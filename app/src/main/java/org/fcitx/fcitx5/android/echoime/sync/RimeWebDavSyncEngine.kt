/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import org.fcitx.fcitx5.android.core.FcitxNativeToastGate
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.rime.RimeBootstrap
import org.fcitx.fcitx5.android.echoime.rime.RimeSyncController
import timber.log.Timber
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Rime WebDAV 按设备分目录双向词库同步引擎：
 * 1. 触发本地 Rime sync 并等待异步导出快照落盘稳定至 <extData>/data/rime/sync/<selfId>/
 * 2. MKCOL <selfId>/ 并增量上传本机目录文件（不改动他机目录）
 * 3. PROPFIND 枚举远端他机目录，按需原子下载新增或变更文件至本地 sync/<otherId>/
 * 4. 若有他机新文件，再次触发本地 Rime sync 并等待维护线程稳定完成词典合并
 */
object RimeWebDavSyncEngine {

    private const val STATE_FILE_NAME = ".echoime_webdav_state.json"
    private const val EXPORT_POLL_INTERVAL_MS = 250L
    private const val EXPORT_WAIT_TIMEOUT_MS = 8_000L
    private const val EXPORT_NO_CHANGE_SETTLE_MS = 1_500L
    private const val MERGE_SETTLE_DELAY_MS = 1_000L
    private const val MAX_RIME_SYNC_FILE_BYTES = 64L * 1024L * 1024L
    private const val MIN_FREE_SPACE_BUFFER_BYTES = 32L * 1024L * 1024L

    private val syncMutex = Mutex()
    @Volatile
    private var imeWindowShown: Boolean = false
    @Volatile
    private var lastImeHiddenAtMs: Long = 0L

    fun onImeWindowShown() {
        imeWindowShown = true
    }

    fun onImeWindowHidden() {
        imeWindowShown = false
        lastImeHiddenAtMs = System.currentTimeMillis()
    }

    fun isUserActivelyTyping(quietWindowMs: Long = 5_000L): Boolean {
        if (imeWindowShown) return true
        val hiddenAt = lastImeHiddenAtMs
        return hiddenAt > 0L && (System.currentTimeMillis() - hiddenAt) < quietWindowMs
    }
    private val stateJson = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    @Serializable
    private data class UploadedFileRecord(
        val sha256: String,
        val size: Long
    )

    @Serializable
    private data class DownloadedFileRecord(
        val etag: String? = null,
        val lastModified: String? = null,
        val size: Long = -1L
    )

    @Serializable
    private data class SyncStateCache(
        val uploaded: MutableMap<String, UploadedFileRecord> = mutableMapOf(),
        val downloaded: MutableMap<String, DownloadedFileRecord> = mutableMapOf()
    )

    private data class FileStamp(val size: Long, val lastModified: Long)

    data class SyncSummary(
        val deviceId: String,
        val uploadedFiles: Int,
        val skippedUploads: Int,
        val downloadedFiles: Int,
        val skippedDownloads: Int,
        val otherDeviceCount: Int,
        val endpoint: String,
        val usedBackup: Boolean
    ) {
        fun toDisplayText(): String {
            val route = if (usedBackup) "备用" else "主"
            return "成功（${route}端点，设备 $deviceId）：上传 $uploadedFiles（跳过 $skippedUploads），" +
                "拉取 $downloadedFiles（跳过 $skippedDownloads，他机 $otherDeviceCount 台）"
        }
    }

    internal fun mergeCustomPhraseFile(target: File, incoming: File): Boolean {
        if (!incoming.isFile) return false
        val incText = runCatching { incoming.readText(Charsets.UTF_8) }.getOrNull() ?: return false
        val baseText = if (target.isFile) {
            runCatching { target.readText(Charsets.UTF_8) }.getOrDefault("")
        } else {
            "# Rime table\n# coding: utf-8\n#@/db_name\tcustom_phrase.txt\n#@/db_type\ttabledb\n# 此行之后不能写注释\n"
        }
        val seen = HashSet<Pair<String, String>>()
        for (line in baseText.lines()) {
            val t = line.trim()
            if (t.isEmpty() || t.startsWith("#")) continue
            val parts = t.split('\t')
            if (parts.size >= 2) {
                seen.add(parts[0].trim() to parts[1].trim())
            }
        }
        val toAppend = StringBuilder()
        var added = false
        for (line in incText.lines()) {
            val t = line.trim()
            if (t.isEmpty() || t.startsWith("#")) continue
            val parts = t.split('\t')
            if (parts.size < 2) continue
            val text = parts[0].trim()
            val code = parts[1].trim()
            if (text.isEmpty() || code.isEmpty()) continue
            if (seen.add(text to code)) {
                toAppend.append(t).append('\n')
                added = true
            }
        }
        if (!added) return false
        val finalText = buildString {
            append(baseText)
            if (baseText.isNotEmpty() && !baseText.endsWith('\n')) append('\n')
            append(toAppend)
        }
        target.parentFile?.let { if (!it.exists()) it.mkdirs() }
        val tmp = File(target.parentFile, "${target.name}.tmp")
        return runCatching {
            tmp.writeText(finalText, Charsets.UTF_8)
            if (!tmp.renameTo(target)) {
                tmp.copyTo(target, overwrite = true)
                tmp.delete()
            }
            true
        }.getOrElse {
            tmp.delete()
            false
        }
    }

    private val echoPrefs get() = AppPrefs.getInstance().echoSync

    suspend fun testConnection(): Result<String> = withContext(Dispatchers.IO) {
        val config = currentConfig()
        if (!config.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先配置主 WebDAV 地址"))
        }
        val client = WebDavClient(config)
        client.testConnection().map { meta ->
            val route = if (meta.usedBackup) "备用地址" else "主地址"
            val msg = "连接成功（$route：${meta.endpoint}，HTTP ${meta.httpCode}）"
            recordStatus(msg)
            msg
        }.onFailure { err ->
            recordStatus("连接失败：${err.message ?: err.javaClass.simpleName}")
        }
    }

    suspend fun syncNow(): Result<SyncSummary> = syncMutex.withLock {
        withContext(Dispatchers.IO) {
            val config = currentConfig()
            if (!config.isConfigured()) {
                val err = IllegalStateException("请先配置主 WebDAV 地址")
                recordStatus("同步失败：${err.message}")
                return@withContext Result.failure(err)
            }

            runCatching {
                val extDataDir = RimeBootstrap.resolveExtDataDir()
                val selfId = resolveAndEnsureSelfId(extDataDir)
                val syncRoot = RimeBootstrap.rimeSyncDir(extDataDir)
                if (!syncRoot.exists()) syncRoot.mkdirs()

                val stateFile = File(syncRoot, STATE_FILE_NAME)
                val stateCache = loadStateCache(stateFile)
                var stateDirty = false
                val client = WebDavClient(config)

                try {
                    FcitxNativeToastGate.beginSuppress()
                    val selfSyncDir = File(syncRoot, selfId)
                    val beforeSnapshot = captureDirSnapshot(selfSyncDir)

                    // 第 1 步：触发本地 Rime sync 并等待后台维护线程导出稳定
                    RimeSyncController.triggerSync().getOrThrow()
                    waitForLocalExportStable(selfSyncDir, beforeSnapshot)
                    val localCustomPhrase = File(RimeBootstrap.rimeUserDir(extDataDir), "custom_phrase.txt")
                    if (localCustomPhrase.isFile) {
                        val destCp = File(selfSyncDir, "custom_phrase.txt")
                        val tmpCp = File(selfSyncDir, "custom_phrase.txt.tmp")
                        runCatching {
                            if (!selfSyncDir.exists()) selfSyncDir.mkdirs()
                            localCustomPhrase.copyTo(tmpCp, overwrite = true)
                            if (!tmpCp.renameTo(destCp)) {
                                if (destCp.exists()) destCp.delete()
                                if (!tmpCp.renameTo(destCp)) {
                                    tmpCp.copyTo(destCp, overwrite = true)
                                    tmpCp.delete()
                                }
                            }
                        }.onFailure { tmpCp.delete() }
                    }

                    // 第 2 步：确保远端 <selfId>/ 目录存在并仅上传本机目录文件
                    val mkcolMeta = client.mkcol(selfId).getOrThrow()
                    var lastEndpoint = mkcolMeta.endpoint
                    var lastUsedBackup = mkcolMeta.usedBackup

                    val selfPropfind = client.propfind(selfId, depth = "1").getOrThrow()
                    lastEndpoint = selfPropfind.endpoint
                    lastUsedBackup = selfPropfind.usedBackup
                    val remoteSelfEntries = if (selfPropfind.httpCode == 404) {
                        emptyMap()
                    } else {
                        selfPropfind.entries
                            .filter { !it.isDirectory }
                            .associateBy { it.name }
                    }

                    var uploadedFiles = 0
                    var skippedUploads = 0
                    val localSelfFiles = selfSyncDir.listFiles()
                        ?.filter { it.isFile && !it.name.endsWith(".tmp") && !it.name.startsWith(".") }
                        ?.sortedBy { it.name }
                        ?: emptyList()

                    for (file in localSelfFiles) {
                        val fileName = file.name
                        if (!isSafeSingleSegment(fileName)) continue
                        val localSize = file.length()
                        val localSha = sha256File(file)
                        val remoteEntry = remoteSelfEntries[fileName]
                        val prevUploaded = stateCache.uploaded[fileName]

                        val unchanged = remoteEntry != null &&
                            prevUploaded != null &&
                            prevUploaded.sha256 == localSha &&
                            prevUploaded.size == localSize &&
                            (remoteEntry.contentLength < 0L || remoteEntry.contentLength == localSize)

                        if (unchanged) {
                            skippedUploads++
                            continue
                        }

                        val putMeta = client.putFile("$selfId/$fileName", file).getOrThrow()
                        lastEndpoint = putMeta.endpoint
                        lastUsedBackup = putMeta.usedBackup
                        stateCache.uploaded[fileName] = UploadedFileRecord(localSha, localSize)
                        stateDirty = true
                        uploadedFiles++
                    }

                    // 第 3 步：列举远端他机目录并按需原子下载新增/变更文件
                    val rootPropfind = client.propfind("", depth = "1").getOrThrow()
                    lastEndpoint = rootPropfind.endpoint
                    lastUsedBackup = rootPropfind.usedBackup

                    val otherDeviceDirs = rootPropfind.entries.filter { entry ->
                        isSyncableOtherDeviceDir(entry, selfId)
                    }

                    var downloadedFiles = 0
                    var skippedDownloads = 0
                    var customPhraseMerged = false

                    for (dirEntry in otherDeviceDirs) {
                        val otherId = dirEntry.name
                        val otherPropfind = client.propfind(otherId, depth = "1").getOrThrow()
                        lastEndpoint = otherPropfind.endpoint
                        lastUsedBackup = otherPropfind.usedBackup

                        val localOtherDir = File(syncRoot, otherId)
                        if (!localOtherDir.exists()) localOtherDir.mkdirs()

                        for (fileEntry in otherPropfind.entries) {
                            if (fileEntry.isDirectory) continue
                            val fileName = fileEntry.name
                            if (!isSafeSingleSegment(fileName) || fileName.startsWith(".")) continue

                            val localTarget = File(localOtherDir, fileName)
                            val stateKey = "$otherId/$fileName"
                            val prevDown = stateCache.downloaded[stateKey]

                            val unchanged = localTarget.isFile &&
                                prevDown != null &&
                                matchesRemoteVersion(prevDown, fileEntry, localTarget.length())

                            if (unchanged) {
                                skippedDownloads++
                                continue
                            }

                            if (fileEntry.contentLength > MAX_RIME_SYNC_FILE_BYTES) {
                                throw NonRetryableSyncException("远端词库文件超过大小上限（$fileName）")
                            }
                            val expectedSize = fileEntry.contentLength.coerceAtLeast(0L)
                            if (localOtherDir.usableSpace < expectedSize + MIN_FREE_SPACE_BUFFER_BYTES) {
                                throw IOException("设备可用存储空间不足，无法拉取词库文件（$fileName）")
                            }

                            val getMeta = client.getFile(
                                relativePath = "$otherId/$fileName",
                                targetFile = localTarget,
                                maxBytes = MAX_RIME_SYNC_FILE_BYTES
                            ).getOrThrow()
                            if (fileName.equals("custom_phrase.txt", ignoreCase = true)) {
                                val targetCp = File(RimeBootstrap.rimeUserDir(extDataDir), "custom_phrase.txt")
                                if (mergeCustomPhraseFile(targetCp, localTarget)) {
                                    customPhraseMerged = true
                                }
                            }
                            lastEndpoint = getMeta.endpoint
                            lastUsedBackup = getMeta.usedBackup
                            stateCache.downloaded[stateKey] = DownloadedFileRecord(
                                etag = fileEntry.etag,
                                lastModified = fileEntry.lastModified,
                                size = if (fileEntry.contentLength >= 0L) fileEntry.contentLength else localTarget.length()
                            )
                            stateDirty = true
                            downloadedFiles++
                        }
                    }

                    // 第 4 步：若有他机新文件，再次触发本地 Rime sync 并等待维护线程落盘合并
                    if (downloadedFiles > 0) {
                        val beforeMergeSnapshot = captureDirSnapshot(selfSyncDir)
                        RimeSyncController.triggerSync().getOrThrow()
                        waitForLocalExportStable(selfSyncDir, beforeMergeSnapshot, maxWaitMs = MERGE_SETTLE_DELAY_MS * 3)
                    }
                    if (customPhraseMerged) {
                        runCatching { RimeSyncController.triggerDeploy() }
                    }

                    val summary = SyncSummary(
                        deviceId = selfId,
                        uploadedFiles = uploadedFiles,
                        skippedUploads = skippedUploads,
                        downloadedFiles = downloadedFiles,
                        skippedDownloads = skippedDownloads,
                        otherDeviceCount = otherDeviceDirs.size,
                        endpoint = lastEndpoint,
                        usedBackup = lastUsedBackup
                    )
                    recordStatus(summary.toDisplayText())
                    Timber.i("Rime WebDAV sync completed: ${summary.toDisplayText()}")
                    summary
                } finally {
                    FcitxNativeToastGate.endSuppress(graceMs = 3_500L)
                    if (stateDirty) {
                        saveStateCache(stateFile, stateCache)
                    }
                }
            }.onFailure { err ->
                Timber.w(err, "Rime WebDAV sync failed")
                recordStatus("同步失败：${err.message ?: err.javaClass.simpleName}")
            }
        }
    }

    internal fun isSyncableOtherDeviceDir(entry: WebDavEntry, selfId: String): Boolean {
        return entry.isDirectory &&
            entry.name != selfId &&
            !entry.name.equals(EchoFileTransferEngine.WEBDAV_TRANSFER_DIR, ignoreCase = true) &&
            !entry.name.equals("clipboard", ignoreCase = true) &&
            RimeBootstrap.isValidInstallationId(entry.name)
    }

    private fun resolveAndEnsureSelfId(extDataDir: File): String {
        val fromFile = RimeBootstrap.readInstallationId(extDataDir)
        if (fromFile != null && RimeBootstrap.isValidInstallationId(fromFile)) {
            if (echoPrefs.rimeDeviceId.getValue() != fromFile) {
                echoPrefs.rimeDeviceId.setValue(fromFile)
            }
            return fromFile
        }
        val fromPref = echoPrefs.rimeDeviceId.getValue().trim()
            .takeIf { RimeBootstrap.isValidInstallationId(it) }
        val chosen = fromPref ?: RimeBootstrap.generateDefaultInstallationId()
        RimeBootstrap.updateInstallationId(chosen, extDataDir).getOrThrow()
        echoPrefs.rimeDeviceId.setValue(chosen)
        return chosen
    }

    private fun captureDirSnapshot(dir: File): Map<String, FileStamp> {
        if (!dir.isDirectory) return emptyMap()
        return dir.listFiles()
            ?.filter { it.isFile && !it.name.startsWith(".") && !it.name.endsWith(".tmp") }
            ?.associate { it.name to FileStamp(it.length(), it.lastModified()) }
            ?: emptyMap()
    }

    /**
     * librime 的 RimeSyncUserData() 会启动后台维护线程异步写盘：
     * 等待目录出现相对 beforeSnapshot 的变化，并在连续两次轮询内大小与修改时间保持稳定后再继续。
     */
    private suspend fun waitForLocalExportStable(
        selfSyncDir: File,
        beforeSnapshot: Map<String, FileStamp>,
        maxWaitMs: Long = EXPORT_WAIT_TIMEOUT_MS
    ) {
        val startedAt = System.currentTimeMillis()
        var previous = beforeSnapshot
        var observedChange = false
        var stableRounds = 0

        while (System.currentTimeMillis() - startedAt < maxWaitMs) {
            delay(EXPORT_POLL_INTERVAL_MS)
            val current = captureDirSnapshot(selfSyncDir)
            if (current.isEmpty()) continue

            if (current != beforeSnapshot) {
                observedChange = true
            }
            if (current == previous) {
                stableRounds++
            } else {
                stableRounds = 0
                previous = current
            }

            if (observedChange && stableRounds >= 2) {
                return
            }
            // 若旧快照非空且超过静默窗口未观察到 mtime/size 变化，说明本轮导出未改盘或已完成
            if (!observedChange && beforeSnapshot.isNotEmpty() &&
                System.currentTimeMillis() - startedAt >= EXPORT_NO_CHANGE_SETTLE_MS &&
                stableRounds >= 2
            ) {
                return
            }
        }
    }

    private fun matchesRemoteVersion(
        cached: DownloadedFileRecord,
        remote: WebDavEntry,
        localSize: Long
    ): Boolean {
        if (remote.contentLength >= 0L && remote.contentLength != localSize) return false
        if (!remote.etag.isNullOrBlank()) {
            return cached.etag == remote.etag
        }
        if (!remote.lastModified.isNullOrBlank()) {
            return cached.lastModified == remote.lastModified &&
                (remote.contentLength < 0L || cached.size == remote.contentLength)
        }
        return false
    }

    private fun loadStateCache(stateFile: File): SyncStateCache {
        if (!stateFile.isFile) return SyncStateCache()
        return runCatching {
            stateJson.decodeFromString<SyncStateCache>(stateFile.readText(Charsets.UTF_8))
        }.getOrElse { SyncStateCache() }
    }

    private fun saveStateCache(stateFile: File, cache: SyncStateCache) {
        val tmp = File(stateFile.parentFile, "${stateFile.name}.tmp")
        runCatching {
            tmp.writeText(stateJson.encodeToString(cache), Charsets.UTF_8)
            if (!tmp.renameTo(stateFile)) {
                tmp.copyTo(stateFile, overwrite = true)
                tmp.delete()
            }
        }.onFailure {
            tmp.delete()
            Timber.w(it, "Failed to persist Rime WebDAV sync state cache")
        }
    }

    private fun sha256File(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(16 * 1024)
        file.inputStream().buffered().use { input ->
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                digest.update(buffer, 0, read)
            }
        }
        return digest.digest().joinToString("") { "%02X".format(Locale.ROOT, it) }
    }

    private fun isSafeSingleSegment(name: String): Boolean {
        return name.isNotEmpty() &&
            name != "." &&
            name != ".." &&
            !name.contains('/') &&
            !name.contains('\\') &&
            !name.contains('\u0000')
    }

    private fun currentConfig(): EndpointConfig = EchoSyncEndpoints.resolveWebDavConfig(echoPrefs)

    private fun recordStatus(message: String) {
        val ts = SimpleDateFormat("yyyy-MM-dd HH:mm:ss", Locale.getDefault()).format(Date())
        echoPrefs.rimeLastSyncTime.setValue(ts)
        echoPrefs.rimeLastSyncStatus.setValue("[$ts] $message")
    }
}
