/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.content.Context
import kotlinx.coroutines.CoroutineName
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.asRequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okio.ByteString.Companion.decodeBase64
import okio.ByteString.Companion.toByteString
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import timber.log.Timber
import java.io.BufferedReader
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStreamReader
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

@Serializable
data class HubPeerInfo(
    val nodeId: String,
    val displayName: String,
    val platform: String = "unknown",
    val app: String = "EchoIME",
    val directEndpoints: List<String> = emptyList(),
    val directToken: String = "",
    val connectedAtMs: Long = 0L,
    val protocolVersion: Int = 2
) {
    fun toSyncNetworkNode(nowMs: Long = System.currentTimeMillis()): SyncNetworkNode =
        SyncNetworkNode(
            nodeId = nodeId,
            displayName = displayName.ifBlank { nodeId },
            platform = platform,
            app = app,
            lastSeenMs = nowMs,
            discoveredFromRime = false,
            directEndpoints = directEndpoints,
            directToken = directToken,
            protocolVersion = protocolVersion.coerceAtLeast(2)
        )
}

@Serializable
private data class HubPeersResponse(
    val ok: Boolean = true,
    val peers: List<HubPeerInfo> = emptyList()
)

@Serializable
data class HubSignalPayload(
    val fromNodeId: String,
    val fromDisplayName: String = "",
    val fromPlatform: String = "android",
    val fromEndpoints: List<String> = emptyList(),
    val fromToken: String = "",
    val toNodeId: String,
    val kind: String,
    val id: String = "",
    val text: String = "",
    val timestampMs: Long = 0L
)

@Serializable
private data class HubRelayOfferEvent(
    val streamId: String,
    val fromNodeId: String,
    val fromDisplayName: String = "",
    val metaB64: String,
    val contentLength: Long = 0L
)

@Serializable
private data class HubUpdateRequest(
    val nodeId: String,
    val displayName: String,
    val directEndpoints: List<String>,
    val directToken: String
)

/**
 * 基于自维护 echoime-sync-server 的实时在线与零落盘流式中转客户端：
 * - 随输入法服务（FcitxInputMethodService）或应用后台常驻维持 SSE 长连接，无需打开键盘或停留在传输页；
 * - 仅展示当前真实在线的其他设备，绝不包含本机；
 * - 跨网段直连不可达时通过服务端纯内存管道实时转发文件与消息，不写服务器磁盘。
 */
object EchoTransferHubClient {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO + CoroutineName("EchoTransferHub"))
    private val initialized = AtomicBoolean(false)
    private val reconnectRequested = AtomicBoolean(false)

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var sseJob: Job? = null

    @Volatile
    private var activeCall: okhttp3.Call? = null

    private val sseHttpClient: OkHttpClient by lazy {
        EchoHttpClients.shared.newBuilder()
            .connectTimeout(6, TimeUnit.SECONDS)
            .readTimeout(60, TimeUnit.SECONDS)
            .writeTimeout(15, TimeUnit.SECONDS)
            .build()
    }

    private val relayTransferClient: OkHttpClient by lazy {
        EchoHttpClients.transfer.newBuilder()
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(300, TimeUnit.SECONDS)
            .writeTimeout(300, TimeUnit.SECONDS)
            .build()
    }

    private val prefChangeListener = ManagedPreference.OnChangeListener<Any> { _, _ ->
        notifyConfigOrIdentityChanged()
    }

    fun init(context: Context) {
        val ctx = context.applicationContext
        appContext = ctx
        if (initialized.compareAndSet(false, true)) {
            val prefs = AppPrefs.getInstance().echoSync
            listOf(
                prefs.serverPrimaryUrl,
                prefs.serverBackupUrl,
                prefs.serverUsername,
                prefs.serverPassword,
                prefs.useSeparateEndpoints,
                prefs.rimePrimaryUrl,
                prefs.rimeBackupUrl,
                prefs.rimeUsername,
                prefs.rimePassword,
                prefs.transferNodeName
            ).forEach { pref ->
                @Suppress("UNCHECKED_CAST")
                (pref as ManagedPreference<Any>).registerOnChangeListener(prefChangeListener)
            }
        }
        ensureStarted(ctx)
    }

    fun ensureStarted(context: Context) {
        val ctx = context.applicationContext
        appContext = ctx
        EchoFileTransferEngine.ensureDirectServerStarted(ctx)
        synchronized(this) {
            if (sseJob?.isActive == true) return
            sseJob = scope.launch { runSseLoop(ctx) }
        }
    }

    fun notifyConfigOrIdentityChanged() {
        reconnectRequested.set(true)
        runCatching { activeCall?.cancel() }
        val ctx = appContext ?: return
        ensureStarted(ctx)
    }

    fun notifySelfInfoChanged() {
        val ctx = appContext ?: return
        scope.launch {
            val cfg = EchoFileTransferEngine.currentTransferHubConfig()
            if (!cfg.isConfigured()) return@launch
            val srv = EchoFileTransferEngine.ensureDirectServerStarted(ctx)
            updateSelfInfo(
                config = cfg,
                nodeId = EchoFileTransferEngine.resolveSelfNodeId(),
                displayName = EchoFileTransferEngine.getSelfDisplayName(),
                directEndpoints = srv.endpoints(),
                directToken = srv.token
            )
        }
    }

    private fun candidateBases(config: EndpointConfig): List<String> {
        val out = mutableListOf<String>()
        val p = config.normalizedPrimary.trimEnd('/')
        if (p.isNotEmpty()) out.add(p)
        val b = config.normalizedBackup?.trimEnd('/').orEmpty()
        if (b.isNotEmpty() && b !in out) out.add(b)
        return out
    }

    private fun readBodyBoundedUtf8(body: okhttp3.ResponseBody?, maxBytes: Int, throwOnExceed: Boolean = true): String {
        if (body == null) return ""
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        body.byteStream().use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                if (total + n > maxBytes) {
                    if (throwOnExceed) {
                        throw IOException("服务端响应体超过大小上限")
                    }
                    val allow = maxBytes - total
                    if (allow > 0) out.write(buf, 0, allow)
                    break
                }
                out.write(buf, 0, n)
                total += n
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }

    private fun extractErrorMessage(code: Int, body: String): String {
        runCatching {
            val idx = body.indexOf("\"error\"")
            if (idx >= 0) {
                val obj = json.parseToJsonElement(body)
                val msg = (obj as? kotlinx.serialization.json.JsonObject)
                    ?.get("error")
                    ?.let { (it as? kotlinx.serialization.json.JsonPrimitive)?.content }
                if (!msg.isNullOrBlank()) return msg
            }
        }
        return when (code) {
            401, 403 -> "服务端认证失败，请检查同步账号或令牌"
            404 -> "对端未在线，或同步服务端版本不支持实时传输"
            else -> "服务端返回 HTTP $code"
        }
    }

    suspend fun fetchOnlinePeers(config: EndpointConfig, selfId: String): Result<List<SyncNetworkNode>> =
        withContext(Dispatchers.IO) {
            if (!config.isConfigured()) {
                return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置同步服务端"))
            }
            var lastErr: Throwable? = null
            for (base in candidateBases(config)) {
                val parsedBase = base.toHttpUrlOrNull() ?: continue
                val url = parsedBase.newBuilder()
                    .addPathSegments("api/v1/transfer/peers")
                    .addQueryParameter("exclude", selfId)
                    .build()
                val reqBuilder = Request.Builder().url(url).get()
                config.authorizationHeader()?.let { reqBuilder.header("Authorization", it) }
                val attempt = runCatching {
                    EchoHttpClients.shared.newCall(reqBuilder.build()).execute().use { resp ->
                        if (resp.code == 200) {
                            val body = readBodyBoundedUtf8(resp.body, 2 * 1024 * 1024)
                            val parsed = json.decodeFromString<HubPeersResponse>(body)
                            val now = System.currentTimeMillis()
                            parsed.peers
                                .filter { !it.nodeId.equals(selfId, ignoreCase = true) }
                                .map { it.toSyncNetworkNode(now) }
                        } else if (resp.code in 400..499) {
                            val body = readBodyBoundedUtf8(resp.body, 4 * 1024, throwOnExceed = false)
                            throw NonRetryableSyncException(extractErrorMessage(resp.code, body))
                        } else {
                            val body = readBodyBoundedUtf8(resp.body, 4 * 1024, throwOnExceed = false)
                            throw IOException(extractErrorMessage(resp.code, body))
                        }
                    }
                }
                if (attempt.isSuccess) return@withContext attempt
                val err = attempt.exceptionOrNull()
                if (err is NonRetryableSyncException) return@withContext Result.failure(err)
                lastErr = err
            }
            Result.failure(lastErr ?: IOException("无法连接同步服务端"))
        }

    suspend fun updateSelfInfo(
        config: EndpointConfig,
        nodeId: String,
        displayName: String,
        directEndpoints: List<String>,
        directToken: String
    ) = withContext(Dispatchers.IO) {
        if (!config.isConfigured()) return@withContext
        val payloadBytes = json.encodeToString(
            HubUpdateRequest(
                nodeId = nodeId,
                displayName = displayName,
                directEndpoints = directEndpoints,
                directToken = directToken
            )
        ).toByteArray(Charsets.UTF_8)
        val jsonMt = "application/json; charset=utf-8".toMediaType()
        for (base in candidateBases(config)) {
            val parsedBase = base.toHttpUrlOrNull() ?: continue
            val url = parsedBase.newBuilder().addPathSegments("api/v1/transfer/update").build()
            val rb = Request.Builder().url(url).post(payloadBytes.toRequestBody(jsonMt))
            config.authorizationHeader()?.let { rb.header("Authorization", it) }
            val ok = runCatching {
                EchoHttpClients.shared.newCall(rb.build()).execute().use { it.isSuccessful || it.code == 404 }
            }.getOrDefault(false)
            if (ok) break
        }
    }

    suspend fun sendSignal(config: EndpointConfig, payload: HubSignalPayload): Result<Unit> =
        withContext(Dispatchers.IO) {
            if (!config.isConfigured()) {
                return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置同步服务端"))
            }
            val bytes = json.encodeToString(payload).toByteArray(Charsets.UTF_8)
            val jsonMt = "application/json; charset=utf-8".toMediaType()
            var lastErr: Throwable? = null
            for (base in candidateBases(config)) {
                val parsedBase = base.toHttpUrlOrNull() ?: continue
                val url = parsedBase.newBuilder().addPathSegments("api/v1/transfer/signal").build()
                val rb = Request.Builder().url(url).post(bytes.toRequestBody(jsonMt))
                config.authorizationHeader()?.let { rb.header("Authorization", it) }
                val attempt = runCatching {
                    EchoHttpClients.shared.newCall(rb.build()).execute().use { resp ->
                        when (resp.code) {
                            in 200..299 -> Unit
                            in 400..499 -> {
                                val body = readBodyBoundedUtf8(resp.body, 4 * 1024, throwOnExceed = false)
                                throw NonRetryableSyncException(extractErrorMessage(resp.code, body))
                            }
                            else -> {
                                val body = readBodyBoundedUtf8(resp.body, 4 * 1024, throwOnExceed = false)
                                throw IOException(extractErrorMessage(resp.code, body))
                            }
                        }
                    }
                }
                if (attempt.isSuccess) return@withContext Result.success(Unit)
                val err = attempt.exceptionOrNull()
                if (err is NonRetryableSyncException) return@withContext Result.failure(err)
                lastErr = err
            }
            Result.failure(lastErr ?: IOException("发送实时信令失败"))
        }

    suspend fun sendFileRelay(
        config: EndpointConfig,
        fromNodeId: String,
        toNodeId: String,
        localFile: File,
        meta: DirectFileMeta
    ): Result<Unit> = withContext(Dispatchers.IO) {
        if (!config.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置同步服务端"))
        }
        val metaB64 = json.encodeToString(meta).toByteArray(Charsets.UTF_8).toByteString().base64()
        val binMt = "application/octet-stream".toMediaType()
        var lastErr: Throwable? = null
        for (base in candidateBases(config)) {
            val parsedBase = base.toHttpUrlOrNull() ?: continue
            val url = parsedBase.newBuilder().addPathSegments("api/v1/transfer/relay/send").build()
            val rb = Request.Builder()
                .url(url)
                .header("X-Echo-From", fromNodeId)
                .header("X-Echo-To", toNodeId)
                .header("X-Echo-Meta", metaB64)
                .post(localFile.asRequestBody(binMt))
            config.authorizationHeader()?.let { rb.header("Authorization", it) }
            val attempt = runCatching {
                relayTransferClient.newCall(rb.build()).execute().use { resp ->
                    when (resp.code) {
                        in 200..299 -> Unit
                        in 400..499 -> {
                            val body = readBodyBoundedUtf8(resp.body, 4 * 1024, throwOnExceed = false)
                            throw NonRetryableSyncException(extractErrorMessage(resp.code, body))
                        }
                        else -> {
                            val body = readBodyBoundedUtf8(resp.body, 4 * 1024, throwOnExceed = false)
                            throw IOException(extractErrorMessage(resp.code, body))
                        }
                    }
                }
            }
            if (attempt.isSuccess) return@withContext Result.success(Unit)
            val err = attempt.exceptionOrNull()
            if (err is NonRetryableSyncException) return@withContext Result.failure(err)
            lastErr = err
        }
        Result.failure(lastErr ?: IOException("中转发送文件失败"))
    }

    private suspend fun runSseLoop(ctx: Context) {
        var backoffMs = 2_000L
        while (scope.isActive) {
            reconnectRequested.set(false)
            val cfg = EchoFileTransferEngine.currentTransferHubConfig()
            if (!cfg.isConfigured()) {
                delay(5_000L)
                continue
            }
            val srv = EchoFileTransferEngine.ensureDirectServerStarted(ctx)
            val selfId = EchoFileTransferEngine.resolveSelfNodeId()
            val displayName = EchoFileTransferEngine.getSelfDisplayName()
            val endpointsParam = srv.endpoints().joinToString(",")
            val authHeader = cfg.authorizationHeader()

            var connectedOnce = false
            for (base in candidateBases(cfg)) {
                if (!scope.isActive || reconnectRequested.get()) break
                val parsedBase = base.toHttpUrlOrNull() ?: continue
                val url = parsedBase.newBuilder()
                    .addPathSegments("api/v1/transfer/stream")
                    .addQueryParameter("nodeId", selfId)
                    .addQueryParameter("displayName", displayName)
                    .addQueryParameter("platform", "android")
                    .addQueryParameter("app", "EchoIME")
                    .addQueryParameter("directEndpoints", endpointsParam)
                    .addQueryParameter("directToken", srv.token)
                    .build()

                val rb = Request.Builder()
                    .url(url)
                    .header("Accept", "text/event-stream")
                authHeader?.let { rb.header("Authorization", it) }

                val call = sseHttpClient.newCall(rb.build())
                activeCall = call
                try {
                    call.execute().use { resp ->
                        if (resp.code == 200) {
                            connectedOnce = true
                            backoffMs = 2_000L
                            val bodyStream = resp.body?.byteStream() ?: return@use
                            BufferedReader(InputStreamReader(bodyStream, Charsets.UTF_8)).use { reader ->
                                var currentEvent = ""
                                while (scope.isActive && !reconnectRequested.get()) {
                                    val line = reader.readLine() ?: break
                                    when {
                                        line.startsWith("event:") -> currentEvent = line.removePrefix("event:").trim()
                                        line.startsWith("data:") -> {
                                            val data = line.removePrefix("data:").trim()
                                            handleSseEvent(ctx, base, authHeader, selfId, currentEvent, data)
                                        }
                                        line.isEmpty() -> currentEvent = ""
                                    }
                                }
                            }
                        } else if (resp.code in 401..405) {
                            Timber.d("Transfer hub stream returned HTTP ${resp.code}, backing off")
                            break
                        }
                    }
                } catch (e: Exception) {
                    if (!reconnectRequested.get()) {
                        Timber.d(e, "Transfer hub SSE disconnected")
                    }
                } finally {
                    if (activeCall === call) activeCall = null
                }
                if (connectedOnce) break
            }

            if (reconnectRequested.get()) continue
            delay(backoffMs)
            backoffMs = (backoffMs * 2).coerceAtMost(30_000L)
        }
    }

    private fun handleSseEvent(
        ctx: Context,
        baseUrl: String,
        authHeader: String?,
        selfId: String,
        eventName: String,
        data: String
    ) {
        when (eventName) {
            "peers" -> {
                val parsed = runCatching { json.decodeFromString<List<HubPeerInfo>>(data) }.getOrNull() ?: return
                val now = System.currentTimeMillis()
                val nodes = parsed
                    .filter { !it.nodeId.equals(selfId, ignoreCase = true) }
                    .map { it.toSyncNetworkNode(now) }
                EchoFileTransferEngine.updateLiveOnlineNodes(nodes)
            }
            "signal" -> {
                val sig = runCatching { json.decodeFromString<HubSignalPayload>(data) }.getOrNull() ?: return
                handleIncomingSignal(ctx, sig)
            }
            "relay_offer" -> {
                val offer = runCatching { json.decodeFromString<HubRelayOfferEvent>(data) }.getOrNull() ?: return
                scope.launch {
                    receiveRelayFile(ctx, baseUrl, authHeader, selfId, offer)
                }
            }
        }
    }

    private fun handleIncomingSignal(ctx: Context, sig: HubSignalPayload) {
        val now = System.currentTimeMillis()
        val senderName = sig.fromDisplayName.ifBlank { sig.fromNodeId }
        when (sig.kind) {
            "connect" -> {
                EchoTransferChatStore.setPeerState(
                    sig.fromNodeId,
                    PeerConnectionState(true, "relay", "", now)
                )
                val sysMsg = TransferChatMessage(
                    id = "sys_relay_${sig.fromNodeId}_$now",
                    peerNodeId = sig.fromNodeId,
                    senderNodeId = sig.fromNodeId,
                    senderName = senderName,
                    direction = "system",
                    kind = "system",
                    text = "$senderName 已通过服务端实时中转与本机建立连接",
                    transport = "relay",
                    status = "received",
                    timestampMs = now
                )
                if (EchoTransferChatStore.appendMessage(sysMsg, markUnread = false)) {
                    EchoTransferNotifier.notifyConnected(
                        context = ctx,
                        peerName = senderName,
                        transport = "relay",
                        peerNodeId = sig.fromNodeId
                    )
                }
            }
            "text" -> {
                val msgId = sig.id.ifBlank { "txt_relay_$now" }
                val msg = TransferChatMessage(
                    id = msgId,
                    peerNodeId = sig.fromNodeId,
                    senderNodeId = sig.fromNodeId,
                    senderName = senderName,
                    direction = "in",
                    kind = "text",
                    text = sig.text,
                    transport = "relay",
                    status = "received",
                    timestampMs = if (sig.timestampMs > 0L) sig.timestampMs else now
                )
                if (EchoTransferChatStore.appendMessage(msg, markUnread = true)) {
                    EchoTransferNotifier.notifyMessage(ctx, msg)
                }
            }
        }
    }

    private fun receiveRelayFile(
        ctx: Context,
        baseUrl: String,
        authHeader: String?,
        selfId: String,
        offer: HubRelayOfferEvent
    ) {
        if (offer.contentLength < 0L || offer.contentLength > EchoFileTransferEngine.MAX_TRANSFER_FILE_BYTES) return
        val meta = runCatching {
            val decoded = offer.metaB64.decodeBase64()?.toByteArray() ?: return@runCatching null
            json.decodeFromString<DirectFileMeta>(decoded.toString(Charsets.UTF_8))
        }.getOrNull() ?: return

        val parsedBase = baseUrl.toHttpUrlOrNull() ?: return
        val url = parsedBase.newBuilder()
            .addPathSegments("api/v1/transfer/relay/recv")
            .addPathSegment(offer.streamId)
            .build()
        val rb = Request.Builder()
            .url(url)
            .header("X-Echo-Node-Id", selfId)
            .get()
        authHeader?.let { rb.header("Authorization", it) }

        val recvDir = File(ctx.cacheDir, EchoFileTransferEngine.TRANSFER_CACHE_DIR).apply { mkdirs() }
        if (!EchoDirectTransferServer.prepareReceiveStorage(recvDir, offer.contentLength)) {
            Timber.w("Insufficient storage for relay file ${offer.streamId} (${offer.contentLength} bytes)")
            return
        }
        val safeName = EchoDirectTransferServer.sanitizeFileName(meta.fileName)
        var dest = File(recvDir, safeName)
        if (dest.exists()) {
            dest = File(recvDir, "${System.currentTimeMillis()}_$safeName")
        }
        val tmp = File(recvDir, "${dest.name}.part")

        var totalBytes = 0L
        val ok = runCatching {
            relayTransferClient.newCall(rb.build()).execute().use { resp ->
                if (!resp.isSuccessful) throw IOException("HTTP ${resp.code}")
                val body = resp.body ?: throw IOException("empty body")
                val respLen = body.contentLength()
                if (respLen > EchoFileTransferEngine.MAX_TRANSFER_FILE_BYTES) {
                    throw IOException("exceeded 256 MB limit")
                }
                if (respLen > offer.contentLength &&
                    !EchoDirectTransferServer.prepareReceiveStorage(recvDir, respLen)
                ) {
                    throw IOException("insufficient storage")
                }
                val input = body.byteStream()
                FileOutputStream(tmp).use { fos ->
                    val buf = ByteArray(64 * 1024)
                    var nextSpaceCheck = 4L * 1024 * 1024
                    while (true) {
                        val n = input.read(buf)
                        if (n <= 0) break
                        totalBytes += n
                        if (totalBytes > EchoFileTransferEngine.MAX_TRANSFER_FILE_BYTES) {
                            throw IOException("exceeded 256 MB limit")
                        }
                        if (totalBytes >= nextSpaceCheck) {
                            nextSpaceCheck = totalBytes + 4L * 1024 * 1024
                            if (recvDir.usableSpace < EchoDirectTransferServer.MIN_FREE_SPACE_BUFFER_BYTES) {
                                throw IOException("insufficient storage")
                            }
                        }
                        fos.write(buf, 0, n)
                    }
                }
            }
            if (!tmp.renameTo(dest)) {
                tmp.copyTo(dest, overwrite = true)
                tmp.delete()
            }
            true
        }.onFailure {
            tmp.delete()
            Timber.w(it, "Failed to receive relay file ${offer.streamId}")
        }.getOrDefault(false)

        if (!ok) return
        val isImg = meta.kind == "image" || EchoFileTransferEngine.isImageMimeOrName(meta.mimeType, safeName)
        val msg = TransferChatMessage(
            id = meta.id,
            peerNodeId = meta.fromNodeId,
            senderNodeId = meta.fromNodeId,
            senderName = meta.fromDisplayName.ifBlank { offer.fromDisplayName.ifBlank { meta.fromNodeId } },
            direction = "in",
            kind = if (isImg) "image" else "file",
            fileName = safeName,
            fileSize = totalBytes,
            mimeType = meta.mimeType.ifBlank { EchoFileTransferEngine.guessMimeType(safeName) },
            localPath = dest.absolutePath,
            transport = "relay",
            status = "received",
            timestampMs = if (meta.timestampMs > 0L) meta.timestampMs else System.currentTimeMillis()
        )
        if (EchoTransferChatStore.appendMessage(msg, markUnread = true)) {
            EchoTransferNotifier.notifyMessage(ctx, msg)
        }
    }
}
