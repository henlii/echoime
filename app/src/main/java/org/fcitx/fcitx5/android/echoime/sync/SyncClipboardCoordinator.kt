/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.content.ClipData
import android.content.Context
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

/**
 * SyncClipboard 前台协调器：
 * - 强引用监听 ClipboardManager，通过 CONFLATED 通道保序推送最新非敏感文本；
 * - 写入远端拉取内容前设置防回环窗口（3,000 ms），阻断双端循环；
 * - 自动轮询不会用已拉取过的旧文本覆盖用户刚复制的敏感剪贴板项；
 * - 输入法窗口弹出时触发轻量 ETag 拉取并在窗口活跃期间按间隔轮询。
 */
object SyncClipboardCoordinator {

    internal const val LOOP_GUARD_WINDOW_MS = 3_000L
    internal const val PUSH_DEDUP_WINDOW_MS = 1_500L
    internal val PUSH_RETRY_DELAYS_MS = longArrayOf(1_500L, 4_000L)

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
    private val pushQueue = Channel<String>(Channel.CONFLATED)
    private val pushSeq = MutableStateFlow(0L)
    private val attachmentListeners = WeakHashSet<OnAttachmentUpdateListener>()
    private val pendingLargeListeners = WeakHashSet<OnPendingLargeUpdateListener>()

    @Volatile
    private var initialized = false

    @Volatile
    private var imeWindowVisible = false

    private var pollingJob: Job? = null
    private var sseJob: Job? = null
    @Volatile
    private var sseActiveCall: Call? = null
    @Volatile
    private var sseConnected: Boolean = false
    @Volatile
    private var sseUnsupportedForConfig: EndpointConfig? = null
    private var cachedConfig: EndpointConfig? = null
    private var cachedClient: SyncClipboardClient? = null

    private var lastEtag: String? = null
    private var lastPulledHash: String? = null
    private var lastPulledAtMs: Long = 0L
    private var lastPushedHash: String? = null
    private var lastPushedAtMs: Long = 0L
    private var inFlightPushHash: String? = null
    private var lastPulledAttachmentHash: String? = null
    private var latestAttachment: RemoteAttachment? = null
    private var pendingLargeAttachment: PendingLargeAttachment? = null

    private val echoPrefs get() = AppPrefs.getInstance().echoSync

    @Keep
    private val clipboardListener = ClipboardManager.OnClipboardUpdateListener { entry ->
        onLocalClipboardUpdate(entry)
    }

    @Keep
    private val configChangeListener = ManagedPreference.OnChangeListener<Any> { _, _ ->
        resetClientState()
        if (imeWindowVisible && echoPrefs.scEnabled.getValue()) {
            startPolling()
            startSse()
        } else if (!echoPrefs.scEnabled.getValue()) {
            stopPolling()
            stopSse()
        }
    }

    fun init(context: Context) {
        synchronized(stateLock) {
            if (initialized) return
            initialized = true
        }
        ClipboardManager.addOnUpdateListener(clipboardListener)
        listOf(
            echoPrefs.serverPrimaryUrl,
            echoPrefs.serverBackupUrl,
            echoPrefs.serverUsername,
            echoPrefs.serverPassword,
            echoPrefs.useSeparateEndpoints,
            echoPrefs.scEnabled,
            echoPrefs.scPrimaryUrl,
            echoPrefs.scBackupUrl,
            echoPrefs.scUsername,
            echoPrefs.scPassword,
            echoPrefs.scPollIntervalSec
        ).forEach { pref ->
            @Suppress("UNCHECKED_CAST")
            (pref as ManagedPreference<Any>).registerOnChangeListener(configChangeListener)
        }
        startPushConsumer()
        Timber.i("SyncClipboardCoordinator initialized for ${context.packageName}")
    }

    fun onImeWindowShown() {
        imeWindowVisible = true
        if (EchoFileTransferEngine.isTransferHubConfigured()) {
            EchoTransferHubClient.ensureStarted(appContext)
        }
        if (!echoPrefs.scEnabled.getValue()) return
        // 后台复制的短信验证码等可能在键盘未聚焦时被系统挡掉回调；在 IO 线程补检近期剪贴板，避免阻塞主线程或拿旧剪贴板覆盖 PC 新内容
        scope.launch(Dispatchers.IO) {
            pushRecentClipboardIfNeeded()
            pullOnceInternal(forceResetEtag = false)
        }
        startPolling()
        startSse()
    }

    fun onImeWindowHidden() {
        imeWindowVisible = false
        stopPolling()
        stopSse()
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

    fun notifyLocalTextPushed(hash: String) {
        val norm = normalizeHash(hash) ?: return
        synchronized(stateLock) {
            lastPushedHash = norm
            lastPushedAtMs = System.currentTimeMillis()
            lastEtag = null
        }
        val internalPrefs = AppPrefs.getInstance().internal
        internalPrefs.lastSyncedClipboardHash.setValue(norm)
        if (normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue()) != norm) {
            internalPrefs.lastDismissedClipboardTextHash.setValue("")
        }
    }

    fun notifyLocalAttachmentPushed(hash: String) {
        val norm = normalizeHash(hash) ?: return
        synchronized(stateLock) {
            lastPushedHash = norm
            lastPushedAtMs = System.currentTimeMillis()
            lastEtag = null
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

    // 敏感剪贴板无关键词时仅放行 4 位 / 6 位短信与 TOTP 验证码（排除 4-4 恢复码与 8 位 PIN）
    private val PURE_OTP_REGEX = Regex("""^(?:\d{4}|\d{6}|\d{3}[\s-]\d{3})$""")
    private val EMBEDDED_OTP_REGEX = Regex("""(?<!\d)(?:\d{4,8}|\d{3}[\s-]\d{3})(?!\d)""")
    private val OTP_ZH_KEYWORDS = listOf("验证码", "动态码", "校验码", "确认码")
    private val OTP_EN_REGEX = Regex("""\b(?:verification code|one-time code|auth code|otp)\b""")
    private val SECRET_ZH_KEYWORDS = listOf("密码", "口令", "私钥", "安全码", "恢复码")
    private val SECRET_EN_REGEX = Regex(
        """\b(?:password|passwd|secret|token|api_key|apikey|private key|security code|passcode|recovery code|cvv|cvc|pin)\b"""
    )

    internal fun isVerificationCodeText(text: String): Boolean {
        val trimmed = text.trim()
        if (trimmed.isEmpty() || trimmed.length > 200) return false
        val lower = trimmed.lowercase(Locale.ROOT)
        if (SECRET_ZH_KEYWORDS.any { lower.contains(it) } || SECRET_EN_REGEX.containsMatchIn(lower)) {
            return false
        }
        if (PURE_OTP_REGEX.matches(trimmed)) return true
        val hasOtpKeyword = OTP_ZH_KEYWORDS.any { lower.contains(it) } || OTP_EN_REGEX.containsMatchIn(lower)
        return hasOtpKeyword && EMBEDDED_OTP_REGEX.containsMatchIn(trimmed)
    }

    internal fun shouldPushEntry(
        entry: ClipboardEntry,
        lastPulledHash: String?,
        lastPulledAtMs: Long,
        lastPushedHash: String?,
        lastPushedAtMs: Long,
        nowMs: Long
    ): Boolean {
        // 敏感剪贴板项过滤：密码绝不上传，但放行短信/2FA 一次性验证码
        if (entry.sensitive && !isVerificationCodeText(entry.text)) return false
        if (entry.text.isEmpty()) return false
        // 超过 10 MB 自动同步上限时静默跳过，不打扰用户（大文件改走分享或手动选节点）
        val maxBytes = SyncClipboardClient.AUTO_SYNC_MAX_ATTACHMENT_BYTES
        if (entry.text.length > maxBytes ||
            (entry.text.length > maxBytes / 3 && entry.text.toByteArray(Charsets.UTF_8).size.toLong() > maxBytes)
        ) {
            return false
        }
        val hash = SyncClipboardHash.hashText(entry.text)
        if (hash == lastPulledHash && (nowMs - lastPulledAtMs) <= LOOP_GUARD_WINDOW_MS) {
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
        persistedDismissedHash: String? = null
    ): Boolean {
        if (!forceManualPull && currentLocalText != null && currentLocalText == pulledText) {
            return true
        }
        val normTextHash = normalizeHash(textHash) ?: return false
        val alreadySeen = normTextHash == normalizeHash(lastPulledHash) ||
            normTextHash == normalizeHash(lastPushedHash) ||
            normTextHash == normalizeHash(inFlightPushHash) ||
            normTextHash == normalizeHash(persistedSyncedHash) ||
            normTextHash == normalizeHash(persistedDismissedHash)
        if (!alreadySeen) return false
        // 自动轮询时若该远端文本已被处理过，绝不再写回剪贴板，避免覆盖用户刚复制的敏感密码或反复触发弹窗
        if (!forceManualPull) return true
        return currentLocalText == pulledText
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
            for (text in pushQueue) {
                val gen = pushSeq.value
                if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) continue
                val pushingHash = SyncClipboardHash.hashText(text)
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
                            client.pushText(text)
                        }
                    )
                } finally {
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
                        lastEtag = null
                    }
                    val internalPrefs = AppPrefs.getInstance().internal
                    internalPrefs.lastSyncedClipboardHash.setValue(norm)
                    if (normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue()) != norm) {
                        internalPrefs.lastDismissedClipboardTextHash.setValue("")
                    }
                    val route = if (pushed.usedBackup) "备用" else "主"
                    recordStatus("已推送文本（${route}端点，${text.length} 字）")
                }.onFailure { err ->
                    Timber.w(err, "SyncClipboard push failed")
                    recordStatus("推送失败：${err.message ?: err.javaClass.simpleName}")
                }
            }
        }
    }

    private fun startPolling() {
        synchronized(stateLock) {
            pollingJob?.cancel()
            pollingJob = scope.launch {
                while (isActive && imeWindowVisible && echoPrefs.scEnabled.getValue()) {
                    val configuredSec = echoPrefs.scPollIntervalSec.getValue().coerceIn(2, 300)
                    val effectiveSec = if (sseConnected) maxOf(configuredSec, 30) else configuredSec
                    delay(effectiveSec * 1_000L)
                    if (!imeWindowVisible || !echoPrefs.scEnabled.getValue()) break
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

    internal fun parseSseClipboardEtag(dataLine: String): String? {
        val marker = "\"etag\""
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

    private fun startSse() {
        synchronized(stateLock) {
            sseJob?.cancel()
            sseActiveCall?.cancel()
            sseActiveCall = null
            sseConnected = false
            val cfg = currentConfig()
            if (!cfg.isConfigured() || sseUnsupportedForConfig == cfg) return
            sseJob = scope.launch {
                val backoffSec = longArrayOf(2L, 5L, 15L, 30L)
                var attempt = 0
                while (isActive && imeWindowVisible && echoPrefs.scEnabled.getValue()) {
                    val activeCfg = currentConfig()
                    if (!activeCfg.isConfigured() || sseUnsupportedForConfig == activeCfg) break
                    val candidates = listOfNotNull(
                        activeCfg.normalizedPrimary.takeIf { it.isNotEmpty() },
                        activeCfg.normalizedBackup
                    )
                    var unsupported = false
                    var connectedOnce = false
                    for (baseUrl in candidates) {
                        if (!isActive || !imeWindowVisible || !echoPrefs.scEnabled.getValue()) break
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
                        sseActiveCall = call
                        try {
                            call.execute().use { resp ->
                                when (resp.code) {
                                    200 -> {
                                        sseConnected = true
                                        connectedOnce = true
                                        attempt = 0
                                        val source = resp.body?.source()
                                        var currentEvent = ""
                                        while (isActive && imeWindowVisible && source != null) {
                                            val line = source.readUtf8Line() ?: break
                                            when {
                                                line.startsWith("event:") -> {
                                                    currentEvent = line.removePrefix("event:").trim()
                                                }
                                                line.startsWith("data:") -> {
                                                    val data = line.removePrefix("data:").trim()
                                                    if (currentEvent == "clipboard") {
                                                        val remoteEtag = parseSseClipboardEtag(data)
                                                        val localEtag = synchronized(stateLock) { lastEtag }
                                                        if (remoteEtag == null || remoteEtag != localEtag) {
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
                            sseConnected = false
                            if (sseActiveCall === call) {
                                sseActiveCall = null
                            }
                        }
                        if (unsupported || connectedOnce) break
                    }
                    if (unsupported) {
                        sseUnsupportedForConfig = activeCfg
                        break
                    }
                    if (!isActive || !imeWindowVisible || !echoPrefs.scEnabled.getValue()) break
                    val waitSec = backoffSec[attempt.coerceAtMost(backoffSec.lastIndex)]
                    attempt++
                    delay(waitSec * 1_000L)
                }
            }
        }
    }

    private fun stopSse() {
        synchronized(stateLock) {
            sseJob?.cancel()
            sseJob = null
            sseActiveCall?.cancel()
            sseActiveCall = null
            sseConnected = false
        }
    }

    private fun pushRecentClipboardIfNeeded() {
        if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) return
        val clip = runCatching { appContext.clipboardManager.primaryClip }.getOrNull() ?: return
        val now = System.currentTimeMillis()
        val entry = ClipboardEntry.fromClipData(clip) ?: return
        if (entry.text.isBlank()) return
        // 先判体积再做哈希；只补推 25 秒内刚复制的短文本或敏感验证码，避免旧本地剪贴板反盖 PC 新剪贴板
        val isOtp = isVerificationCodeText(entry.text)
        if (entry.sensitive && !isOtp) return
        if (entry.text.length > 4096) return
        val isRecent = entry.timestamp > 0L && (now - entry.timestamp) in 0L..25_000L
        if (!isOtp && !isRecent) return
        val hash = SyncClipboardHash.hashText(entry.text)
        val normHash = normalizeHash(hash)
        val internalPrefs = AppPrefs.getInstance().internal
        val persistedSynced = normalizeHash(internalPrefs.lastSyncedClipboardHash.getValue())
        val persistedDismissed = normalizeHash(internalPrefs.lastDismissedClipboardTextHash.getValue())
        val allowed = synchronized(stateLock) {
            val alreadyHandled = normHash != null && (
                normHash == normalizeHash(lastPulledHash) ||
                    normHash == normalizeHash(lastPushedHash) ||
                    normHash == normalizeHash(inFlightPushHash) ||
                    normHash == persistedSynced ||
                    normHash == persistedDismissed
                )
            if (alreadyHandled) {
                false
            } else if (!shouldPushEntry(entry, lastPulledHash, lastPulledAtMs, lastPushedHash, lastPushedAtMs, now)) {
                false
            } else {
                // 入队前立即标记 inFlightPushHash，避免连续触发 onImeWindowShown 时并发自取消
                inFlightPushHash = hash
                true
            }
        }
        if (!allowed) return
        pushSeq.value = pushSeq.value + 1L
        pushQueue.trySend(entry.text)
    }

    private fun onLocalClipboardUpdate(entry: ClipboardEntry) {
        if (entry.sensitive && !isVerificationCodeText(entry.text)) {
            Timber.d("SyncClipboard skipped sensitive clipboard entry")
            return
        }
        if (!echoPrefs.scEnabled.getValue() || !echoPrefs.scAutoPush.getValue()) return

        val now = System.currentTimeMillis()
        val allowed = synchronized(stateLock) {
            shouldPushEntry(entry, lastPulledHash, lastPulledAtMs, lastPushedHash, lastPushedAtMs, now)
        }
        if (!allowed) {
            Timber.d("SyncClipboard loop/dedup guard suppressed push")
            return
        }
        pushSeq.value = pushSeq.value + 1L
        pushQueue.trySend(entry.text)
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
            client.pull(
                lastEtag = etagToUse,
                downloadAttachment = downloadAttachment,
                attachmentOutputDir = attachmentCacheDir(),
                skipAttachmentHashes = skipHashes,
                maxDownloadBytes = maxBytes,
                skipOversizeAttachment = !allowOversizeManual
            ).mapCatching { result ->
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

    private fun readCurrentLocalClipboardText(): String? {
        ClipboardManager.lastEntry?.text?.let { return it }
        return runCatching {
            appContext.clipboardManager.primaryClip
                ?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)
                ?.text
                ?.toString()
        }.getOrNull()
    }

    private suspend fun applyPulledResult(
        result: SyncClipboardClient.PullResult.Updated,
        forceManualPull: Boolean
    ): String {
        val route = if (result.usedBackup) "备用" else "主"
        val text = result.resolvedText
        if (text != null) {
            clearPendingLargeIfPresent()
            val textHash = SyncClipboardHash.hashText(text)
            val currentLocalText = readCurrentLocalClipboardText()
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
                    persistedDismissedHash = persistedDismissedHash
                )
            }
            if (skip) {
                if (!forceManualPull && (currentLocalText == text || normalizeHash(textHash) == persistedDismissedHash)) {
                    synchronized(stateLock) {
                        lastPulledHash = textHash
                    }
                    if (persistedSyncedHash != textHash) {
                        internalPrefs.lastSyncedClipboardHash.setValue(textHash)
                    }
                }
                return "本地剪贴板已是最新"
            }
            // 先落防回环记录，再写回系统剪贴板；捕获 Android 1 MB Binder 事务超限避免崩溃
            synchronized(stateLock) {
                lastPulledHash = textHash
                lastPulledAtMs = System.currentTimeMillis()
            }
            val clipWriteResult = withContext(Dispatchers.Main) {
                runCatching {
                    val clip = ClipData.newPlainText("EchoIME SyncClipboard", text)
                    appContext.clipboardManager.setPrimaryClip(clip)
                }
            }
            if (clipWriteResult.isFailure) {
                Timber.w(clipWriteResult.exceptionOrNull(), "Failed to write pulled text to system clipboard")
                val msg = "远端文本超出系统剪贴板单次写入上限，已跳过"
                recordStatus(msg)
                return msg
            }
            internalPrefs.lastSyncedClipboardHash.setValue(textHash)
            if (persistedDismissedHash != null && persistedDismissedHash != textHash) {
                internalPrefs.lastDismissedClipboardTextHash.setValue("")
            }
            val msg = "已拉取文本（${route}端点，${text.length} 字）"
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
                cachedClient = SyncClipboardClient(config, EchoHttpClients.transfer)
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
        }
        pushSeq.value = pushSeq.value + 1L
    }

    private fun recordStatus(message: String) {
        val ts = SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(Date())
        echoPrefs.scLastStatus.setValue("[$ts] $message")
    }
}
