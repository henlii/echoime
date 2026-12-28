/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.content.ClipData
import android.content.ClipDescription
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.annotation.Keep
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.Call
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Request
import org.fcitx.fcitx5.android.data.clipboard.ClipboardManager
import org.fcitx.fcitx5.android.data.clipboard.db.ClipboardEntry
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.utils.WeakHashSet
import org.fcitx.fcitx5.android.utils.appContext
import org.fcitx.fcitx5.android.utils.clipboardManager
import timber.log.Timber
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.UUID

/**
 * SyncClipboard 跨设备剪贴板同步协调器：
 * - 作为系统默认输入法直接监听系统剪贴板变化，支持后台实时推送全部文本（含密码管理器等敏感项）；
 * - 后台保持 SSE 实时事件流（不支持 SSE 时自动回退为低频轮询），电脑端复制后无需弹起键盘也能实时拉取；
 * - 写入远端拉取内容前设置防回环窗口（3,000 ms），阻断双端循环；
 * - 自动轮询不会用已处理过的旧文本覆盖本地刚复制的新内容。
 */
object SyncClipboardCoordinator {

    internal const val LOOP_GUARD_WINDOW_MS = 3_000L
    internal const val PUSH_DEDUP_WINDOW_MS = 1_500L
    internal const val PULL_RETRY_DELAY_MS = 1_500L
    internal const val PENDING_FOREGROUND_CLIP_TTL_MS = 10L * 60L * 1_000L
    internal const val ANDROID_CLIPBOARD_SAFE_UTF16_CHARS = 200_000
    internal val PUSH_RETRY_DELAYS_MS = longArrayOf(1_500L, 4_000L)

    private data class PendingForegroundClip(
        val text: String,
        val html: String,
        val richHash: String,
        val plainHash: String,
        val writtenAtMs: Long
    )

    private sealed interface PushPayload {
        val hash: String

        data class RichText(
            val text: String,
            val html: String,
            override val hash: String
        ) : PushPayload

        data class LocalAttachment(
            val fileName: String,
            val tempFile: File,
            val isImage: Boolean,
            override val hash: String
        ) : PushPayload
    }

    data class RemoteAttachment(
        val fileName: String,
        val localFile: File,
        val mimeType: String,
        val size: Long,
        val isImage: Boolean,
        val hash: String,
        val updatedAtMs: Long,
        val fromBackup: Boolean = false
    )

    /**
     * 远端 SyncClipboard 存在超过 10 MB 自动同步上限的附件时，仅保存元数据提示，不自动下载。
     */
    data class PendingLargeAttachment(
        val fileName: String,
        val sizeBytes: Long,
        val isImage: Boolean,
        val hash: String,
        val detectedAtMs: Long
    )

    fun interface OnAttachmentUpdateListener {
        fun onAttachmentUpdate(attachment: RemoteAttachment?)
    }

    fun interface OnPendingLargeUpdateListener {
        fun onPendingLargeUpdate(pending: PendingLargeAttachment?)
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val pullMutex = Mutex()
    private val stateLock = Any()
    private val pushQueue = Channel<PushPayload>(
        capacity = Channel.CONFLATED,
        onUndeliveredElement = { dropped ->
            if (dropped is PushPayload.LocalAttachment) {
                dropped.tempFile.delete()
            }
        }
    )
    private val pushSeq = MutableStateFlow(0L)
    private val attachmentListeners = WeakHashSet<OnAttachmentUpdateListener>()
    private val pendingLargeListeners = WeakHashSet<OnPendingLargeUpdateListener>()

    @Volatile
    private var initialized = false

    @Volatile
    private var imeWindowVisible = false

    @Volatile
    private var systemClipboardRegistered = false

    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }
    private var lastSystemClipTimestamp = -1L
    private var lastSystemClipHash = 0

    private var pollingJob: Job? = null
    private var sseJob: Job? = null
    @Volatile
    private var sseActiveCall: Call? = null
    @Volatile
    private var sseConnected: Boolean = false
    @Volatile
    private var sseLastFrameAtMs: Long = 0L
    @Volatile
    private var sseStartedAtMs: Long = 0L
    @Volatile
    private var sseUnsupportedForConfig: EndpointConfig? = null
    private var cachedConfig: EndpointConfig? = null
    private var cachedClient: SyncClipboardClient? = null

    private var lastEtag: String? = null
    private var lastPulledHash: String? = null
    private var lastPulledPlainTextHash: String? = null
    private var lastPulledAtMs: Long = 0L
    private var lastPushedHash: String? = null
    private var lastPushedAtMs: Long = 0L
    private var inFlightPushHash: String? = null
    private var lastPulledAttachmentHash: String? = null
    private var latestAttachment: RemoteAttachment? = null
    private var pendingLargeAttachment: PendingLargeAttachment? = null
    private var pendingForegroundClip: PendingForegroundClip? = null

    private val echoPrefs get() = AppPrefs.getInstance().echoSync

    @Keep
    private val systemClipboardListener = android.content.ClipboardManager.OnPrimaryClipChangedListener {
        val clip = runCatching { appContext.clipboardManager.primaryClip }.getOrNull() ?: return@OnPrimaryClipChangedListener
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ts = clip.description.timestamp
            if (ts > 0L && ts == lastSystemClipTimestamp) return@OnPrimaryClipChangedListener
            if (ts > 0L) lastSystemClipTimestamp = ts
        } else {
            val ts = System.currentTimeMillis()
            val h = clip.hashCode()
            if (ts - lastSystemClipTimestamp < 100L && h == lastSystemClipHash) return@OnPrimaryClipChangedListener
            lastSystemClipTimestamp = ts
            lastSystemClipHash = h
        }
        val localUris = mutableListOf<Uri>()
        for (idx in 0 until clip.itemCount) {
            val u = clip.getItemAt(idx)?.uri ?: continue
            val scheme = u.scheme?.lowercase(Locale.ROOT)
            if (scheme == "content" || scheme == "file") {
                localUris.add(u)
            }
        }
        // 参考 Windows：一次复制多个文件/图片时静默跳过
        if (localUris.size > 1) {
            Timber.d("SyncClipboard skipped multi-file clipboard (${localUris.size} items)")
            return@OnPrimaryClipChangedListener
        }
        if (localUris.size == 1) {
            val singleUri = localUris[0]
            val descMime = (0 until clip.description.mimeTypeCount)
                .mapNotNull { clip.description.getMimeType(it) }
                .firstOrNull {
                    !it.equals("text/plain", true) &&
                        !it.equals("text/html", true) &&
                        !it.equals("text/uri-list", true)
                }
            scope.launch(Dispatchers.IO) {
                onLocalAttachmentUriUpdate(singleUri, descMime)
            }
            return@OnPrimaryClipChangedListener
        }
        val firstItem = if (clip.itemCount > 0) clip.getItemAt(0) else null
        val rawText = firstItem?.text?.toString()
            ?: runCatching { firstItem?.coerceToText(appContext)?.toString() }.getOrNull()
            ?: ""
        val rawHtml = firstItem?.htmlText.orEmpty()
        scope.launch(Dispatchers.IO) {
            onLocalTextUpdate(rawText, rawHtml)
        }
    }

    @Keep
    private val configChangeListener = ManagedPreference.OnChangeListener<Any> { _, _ ->
        resetClientState()
        updateSystemClipboardListener()
        if (echoPrefs.scEnabled.getValue()) {
            startPolling()
            startSse()
        } else {
            stopPolling()
            stopSse()
        }
    }

    private fun updateSystemClipboardListener() {
        val apply: () -> Unit = {
            synchronized(stateLock) {
                val wantRegistered = initialized && echoPrefs.scEnabled.getValue() && echoPrefs.scAutoPush.getValue()
                if (wantRegistered && !systemClipboardRegistered) {
                    runCatching {
                        appContext.clipboardManager.addPrimaryClipChangedListener(systemClipboardListener)
                        systemClipboardRegistered = true
                    }
                } else if (!wantRegistered && systemClipboardRegistered) {
                    runCatching {
                        appContext.clipboardManager.removePrimaryClipChangedListener(systemClipboardListener)
                    }
                    systemClipboardRegistered = false
                }
            }
        }
        if (Looper.myLooper() == Looper.getMainLooper()) {
            apply()
        } else {
            mainHandler.post(apply)
        }
    }

    private fun pruneStalePushTempFiles() {
        scope.launch(Dispatchers.IO) {
            val cutoff = System.currentTimeMillis() - 60L * 60L * 1000L
            attachmentCacheDir().listFiles()?.forEach { f ->
                if (f.isFile && f.name.startsWith(SyncClipboardClient.TEMP_FILE_PREFIX) && f.lastModified() < cutoff) {
                    f.delete()
                }
            }
        }
    }

    fun init(context: Context) {
        synchronized(stateLock) {
            if (initialized) return
            initialized = true
        }
        listOf(
            echoPrefs.serverPrimaryUrl,
            echoPrefs.serverBackupUrl,
            echoPrefs.serverUsername,
            echoPrefs.serverPassword,
            echoPrefs.useSeparateEndpoints,
            echoPrefs.scEnabled,
            echoPrefs.scAutoPush,
            echoPrefs.scPrimaryUrl,
            echoPrefs.scBackupUrl,
            echoPrefs.scUsername,
            echoPrefs.scPassword,
            echoPrefs.scPollIntervalSec
        ).forEach { pref ->
            @Suppress("UNCHECKED_CAST")
            (pref as ManagedPreference<Any>).registerOnChangeListener(configChangeListener)
        }
        pruneStalePushTempFiles()
        startPushConsumer()
        ensureBackgroundSyncStarted()
        Timber.i("SyncClipboardCoordinator initialized for ${context.packageName}")
    }

    fun ensureBackgroundSyncStarted() {
        if (!initialized) return
        updateSystemClipboardListener()
        if (!echoPrefs.scEnabled.getValue()) {
            stopPolling()
            stopSse()
            return
        }
        val needStartPolling: Boolean
        val needStartSse: Boolean
        synchronized(stateLock) {
            needStartPolling = pollingJob?.isActive != true
            needStartSse = sseJob?.isActive != true
        }
        if (needStartPolling) startPolling()
        if (needStartSse) startSse()
    }

    fun onImeWindowShown() {
        imeWindowVisible = true
        if (EchoFileTransferEngine.isTransferHubConfigured()) {
            EchoTransferHubClient.ensureStarted(appContext)
        }
        if (!echoPrefs.scEnabled.getValue()) return
        val wasSseActive = synchronized(stateLock) { sseJob?.isActive == true }
        ensureBackgroundSyncStarted()
        // 仅在已有 SSE 且超过 5 秒未就绪或心跳超过 20 秒未刷新时重建，避免刚启动的连接被立即打断
        val sseAgeMs = System.currentTimeMillis() - sseStartedAtMs
        if (wasSseActive && sseAgeMs > 5_000L && !isSseFresh(maxAgeMs = 20_000L)) {
            startSse()
            startPolling()
        } else if (!isSseFresh()) {
            startPolling()
        }
        // 前台补写后台可能被 ROM 静默吞掉的剪贴板，随后补检近期本地复制并立刻拉取一次远端状态
        scope.launch(Dispatchers.IO) {
            flushPendingForegroundClipIfNeeded()
            pushRecentClipboardIfNeeded()
            pullOnceInternal(forceResetEtag = false)
        }
    }

    fun onImeWindowHidden() {
        imeWindowVisible = false
        // 保持后台 SSE 实时接收与低频轮询回退，不随键盘收起而断开同步
    }

    suspend fun testConnection(): Result<String> = withContext(Dispatchers.IO) {
        val config = currentConfig()
        if (!config.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先配置主服务器地址"))
        }
        val client = SyncClipboardClient(config)
        client.testConnection().map { res ->
            val route = if (res.usedBackup) "备用地址" else "主地址"
            val detail = if (res.hasExistingClipboard) "HTTP ${res.httpCode}" else "已连通（远端暂无剪贴板内容）"
            val msg = "连接成功（$route：${res.endpoint}，$detail）"
            recordStatus(msg)
            msg
        }.onFailure { err ->
            recordStatus("连接失败：${err.message ?: err.javaClass.simpleName}")
        }
    }

    suspend fun pullNow(): Result<String> = withContext(Dispatchers.IO) {
        pullOnceInternal(forceResetEtag = true, forceDownloadAttachment = false, allowOversizeManual = false)
    }

    suspend fun pullLatestAttachment(allowOversizeManual: Boolean = false): Result<Pair<String, RemoteAttachment?>> =
        withContext(Dispatchers.IO) {
            pullOnceInternal(
                forceResetEtag = true,
                forceDownloadAttachment = true,
                allowOversizeManual = allowOversizeManual
            ).map { msg ->
                msg to getLatestAttachment()
            }
        }

    fun addAttachmentListener(listener: OnAttachmentUpdateListener) {
        synchronized(stateLock) {
            attachmentListeners.add(listener)
        }
    }

    fun removeAttachmentListener(listener: OnAttachmentUpdateListener) {
        synchronized(stateLock) {
            attachmentListeners.remove(listener)
        }
    }

    fun addPendingLargeListener(listener: OnPendingLargeUpdateListener) {
        synchronized(stateLock) {
            pendingLargeListeners.add(listener)
        }
    }

    fun removePendingLargeListener(listener: OnPendingLargeUpdateListener) {
        synchronized(stateLock) {
            pendingLargeListeners.remove(listener)
        }
    }

    fun getPendingLargeAttachment(): PendingLargeAttachment? {
        synchronized(stateLock) {
            return pendingLargeAttachment
        }
    }

    fun getLatestAttachment(): RemoteAttachment? {
        synchronized(stateLock) {
            val cached = latestAttachment
            if (cached != null && cached.localFile.isFile) {
                return cached
            }
            val restored = restoreLatestAttachmentFromDisk()
            latestAttachment = restored
            return restored
        }
    }

    fun clearLatestAttachment() {
        val dir = attachmentCacheDir()
        if (dir.isDirectory) {
            dir.listFiles()?.forEach { file ->
                if (file.isFile && !file.name.startsWith(SyncClipboardClient.TEMP_FILE_PREFIX)) {
                    file.delete()
                }
            }
        }
        synchronized(stateLock) {
            latestAttachment = null
            lastPulledAttachmentHash = null
        }
        notifyAttachmentListeners(null)
    }

    fun beginManualPush(hash: String) {
        val norm = normalizeHash(hash) ?: return
        synchronized(stateLock) {
            inFlightPushHash = norm
            pendingForegroundClip = null
        }
    }

    fun endManualPush(hash: String) {
        val norm = normalizeHash(hash) ?: return
        synchronized(stateLock) {
            if (normalizeHash(inFlightPushHash) == norm) {
                inFlightPushHash = null
            }
        }
    }

    /**
     * 在短窗口（LOOP_GUARD_WINDOW_MS）内抑制本机刚写入文本触发后台自动重推，
     * 不会污染持久化已同步哈希与 ETag。
     */
    fun suppressLocalAutoPushOnce(text: String) {
        if (text.isEmpty()) return
        val plainHash = SyncClipboardHash.hashText(text)
        synchronized(stateLock) {
            lastPulledHash = plainHash
            lastPulledPlainTextHash = plainHash
            lastPulledAtMs = System.currentTimeMillis()
            pendingForegroundClip = null
        }
    }

    fun notifyLocalTextPushed(hash: String, etag: String? = null) {
        val norm = normalizeHash(hash) ?: return
        synchronized(stateLock) {
            lastPushedHash = norm
            lastPushedAtMs = System.currentTimeMillis()
            lastEtag = etag?.takeIf { it.isNotBlank() }
            pendingForegroundClip = null
        }
        val internalPrefs = AppPrefs.getInstance().internal
        internalPrefs.lastSyncedClipboardHash.setValue(norm)
        if (normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue()) != norm) {
            internalPrefs.lastDismissedClipboardTextHash.setValue("")
        }
    }

    fun notifyLocalAttachmentPushed(hash: String, etag: String? = null) {
        val norm = normalizeHash(hash) ?: return
        synchronized(stateLock) {
            lastPushedHash = norm
            lastPushedAtMs = System.currentTimeMillis()
            lastEtag = etag?.takeIf { it.isNotBlank() }
            pendingForegroundClip = null
        }
        val internalPrefs = AppPrefs.getInstance().internal
        internalPrefs.lastSyncedAttachmentHash.setValue(norm)
        if (normalizeHash(internalPrefs.lastDismissedAttachmentHash.getValue()) != norm) {
            internalPrefs.lastDismissedAttachmentHash.setValue("")
        }
    }

    fun markTextDismissed(textHash: String) {
        val norm = normalizeHash(textHash) ?: return
        AppPrefs.getInstance().internal.lastDismissedClipboardTextHash.setValue(norm)
    }

    fun markAttachmentDismissed(attachmentHash: String) {
        val norm = normalizeHash(attachmentHash) ?: return
        val internalPrefs = AppPrefs.getInstance().internal
        internalPrefs.lastDismissedAttachmentHash.setValue(norm)
        internalPrefs.lastSyncedAttachmentHash.setValue(norm)
    }

    private fun normalizeHash(hash: String?): String? =
        hash?.trim()?.uppercase(Locale.ROOT)?.takeIf { it.isNotEmpty() }

    internal fun formatAttachmentMeta(hash: String, fileName: String, size: Long): String {
        val norm = normalizeHash(hash) ?: return ""
        if (fileName.isEmpty() || size < 0L) return ""
        return "$norm|$fileName|$size"
    }

    internal fun parseAttachmentMeta(raw: String): Triple<String, String, Long>? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return null
        val firstSep = trimmed.indexOf('|')
        val lastSep = trimmed.lastIndexOf('|')
        if (firstSep <= 0 || lastSep <= firstSep + 1 || lastSep >= trimmed.lastIndex) return null
        val hash = normalizeHash(trimmed.substring(0, firstSep)) ?: return null
        val fileName = trimmed.substring(firstSep + 1, lastSep)
        val size = trimmed.substring(lastSep + 1).toLongOrNull() ?: return null
        if (fileName.isEmpty() || size < 0L) return null
        return Triple(hash, fileName, size)
    }

    internal fun shouldSkipAutoApplyPulledAttachment(
        attachmentHash: String,
        forceManualPull: Boolean,
        lastPulledAttachmentHash: String?,
        lastPushedHash: String?,
        persistedSyncedAttachmentHash: String? = null,
        persistedDismissedAttachmentHash: String? = null
    ): Boolean {
        if (forceManualPull) return false
        val norm = normalizeHash(attachmentHash) ?: return false
        return norm == normalizeHash(lastPulledAttachmentHash) ||
            norm == normalizeHash(lastPushedHash) ||
            norm == normalizeHash(persistedSyncedAttachmentHash) ||
            norm == normalizeHash(persistedDismissedAttachmentHash)
    }

    internal fun shouldPushEntry(
        entry: ClipboardEntry,
        lastPulledHash: String?,
        lastPulledAtMs: Long,
        lastPushedHash: String?,
        lastPushedAtMs: Long,
        nowMs: Long,
        html: String = "",
        lastPulledPlainTextHash: String? = null
    ): Boolean {
        // 自建私有服务器场景不过滤敏感剪贴板，超长文本保留前段丢弃尾部
        if (entry.text.isEmpty()) return false
        val maxBytes = SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES.toInt()
        val (cleanText, cleanHtml) = SyncClipboardHash.prepareRichText(entry.text, html, maxBytes)
        if (cleanText.isEmpty()) return false
        val hash = SyncClipboardHash.hashRichText(cleanText, cleanHtml)
        val plainHash = SyncClipboardHash.hashText(cleanText)
        if ((hash == lastPulledHash || (lastPulledPlainTextHash != null && plainHash == lastPulledPlainTextHash)) &&
            (nowMs - lastPulledAtMs) <= LOOP_GUARD_WINDOW_MS
        ) {
            return false
        }
        if (hash == lastPushedHash && (nowMs - lastPushedAtMs) <= PUSH_DEDUP_WINDOW_MS) {
            return false
        }
        return true
    }

    internal fun shouldSkipAutoApplyPulledText(
        textHash: String,
        forceManualPull: Boolean,
        lastPulledHash: String?,
        lastPushedHash: String?,
        currentLocalText: String?,
        pulledText: String,
        inFlightPushHash: String? = null,
        persistedSyncedHash: String? = null,
        persistedDismissedHash: String? = null,
        pulledHtml: String = "",
        currentLocalHtml: String = ""
    ): Boolean {
        val localMatchesExact = currentLocalText != null &&
            currentLocalText == pulledText &&
            (pulledHtml.isEmpty() || currentLocalHtml == pulledHtml)
        if (!forceManualPull && localMatchesExact) {
            return true
        }
        val normTextHash = normalizeHash(textHash) ?: return false
        val alreadySeen = normTextHash == normalizeHash(lastPulledHash) ||
            normTextHash == normalizeHash(lastPushedHash) ||
            normTextHash == normalizeHash(inFlightPushHash) ||
            normTextHash == normalizeHash(persistedSyncedHash) ||
            normTextHash == normalizeHash(persistedDismissedHash)
        if (!alreadySeen) return false
        // 自动轮询时若该远端文本已被处理过，绝不再写回剪贴板，避免覆盖本地刚复制的新内容
        if (!forceManualPull) return true
        return localMatchesExact
    }

    internal suspend fun <T> executePullWithRetry(
        retryDelayMs: Long = PULL_RETRY_DELAY_MS,
        onBeforeRetry: () -> Unit = {},
        waitForRetry: suspend (delayMs: Long) -> Unit = { delay(it) },
        attempt: suspend () -> Result<T>
    ): Result<T> {
        val first = attempt()
        if (first.isSuccess) return first
        if (first.exceptionOrNull() is NonRetryableSyncException) return first
        onBeforeRetry()
        if (retryDelayMs > 0L) {
            waitForRetry(retryDelayMs)
        }
        return attempt()
    }

    internal suspend fun <T> executePushWithRetry(
        retryDelaysMs: LongArray = PUSH_RETRY_DELAYS_MS,
        shouldAbort: () -> Boolean = { false },
        onRetryScheduled: (attemptIndex: Int, totalRetries: Int) -> Unit = { _, _ -> },
        waitForNext: suspend (delayMs: Long) -> Boolean,
        attempt: suspend () -> Result<T>
    ): Result<T>? {
        var lastResult: Result<T>? = null
        val totalRetries = retryDelaysMs.size
        for (idx in 0..totalRetries) {
            if (shouldAbort()) return null
            val res = attempt()
            if (res.isSuccess) return res
            lastResult = res
            val err = res.exceptionOrNull()
            if (err is NonRetryableSyncException) {
                return res
            }
            if (idx >= totalRetries || shouldAbort()) {
                return res
            }
            onRetryScheduled(idx + 1, totalRetries)
            val interrupted = waitForNext(retryDelaysMs[idx])
            if (interrupted || shouldAbort()) {
                return null
            }
        }
        return lastResult
    }

    private fun startPushConsumer() {
        scope.launch {
            for (payload in pushQueue) {
                val gen = pushSeq.value
                val pushingHash = payload.hash
                if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) {
                    if (payload is PushPayload.LocalAttachment) payload.tempFile.delete()
                    synchronized(stateLock) {
                        if (inFlightPushHash == pushingHash) {
                            inFlightPushHash = null
                        }
                    }
                    continue
                }
                synchronized(stateLock) {
                    inFlightPushHash = pushingHash
                }
                val res = try {
                    executePushWithRetry(
                        retryDelaysMs = PUSH_RETRY_DELAYS_MS,
                        shouldAbort = {
                            pushSeq.value != gen ||
                                !echoPrefs.scEnabled.getValue() ||
                                !echoPrefs.scAutoPush.getValue()
                        },
                        onRetryScheduled = { attemptIdx, total ->
                            recordStatus("推送失败，正在自动重试（$attemptIdx/$total）…")
                        },
                        waitForNext = { delayMs ->
                            withTimeoutOrNull(delayMs) {
                                pushSeq.first { it != gen }
                            } != null
                        },
                        attempt = {
                            val client = getOrCreateClient()
                                ?: return@executePushWithRetry Result.failure(NonRetryableSyncException("未配置主服务器地址"))
                            when (payload) {
                                is PushPayload.RichText -> client.pushText(payload.text, payload.html)
                                is PushPayload.LocalAttachment ->
                                    client.pushFile(payload.fileName, payload.tempFile, payload.isImage)
                            }
                        }
                    )
                } finally {
                    if (payload is PushPayload.LocalAttachment) {
                        payload.tempFile.delete()
                    }
                    synchronized(stateLock) {
                        if (inFlightPushHash == pushingHash) {
                            inFlightPushHash = null
                        }
                    }
                } ?: continue

                res.onSuccess { pushed ->
                    val norm = normalizeHash(pushed.hash) ?: pushed.hash
                    synchronized(stateLock) {
                        lastPushedHash = norm
                        lastPushedAtMs = System.currentTimeMillis()
                        lastEtag = pushed.etag?.takeIf { it.isNotBlank() }
                    }
                    val internalPrefs = AppPrefs.getInstance().internal
                    val route = if (pushed.usedBackup) "备用" else "主"
                    when (payload) {
                        is PushPayload.RichText -> {
                            internalPrefs.lastSyncedClipboardHash.setValue(norm)
                            if (normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue()) != norm) {
                                internalPrefs.lastDismissedClipboardTextHash.setValue("")
                            }
                            val kindLabel = if (payload.html.isEmpty()) "文本" else "富文本"
                            recordStatus("已推送${kindLabel}（${route}端点，${payload.text.length} 字）")
                        }
                        is PushPayload.LocalAttachment -> {
                            internalPrefs.lastSyncedAttachmentHash.setValue(norm)
                            if (normalizeHash(internalPrefs.lastDismissedAttachmentHash.getValue()) != norm) {
                                internalPrefs.lastDismissedAttachmentHash.setValue("")
                            }
                            val kindLabel = if (payload.isImage) "图片" else "文件"
                            recordStatus("已推送${kindLabel}（${route}端点，${payload.fileName}）")
                        }
                    }
                }.onFailure { err ->
                    Timber.w(err, "SyncClipboard push failed")
                    recordStatus("推送失败：${err.message ?: err.javaClass.simpleName}")
                }
            }
        }
    }

    private fun isSseFresh(
        nowMs: Long = System.currentTimeMillis(),
        maxAgeMs: Long = 40_000L
    ): Boolean {
        return sseConnected && sseLastFrameAtMs > 0L && (nowMs - sseLastFrameAtMs) <= maxAgeMs
    }

    private fun startPolling() {
        synchronized(stateLock) {
            pollingJob?.cancel()
            pollingJob = scope.launch {
                while (isActive && echoPrefs.scEnabled.getValue()) {
                    val configuredSec = echoPrefs.scPollIntervalSec.getValue().coerceIn(2, 300)
                    // 仅在 SSE 40 秒内真实收到过帧时降频，防止反代缓冲憋住 SSE 导致同步卡顿
                    val sseFresh = isSseFresh()
                    val effectiveSec = when {
                        imeWindowVisible && sseFresh -> maxOf(configuredSec, 25)
                        imeWindowVisible -> configuredSec
                        sseFresh -> maxOf(configuredSec, 90)
                        else -> maxOf(configuredSec, 5)
                    }
                    delay(effectiveSec * 1_000L)
                    if (!echoPrefs.scEnabled.getValue()) break
                    pullOnceInternal(forceResetEtag = false)
                }
            }
        }
    }

    private fun stopPolling() {
        synchronized(stateLock) {
            pollingJob?.cancel()
            pollingJob = null
        }
    }

    private fun parseSseJsonStringField(dataLine: String, fieldName: String): String? {
        val marker = "\"$fieldName\""
        val idx = dataLine.indexOf(marker)
        if (idx < 0) return null
        val colon = dataLine.indexOf(':', idx + marker.length)
        if (colon < 0) return null
        val firstQuote = dataLine.indexOf('"', colon + 1)
        if (firstQuote < 0) return null
        val sb = StringBuilder()
        var i = firstQuote + 1
        while (i < dataLine.length) {
            val ch = dataLine[i]
            if (ch == '\\' && i + 1 < dataLine.length) {
                sb.append(dataLine[i + 1])
                i += 2
                continue
            }
            if (ch == '"') {
                return sb.toString().takeIf { it.isNotBlank() }
            }
            sb.append(ch)
            i++
        }
        return null
    }

    internal fun parseSseClipboardEtag(dataLine: String): String? =
        parseSseJsonStringField(dataLine, "etag")

    internal fun parseSseClipboardHash(dataLine: String): String? =
        parseSseJsonStringField(dataLine, "hash")

    private fun startSse() {
        val oldCall: Call?
        synchronized(stateLock) {
            sseJob?.cancel()
            oldCall = sseActiveCall
            sseActiveCall = null
            sseConnected = false
            sseLastFrameAtMs = 0L
            sseStartedAtMs = System.currentTimeMillis()
            val cfg = currentConfig()
            if (!cfg.isConfigured() || sseUnsupportedForConfig == cfg) {
                if (oldCall != null) {
                    scope.launch(Dispatchers.IO) { runCatching { oldCall.cancel() } }
                }
                return
            }
            sseJob = scope.launch {
                val backoffSec = longArrayOf(2L, 5L, 15L, 30L)
                var attempt = 0
                while (isActive && echoPrefs.scEnabled.getValue()) {
                    val activeCfg = currentConfig()
                    if (!activeCfg.isConfigured() || sseUnsupportedForConfig == activeCfg) break
                    val candidates = listOfNotNull(
                        activeCfg.normalizedPrimary.takeIf { it.isNotEmpty() },
                        activeCfg.normalizedBackup
                    )
                    var unsupported = false
                    var connectedOnce = false
                    for (baseUrl in candidates) {
                        if (!isActive || !echoPrefs.scEnabled.getValue()) break
                        val parsed = baseUrl.trimEnd('/').toHttpUrlOrNull() ?: continue
                        val url = parsed.newBuilder()
                            .addPathSegment("api")
                            .addPathSegment("v1")
                            .addPathSegment("events")
                            .build()
                        val reqBuilder = Request.Builder()
                            .url(url)
                            .get()
                            .header("Accept", "text/event-stream")
                        activeCfg.authorizationHeader()?.let { reqBuilder.header("Authorization", it) }
                        val call = EchoHttpClients.sse.newCall(reqBuilder.build())
                        synchronized(stateLock) {
                            sseActiveCall = call
                        }
                        try {
                            call.execute().use { resp ->
                                when (resp.code) {
                                    200 -> {
                                        synchronized(stateLock) {
                                            if (sseActiveCall === call) {
                                                sseConnected = true
                                            }
                                        }
                                        connectedOnce = true
                                        attempt = 0
                                        val source = resp.body?.source()
                                        var currentEvent = ""
                                        while (isActive && echoPrefs.scEnabled.getValue() && source != null) {
                                            val line = source.readUtf8Line() ?: break
                                            if (line.isNotEmpty()) {
                                                synchronized(stateLock) {
                                                    if (sseActiveCall === call) {
                                                        sseConnected = true
                                                        sseLastFrameAtMs = System.currentTimeMillis()
                                                    }
                                                }
                                            }
                                            when {
                                                line.startsWith("event:") -> {
                                                    currentEvent = line.removePrefix("event:").trim()
                                                }
                                                line.startsWith("data:") -> {
                                                    val data = line.removePrefix("data:").trim()
                                                    if (currentEvent == "clipboard") {
                                                        val remoteEtag = parseSseClipboardEtag(data)
                                                        val remoteHash = normalizeHash(parseSseClipboardHash(data))
                                                        val shouldSkip = synchronized(stateLock) {
                                                            shouldSkipSseClipboardEvent(
                                                                remoteEtag = remoteEtag,
                                                                remoteHash = remoteHash,
                                                                lastEtag = lastEtag,
                                                                lastPushedHash = lastPushedHash,
                                                                lastPulledHash = lastPulledHash,
                                                                inFlightPushHash = inFlightPushHash
                                                            )
                                                        }
                                                        if (!shouldSkip) {
                                                            scope.launch {
                                                                pullOnceInternal(forceResetEtag = false)
                                                            }
                                                        }
                                                    }
                                                }
                                                line.isEmpty() -> {
                                                    currentEvent = ""
                                                }
                                            }
                                        }
                                    }
                                    401, 403, 404, 405 -> {
                                        unsupported = true
                                    }
                                }
                            }
                        } catch (_: Exception) {
                            // 网络波动或主动取消，由外层决定是否退避重连
                        } finally {
                            synchronized(stateLock) {
                                if (sseActiveCall === call) {
                                    sseActiveCall = null
                                    sseConnected = false
                                    sseLastFrameAtMs = 0L
                                }
                            }
                        }
                        if (unsupported || connectedOnce) break
                    }
                    if (unsupported) {
                        sseUnsupportedForConfig = activeCfg
                        break
                    }
                    if (!isActive || !echoPrefs.scEnabled.getValue()) break
                    val waitSec = backoffSec[attempt.coerceAtMost(backoffSec.lastIndex)]
                    attempt++
                    delay(waitSec * 1_000L)
                }
            }
        }
        if (oldCall != null) {
            scope.launch(Dispatchers.IO) { runCatching { oldCall.cancel() } }
        }
    }

    internal fun shouldSkipSseClipboardEvent(
        remoteEtag: String?,
        remoteHash: String?,
        lastEtag: String?,
        lastPushedHash: String?,
        lastPulledHash: String?,
        inFlightPushHash: String?
    ): Boolean {
        if (!remoteEtag.isNullOrBlank() && !lastEtag.isNullOrBlank()) {
            // 服务端 ETag 基于完整 JSON 字节计算：ETag 明确不同时说明载荷（含 html）已变，不得仅凭纯文本 hash 跳过
            return remoteEtag == lastEtag
        }
        val normRemote = normalizeHash(remoteHash) ?: return false
        return normRemote == normalizeHash(lastPushedHash) ||
            normRemote == normalizeHash(lastPulledHash) ||
            normRemote == normalizeHash(inFlightPushHash)
    }

    private fun stopSse() {
        val oldCall: Call?
        synchronized(stateLock) {
            sseJob?.cancel()
            sseJob = null
            oldCall = sseActiveCall
            sseActiveCall = null
            sseConnected = false
            sseLastFrameAtMs = 0L
        }
        if (oldCall != null) {
            scope.launch(Dispatchers.IO) { runCatching { oldCall.cancel() } }
        }
    }

    private fun pushRecentClipboardIfNeeded() {
        if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) return
        val clip = runCatching { appContext.clipboardManager.primaryClip }.getOrNull() ?: return
        val now = System.currentTimeMillis()
        val firstItem = if (clip.itemCount > 0) clip.getItemAt(0) else null
        val rawText = firstItem?.text?.toString().orEmpty()
        val rawHtml = firstItem?.htmlText.orEmpty()
        if (rawText.isBlank()) return
        val clipTs = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) clip.description.timestamp else 0L
        val isRecent = clipTs > 0L && (now - clipTs) in 0L..60_000L
        if (!isRecent) return
        val maxBytes = SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES.toInt()
        val (cleanText, cleanHtml) = SyncClipboardHash.prepareRichText(rawText, rawHtml, maxBytes)
        if (cleanText.isEmpty()) return
        val hash = SyncClipboardHash.hashRichText(cleanText, cleanHtml)
        val normHash = normalizeHash(hash)
        val normPlainHash = normalizeHash(SyncClipboardHash.hashText(cleanText))
        val internalPrefs = AppPrefs.getInstance().internal
        val persistedSynced = normalizeHash(internalPrefs.lastSyncedClipboardHash.getValue())
        val persistedDismissed = normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue())
        val entry = ClipboardEntry(text = cleanText, timestamp = clipTs)
        val allowed = synchronized(stateLock) {
            val alreadyHandled = (normHash != null && (
                normHash == normalizeHash(lastPulledHash) ||
                    normHash == normalizeHash(lastPushedHash) ||
                    normHash == normalizeHash(inFlightPushHash) ||
                    normHash == persistedSynced ||
                    normHash == persistedDismissed
                )) || (normPlainHash != null && normPlainHash == normalizeHash(lastPulledPlainTextHash))
            if (alreadyHandled) {
                false
            } else if (!shouldPushEntry(
                    entry = entry,
                    lastPulledHash = lastPulledHash,
                    lastPulledAtMs = lastPulledAtMs,
                    lastPushedHash = lastPushedHash,
                    lastPushedAtMs = lastPushedAtMs,
                    nowMs = now,
                    html = cleanHtml,
                    lastPulledPlainTextHash = lastPulledPlainTextHash
                )
            ) {
                false
            } else {
                // 入队前立即标记 inFlightPushHash，避免连续触发 onImeWindowShown 时并发自取消
                inFlightPushHash = hash
                true
            }
        }
        if (!allowed) return
        pushSeq.value = pushSeq.value + 1L
        pushQueue.trySend(PushPayload.RichText(cleanText, cleanHtml, hash))
    }

    private fun onLocalTextUpdate(rawText: String, rawHtml: String) {
        if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) return
        if (rawText.isEmpty()) return
        val maxBytes = SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES.toInt()
        val (cleanText, cleanHtml) = SyncClipboardHash.prepareRichText(rawText, rawHtml, maxBytes)
        if (cleanText.isEmpty()) return

        val now = System.currentTimeMillis()
        val hash = SyncClipboardHash.hashRichText(cleanText, cleanHtml)
        val plainHash = SyncClipboardHash.hashText(cleanText)
        val entry = ClipboardEntry(text = cleanText)
        val allowed = synchronized(stateLock) {
            pendingForegroundClip?.let { pending ->
                if (pending.plainHash != plainHash) {
                    pendingForegroundClip = null
                }
            }
            if (!shouldPushEntry(
                    entry = entry,
                    lastPulledHash = lastPulledHash,
                    lastPulledAtMs = lastPulledAtMs,
                    lastPushedHash = lastPushedHash,
                    lastPushedAtMs = lastPushedAtMs,
                    nowMs = now,
                    html = cleanHtml,
                    lastPulledPlainTextHash = lastPulledPlainTextHash
                )
            ) {
                false
            } else if (normalizeHash(hash) == normalizeHash(inFlightPushHash)) {
                false
            } else {
                inFlightPushHash = hash
                true
            }
        }
        if (!allowed) {
            Timber.d("SyncClipboard loop/dedup guard suppressed push")
            return
        }
        pushSeq.value = pushSeq.value + 1L
        pushQueue.trySend(PushPayload.RichText(cleanText, cleanHtml, hash))
    }

    private fun onLocalAttachmentUriUpdate(uri: Uri, descMime: String?) {
        if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) return
        // 与文件传输一致：仅接受外部 content:// URI，禁止 file:// 与自身 FileProvider 防止私有目录外泄
        if (!EchoFileTransferEngine.isSafeExternalShareUri(appContext, uri)) {
            Timber.d("SyncClipboard skipped unsafe attachment URI: $uri")
            return
        }
        val maxBytes = SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES
        val resolver = appContext.contentResolver

        val resolvedMime = runCatching { resolver.getType(uri) }.getOrNull()?.takeIf { it.isNotBlank() } ?: descMime
        if (resolvedMime.equals(DocumentsContract.Document.MIME_TYPE_DIR, ignoreCase = true)) {
            return
        }

        var displayName: String? = null
        var reportedSize: Long = -1L
        runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        if (nameIdx >= 0) displayName = cursor.getString(nameIdx)
                        val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) reportedSize = cursor.getLong(sizeIdx)
                    }
                }
        }
        if (reportedSize > maxBytes) return

        val cleanedName = EchoFileTransferEngine.sanitizeTransferFileName(
            rawName = displayName?.takeIf { it.isNotBlank() } ?: uri.lastPathSegment,
            mimeType = resolvedMime
        )
        val safeName = runCatching { SyncClipboardClient.sanitizeDataName(cleanedName) }.getOrNull() ?: return
        val isImage = resolvedMime?.startsWith("image/", ignoreCase = true) == true ||
            EchoFileTransferEngine.isImageMimeOrName(resolvedMime, safeName)

        val dir = attachmentCacheDir()
        if (!dir.exists() && !dir.mkdirs()) return
        val tempFile = File(dir, "${SyncClipboardClient.TEMP_FILE_PREFIX}push_${UUID.randomUUID()}")
        var total = 0L
        val copied = runCatching {
            val ins = resolver.openInputStream(uri) ?: return@runCatching false
            ins.use { input ->
                tempFile.outputStream().buffered().use { output ->
                    val buf = ByteArray(16 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        total += n
                        if (total > maxBytes) {
                            return@runCatching false
                        }
                        output.write(buf, 0, n)
                    }
                }
            }
            total > 0L
        }.getOrDefault(false)

        if (!copied) {
            tempFile.delete()
            return
        }

        val hash = runCatching { SyncClipboardHash.hashFile(safeName, tempFile) }.getOrNull()
        if (hash.isNullOrEmpty()) {
            tempFile.delete()
            return
        }
        val normHash = normalizeHash(hash)
        val now = System.currentTimeMillis()
        val allowed = synchronized(stateLock) {
            val isLoop = (normHash == normalizeHash(lastPulledAttachmentHash) || normHash == normalizeHash(lastPulledHash)) &&
                (now - lastPulledAtMs) <= LOOP_GUARD_WINDOW_MS
            val isDedup = normHash == normalizeHash(lastPushedHash) && (now - lastPushedAtMs) <= PUSH_DEDUP_WINDOW_MS
            val isSameInFlight = normHash == normalizeHash(inFlightPushHash)
            if (isLoop || isDedup || isSameInFlight) {
                false
            } else {
                pendingForegroundClip = null
                inFlightPushHash = hash
                true
            }
        }
        if (!allowed) {
            tempFile.delete()
            return
        }
        pushSeq.value = pushSeq.value + 1L
        pushQueue.trySend(PushPayload.LocalAttachment(safeName, tempFile, isImage, hash))
    }

    private suspend fun pullOnceInternal(
        forceResetEtag: Boolean,
        forceDownloadAttachment: Boolean = false,
        allowOversizeManual: Boolean = false
    ): Result<String> {
        return pullMutex.withLock {
            val client = getOrCreateClient()
                ?: return@withLock Result.failure(IllegalStateException("请先配置主服务器地址"))
            val etagToUse = if (forceResetEtag) null else synchronized(stateLock) { lastEtag }
            val skipHashes = if (forceResetEtag) {
                emptySet()
            } else {
                val internalPrefs = AppPrefs.getInstance().internal
                val persistedAttachmentHash = normalizeHash(internalPrefs.lastSyncedAttachmentHash.getValue())
                val persistedDismissedAttachmentHash = normalizeHash(internalPrefs.lastDismissedAttachmentHash.getValue())
                synchronized(stateLock) {
                    buildSet {
                        normalizeHash(lastPushedHash)?.let { add(it) }
                        normalizeHash(pendingLargeAttachment?.hash)?.let { add(it) }
                        normalizeHash(lastPulledAttachmentHash)?.let { add(it) }
                        persistedAttachmentHash?.let { add(it) }
                        persistedDismissedAttachmentHash?.let { add(it) }
                    }
                }
            }
            val downloadAttachment = forceDownloadAttachment || echoPrefs.scDownloadFiles.getValue()
            val maxBytes = if (allowOversizeManual) {
                SyncClipboardClient.MANUAL_MAX_ATTACHMENT_BYTES
            } else {
                SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES
            }
            executePullWithRetry(
                retryDelayMs = PULL_RETRY_DELAY_MS,
                onBeforeRetry = { EchoHttpClients.evictIdleConnections() }
            ) {
                client.pull(
                    lastEtag = etagToUse,
                    downloadAttachment = downloadAttachment,
                    attachmentOutputDir = attachmentCacheDir(),
                    skipAttachmentHashes = skipHashes,
                    maxDownloadBytes = maxBytes,
                    skipOversizeAttachment = !allowOversizeManual
                )
            }.mapCatching { result ->
                when (result) {
                    is SyncClipboardClient.PullResult.NotModified -> {
                        "远端无变化"
                    }
                    is SyncClipboardClient.PullResult.Empty -> {
                        synchronized(stateLock) { lastEtag = null }
                        clearPendingLargeIfPresent()
                        "远端暂无内容"
                    }
                    is SyncClipboardClient.PullResult.Updated -> {
                        synchronized(stateLock) { lastEtag = result.etag }
                        applyPulledResult(result, forceManualPull = forceResetEtag)
                    }
                }
            }.onFailure { err ->
                Timber.w(err, "SyncClipboard pull failed")
                recordStatus("拉取失败：${err.message ?: err.javaClass.simpleName}")
            }
        }
    }

    private suspend fun flushPendingForegroundClipIfNeeded() {
        pullMutex.withLock {
            val pending = synchronized(stateLock) { pendingForegroundClip } ?: return
            val now = System.currentTimeMillis()
            if (now - pending.writtenAtMs > PENDING_FOREGROUND_CLIP_TTL_MS) {
                synchronized(stateLock) {
                    if (pendingForegroundClip === pending) pendingForegroundClip = null
                }
                return
            }
            val currentClip = runCatching { appContext.clipboardManager.primaryClip }.getOrNull()
            val currentText = if (currentClip != null && currentClip.itemCount > 0) {
                currentClip.getItemAt(0)?.text?.toString()
            } else {
                null
            }
            if (currentText == pending.text) {
                synchronized(stateLock) {
                    if (pendingForegroundClip === pending) pendingForegroundClip = null
                }
                return
            }
            val currentClipTs = if (currentClip != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                currentClip.description.timestamp
            } else {
                0L
            }
            // 本地已有更新的复制内容（含非文本图片/文件）或当前为非文本剪贴板时绝不覆盖
            val hasNonTextClip = currentClip != null && currentClip.itemCount > 0 && currentText == null
            if (hasNonTextClip || (currentClip != null && currentClipTs > pending.writtenAtMs + 500L)) {
                synchronized(stateLock) {
                    if (pendingForegroundClip === pending) pendingForegroundClip = null
                }
                return
            }
            val stillCurrent = synchronized(stateLock) {
                if (pendingForegroundClip !== pending) {
                    false
                } else {
                    lastPulledHash = pending.richHash
                    lastPulledPlainTextHash = pending.plainHash
                    lastPulledAtMs = System.currentTimeMillis()
                    true
                }
            }
            if (!stillCurrent) return
            val rewriteResult = withContext(Dispatchers.Main) {
                val firstTry = runCatching {
                    val clip = if (pending.html.isNotEmpty()) {
                        ClipData.newHtmlText("EchoIME SyncClipboard", pending.text, pending.html)
                    } else {
                        ClipData.newPlainText("EchoIME SyncClipboard", pending.text)
                    }
                    appContext.clipboardManager.setPrimaryClip(clip)
                }
                if (firstTry.isSuccess || pending.html.isEmpty()) {
                    firstTry
                } else {
                    runCatching {
                        val clip = ClipData.newPlainText("EchoIME SyncClipboard", pending.text)
                        appContext.clipboardManager.setPrimaryClip(clip)
                    }
                }
            }
            if (rewriteResult.isSuccess) {
                synchronized(stateLock) {
                    if (pendingForegroundClip === pending) pendingForegroundClip = null
                }
            }
        }
    }

    private fun readCurrentLocalClipboardTextAndHtml(): Pair<String?, String> {
        val clip = runCatching { appContext.clipboardManager.primaryClip }.getOrNull()
        if (clip != null && clip.itemCount > 0) {
            val item = clip.getItemAt(0)
            val txt = item?.text?.toString()
            if (txt != null) {
                return txt to item.htmlText.orEmpty()
            }
        }
        return ClipboardManager.lastEntry?.text to ""
    }

    private suspend fun applyPulledResult(
        result: SyncClipboardClient.PullResult.Updated,
        forceManualPull: Boolean
    ): String {
        val route = if (result.usedBackup) "备用" else "主"
        val text = result.resolvedText
        val html = result.resolvedHtml
        if (text != null) {
            clearPendingLargeIfPresent()
            val textHash = SyncClipboardHash.hashRichText(text, html)
            val (currentLocalText, currentLocalHtml) = readCurrentLocalClipboardTextAndHtml()
            val internalPrefs = AppPrefs.getInstance().internal
            val persistedSyncedHash = normalizeHash(internalPrefs.lastSyncedClipboardHash.getValue())
            val persistedDismissedHash = normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue())
            val skip = synchronized(stateLock) {
                shouldSkipAutoApplyPulledText(
                    textHash = textHash,
                    forceManualPull = forceManualPull,
                    lastPulledHash = lastPulledHash,
                    lastPushedHash = lastPushedHash,
                    currentLocalText = currentLocalText,
                    pulledText = text,
                    inFlightPushHash = inFlightPushHash,
                    persistedSyncedHash = persistedSyncedHash,
                    persistedDismissedHash = persistedDismissedHash,
                    pulledHtml = html,
                    currentLocalHtml = currentLocalHtml
                )
            }
            if (skip) {
                if (!forceManualPull && (currentLocalText == text || normalizeHash(textHash) == persistedDismissedHash)) {
                    synchronized(stateLock) {
                        lastPulledHash = textHash
                        lastPulledPlainTextHash = SyncClipboardHash.hashText(text)
                    }
                    if (persistedSyncedHash != textHash) {
                        internalPrefs.lastSyncedClipboardHash.setValue(textHash)
                    }
                }
                return "本地剪贴板已是最新"
            }
            // 先落防回环记录，再写回系统剪贴板；若富文本或超长文本撞 Android 1 MB Binder 上限，依次降级为纯文本与前段截断写入
            synchronized(stateLock) {
                lastPulledHash = textHash
                lastPulledPlainTextHash = SyncClipboardHash.hashText(text)
                lastPulledAtMs = System.currentTimeMillis()
            }
            var wroteHtml = false
            var wroteTruncated = false
            var writtenText: String = text
            val clipWriteResult = withContext(Dispatchers.Main) {
                val firstTry = runCatching {
                    val clip = if (html.isNotEmpty()) {
                        ClipData.newHtmlText("EchoIME SyncClipboard", text, html)
                    } else {
                        ClipData.newPlainText("EchoIME SyncClipboard", text)
                    }
                    appContext.clipboardManager.setPrimaryClip(clip)
                    wroteHtml = html.isNotEmpty()
                }
                if (firstTry.isSuccess) return@withContext firstTry
                if (html.isNotEmpty()) {
                    val plainTry = runCatching {
                        val clip = ClipData.newPlainText("EchoIME SyncClipboard", text)
                        appContext.clipboardManager.setPrimaryClip(clip)
                    }
                    if (plainTry.isSuccess) return@withContext plainTry
                }
                val clipped = SyncClipboardHash.truncateUtf16Chars(text, ANDROID_CLIPBOARD_SAFE_UTF16_CHARS)
                synchronized(stateLock) {
                    lastPulledPlainTextHash = SyncClipboardHash.hashText(clipped)
                    lastPulledAtMs = System.currentTimeMillis()
                }
                runCatching {
                    val clip = ClipData.newPlainText("EchoIME SyncClipboard", clipped)
                    appContext.clipboardManager.setPrimaryClip(clip)
                    wroteTruncated = clipped.length < text.length
                    writtenText = clipped
                }
            }
            if (clipWriteResult.isFailure) {
                Timber.w(clipWriteResult.exceptionOrNull(), "Failed to write pulled text to system clipboard")
                val msg = "写入系统剪贴板失败，已跳过"
                recordStatus(msg)
                return msg
            }
            val writtenLength = writtenText.length
            val writtenAt = System.currentTimeMillis()
            // 直接写入 EchoIME 内部剪贴板并通知顶栏，避免后台无焦点时系统回调反读 primaryClip 返回 null
            ClipboardManager.recordSyncedText(
                text = writtenText,
                mimeType = if (wroteHtml) ClipDescription.MIMETYPE_TEXT_HTML else ClipDescription.MIMETYPE_TEXT_PLAIN,
                timestampMs = writtenAt
            )
            synchronized(stateLock) {
                pendingForegroundClip = if (!imeWindowVisible) {
                    PendingForegroundClip(
                        text = writtenText,
                        html = if (wroteHtml) html else "",
                        richHash = textHash,
                        plainHash = SyncClipboardHash.hashText(writtenText),
                        writtenAtMs = writtenAt
                    )
                } else {
                    null
                }
            }
            internalPrefs.lastSyncedClipboardHash.setValue(textHash)
            if (persistedDismissedHash != null && persistedDismissedHash != textHash) {
                internalPrefs.lastDismissedClipboardTextHash.setValue("")
            }
            val kindLabel = when {
                wroteHtml -> "富文本"
                wroteTruncated -> "截断文本"
                else -> "文本"
            }
            val msg = "已拉取${kindLabel}（${route}端点，${writtenLength} 字）"
            recordStatus(msg)
            return msg
        }

        if (result.attachmentSkippedByHash) {
            return "远端附件已是最新"
        }

        if (result.attachmentSkippedOversize) {
            if (result.payload.isTextType()) {
                clearPendingLargeIfPresent()
                val msg = "远端文本超过 10 MB 自动上限，已静默跳过"
                recordStatus(msg)
                return msg
            }
            val fileName = result.payload.dataName.ifBlank { result.payload.text.ifBlank { "未命名文件" } }
            val declaredImage = result.payload.type.equals(SyncClipboardPayload.TYPE_IMAGE, ignoreCase = true)
            val isImg = declaredImage || EchoFileTransferEngine.isImageMimeOrName(null, fileName)
            val pending = PendingLargeAttachment(
                fileName = fileName,
                sizeBytes = result.skippedOversizeBytes,
                isImage = isImg,
                hash = result.effectiveHash,
                detectedAtMs = System.currentTimeMillis()
            )
            val changed = synchronized(stateLock) {
                val prev = pendingLargeAttachment
                pendingLargeAttachment = pending
                prev?.hash != pending.hash || prev?.fileName != pending.fileName
            }
            if (changed || forceManualPull) {
                notifyPendingLargeListeners(pending)
                val sizeText = EchoFileTransferEngine.formatFileSize(result.skippedOversizeBytes)
                val msg = "远端文件超过 10 MB 未自动下载：$fileName（$sizeText，可在文件传输页按需拉取）"
                recordStatus(msg)
                return msg
            }
            return "远端大文件等待按需拉取"
        }

        val streamedFile = result.attachmentFile
        val bytes = result.attachmentBytes
        val fileName = result.payload.dataName
        val savedFile = when {
            streamedFile != null && streamedFile.isFile -> {
                pruneOtherCachedAttachments(keepFile = streamedFile)
                streamedFile
            }
            bytes != null && fileName.isNotBlank() -> {
                saveAttachmentToCache(fileName, bytes)
            }
            else -> null
        }

        if (savedFile != null) {
            clearPendingLargeIfPresent()
            val declaredImage = result.payload.type.equals(SyncClipboardPayload.TYPE_IMAGE, ignoreCase = true)
            val (mimeType, isImage) = EchoFileTransferEngine.resolveEffectiveMimeAndIsImage(
                file = savedFile,
                fileName = savedFile.name,
                declaredImage = declaredImage
            )
            val normalizedHash = normalizeHash(result.effectiveHash).orEmpty()
            val stableUpdatedAtMs = savedFile.lastModified().takeIf { it > 0L } ?: System.currentTimeMillis()
            val attachment = RemoteAttachment(
                fileName = savedFile.name,
                localFile = savedFile,
                mimeType = mimeType,
                size = savedFile.length(),
                isImage = isImage,
                hash = normalizedHash,
                updatedAtMs = stableUpdatedAtMs,
                fromBackup = result.usedBackup
            )
            val internalPrefs = AppPrefs.getInstance().internal
            val persistedSyncedAttachmentHash = normalizeHash(internalPrefs.lastSyncedAttachmentHash.getValue())
            val persistedDismissedAttachmentHash = normalizeHash(internalPrefs.lastDismissedAttachmentHash.getValue())
            val alreadySeen = synchronized(stateLock) {
                val skip = shouldSkipAutoApplyPulledAttachment(
                    attachmentHash = normalizedHash,
                    forceManualPull = false,
                    lastPulledAttachmentHash = lastPulledAttachmentHash,
                    lastPushedHash = lastPushedHash,
                    persistedSyncedAttachmentHash = persistedSyncedAttachmentHash,
                    persistedDismissedAttachmentHash = persistedDismissedAttachmentHash
                )
                latestAttachment = attachment
                lastPulledAttachmentHash = normalizedHash.takeIf { it.isNotEmpty() }
                lastPulledAtMs = System.currentTimeMillis()
                skip
            }
            if (normalizedHash.isNotEmpty()) {
                internalPrefs.lastSyncedAttachmentHash.setValue(normalizedHash)
                internalPrefs.lastSyncedAttachmentMeta.setValue(
                    formatAttachmentMeta(normalizedHash, savedFile.name, savedFile.length())
                )
                if (!alreadySeen && persistedDismissedAttachmentHash != null && persistedDismissedAttachmentHash != normalizedHash) {
                    internalPrefs.lastDismissedAttachmentHash.setValue("")
                }
            }
            val shouldNotify = forceManualPull || !alreadySeen
            if (shouldNotify) {
                notifyAttachmentListeners(attachment)
            }
            val sizeText = EchoFileTransferEngine.formatFileSize(savedFile.length())
            val msg = "已缓存远端附件：${savedFile.name}（$sizeText，${route}端点）"
            recordStatus(msg)
            return msg
        }

        val msg = "远端类型为 ${result.payload.type}（未下载附件）"
        recordStatus(msg)
        return msg
    }

    private fun attachmentCacheDir(): File = File(appContext.cacheDir, EchoFileTransferEngine.SYNCCLIPBOARD_CACHE_DIR)

    private fun saveAttachmentToCache(fileName: String, bytes: ByteArray): File {
        val cacheDir = attachmentCacheDir()
        if (!cacheDir.exists()) cacheDir.mkdirs()
        val safeName = SyncClipboardClient.sanitizeDataName(fileName)
        val localFileName = EchoFileTransferEngine.sanitizeTransferFileName(safeName)
            .let { if (it.startsWith(SyncClipboardClient.TEMP_FILE_PREFIX)) "file_$it" else it }
        val outFile = File(cacheDir, localFileName)
        val tmpFile = File(cacheDir, "${SyncClipboardClient.TEMP_FILE_PREFIX}${java.util.UUID.randomUUID()}")
        try {
            tmpFile.writeBytes(bytes)
            if (!tmpFile.renameTo(outFile)) {
                tmpFile.copyTo(outFile, overwrite = true)
                tmpFile.delete()
            }
        } catch (e: Exception) {
            tmpFile.delete()
            throw e
        }
        pruneOtherCachedAttachments(keepFile = outFile)
        return outFile
    }

    /**
     * 本地仅保留最新一条 SyncClipboard 附件，不保留历史副本。
     */
    private fun pruneOtherCachedAttachments(keepFile: File) {
        val cacheDir = attachmentCacheDir()
        if (!cacheDir.isDirectory) return
        val keepCanonical = runCatching { keepFile.canonicalFile }.getOrDefault(keepFile)
        cacheDir.listFiles()?.forEach { file ->
            if (!file.isFile) return@forEach
            val fileCanonical = runCatching { file.canonicalFile }.getOrDefault(file)
            if (fileCanonical != keepCanonical && !file.name.startsWith(SyncClipboardClient.TEMP_FILE_PREFIX)) {
                file.delete()
            }
        }
    }

    private fun restoreLatestAttachmentFromDisk(): RemoteAttachment? {
        val cacheDir = attachmentCacheDir()
        if (!cacheDir.isDirectory) return null
        val newest = cacheDir.listFiles()
            ?.filter { it.isFile && !it.name.startsWith(SyncClipboardClient.TEMP_FILE_PREFIX) }
            ?.maxByOrNull { it.lastModified() }
            ?: return null
        val (mimeType, isImage) = EchoFileTransferEngine.resolveEffectiveMimeAndIsImage(
            file = newest,
            fileName = newest.name,
            declaredImage = false
        )
        val internalPrefs = AppPrefs.getInstance().internal
        val parsedMeta = parseAttachmentMeta(internalPrefs.lastSyncedAttachmentMeta.getValue())
        val restoredHash = if (parsedMeta != null && parsedMeta.second == newest.name && parsedMeta.third == newest.length()) {
            parsedMeta.first
        } else if (newest.length() in 1L..SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES) {
            runCatching { SyncClipboardHash.hashFile(newest.name, newest) }
                .getOrNull()
                ?.also { computed ->
                    internalPrefs.lastSyncedAttachmentMeta.setValue(
                        formatAttachmentMeta(computed, newest.name, newest.length())
                    )
                }
                .orEmpty()
        } else {
            ""
        }
        return RemoteAttachment(
            fileName = newest.name,
            localFile = newest,
            mimeType = mimeType,
            size = newest.length(),
            isImage = isImage,
            hash = restoredHash,
            updatedAtMs = newest.lastModified(),
            fromBackup = false
        )
    }

    private fun notifyAttachmentListeners(attachment: RemoteAttachment?) {
        val snapshot = synchronized(stateLock) {
            if (attachmentListeners.isEmpty()) emptyList() else attachmentListeners.toList()
        }
        if (snapshot.isEmpty()) return
        scope.launch(Dispatchers.Main) {
            for (listener in snapshot) {
                runCatching { listener.onAttachmentUpdate(attachment) }
                    .onFailure { Timber.w(it, "Attachment update listener failed") }
            }
        }
    }

    private fun clearPendingLargeIfPresent() {
        val had = synchronized(stateLock) {
            val prev = pendingLargeAttachment
            pendingLargeAttachment = null
            prev != null
        }
        if (had) {
            notifyPendingLargeListeners(null)
        }
    }

    private fun notifyPendingLargeListeners(pending: PendingLargeAttachment?) {
        val snapshot = synchronized(stateLock) {
            if (pendingLargeListeners.isEmpty()) emptyList() else pendingLargeListeners.toList()
        }
        if (snapshot.isEmpty()) return
        scope.launch(Dispatchers.Main) {
            for (listener in snapshot) {
                runCatching { listener.onPendingLargeUpdate(pending) }
                    .onFailure { Timber.w(it, "PendingLarge update listener failed") }
            }
        }
    }

    private fun currentConfig(): EndpointConfig = EchoSyncEndpoints.resolveClipboardConfig(echoPrefs)

    private fun getOrCreateClient(): SyncClipboardClient? {
        val config = currentConfig()
        if (!config.isConfigured()) return null
        synchronized(stateLock) {
            if (cachedConfig != config || cachedClient == null) {
                cachedConfig = config
                cachedClient = SyncClipboardClient(
                    config = config,
                    httpClient = EchoHttpClients.clipboard,
                    transferHttpClient = EchoHttpClients.transfer
                )
                lastEtag = null
            }
            return cachedClient
        }
    }

    private fun resetClientState() {
        synchronized(stateLock) {
            cachedConfig = null
            cachedClient = null
            lastEtag = null
            sseUnsupportedForConfig = null
            pendingForegroundClip = null
        }
        pushSeq.value = pushSeq.value + 1L
    }

    private fun recordStatus(message: String) {
        val ts = SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(Date())
        echoPrefs.scLastStatus.setValue("[$ts] $message")
    }
}
