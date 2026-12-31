/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import android.content.Context
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.Call
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Request
import org.apache.commons.compress.archivers.tar.TarArchiveInputStream
import org.apache.commons.compress.compressors.bzip2.BZip2CompressorInputStream
import org.fcitx.fcitx5.android.FcitxApplication
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.rime.RimeGrammarManager
import org.fcitx.fcitx5.android.echoime.sync.EchoHttpClients
import org.fcitx.fcitx5.android.echoime.voice.EchoOfflineAsrClient
import timber.log.Timber
import java.io.File
import java.io.IOException
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/**
 * 离线模型下载、安全解压、启用与删除总控：
 * 所有模型文件均存于应用私有目录（filesDir / getExternalFilesDir），
 * 卸载 EchoIME 时由系统同步彻底清除，不留残留。
 */
object EchoOfflineModelManager {

    sealed interface ModelTransferState {
        data object Idle : ModelTransferState
        data class Downloading(val downloadedBytes: Long, val totalBytes: Long) : ModelTransferState
        data object Extracting : ModelTransferState
        data object Deploying : ModelTransferState
        data class Failed(val message: String) : ModelTransferState
    }

    private const val ASR_REL_DIR = "echoime/models/asr"
    private const val READY_MARKER = ".ready"
    private const val PROGRESS_EMIT_INTERVAL_MS = 150L
    private const val MAX_EXTRACT_TOTAL_BYTES = 1536L * 1024L * 1024L
    private const val MIN_FREE_SPACE_BUFFER_BYTES = 64L * 1024L * 1024L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val installLock = Any()
    private val activeJobs = ConcurrentHashMap<String, Job>()
    private val activeCalls = ConcurrentHashMap<String, Call>()

    private val _transferStates = MutableStateFlow<Map<String, ModelTransferState>>(emptyMap())
    val transferStates: StateFlow<Map<String, ModelTransferState>> = _transferStates.asStateFlow()

    private val downloadClient by lazy {
        EchoHttpClients.shared.newBuilder()
            .connectTimeout(15L, TimeUnit.SECONDS)
            .readTimeout(60L, TimeUnit.SECONDS)
            .writeTimeout(30L, TimeUnit.SECONDS)
            .followRedirects(true)
            .followSslRedirects(false)
            .build()
    }

    internal fun isAllowedDownloadUrl(rawUrl: String): Boolean {
        val parsed = rawUrl.trim().toHttpUrlOrNull() ?: return false
        if (parsed.scheme == "https") return true
        if (parsed.scheme != "http") return false
        val host = parsed.host.lowercase(Locale.ROOT)
        if (host == "localhost" || host == "::1" || host.endsWith(".local")) return true
        val parts = host.split('.')
        if (parts.size == 4) {
            val o = IntArray(4)
            for (i in 0 until 4) {
                val v = parts[i].toIntOrNull() ?: return false
                if (v !in 0..255) return false
                o[i] = v
            }
            return o[0] == 10 ||
                o[0] == 127 ||
                (o[0] == 172 && o[1] in 16..31) ||
                (o[0] == 192 && o[1] == 168) ||
                (o[0] == 100 && o[1] in 64..127) ||
                (o[0] == 169 && o[1] == 254)
        }
        if (host.contains(':')) {
            val clean = host.trim('[', ']')
            return clean == "::1" ||
                clean.startsWith("fc") || clean.startsWith("fd") ||
                clean.startsWith("fe8") || clean.startsWith("fe9") ||
                clean.startsWith("fea") || clean.startsWith("feb")
        }
        return false
    }

    fun asrRootDir(context: Context): File = File(context.applicationContext.filesDir, ASR_REL_DIR)

    fun asrModelDir(context: Context, modelId: String): File = File(asrRootDir(context), modelId)

    private fun isDirectBoot(): Boolean = runCatching {
        FcitxApplication.getInstance().isDirectBootMode
    }.getOrDefault(false)

    fun isInstalled(context: Context, spec: EchoOfflineModelSpec): Boolean {
        if (isDirectBoot()) return false
        return when (spec.category) {
            EchoOfflineModelCategory.ASR -> {
                val dir = asrModelDir(context, spec.id)
                val arch = spec.asrArch ?: return false
                File(dir, READY_MARKER).isFile && EchoOfflineAsrModelLocator.locate(dir, arch) != null
            }
            EchoOfflineModelCategory.RIME_GRAMMAR -> {
                val name = spec.grammarFileName ?: return false
                val file = RimeGrammarManager.grammarFile(name)
                file.isFile && file.length() > 1024L * 1024L
            }
        }
    }

    fun installedSizeBytes(context: Context, spec: EchoOfflineModelSpec): Long {
        if (!isInstalled(context, spec)) return 0L
        return when (spec.category) {
            EchoOfflineModelCategory.ASR -> dirSizeBytes(asrModelDir(context, spec.id))
            EchoOfflineModelCategory.RIME_GRAMMAR -> {
                val name = spec.grammarFileName ?: return 0L
                RimeGrammarManager.grammarFile(name).length()
            }
        }
    }

    fun installedAsrModels(context: Context): List<EchoOfflineModelSpec> {
        return EchoOfflineModelCatalog.ASR_MODELS.filter { isInstalled(context, it) }
    }

    fun installedGrammarModels(context: Context): List<EchoOfflineModelSpec> {
        return EchoOfflineModelCatalog.RIME_GRAMMAR_MODELS.filter { isInstalled(context, it) }
    }

    fun totalInstalledBytes(context: Context): Long {
        return EchoOfflineModelCatalog.MODELS.sumOf { installedSizeBytes(context, it) }
    }

    fun resolveActiveAsrModel(
        context: Context
    ): Pair<EchoOfflineModelSpec, EchoOfflineAsrModelLocator.ResolvedAsrModelFiles>? {
        if (isDirectBoot()) return null
        val voicePrefs = AppPrefs.getInstance().echoVoice
        val preferredId = voicePrefs.offlineAsrModelId.getValue().trim()
        val preferred = preferredId.takeIf { it.isNotEmpty() }
            ?.let { EchoOfflineModelCatalog.findById(it) }
            ?.takeIf { it.category == EchoOfflineModelCategory.ASR && isInstalled(context, it) }
        val spec = preferred ?: installedAsrModels(context).firstOrNull() ?: return null
        val arch = spec.asrArch ?: return null
        val files = EchoOfflineAsrModelLocator.locate(asrModelDir(context, spec.id), arch) ?: return null
        return spec to files
    }

    private val installSeq = java.util.concurrent.atomic.AtomicLong(0L)

    private fun updateStateIfCurrent(modelId: String, job: Job?, state: ModelTransferState) {
        val isCurrent = synchronized(installLock) {
            job != null && activeJobs[modelId] === job
        }
        if (isCurrent) {
            updateState(modelId, state)
        }
    }

    fun startInstall(context: Context, spec: EchoOfflineModelSpec) {
        synchronized(installLock) {
            if (activeJobs[spec.id]?.isActive == true) return
            val appCtx = context.applicationContext
            val runId = installSeq.incrementAndGet()
            val job = scope.launch(start = CoroutineStart.LAZY) {
                installModelInternal(appCtx, spec, runId)
            }
            activeJobs[spec.id] = job
            job.invokeOnCompletion {
                synchronized(installLock) {
                    if (activeJobs.remove(spec.id, job)) {
                        activeCalls.remove(spec.id)
                    }
                }
            }
            job.start()
        }
    }

    fun cancelInstall(modelId: String) {
        val call: Call?
        val job: Job?
        synchronized(installLock) {
            call = activeCalls.remove(modelId)
            job = activeJobs.remove(modelId)
        }
        call?.cancel()
        job?.cancel()
        updateState(modelId, ModelTransferState.Idle)
    }

    private suspend fun installModelInternal(context: Context, spec: EchoOfflineModelSpec, runId: Long) {
        val myJob = currentCoroutineContext()[Job]
        val mirror = AppPrefs.getInstance().echoVoice.modelMirrorPrefix.getValue()
        val url = EchoOfflineModelCatalog.resolveDownloadUrl(spec.downloadUrl, mirror)
        val tmpDir = File(context.cacheDir, "echoime-model-dl").apply { mkdirs() }
        val partFile = File(tmpDir, "${spec.id}.${runId}.part")
        val stagingDir = File(asrRootDir(context), "${spec.id}.${runId}.staging")

        updateStateIfCurrent(spec.id, myJob, ModelTransferState.Downloading(0L, spec.approxSizeMb * 1024L * 1024L))

        try {
            if (!isAllowedDownloadUrl(url)) {
                throw IllegalArgumentException("公网模型地址仅允许使用 https://，内网地址方可使用 http://")
            }
            val approxBytes = spec.approxSizeMb.coerceAtLeast(1) * 1024L * 1024L
            if (tmpDir.usableSpace < approxBytes + MIN_FREE_SPACE_BUFFER_BYTES) {
                throw IOException("手机可用存储空间不足，无法下载模型")
            }

            val req = Request.Builder().url(url).get().build()
            val call = downloadClient.newCall(req)
            val registered = synchronized(installLock) {
                if (myJob != null && myJob.isActive && activeJobs[spec.id] === myJob) {
                    activeCalls[spec.id] = call
                    true
                } else {
                    false
                }
            }
            if (!registered) {
                call.cancel()
                throw CancellationException("安装任务已被取消或替换")
            }

            call.execute().use { resp ->
                if (!resp.isSuccessful) {
                    throw IOException("下载失败（HTTP ${resp.code}）")
                }
                val body = resp.body ?: throw IOException("下载响应体为空")
                val total = body.contentLength().takeIf { it > 0L } ?: approxBytes
                if (tmpDir.usableSpace < total + MIN_FREE_SPACE_BUFFER_BYTES) {
                    throw IOException("手机可用存储空间不足，无法下载模型")
                }
                var downloaded = 0L
                var lastEmit = 0L
                val buf = ByteArray(32 * 1024)
                partFile.outputStream().buffered().use { out ->
                    body.byteStream().use { input ->
                        while (true) {
                            currentCoroutineContext().ensureActive()
                            val read = input.read(buf)
                            if (read <= 0) break
                            out.write(buf, 0, read)
                            downloaded += read
                            val now = System.currentTimeMillis()
                            if (now - lastEmit >= PROGRESS_EMIT_INTERVAL_MS) {
                                lastEmit = now
                                updateStateIfCurrent(spec.id, myJob, ModelTransferState.Downloading(downloaded, total))
                            }
                        }
                    }
                }
                updateStateIfCurrent(spec.id, myJob, ModelTransferState.Downloading(downloaded, total))
            }

            currentCoroutineContext().ensureActive()

            when (spec.category) {
                EchoOfflineModelCategory.ASR -> {
                    updateStateIfCurrent(spec.id, myJob, ModelTransferState.Extracting)
                    stagingDir.deleteRecursively()
                    stagingDir.mkdirs()
                    extractTarBz2Safely(partFile, stagingDir) { myJob?.isActive == false }
                    currentCoroutineContext().ensureActive()
                    if (spec.pruneNonInt8) {
                        pruneNonInt8Weights(stagingDir)
                    }
                    val arch = spec.asrArch ?: throw IllegalStateException("未知语音模型架构")
                    EchoOfflineAsrModelLocator.locate(stagingDir, arch)
                        ?: throw IOException("解压后缺少必需的模型文件")

                    val targetDir = asrModelDir(context, spec.id)
                    targetDir.deleteRecursively()
                    targetDir.parentFile?.mkdirs()
                    if (!stagingDir.renameTo(targetDir)) {
                        stagingDir.copyRecursively(targetDir, overwrite = true)
                        stagingDir.deleteRecursively()
                    }
                    File(targetDir, READY_MARKER).writeText("ok\n", Charsets.UTF_8)

                    val voicePrefs = AppPrefs.getInstance().echoVoice
                    if (voicePrefs.offlineAsrModelId.getValue().isBlank()) {
                        voicePrefs.offlineAsrModelId.setValue(spec.id)
                    }
                }
                EchoOfflineModelCategory.RIME_GRAMMAR -> {
                    updateStateIfCurrent(spec.id, myJob, ModelTransferState.Deploying)
                    val fileName = spec.grammarFileName ?: throw IllegalStateException("缺少语法模型文件名")
                    val language = spec.grammarLanguage ?: throw IllegalStateException("缺少语法模型标识")
                    val targetFile = RimeGrammarManager.grammarFile(fileName)
                    targetFile.parentFile?.mkdirs()
                    val sameDirTmp = File(targetFile.parentFile, "${targetFile.name}.${runId}.tmp")
                    try {
                        partFile.copyTo(sameDirTmp, overwrite = true)
                        if (!sameDirTmp.renameTo(targetFile)) {
                            if (targetFile.exists()) targetFile.delete()
                            if (!sameDirTmp.renameTo(targetFile)) {
                                throw IOException("原子写入语法模型文件失败")
                            }
                        }
                    } finally {
                        sameDirTmp.delete()
                    }
                    RimeGrammarManager.enableAndDeploy(language).getOrThrow()
                    AppPrefs.getInstance().echoVoice.offlineRimeGrammarId.setValue(spec.id)
                }
            }
            updateStateIfCurrent(spec.id, myJob, ModelTransferState.Idle)
            Timber.i("Installed offline model: %s", spec.id)
        } catch (e: CancellationException) {
            updateStateIfCurrent(spec.id, myJob, ModelTransferState.Idle)
            throw e
        } catch (e: Throwable) {
            if (!currentCoroutineContext().isActive) {
                updateStateIfCurrent(spec.id, myJob, ModelTransferState.Idle)
            } else {
                Timber.w(e, "Failed to install offline model %s", spec.id)
                updateStateIfCurrent(spec.id, myJob, ModelTransferState.Failed(e.message ?: "安装失败"))
            }
        } finally {
            partFile.delete()
            stagingDir.deleteRecursively()
        }
    }

    suspend fun deleteModel(context: Context, spec: EchoOfflineModelSpec): Result<Unit> =
        withContext(Dispatchers.IO) {
            val call: Call?
            val job: Job?
            synchronized(installLock) {
                call = activeCalls.remove(spec.id)
                job = activeJobs.remove(spec.id)
            }
            call?.cancel()
            job?.cancelAndJoin()
            updateState(spec.id, ModelTransferState.Idle)
            runCatching {
                val voicePrefs = AppPrefs.getInstance().echoVoice
                when (spec.category) {
                    EchoOfflineModelCategory.ASR -> {
                        asrModelDir(context, spec.id).deleteRecursively()
                        if (voicePrefs.offlineAsrModelId.getValue() == spec.id) {
                            val next = installedAsrModels(context).firstOrNull()
                            voicePrefs.offlineAsrModelId.setValue(next?.id.orEmpty())
                            if (next == null && voicePrefs.asrEngineMode.getValue() == "offline") {
                                voicePrefs.asrEngineMode.setValue("online")
                            }
                            EchoOfflineAsrClient.unloadModel(context)
                        }
                    }
                    EchoOfflineModelCategory.RIME_GRAMMAR -> {
                        spec.grammarFileName?.let { name ->
                            RimeGrammarManager.grammarFile(name).delete()
                        }
                        if (voicePrefs.offlineRimeGrammarId.getValue() == spec.id) {
                            val next = installedGrammarModels(context).firstOrNull()
                            if (next != null && next.grammarLanguage != null) {
                                RimeGrammarManager.enableAndDeploy(next.grammarLanguage)
                                voicePrefs.offlineRimeGrammarId.setValue(next.id)
                            } else {
                                RimeGrammarManager.disableAndDeploy()
                                voicePrefs.offlineRimeGrammarId.setValue("")
                            }
                        }
                    }
                }
                updateState(spec.id, ModelTransferState.Idle)
            }
        }

    /**
     * 安全解压 .tar.bz2 到目标目录：严格校验路径穿越、总解压字节上限与可用存储空间，并响应协程取消。
     */
    fun extractTarBz2Safely(
        archiveFile: File,
        destDir: File,
        isCancelled: () -> Boolean = { false }
    ) {
        val canonicalRoot = destDir.canonicalFile
        if (!canonicalRoot.exists()) canonicalRoot.mkdirs()
        val minRequiredSpace = maxOf(archiveFile.length() * 2L, MIN_FREE_SPACE_BUFFER_BYTES)
        if (canonicalRoot.usableSpace < minRequiredSpace) {
            throw IOException("设备可用存储空间不足，无法解压模型")
        }
        val rootPrefix = canonicalRoot.path + File.separator
        val buf = ByteArray(32 * 1024)
        var totalExtracted = 0L
        var nextSpaceCheck = 16L * 1024L * 1024L
        archiveFile.inputStream().buffered().use { fis ->
            BZip2CompressorInputStream(fis).use { bz2 ->
                TarArchiveInputStream(bz2).use { tar ->
                    var entry = tar.nextEntry
                    while (entry != null) {
                        if (isCancelled() || Thread.currentThread().isInterrupted) {
                            throw CancellationException("Extraction cancelled")
                        }
                        if (!tar.canReadEntryData(entry)) {
                            entry = tar.nextEntry
                            continue
                        }
                        if (entry.isSymbolicLink || entry.isLink) {
                            entry = tar.nextEntry
                            continue
                        }
                        val target = File(canonicalRoot, entry.name).canonicalFile
                        if (target != canonicalRoot && !target.path.startsWith(rootPrefix)) {
                            throw SecurityException("Blocked tar-slip entry: ${entry.name}")
                        }
                        if (entry.isDirectory) {
                            target.mkdirs()
                        } else if (entry.isFile) {
                            target.parentFile?.mkdirs()
                            target.outputStream().buffered().use { out ->
                                while (true) {
                                    if (isCancelled() || Thread.currentThread().isInterrupted) {
                                        throw CancellationException("Extraction cancelled")
                                    }
                                    val read = tar.read(buf)
                                    if (read <= 0) break
                                    totalExtracted += read
                                    if (totalExtracted > MAX_EXTRACT_TOTAL_BYTES) {
                                        throw IOException("模型解压体积超过上限（1.5 GB），已中止")
                                    }
                                    if (totalExtracted >= nextSpaceCheck) {
                                        nextSpaceCheck = totalExtracted + 16L * 1024L * 1024L
                                        if (canonicalRoot.usableSpace < MIN_FREE_SPACE_BUFFER_BYTES) {
                                            throw IOException("设备可用存储空间不足，解压已中止")
                                        }
                                    }
                                    out.write(buf, 0, read)
                                }
                            }
                        }
                        entry = tar.nextEntry
                    }
                }
            }
        }
    }

    /**
     * 针对包含 FP32 与 INT8 双份权重的模型包，清理冗余 FP32 权重与示例音频以压缩占用。
     */
    fun pruneNonInt8Weights(modelDir: File) {
        val allFiles = modelDir.walkTopDown().filter { it.isFile }.toList()
        val hasInt8Encoder = allFiles.any {
            it.name.contains("encoder", ignoreCase = true) && it.name.contains(".int8.onnx", ignoreCase = true)
        }
        val hasInt8Joiner = allFiles.any {
            it.name.contains("joiner", ignoreCase = true) && it.name.contains(".int8.onnx", ignoreCase = true)
        }
        for (file in allFiles) {
            val lower = file.name.lowercase()
            if (lower.endsWith(".wav")) {
                file.delete()
                continue
            }
            if (hasInt8Encoder && lower.contains("encoder") && lower.endsWith(".onnx") && !lower.contains(".int8.")) {
                file.delete()
            } else if (hasInt8Joiner && lower.contains("joiner") && lower.endsWith(".onnx") && !lower.contains(".int8.")) {
                file.delete()
            }
        }
    }

    private fun dirSizeBytes(dir: File): Long {
        if (!dir.exists()) return 0L
        return dir.walkTopDown().filter { it.isFile }.sumOf { it.length() }
    }

    private fun updateState(modelId: String, state: ModelTransferState) {
        _transferStates.update { current ->
            if (state == ModelTransferState.Idle) current - modelId else current + (modelId to state)
        }
    }
}
