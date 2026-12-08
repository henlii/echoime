/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import android.content.Context
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import okhttp3.Call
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

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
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
            .followSslRedirects(true)
            .build()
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

    fun startInstall(context: Context, spec: EchoOfflineModelSpec) {
        if (activeJobs[spec.id]?.isActive == true) return
        val appCtx = context.applicationContext
        val job = scope.launch {
            installModelInternal(appCtx, spec)
        }
        activeJobs[spec.id] = job
        job.invokeOnCompletion {
            activeJobs.remove(spec.id, job)
            activeCalls.remove(spec.id)
        }
    }

    fun cancelInstall(modelId: String) {
        activeCalls.remove(modelId)?.cancel()
        activeJobs.remove(modelId)?.cancel()
        updateState(modelId, ModelTransferState.Idle)
    }

    private suspend fun installModelInternal(context: Context, spec: EchoOfflineModelSpec) {
        val mirror = AppPrefs.getInstance().echoVoice.modelMirrorPrefix.getValue()
        val url = EchoOfflineModelCatalog.resolveDownloadUrl(spec.downloadUrl, mirror)
        val tmpDir = File(context.cacheDir, "echoime-model-dl").apply { mkdirs() }
        val partFile = File(tmpDir, "${spec.id}.part")
        val stagingDir = File(asrRootDir(context), "${spec.id}.staging")

        updateState(spec.id, ModelTransferState.Downloading(0L, spec.approxSizeMb * 1024L * 1024L))

        try {
            val req = Request.Builder().url(url).get().build()
            val call = downloadClient.newCall(req)
            activeCalls[spec.id] = call

            call.execute().use { resp ->
                if (!resp.isSuccessful) {
                    throw IOException("下载失败（HTTP ${resp.code}）")
                }
                val body = resp.body ?: throw IOException("下载响应体为空")
                val total = body.contentLength().takeIf { it > 0L }
                    ?: (spec.approxSizeMb * 1024L * 1024L)
                var downloaded = 0L
                var lastEmit = 0L
                val buf = ByteArray(32 * 1024)
                partFile.outputStream().buffered().use { out ->
                    body.byteStream().use { input ->
                        while (true) {
                            val read = input.read(buf)
                            if (read <= 0) break
                            out.write(buf, 0, read)
                            downloaded += read
                            val now = System.currentTimeMillis()
                            if (now - lastEmit >= PROGRESS_EMIT_INTERVAL_MS) {
                                lastEmit = now
                                updateState(spec.id, ModelTransferState.Downloading(downloaded, total))
                            }
                        }
                    }
                }
                updateState(spec.id, ModelTransferState.Downloading(downloaded, total))
            }

            when (spec.category) {
                EchoOfflineModelCategory.ASR -> {
                    updateState(spec.id, ModelTransferState.Extracting)
                    stagingDir.deleteRecursively()
                    stagingDir.mkdirs()
                    extractTarBz2Safely(partFile, stagingDir)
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
                    updateState(spec.id, ModelTransferState.Deploying)
                    val fileName = spec.grammarFileName ?: throw IllegalStateException("缺少语法模型文件名")
                    val language = spec.grammarLanguage ?: throw IllegalStateException("缺少语法模型标识")
                    val targetFile = RimeGrammarManager.grammarFile(fileName)
                    targetFile.parentFile?.mkdirs()
                    if (!partFile.renameTo(targetFile)) {
                        partFile.copyTo(targetFile, overwrite = true)
                        partFile.delete()
                    }
                    RimeGrammarManager.enableAndDeploy(language).getOrThrow()
                    AppPrefs.getInstance().echoVoice.offlineRimeGrammarId.setValue(spec.id)
                }
            }
            updateState(spec.id, ModelTransferState.Idle)
            Timber.i("Installed offline model: %s", spec.id)
        } catch (e: CancellationException) {
            updateState(spec.id, ModelTransferState.Idle)
            throw e
        } catch (e: Throwable) {
            if (!currentCoroutineContext().isActive) {
                updateState(spec.id, ModelTransferState.Idle)
            } else {
                Timber.w(e, "Failed to install offline model %s", spec.id)
                updateState(spec.id, ModelTransferState.Failed(e.message ?: "安装失败"))
            }
        } finally {
            partFile.delete()
            stagingDir.deleteRecursively()
        }
    }

    suspend fun deleteModel(context: Context, spec: EchoOfflineModelSpec): Result<Unit> =
        withContext(Dispatchers.IO) {
            activeCalls.remove(spec.id)?.cancel()
            activeJobs.remove(spec.id)?.cancelAndJoin()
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
     * 安全解压 .tar.bz2 到目标目录：严格校验路径穿越并忽略符号链接与非常规文件。
     */
    fun extractTarBz2Safely(archiveFile: File, destDir: File) {
        val canonicalRoot = destDir.canonicalFile
        val rootPrefix = canonicalRoot.path + File.separator
        val buf = ByteArray(32 * 1024)
        archiveFile.inputStream().buffered().use { fis ->
            BZip2CompressorInputStream(fis).use { bz2 ->
                TarArchiveInputStream(bz2).use { tar ->
                    var entry = tar.nextEntry
                    while (entry != null) {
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
                                    if (Thread.currentThread().isInterrupted) {
                                        throw InterruptedException("Extraction cancelled")
                                    }
                                    val read = tar.read(buf)
                                    if (read <= 0) break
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
