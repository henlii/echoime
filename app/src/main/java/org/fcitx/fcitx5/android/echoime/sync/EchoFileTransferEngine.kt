/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Process
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.asRequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okio.ByteString.Companion.toByteString
import org.fcitx.fcitx5.android.BuildConfig
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.rime.RimeBootstrap
import timber.log.Timber
import java.io.File
import java.io.IOException
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import java.util.UUID

/**
 * EchoIME 跨设备文件传输与同步网络节点引擎：
 * - 剪贴板自动同步（SyncClipboard）仅处理不大于 10 MB 的单文件/图片；
 * - 大于 10 MB 或多文件不自动静默同步，而是发现同步网络内的设备节点（WebDAV _nodes/ 与既有 Rime 设备目录），
 *   由用户手动选择目标节点后，按节点收件箱（echoime-transfer/inbox/<nodeId>/）或公共中转（echoime-transfer/shared/）流式传输；
 * - 本地不建历史库，仅保留当前最新缓存文件，远端收件箱与节点列表按需实时读取。
 */
object EchoFileTransferEngine {

    const val SYNC_CLIPBOARD_MAX_BYTES = 10L * 1024 * 1024
    const val MAX_TRANSFER_FILE_BYTES = 256L * 1024 * 1024
    const val PEER_ONLINE_WINDOW_MS = 10L * 60 * 1000
    const val PEER_CONNECTION_TTL_MS = 30L * 60 * 1000
    const val SESSION_RELAY_TTL_MS = 60L * 60 * 1000
    const val WEBDAV_TRANSFER_DIR = "echoime-transfer"
    const val NODES_SUBDIR = "$WEBDAV_TRANSFER_DIR/_nodes"
    const val INBOX_ROOT_SUBDIR = "$WEBDAV_TRANSFER_DIR/inbox"
    const val SHARED_SUBDIR = "$WEBDAV_TRANSFER_DIR/shared"
    const val SESSIONS_ROOT_SUBDIR = "$WEBDAV_TRANSFER_DIR/sessions"
    const val SYNCCLIPBOARD_CACHE_DIR = "echoime_syncclipboard"
    const val TRANSFER_CACHE_DIR = "echoime_transfer"
    private const val STAGE_PREFIX = ".stage_"
    private const val MIN_FREE_SPACE_BUFFER_BYTES = 32L * 1024 * 1024
    private const val MAX_UTF8_FILENAME_BYTES = 180
    private const val SPACE_CHECK_INTERVAL_BYTES = 4L * 1024 * 1024
    private const val ANNOUNCE_THROTTLE_MS = 5 * 60 * 1000L
    private const val MAX_NODE_JSON_BYTES = 64L * 1024
    private const val MAX_DISCOVERED_NODE_FILES = 64

    enum class TransferChannel {
        SYNC_CLIPBOARD,
        WEBDAV
    }

    data class TransferSendResult(
        val channel: TransferChannel,
        val targetLabel: String,
        val uploadedNames: List<String>,
        val totalBytes: Long,
        val endpoint: String,
        val usedBackup: Boolean
    )

    private data class StagedFile(
        val file: File,
        val safeName: String,
        val mimeType: String,
        val isImage: Boolean,
        val size: Long
    )

    private val nodeJson = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    @Volatile
    private var lastAnnouncedAtMs: Long = 0L

    @Volatile
    private var directServer: EchoDirectTransferServer? = null
    private val directLock = Any()
    private val latestDiscoveredNodes = java.util.concurrent.ConcurrentHashMap<String, SyncNetworkNode>()
    private val nodesListeners = java.util.concurrent.CopyOnWriteArrayList<() -> Unit>()

    fun addNodesListener(listener: () -> Unit) {
        nodesListeners.addIfAbsent(listener)
    }

    fun removeNodesListener(listener: () -> Unit) {
        nodesListeners.remove(listener)
    }

    fun getCachedOnlineNodes(): List<SyncNetworkNode> {
        val selfId = resolveSelfNodeId()
        return latestDiscoveredNodes.values
            .filter { !it.nodeId.equals(selfId, ignoreCase = true) }
            .sortedBy { it.displayName.lowercase(Locale.ROOT) }
    }

    internal fun updateLiveOnlineNodes(nodes: List<SyncNetworkNode>) {
        val selfId = resolveSelfNodeId()
        val filtered = nodes.filter { !it.nodeId.equals(selfId, ignoreCase = true) }
        val onlineKeys = filtered.map { it.nodeId.lowercase(Locale.ROOT) }.toSet()
        latestDiscoveredNodes.clear()
        filtered.forEach { latestDiscoveredNodes[it.nodeId] = it }
        // 清理已下线对端的连接状态
        for (peerId in EchoTransferChatStore.allKnownPeerIds()) {
            if (peerId.lowercase(Locale.ROOT) !in onlineKeys && isPeerConnected(peerId)) {
                EchoTransferChatStore.setPeerState(
                    peerId,
                    PeerConnectionState(connected = false, transport = "offline", activeEndpoint = "", lastConnectedMs = 0L)
                )
            }
        }
        nodesListeners.forEach { runCatching { it() } }
    }

    fun ensureDirectServerStarted(context: Context): EchoDirectTransferServer {
        val appCtx = context.applicationContext
        EchoTransferChatStore.init(appCtx)
        synchronized(directLock) {
            directServer?.let { return it }
            val recvDir = File(appCtx.cacheDir, TRANSFER_CACHE_DIR)
            val srv = EchoDirectTransferServer(
                selfNodeIdProvider = { resolveSelfNodeId() },
                selfDisplayNameProvider = { getSelfDisplayName() },
                receiveDir = recvDir,
                onConnected = { payload ->
                    val now = System.currentTimeMillis()
                    EchoTransferChatStore.setPeerState(
                        payload.fromNodeId,
                        PeerConnectionState(
                            connected = true,
                            transport = "direct",
                            activeEndpoint = payload.fromEndpoints.firstOrNull { isSafeDirectEndpointUrl(it) }.orEmpty(),
                            lastConnectedMs = now
                        )
                    )
                    EchoTransferChatStore.appendMessage(
                        TransferChatMessage(
                            id = "sys_conn_${payload.fromNodeId}_$now",
                            peerNodeId = payload.fromNodeId,
                            senderNodeId = payload.fromNodeId,
                            senderName = payload.fromDisplayName,
                            direction = "system",
                            kind = "system",
                            text = "${payload.fromDisplayName} 已建立直连，可开始互传",
                            transport = "direct",
                            status = "received",
                            timestampMs = now
                        ),
                        markUnread = false
                    )
                    EchoTransferNotifier.notifyConnected(
                        context = appCtx,
                        peerName = payload.fromDisplayName,
                        transport = "direct",
                        peerNodeId = payload.fromNodeId
                    )
                },
                onMessage = { msg ->
                    EchoTransferChatStore.appendMessage(msg, markUnread = true)
                    EchoTransferNotifier.notifyMessage(appCtx, msg)
                },
                knownPeerIdsProvider = {
                    val known = HashSet<String>()
                    known.addAll(latestDiscoveredNodes.keys)
                    known.addAll(EchoTransferChatStore.allKnownPeerIds())
                    known
                }
            )
            runCatching { srv.start() }
                .onFailure { Timber.w(it, "Failed to start Android direct transfer server") }
            directServer = srv
            return srv
        }
    }

    /**
     * 校验对端直连地址：仅允许 http:// 且主机必须为 RFC1918 或 CGNAT (100.64.0.0/10) 私网 IPv4，
     * 防止恶意对端诱导本机携带直连令牌访问公网或本机敏感端口。
     */
    internal fun isSafeDirectEndpointUrl(rawUrl: String): Boolean {
        val parsed = rawUrl.trim().toHttpUrlOrNull() ?: return false
        if (parsed.scheme != "http") return false
        if (parsed.username.isNotEmpty() || parsed.password.isNotEmpty()) return false
        if (parsed.port !in 1..65535) return false
        val parts = parsed.host.split('.')
        if (parts.size != 4) return false
        val octets = IntArray(4)
        for (i in 0 until 4) {
            val s = parts[i]
            if (s.isEmpty() || (s.length > 1 && s.startsWith("0"))) return false
            val v = s.toIntOrNull() ?: return false
            if (v !in 0..255) return false
            octets[i] = v
        }
        val o0 = octets[0]
        val o1 = octets[1]
        return o0 == 10 ||
            (o0 == 172 && o1 in 16..31) ||
            (o0 == 192 && o1 == 168) ||
            (o0 == 100 && o1 in 64..127)
    }

    private fun directHttpClient(readTimeoutSec: Long = 10L): okhttp3.OkHttpClient =
        EchoHttpClients.shared.newBuilder()
            .proxy(java.net.Proxy.NO_PROXY)
            .followRedirects(false)
            .followSslRedirects(false)
            .connectTimeout(1500L, java.util.concurrent.TimeUnit.MILLISECONDS)
            .readTimeout(readTimeoutSec, java.util.concurrent.TimeUnit.SECONDS)
            .writeTimeout(readTimeoutSec, java.util.concurrent.TimeUnit.SECONDS)
            .build()

    private fun webDavRelayUploadClient(): okhttp3.OkHttpClient =
        EchoHttpClients.transfer.newBuilder()
            .readTimeout(180L, java.util.concurrent.TimeUnit.SECONDS)
            .writeTimeout(180L, java.util.concurrent.TimeUnit.SECONDS)
            .build()

    fun sessionPairKey(a: String, b: String): String = if (a <= b) "${a}__${b}" else "${b}__${a}"

    fun isNodeOnline(node: SyncNetworkNode, nowMs: Long = System.currentTimeMillis()): Boolean =
        node.lastSeenMs > 0L && (nowMs - node.lastSeenMs) in 0L..PEER_ONLINE_WINDOW_MS

    fun isPeerConnected(peerNodeId: String, nowMs: Long = System.currentTimeMillis()): Boolean {
        val st = EchoTransferChatStore.getPeerState(peerNodeId)
        return st.connected && (nowMs - st.lastConnectedMs) in 0L..PEER_CONNECTION_TTL_MS
    }

    internal fun extractRelayTimestampMs(fileName: String): Long? {
        val rest = when {
            fileName.startsWith("msg_") -> fileName.removePrefix("msg_")
            fileName.startsWith("f_") -> fileName.removePrefix("f_")
            else -> return null
        }
        val tsPart = rest.substringBefore('_')
        if (tsPart.length < 10) return null
        return tsPart.toLongOrNull()
    }

    suspend fun connectToPeer(context: Context, peer: SyncNetworkNode): PeerConnectionState =
        withContext(Dispatchers.IO) {
            EchoTransferHubClient.ensureStarted(context)
            val srv = ensureDirectServerStarted(context)
            val now = System.currentTimeMillis()
            val hubCfg = currentTransferHubConfig()
            val selfId = resolveSelfNodeId()
            val refreshedList = if (hubCfg.isConfigured()) {
                EchoTransferHubClient.fetchOnlinePeers(hubCfg, selfId).getOrNull()
            } else {
                null
            }
            if (refreshedList != null) {
                updateLiveOnlineNodes(refreshedList)
            }
            val refreshedPeer = refreshedList
                ?.firstOrNull { it.nodeId.equals(peer.nodeId, ignoreCase = true) }
                ?: latestDiscoveredNodes.values.firstOrNull { it.nodeId.equals(peer.nodeId, ignoreCase = true) }

            if (refreshedPeer == null) {
                val offline = PeerConnectionState(
                    connected = false,
                    transport = "none",
                    activeEndpoint = "",
                    lastConnectedMs = 0L
                )
                EchoTransferChatStore.setPeerState(peer.nodeId, offline)
                return@withContext offline
            }

            if (refreshedPeer.directToken.isNotBlank() && refreshedPeer.directEndpoints.isNotEmpty()) {
                val payload = DirectConnectPayload(
                    fromNodeId = selfId,
                    fromDisplayName = getSelfDisplayName(),
                    fromPlatform = "android",
                    fromEndpoints = srv.endpoints(),
                    fromToken = srv.token
                )
                val bodyBytes = nodeJson.encodeToString(payload).toByteArray(Charsets.UTF_8)
                val jsonMt = "application/json; charset=utf-8".toMediaType()
                val client = directHttpClient(4L)
                for (ep in refreshedPeer.directEndpoints) {
                    if (!isSafeDirectEndpointUrl(ep)) continue
                    val base = ep.trimEnd('/')
                    val req = okhttp3.Request.Builder()
                        .url("$base/echoime/v1/connect")
                        .header("Authorization", "Bearer ${refreshedPeer.directToken}")
                        .post(bodyBytes.toRequestBody(jsonMt))
                        .build()
                    val ok = runCatching {
                        client.newCall(req).execute().use { it.isSuccessful }
                    }.getOrDefault(false)
                    if (ok) {
                        val st = PeerConnectionState(
                            connected = true,
                            transport = "direct",
                            activeEndpoint = base,
                            lastConnectedMs = now
                        )
                        EchoTransferChatStore.setPeerState(refreshedPeer.nodeId, st)
                        EchoTransferChatStore.appendMessage(
                            TransferChatMessage(
                                id = "sys_out_${refreshedPeer.nodeId}_$now",
                                peerNodeId = refreshedPeer.nodeId,
                                senderNodeId = selfId,
                                senderName = getSelfDisplayName(),
                                direction = "system",
                                kind = "system",
                                text = "已与 ${refreshedPeer.displayName} 建立直连",
                                transport = "direct",
                                status = "sent",
                                timestampMs = now
                            ),
                            markUnread = false
                        )
                        return@withContext st
                    }
                }
            }

            // 直连不可达：通过自建同步服务端实时信令建立中转连接（0 落盘、对端离线直接拒绝）
            if (hubCfg.isConfigured()) {
                val selfName = getSelfDisplayName()
                val sigRes = EchoTransferHubClient.sendSignal(
                    hubCfg,
                    HubSignalPayload(
                        fromNodeId = selfId,
                        fromDisplayName = selfName,
                        fromPlatform = "android",
                        fromEndpoints = srv.endpoints(),
                        fromToken = srv.token,
                        toNodeId = refreshedPeer.nodeId,
                        kind = "connect",
                        id = "hello_$now",
                        timestampMs = now
                    )
                )
                if (sigRes.isSuccess) {
                    val relaySt = PeerConnectionState(
                        connected = true,
                        transport = "relay",
                        activeEndpoint = "",
                        lastConnectedMs = now
                    )
                    EchoTransferChatStore.setPeerState(refreshedPeer.nodeId, relaySt)
                    EchoTransferChatStore.appendMessage(
                        TransferChatMessage(
                            id = "sys_relay_${refreshedPeer.nodeId}_$now",
                            peerNodeId = refreshedPeer.nodeId,
                            senderNodeId = selfId,
                            senderName = selfName,
                            direction = "system",
                            kind = "system",
                            text = "直连不可达，已通过服务端实时中转与 ${refreshedPeer.displayName} 建立连接",
                            transport = "relay",
                            status = "sent",
                            timestampMs = now
                        ),
                        markUnread = false
                    )
                    return@withContext relaySt
                }
            }

            val offline = PeerConnectionState(
                connected = false,
                transport = "none",
                activeEndpoint = "",
                lastConnectedMs = 0L
            )
            EchoTransferChatStore.setPeerState(refreshedPeer.nodeId, offline)
            offline
        }

    suspend fun sendTextToPeer(context: Context, peer: SyncNetworkNode, rawText: String): Result<String> =
        withContext(Dispatchers.IO) {
            val effectivePeer = latestDiscoveredNodes[peer.nodeId] ?: peer
            val text = rawText.trim()
            if (text.isEmpty()) return@withContext Result.failure(IllegalArgumentException("消息不能为空"))
            if (!isPeerConnected(effectivePeer.nodeId)) {
                return@withContext Result.failure(IllegalStateException("请先与目标设备建立连接后再发送"))
            }
            ensureDirectServerStarted(context)
            val now = System.currentTimeMillis()
            val selfId = resolveSelfNodeId()
            val selfName = getSelfDisplayName()
            val msgId = "txt_$now"
            val msg = TransferChatMessage(
                id = msgId,
                peerNodeId = effectivePeer.nodeId,
                senderNodeId = selfId,
                senderName = selfName,
                direction = "out",
                kind = "text",
                text = text,
                transport = "direct",
                status = "sending",
                timestampMs = now
            )
            EchoTransferChatStore.appendMessage(msg, markUnread = false)

            val candidates = LinkedHashSet<String>().apply {
                val active = EchoTransferChatStore.getPeerState(effectivePeer.nodeId).activeEndpoint
                if (active.isNotBlank()) add(active)
                effectivePeer.directEndpoints.forEach { if (it.isNotBlank()) add(it) }
            }
            var directOk = false
            if (candidates.isNotEmpty() && effectivePeer.directToken.isNotBlank()) {
                val body = nodeJson.encodeToString(msg).toByteArray(Charsets.UTF_8)
                val jsonMt = "application/json; charset=utf-8".toMediaType()
                val client = directHttpClient(10L)
                for (ep in candidates) {
                    if (!isSafeDirectEndpointUrl(ep)) continue
                    val base = ep.trimEnd('/')
                    val req = okhttp3.Request.Builder()
                        .url("$base/echoime/v1/message")
                        .header("Authorization", "Bearer ${effectivePeer.directToken}")
                        .post(body.toRequestBody(jsonMt))
                        .build()
                    if (runCatching { client.newCall(req).execute().use { it.isSuccessful } }.getOrDefault(false)) {
                        directOk = true
                        EchoTransferChatStore.setPeerState(
                            effectivePeer.nodeId,
                            PeerConnectionState(true, "direct", base, now)
                        )
                        break
                    }
                }
            }
            if (directOk) {
                EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "sent", "direct")
                return@withContext Result.success("direct")
            }

            // 自动降级服务端实时中转（0 落盘）
            val hubCfg = currentTransferHubConfig()
            if (!hubCfg.isConfigured()) {
                EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "failed", null)
                return@withContext Result.failure(IllegalStateException("直连不可达且未配置同步服务端"))
            }
            val sigRes = EchoTransferHubClient.sendSignal(
                hubCfg,
                HubSignalPayload(
                    fromNodeId = selfId,
                    fromDisplayName = selfName,
                    fromPlatform = "android",
                    toNodeId = effectivePeer.nodeId,
                    kind = "text",
                    id = msgId,
                    text = text,
                    timestampMs = now
                )
            )
            sigRes.fold(
                onSuccess = {
                    EchoTransferChatStore.setPeerState(
                        effectivePeer.nodeId,
                        PeerConnectionState(true, "relay", "", now)
                    )
                    EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "sent", "relay")
                    Result.success("relay")
                },
                onFailure = { err ->
                    EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "failed", null)
                    Result.failure(err)
                }
            )
        }

    suspend fun sendUrisToPeerChat(context: Context, peer: SyncNetworkNode, uris: List<Uri>): Result<Int> =
        withContext(Dispatchers.IO) {
            if (uris.isEmpty()) return@withContext Result.success(0)
            val effectivePeer = latestDiscoveredNodes[peer.nodeId] ?: peer
            if (!isPeerConnected(effectivePeer.nodeId)) {
                return@withContext Result.failure(IllegalStateException("请先与目标设备建立连接后再发送"))
            }
            ensureDirectServerStarted(context)
            val selfId = resolveSelfNodeId()
            val selfName = getSelfDisplayName()
            var okCount = 0
            var lastError: Throwable? = null
            val outDir = File(context.applicationContext.cacheDir, "echoime_transfer_out").apply { mkdirs() }
            val usedNames = mutableSetOf<String>()

            for ((idx, uri) in uris.withIndex()) {
                val stagedRes = runCatching {
                    stageUriToTempFile(context, outDir, uri, idx, usedNames, maxBytes = MAX_TRANSFER_FILE_BYTES)
                }
                val staged = stagedRes.getOrElse { err ->
                    Timber.w(err, "sendUrisToPeerChat stageUriToTempFile failed for uri=$uri")
                    lastError = err
                    continue
                }
                val now = System.currentTimeMillis()
                val msgId = "f_${now}_$idx"
                val namedDest = File(outDir, "${now}_${idx}_${staged.safeName}")
                val finalLocalFile = if (staged.file.renameTo(namedDest)) namedDest else staged.file
                val kind = if (staged.isImage) "image" else "file"
                val msg = TransferChatMessage(
                    id = msgId,
                    peerNodeId = effectivePeer.nodeId,
                    senderNodeId = selfId,
                    senderName = selfName,
                    direction = "out",
                    kind = kind,
                    fileName = staged.safeName,
                    fileSize = staged.size,
                    mimeType = staged.mimeType,
                    localPath = finalLocalFile.absolutePath,
                    transport = "direct",
                    status = "sending",
                    timestampMs = now
                )
                EchoTransferChatStore.appendMessage(msg, markUnread = false)

                val candidates = LinkedHashSet<String>().apply {
                    val active = EchoTransferChatStore.getPeerState(effectivePeer.nodeId).activeEndpoint
                    if (active.isNotBlank()) add(active)
                    effectivePeer.directEndpoints.forEach { if (it.isNotBlank()) add(it) }
                }
                var directOk = false
                if (candidates.isNotEmpty() && effectivePeer.directToken.isNotBlank()) {
                    val meta = DirectFileMeta(
                        id = msgId,
                        fromNodeId = selfId,
                        fromDisplayName = selfName,
                        kind = kind,
                        fileName = staged.safeName,
                        mimeType = staged.mimeType,
                        timestampMs = now
                    )
                    val metaB64 = nodeJson.encodeToString(meta).toByteArray(Charsets.UTF_8).toByteString().base64()
                    val binMt = "application/octet-stream".toMediaType()
                    val client = directHttpClient(180L)
                    for (ep in candidates) {
                        if (!isSafeDirectEndpointUrl(ep)) continue
                        val base = ep.trimEnd('/')
                        val req = okhttp3.Request.Builder()
                            .url("$base/echoime/v1/file")
                            .header("Authorization", "Bearer ${effectivePeer.directToken}")
                            .header("X-Echo-Meta", metaB64)
                            .post(finalLocalFile.asRequestBody(binMt))
                            .build()
                        val directRes = runCatching {
                            client.newCall(req).execute().use { resp ->
                                if (!resp.isSuccessful) {
                                    throw IOException("直连上传返回 HTTP ${resp.code}")
                                }
                                true
                            }
                        }
                        if (directRes.getOrDefault(false)) {
                            directOk = true
                            EchoTransferChatStore.setPeerState(
                                effectivePeer.nodeId,
                                PeerConnectionState(true, "direct", base, now)
                            )
                            break
                        } else {
                            lastError = directRes.exceptionOrNull()
                        }
                    }
                }

                if (directOk) {
                    EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "sent", "direct")
                    okCount++
                } else {
                    val hubCfg = currentTransferHubConfig()
                    if (hubCfg.isConfigured()) {
                        val meta = DirectFileMeta(
                            id = msgId,
                            fromNodeId = selfId,
                            fromDisplayName = selfName,
                            kind = kind,
                            fileName = staged.safeName,
                            mimeType = staged.mimeType,
                            timestampMs = now
                        )
                        val relayRes = EchoTransferHubClient.sendFileRelay(
                            config = hubCfg,
                            fromNodeId = selfId,
                            toNodeId = effectivePeer.nodeId,
                            localFile = finalLocalFile,
                            meta = meta
                        )
                        if (relayRes.isSuccess) {
                            EchoTransferChatStore.setPeerState(
                                effectivePeer.nodeId,
                                PeerConnectionState(true, "relay", "", now)
                            )
                            EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "sent", "relay")
                            okCount++
                        } else {
                            val err = relayRes.exceptionOrNull()
                            Timber.w(err, "sendUrisToPeerChat live relay failed for ${staged.safeName}")
                            if (err != null) lastError = err
                            EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "failed", null)
                        }
                    } else {
                        if (lastError == null) {
                            lastError = IllegalStateException("直连不可达且未配置同步服务端")
                        }
                        EchoTransferChatStore.updateMessageStatus(effectivePeer.nodeId, msgId, "failed", null)
                    }
                }
            }
            if (okCount == 0) {
                Result.failure(lastError ?: IllegalStateException("文件发送失败"))
            } else {
                Result.success(okCount)
            }
        }

    suspend fun pollSessionMessages(context: Context): Int = withContext(Dispatchers.IO) {
        val davCfg = currentWebDavConfig()
        if (!davCfg.isConfigured()) return@withContext 0
        val appCtx = context.applicationContext
        EchoTransferChatStore.init(appCtx)
        val selfId = resolveSelfNodeId()
        val client = WebDavClient(davCfg, EchoHttpClients.shared)
        val root = client.propfind(SESSIONS_ROOT_SUBDIR, depth = "1").getOrNull() ?: return@withContext 0
        if (root.httpCode == 404) return@withContext 0

        val recvDir = File(appCtx.cacheDir, TRANSFER_CACHE_DIR).apply { if (!exists()) mkdirs() }
        val now = System.currentTimeMillis()
        var count = 0
        for (dir in root.entries.filter { it.isDirectory }) {
            val parts = dir.name.split("__")
            if (parts.size != 2 || (parts[0] != selfId && parts[1] != selfId)) continue
            val sessDir = "$SESSIONS_ROOT_SUBDIR/${dir.name}"
            val listing = client.propfind(sessDir, depth = "1").getOrNull() ?: continue
            for (entry in listing.entries.filter { !it.isDirectory && it.name.startsWith("msg_") && it.name.endsWith(".json") }) {
                val remoteJson = "$sessDir/${entry.name}"
                val bytes = client.getBytes(remoteJson, MAX_NODE_JSON_BYTES).getOrNull() ?: continue
                val parsed = runCatching {
                    nodeJson.decodeFromString<TransferChatMessage>(bytes.toString(Charsets.UTF_8))
                }.getOrNull()
                if (parsed == null) {
                    val ts = extractRelayTimestampMs(entry.name) ?: 0L
                    if (ts > 0L && now - ts > SESSION_RELAY_TTL_MS) {
                        runCatching { client.delete(remoteJson) }
                    }
                    continue
                }
                val ts = extractRelayTimestampMs(entry.name) ?: parsed.timestampMs
                if (ts > 0L && now - ts > SESSION_RELAY_TTL_MS) {
                    if (isSafeSessionRemotePath(parsed.remotePath)) {
                        runCatching { client.delete(parsed.remotePath) }
                    }
                    runCatching { client.delete(remoteJson) }
                    continue
                }
                if (parsed.senderNodeId == selfId || EchoTransferChatStore.isWebDavConsumed(parsed.id)) continue

                if (parsed.kind == "connect_hello") {
                    EchoTransferChatStore.setPeerState(
                        parsed.senderNodeId,
                        PeerConnectionState(true, "webdav", "", now)
                    )
                    val sysMsg = parsed.copy(
                        peerNodeId = parsed.senderNodeId,
                        direction = "system",
                        kind = "system",
                        text = "${parsed.senderName} 已通过中转与本机建立连接",
                        transport = "webdav",
                        status = "received"
                    )
                    EchoTransferChatStore.markWebDavConsumed(sysMsg.id)
                    if (EchoTransferChatStore.appendMessage(sysMsg, markUnread = false)) {
                        EchoTransferNotifier.notifyConnected(
                            context = appCtx,
                            peerName = parsed.senderName,
                            transport = "webdav",
                            peerNodeId = parsed.senderNodeId
                        )
                        count++
                    }
                    runCatching { client.delete(remoteJson) }
                    continue
                }

                var localPath = ""
                if (isSafeSessionRemotePath(parsed.remotePath) && parsed.fileSize <= MAX_TRANSFER_FILE_BYTES) {
                    val safeName = EchoDirectTransferServer.sanitizeFileName(parsed.fileName)
                    val dest = File(recvDir, "${System.currentTimeMillis()}_$safeName")
                    if (client.getFile(parsed.remotePath, dest).isSuccess) {
                        if (dest.length() <= MAX_TRANSFER_FILE_BYTES) {
                            localPath = dest.absolutePath
                        } else {
                            dest.delete()
                        }
                        runCatching { client.delete(parsed.remotePath) }
                    }
                }
                val finalMsg = parsed.copy(
                    peerNodeId = parsed.senderNodeId,
                    direction = "in",
                    transport = "webdav",
                    status = "received",
                    localPath = localPath
                )
                EchoTransferChatStore.markWebDavConsumed(finalMsg.id)
                if (EchoTransferChatStore.appendMessage(finalMsg, markUnread = true)) {
                    EchoTransferNotifier.notifyMessage(appCtx, finalMsg)
                    count++
                }
                runCatching { client.delete(remoteJson) }
            }
            // 清理超过 1 小时的孤儿中转附件
            val filesDir = "$sessDir/files"
            val filesListing = client.propfind(filesDir, depth = "1").getOrNull()
            if (filesListing != null) {
                for (f in filesListing.entries.filter { !it.isDirectory }) {
                    val ts = extractRelayTimestampMs(f.name) ?: continue
                    if (now - ts > SESSION_RELAY_TTL_MS) {
                        val rpath = "$filesDir/${f.name}"
                        if (isSafeSessionRemotePath(rpath)) {
                            runCatching { client.delete(rpath) }
                        }
                    }
                }
            }
        }
        count
    }

    private fun isSafeSessionRemotePath(path: String): Boolean {
        if (path.isBlank() || path.contains('\\') || path.contains('\u0000')) return false
        if (!path.startsWith("$SESSIONS_ROOT_SUBDIR/")) return false
        val segments = path.split('/')
        return segments.all { seg -> seg.isNotEmpty() && seg != "." && seg != ".." }
    }

    private val echoPrefs get() = AppPrefs.getInstance().echoSync

    fun isSyncClipboardConfigured(): Boolean = currentSyncClipboardConfig().isConfigured()

    fun isWebDavConfigured(): Boolean = currentWebDavConfig().isConfigured()

    fun isTransferHubConfigured(): Boolean = currentTransferHubConfig().isConfigured()

    internal fun currentTransferHubConfig(): EndpointConfig {
        val unified = EchoSyncEndpoints.resolveUnifiedConfig(echoPrefs)
        if (unified.isConfigured()) return unified
        val dav = EchoSyncEndpoints.resolveWebDavConfig(echoPrefs)
        if (dav.isConfigured()) return dav
        return EchoSyncEndpoints.resolveClipboardConfig(echoPrefs)
    }

    fun resolveSelfNodeId(): String {
        val extDataDir = RimeBootstrap.resolveExtDataDir()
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
        runCatching { RimeBootstrap.updateInstallationId(chosen, extDataDir) }
        echoPrefs.rimeDeviceId.setValue(chosen)
        return chosen
    }

    fun getSelfDisplayName(): String {
        val custom = echoPrefs.transferNodeName.getValue().trim()
        if (custom.isNotEmpty()) return custom
        return defaultDeviceDisplayName()
    }

    fun setSelfDisplayName(rawName: String) {
        val cleaned = rawName.trim().replace(Regex("[\\r\\n\\t]"), " ").take(48).trim()
        echoPrefs.transferNodeName.setValue(cleaned)
    }

    private fun defaultDeviceDisplayName(): String {
        val model = runCatching { Build.MODEL?.trim().orEmpty() }.getOrDefault("")
        return model.ifEmpty { "Android 设备" }
    }

    fun isValidNodeId(id: String): Boolean = RimeBootstrap.isValidInstallationId(id)

    /**
     * 校验外部传入的分享 URI：
     * 1. 仅接受 content:// 协议，禁止 file:// 等本地路径，防范第三方应用诱导外泄 EchoIME 私有目录；
     * 2. 剥离 Android userId@ 前缀后校验真实 authority 与 Provider UID，防范 0@selfPkg 绕过。
     */
    fun isSafeExternalShareUri(context: Context, uri: Uri): Boolean {
        if (!ContentResolver.SCHEME_CONTENT.equals(uri.scheme, ignoreCase = true)) {
            return false
        }
        val rawAuthority = uri.authority ?: return false
        if (rawAuthority.isBlank() || rawAuthority.any { it.isWhitespace() || it.code < 0x20 }) {
            return false
        }
        val cleanAuthority = extractNormalizedAuthority(rawAuthority) ?: return false
        val selfPkg = context.packageName
        if (isSelfPackageAuthority(cleanAuthority, selfPkg)) {
            return false
        }
        val uriHost = uri.host?.trim()?.takeIf { it.isNotEmpty() }
        if (uriHost != null && isSelfPackageAuthority(uriHost, selfPkg)) {
            return false
        }
        val providerInfo = runCatching {
            context.packageManager.resolveContentProvider(cleanAuthority, 0)
        }.getOrNull()
        if (providerInfo != null) {
            if (providerInfo.packageName == selfPkg) return false
            if (providerInfo.applicationInfo?.uid == Process.myUid()) return false
        }
        return true
    }

    internal fun extractNormalizedAuthority(rawAuthority: String): String? {
        if (rawAuthority.isBlank() || rawAuthority.any { it.isWhitespace() || it.code < 0x20 }) {
            return null
        }
        val cleaned = rawAuthority.substringAfterLast('@').substringBefore(':').trim()
        return cleaned.takeIf { it.isNotEmpty() }
    }

    internal fun isSelfPackageAuthority(authority: String, selfPkg: String): Boolean {
        val cleaned = extractNormalizedAuthority(authority) ?: return true
        return cleaned.equals(selfPkg, ignoreCase = true) ||
            cleaned.startsWith("$selfPkg.", ignoreCase = true)
    }

    /**
     * 判定发送前是否满足 10 MB 自动走剪贴板条件，否则一律要求用户手动选择同步网络节点。
     */
    internal fun chooseSendPreparation(
        fileCount: Int,
        singleKnownSize: Long,
        syncClipboardConfigured: Boolean
    ): SendPreparation {
        if (fileCount == 1 &&
            syncClipboardConfigured &&
            singleKnownSize in 0L..SYNC_CLIPBOARD_MAX_BYTES
        ) {
            return SendPreparation.AutoSyncClipboard
        }
        val totalKnown = if (fileCount == 1 && singleKnownSize >= 0L) singleKnownSize else -1L
        return SendPreparation.RequireNodePicker(
            fileCount = fileCount,
            knownTotalBytes = totalKnown,
            hasUnknownSize = totalKnown < 0L
        )
    }

    fun inspectSendMode(context: Context, uris: List<Uri>): SendPreparation {
        if (uris.isEmpty()) {
            return SendPreparation.RequireNodePicker(0, 0L, false)
        }
        var totalKnown = 0L
        var hasUnknown = false
        for (uri in uris) {
            val size = queryUriSize(context, uri)
            if (size >= 0L) {
                totalKnown += size
            } else {
                hasUnknown = true
            }
        }
        if (uris.size == 1 && !hasUnknown) {
            return chooseSendPreparation(
                fileCount = 1,
                singleKnownSize = totalKnown,
                syncClipboardConfigured = isSyncClipboardConfigured()
            )
        }
        return SendPreparation.RequireNodePicker(
            fileCount = uris.size,
            knownTotalBytes = if (hasUnknown) -1L else totalKnown,
            hasUnknownSize = hasUnknown
        )
    }

    private fun queryUriSize(context: Context, uri: Uri): Long {
        if (!isSafeExternalShareUri(context, uri)) return -1L
        return runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.SIZE),
                null,
                null,
                null
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (idx >= 0 && !cursor.isNull(idx)) cursor.getLong(idx) else -1L
                } else {
                    -1L
                }
            } ?: -1L
        }.getOrDefault(-1L)
    }

    /**
     * 向同步网络（WebDAV echoime-transfer/_nodes/<selfId>.json）上报本机在线节点信息并预建收件箱目录。
     */
    suspend fun announceSelfNode(force: Boolean = false): Result<SyncNetworkNode> = withContext(Dispatchers.IO) {
        val webDavConfig = currentWebDavConfig()
        if (!webDavConfig.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("尚未配置 WebDAV 服务器"))
        }
        val client = WebDavClient(webDavConfig, EchoHttpClients.shared)
        announceSelfNodeInternal(client, force)
    }

    private fun announceSelfNodeInternal(client: WebDavClient, force: Boolean): Result<SyncNetworkNode> {
        val now = System.currentTimeMillis()
        val selfId = resolveSelfNodeId()
        val srv = directServer
        val node = SyncNetworkNode(
            nodeId = selfId,
            displayName = getSelfDisplayName(),
            platform = "android",
            app = "EchoIME",
            lastSeenMs = now,
            discoveredFromRime = false,
            directEndpoints = srv?.endpoints().orEmpty(),
            directToken = srv?.token.orEmpty(),
            protocolVersion = 2
        )
        if (!force && (now - lastAnnouncedAtMs) < ANNOUNCE_THROTTLE_MS) {
            return Result.success(node)
        }
        return runCatching {
            ensureWebDavDirChain(client, listOf(WEBDAV_TRANSFER_DIR, NODES_SUBDIR, INBOX_ROOT_SUBDIR, "$INBOX_ROOT_SUBDIR/$selfId"))
            val bytes = nodeJson.encodeToString(node).toByteArray(Charsets.UTF_8)
            putBytesWithMkcolRetry(client, NODES_SUBDIR, "$selfId.json", bytes)
            lastAnnouncedAtMs = now
            node
        }.onFailure {
            Timber.d(it, "announceSelfNode skipped/failed")
        }
    }

    /**
     * 从自建同步服务端获取当前真实在线的其他设备（严格排除本机，不再混入 Rime 目录或离线僵尸节点）。
     */
    suspend fun discoverNodes(forceAnnounce: Boolean = false): Result<List<SyncNetworkNode>> =
        withContext(Dispatchers.IO) {
            val hubCfg = currentTransferHubConfig()
            if (!hubCfg.isConfigured()) {
                return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置同步服务端"))
            }
            if (forceAnnounce) {
                EchoTransferHubClient.notifySelfInfoChanged()
            }
            val selfId = resolveSelfNodeId()
            EchoTransferHubClient.fetchOnlinePeers(hubCfg, selfId).onSuccess { list ->
                updateLiveOnlineNodes(list)
            }
        }

    private fun sanitizeDiscoveredNode(raw: SyncNetworkNode): SyncNetworkNode {
        val cleanName = sanitizeUiField(raw.displayName, 48).ifEmpty { raw.nodeId }
        val cleanPlatform = sanitizeUiField(raw.platform, 24).ifEmpty { "unknown" }
        val cleanApp = sanitizeUiField(raw.app, 32).ifEmpty { "EchoIME" }
        val boundedTime = raw.lastSeenMs.coerceIn(0L, System.currentTimeMillis() + 5 * 60 * 1000L)
        return raw.copy(
            displayName = cleanName,
            platform = cleanPlatform,
            app = cleanApp,
            lastSeenMs = boundedTime,
            discoveredFromRime = false
        )
    }

    private fun sanitizeUiField(raw: String, maxLen: Int): String {
        return raw.replace(Regex("[\\u0000-\\u001F\\r\\n\\t]"), " ")
            .replace(Regex("\\s+"), " ")
            .trim()
            .take(maxLen)
    }

    internal fun mergeDiscoveredNodes(
        selfId: String,
        registeredNodes: List<SyncNetworkNode>,
        rimeRootEntries: List<WebDavEntry>
    ): List<SyncNetworkNode> {
        val byId = linkedMapOf<String, SyncNetworkNode>()
        for (node in registeredNodes) {
            if (isValidNodeId(node.nodeId) && node.nodeId != selfId) {
                val existing = byId[node.nodeId]
                if (existing == null || node.lastSeenMs >= existing.lastSeenMs) {
                    byId[node.nodeId] = node
                }
            }
        }
        for (entry in rimeRootEntries) {
            if (!RimeWebDavSyncEngine.isSyncableOtherDeviceDir(entry, selfId)) continue
            if (byId.containsKey(entry.name)) continue
            byId[entry.name] = SyncNetworkNode(
                nodeId = entry.name,
                displayName = entry.name,
                platform = "sync-device",
                app = "Rime Sync",
                lastSeenMs = parseHttpDateMillis(entry.lastModified),
                discoveredFromRime = true
            )
        }
        return byId.values.sortedWith(
            compareByDescending<SyncNetworkNode> { it.lastSeenMs }
                .thenBy { it.displayName.lowercase(Locale.ROOT) }
        )
    }

    suspend fun sendPlainText(text: String): Result<SyncClipboardClient.PushResult> = withContext(Dispatchers.IO) {
        val scConfig = currentSyncClipboardConfig()
        if (!scConfig.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 SyncClipboard 服务器"))
        }
        val bytes = text.toByteArray(Charsets.UTF_8)
        if (bytes.size.toLong() > SYNC_CLIPBOARD_MAX_BYTES) {
            return@withContext Result.failure(IllegalStateException("文本超过 10 MB 剪贴板同步上限"))
        }
        val textHash = SyncClipboardHash.hashText(text)
        SyncClipboardCoordinator.beginManualPush(textHash)
        return@withContext try {
            val client = SyncClipboardClient(scConfig, EchoHttpClients.clipboard)
            client.pushText(text).onSuccess { res ->
                SyncClipboardCoordinator.notifyLocalTextPushed(res.hash, res.etag)
            }
        } finally {
            SyncClipboardCoordinator.endManualPush(textHash)
        }
    }

    /**
     * 向用户明确选定的目标（SyncClipboard / 指定设备节点收件箱 / 公共中转目录）发送文件。
     */
    suspend fun sendUrisToTarget(
        context: Context,
        uris: List<Uri>,
        target: TransferTarget
    ): Result<TransferSendResult> = withContext(Dispatchers.IO) {
        if (uris.isEmpty()) {
            return@withContext Result.failure(IllegalArgumentException("未选择任何文件"))
        }
        try {
            val transferDir = ensureTransferCacheDir(context)
            when (target) {
                TransferTarget.SyncClipboard -> {
                    val scConfig = currentSyncClipboardConfig()
                    if (!scConfig.isConfigured()) {
                        return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 SyncClipboard 服务器"))
                    }
                    if (uris.size != 1) {
                        return@withContext Result.failure(IllegalStateException("SyncClipboard 仅支持单文件，多文件请选择同步网络节点传输"))
                    }
                    val item = stageUriToTempFile(
                        context = context,
                        transferDir = transferDir,
                        uri = uris.single(),
                        index = 0,
                        usedNames = mutableSetOf(),
                        maxBytes = SYNC_CLIPBOARD_MAX_BYTES
                    )
                    try {
                        if (item.size > SYNC_CLIPBOARD_MAX_BYTES) {
                            return@withContext Result.failure(
                                IllegalStateException("文件超过 10 MB 剪贴板同步上限，请改选同步网络节点传输")
                            )
                        }
                        val fileHash = SyncClipboardHash.hashFile(item.safeName, item.file)
                        SyncClipboardCoordinator.beginManualPush(fileHash)
                        try {
                            val client = SyncClipboardClient(
                                config = scConfig,
                                httpClient = EchoHttpClients.clipboard,
                                transferHttpClient = EchoHttpClients.transfer
                            )
                            client.pushFile(item.safeName, item.file, item.isImage).map { res ->
                                SyncClipboardCoordinator.notifyLocalAttachmentPushed(res.hash, res.etag)
                                TransferSendResult(
                                    channel = TransferChannel.SYNC_CLIPBOARD,
                                    targetLabel = target.displayLabel(),
                                    uploadedNames = listOf(item.safeName),
                                    totalBytes = item.size,
                                    endpoint = res.endpoint,
                                    usedBackup = res.usedBackup
                                )
                            }
                        } finally {
                            SyncClipboardCoordinator.endManualPush(fileHash)
                        }
                    } finally {
                        item.file.delete()
                    }
                }
                is TransferTarget.DeviceNode -> {
                    val webDavConfig = currentWebDavConfig()
                    if (!webDavConfig.isConfigured()) {
                        return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 WebDAV 服务器"))
                    }
                    val targetNodeId = target.node.nodeId
                    if (!isValidNodeId(targetNodeId)) {
                        return@withContext Result.failure(IllegalArgumentException("非法目标节点 ID：$targetNodeId"))
                    }
                    val targetDir = "$INBOX_ROOT_SUBDIR/$targetNodeId"
                    val dirChain = listOf(WEBDAV_TRANSFER_DIR, INBOX_ROOT_SUBDIR, targetDir)
                    streamUploadToWebDavDir(
                        context = context,
                        transferDir = transferDir,
                        uris = uris,
                        webDavConfig = webDavConfig,
                        dirChain = dirChain,
                        targetDir = targetDir,
                        targetLabel = target.displayLabel()
                    )
                }
                TransferTarget.SharedFolder -> {
                    val webDavConfig = currentWebDavConfig()
                    if (!webDavConfig.isConfigured()) {
                        return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 WebDAV 服务器"))
                    }
                    val dirChain = listOf(WEBDAV_TRANSFER_DIR, SHARED_SUBDIR)
                    streamUploadToWebDavDir(
                        context = context,
                        transferDir = transferDir,
                        uris = uris,
                        webDavConfig = webDavConfig,
                        dirChain = dirChain,
                        targetDir = SHARED_SUBDIR,
                        targetLabel = target.displayLabel()
                    )
                }
            }
        } catch (e: Exception) {
            Timber.w(e, "EchoFileTransferEngine.sendUrisToTarget failed")
            Result.failure(e)
        }
    }

    private fun streamUploadToWebDavDir(
        context: Context,
        transferDir: File,
        uris: List<Uri>,
        webDavConfig: EndpointConfig,
        dirChain: List<String>,
        targetDir: String,
        targetLabel: String
    ): Result<TransferSendResult> = runCatching {
        val client = WebDavClient(webDavConfig, EchoHttpClients.transfer)
        val mkcolMeta = ensureWebDavDirChain(client, dirChain)
        var lastEndpoint = mkcolMeta.endpoint
        var lastUsedBackup = mkcolMeta.usedBackup
        var totalBytes = 0L
        val names = mutableListOf<String>()
        val usedNames = mutableSetOf<String>()
        for ((idx, uri) in uris.withIndex()) {
            val staged = stageUriToTempFile(context, transferDir, uri, idx, usedNames)
            try {
                val putMeta = putFileWithMkcolChainRetry(client, dirChain, targetDir, staged.safeName, staged.file)
                lastEndpoint = putMeta.endpoint
                lastUsedBackup = putMeta.usedBackup
                totalBytes += staged.size
                names.add(staged.safeName)
            } finally {
                staged.file.delete()
            }
        }
        TransferSendResult(
            channel = TransferChannel.WEBDAV,
            targetLabel = targetLabel,
            uploadedNames = names,
            totalBytes = totalBytes,
            endpoint = lastEndpoint,
            usedBackup = lastUsedBackup
        )
    }

    private fun ensureWebDavDirChain(client: WebDavClient, dirs: List<String>): WebDavClient.EndpointMeta {
        var lastMeta: WebDavClient.EndpointMeta? = null
        for (dir in dirs) {
            lastMeta = client.mkcol(dir).getOrThrow()
        }
        return lastMeta ?: throw IOException("WebDAV 目录列表为空")
    }

    private fun putFileWithMkcolChainRetry(
        client: WebDavClient,
        dirChain: List<String>,
        targetDir: String,
        safeName: String,
        localFile: File
    ): WebDavClient.EndpointMeta {
        val remotePath = "$targetDir/$safeName"
        val first = client.putFile(remotePath, localFile)
        if (first.isSuccess) return first.getOrThrow()
        val err = first.exceptionOrNull()
        val msg = err?.message.orEmpty()
        if (msg.contains("HTTP 404") || msg.contains("HTTP 409")) {
            ensureWebDavDirChain(client, dirChain)
            return client.putFile(remotePath, localFile).getOrThrow()
        }
        throw err ?: IOException("WebDAV 上传失败：$safeName")
    }

    private fun putBytesWithMkcolRetry(
        client: WebDavClient,
        targetDir: String,
        fileName: String,
        bytes: ByteArray
    ): WebDavClient.EndpointMeta {
        val remotePath = "$targetDir/$fileName"
        val first = client.putBytes(remotePath, bytes)
        if (first.isSuccess) return first.getOrThrow()
        val err = first.exceptionOrNull()
        val msg = err?.message.orEmpty()
        if (msg.contains("HTTP 404") || msg.contains("HTTP 409")) {
            val parts = targetDir.trim('/').split('/').filter { it.isNotEmpty() }
            val chain = mutableListOf<String>()
            var acc = ""
            for (part in parts) {
                acc = if (acc.isEmpty()) part else "$acc/$part"
                chain.add(acc)
            }
            ensureWebDavDirChain(client, chain)
            return client.putBytes(remotePath, bytes).getOrThrow()
        }
        throw err ?: IOException("WebDAV 写入失败：$fileName")
    }

    /**
     * 实时拉取发给本机收件箱（echoime-transfer/inbox/<selfId>/）与公共中转（echoime-transfer/shared/）的远端文件列表。
     */
    suspend fun listIncomingWebDavFiles(): Result<List<RemoteTransferFile>> = withContext(Dispatchers.IO) {
        val webDavConfig = currentWebDavConfig()
        if (!webDavConfig.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 WebDAV 服务器"))
        }
        val selfId = resolveSelfNodeId()
        val inboxDir = "$INBOX_ROOT_SUBDIR/$selfId"
        val client = WebDavClient(webDavConfig, EchoHttpClients.transfer)
        runCatching {
            val inboxRes = client.propfind(inboxDir, depth = "1").getOrThrow()
            val inboxFiles = if (inboxRes.httpCode == 404) {
                emptyList()
            } else {
                inboxRes.entries
                    .filter { !it.isDirectory && !it.name.startsWith(".") }
                    .sortedWith(
                        compareByDescending<WebDavEntry> { parseHttpDateMillis(it.lastModified) }
                            .thenBy { it.name.lowercase(Locale.ROOT) }
                    )
                    .map { RemoteTransferFile(it, TransferBucket.INBOX, inboxDir) }
            }

            val sharedRes = client.propfind(SHARED_SUBDIR, depth = "1").getOrThrow()
            val sharedFiles = if (sharedRes.httpCode == 404) {
                emptyList()
            } else {
                sharedRes.entries
                    .filter { !it.isDirectory && !it.name.startsWith(".") }
                    .sortedWith(
                        compareByDescending<WebDavEntry> { parseHttpDateMillis(it.lastModified) }
                            .thenBy { it.name.lowercase(Locale.ROOT) }
                    )
                    .map { RemoteTransferFile(it, TransferBucket.SHARED, SHARED_SUBDIR) }
            }

            inboxFiles + sharedFiles
        }
    }

    suspend fun downloadTransferFile(
        context: Context,
        remoteFile: RemoteTransferFile
    ): Result<File> = withContext(Dispatchers.IO) {
        val webDavConfig = currentWebDavConfig()
        if (!webDavConfig.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 WebDAV 服务器"))
        }
        runCatching {
            validateTransferRelativeDir(remoteFile.relativeDir)
            val validRemoteName = validateWebDavEntryName(remoteFile.entry.name)
            val transferDir = ensureTransferCacheDir(context)
            val expectedSize = remoteFile.entry.contentLength
            if (expectedSize > 0L && expectedSize + MIN_FREE_SPACE_BUFFER_BYTES > transferDir.usableSpace) {
                throw IOException("本地存储空间不足，无法下载该文件")
            }
            val localSafeName = sanitizeTransferFileName(validRemoteName)
            val target = File(transferDir, localSafeName)
            val client = WebDavClient(webDavConfig, EchoHttpClients.transfer)
            client.getFile("${remoteFile.relativeDir}/$validRemoteName", target).getOrThrow()
            pruneOtherDownloadedFiles(transferDir, keepFile = target)
            target
        }
    }

    suspend fun deleteTransferFile(remoteFile: RemoteTransferFile): Result<Unit> = withContext(Dispatchers.IO) {
        val webDavConfig = currentWebDavConfig()
        if (!webDavConfig.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先在「云同步」中配置 WebDAV 服务器"))
        }
        runCatching {
            validateTransferRelativeDir(remoteFile.relativeDir)
            val validRemoteName = validateWebDavEntryName(remoteFile.entry.name)
            val client = WebDavClient(webDavConfig, EchoHttpClients.transfer)
            client.delete("${remoteFile.relativeDir}/$validRemoteName").getOrThrow()
            Unit
        }
    }

    internal fun validateTransferRelativeDir(relativeDir: String) {
        if (relativeDir == SHARED_SUBDIR) return
        val inboxPrefix = "$INBOX_ROOT_SUBDIR/"
        if (relativeDir.startsWith(inboxPrefix)) {
            val nodeId = relativeDir.removePrefix(inboxPrefix)
            if (isValidNodeId(nodeId)) return
        }
        throw NonRetryableSyncException("非法传输目录：$relativeDir")
    }

    suspend fun saveFileToPublicStorage(
        context: Context,
        localFile: File,
        fileName: String,
        mimeType: String,
        isImage: Boolean
    ): Result<Uri> = withContext(Dispatchers.IO) {
        runCatching {
            require(localFile.isFile) { "本地缓存文件不存在" }
            val (resolvedMime, resolvedIsImage) = resolveEffectiveMimeAndIsImage(
                file = localFile,
                fileName = fileName,
                declaredImage = isImage
            )
            val finalMime = if (mimeType.isNotBlank() && mimeType != "application/octet-stream") {
                mimeType
            } else {
                resolvedMime
            }
            // Android 10+ MediaStore.Images 仅允许合法 image/* MIME，否则改存 Download/EchoIME 避免异常
            val saveToImages = resolvedIsImage && finalMime.startsWith("image/", ignoreCase = true)
            val safeName = sanitizeTransferFileName(fileName, finalMime)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                val resolver = context.contentResolver
                val collection = if (saveToImages) {
                    MediaStore.Images.Media.EXTERNAL_CONTENT_URI
                } else {
                    MediaStore.Downloads.EXTERNAL_CONTENT_URI
                }
                val relativePath = if (saveToImages) {
                    "${Environment.DIRECTORY_PICTURES}/EchoIME"
                } else {
                    "${Environment.DIRECTORY_DOWNLOADS}/EchoIME"
                }
                val values = ContentValues().apply {
                    put(MediaStore.MediaColumns.DISPLAY_NAME, safeName)
                    put(MediaStore.MediaColumns.MIME_TYPE, finalMime)
                    put(MediaStore.MediaColumns.RELATIVE_PATH, relativePath)
                    put(MediaStore.MediaColumns.IS_PENDING, 1)
                }
                val itemUri = resolver.insert(collection, values)
                    ?: throw IOException("无法写入系统媒体库")
                try {
                    resolver.openOutputStream(itemUri)?.use { output ->
                        localFile.inputStream().buffered().use { input ->
                            input.copyTo(output, bufferSize = 32 * 1024)
                        }
                    } ?: throw IOException("无法打开系统媒体库输出流")
                    val done = ContentValues().apply {
                        put(MediaStore.MediaColumns.IS_PENDING, 0)
                    }
                    resolver.update(itemUri, done, null, null)
                    itemUri
                } catch (e: Exception) {
                    runCatching { resolver.delete(itemUri, null, null) }
                    throw e
                }
            } else {
                val baseType = if (saveToImages) Environment.DIRECTORY_PICTURES else Environment.DIRECTORY_DOWNLOADS
                val baseDir = context.getExternalFilesDir(baseType)
                    ?: throw IOException("无法访问外部应用目录")
                val targetDir = File(baseDir, "EchoIME").apply { mkdirs() }
                val targetFile = File(targetDir, safeName)
                localFile.inputStream().buffered().use { input ->
                    targetFile.outputStream().buffered().use { output ->
                        input.copyTo(output, bufferSize = 32 * 1024)
                    }
                }
                getShareableUri(context, targetFile)
            }
        }
    }

    fun getShareableUri(context: Context, localFile: File): Uri {
        return FileProvider.getUriForFile(
            context,
            "${BuildConfig.APPLICATION_ID}.echoime.fileprovider",
            localFile
        )
    }

    private fun stageUriToTempFile(
        context: Context,
        transferDir: File,
        uri: Uri,
        index: Int,
        usedNames: MutableSet<String>,
        maxBytes: Long? = null
    ): StagedFile {
        if (!isSafeExternalShareUri(context, uri)) {
            throw SecurityException("拒绝读取不受支持或属于应用私有的 URI")
        }
        val resolver = context.contentResolver
        var queriedName: String? = null
        var queriedSize = -1L
        runCatching {
            resolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIdx >= 0 && !cursor.isNull(nameIdx)) {
                        queriedName = cursor.getString(nameIdx)
                    }
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) {
                        queriedSize = cursor.getLong(sizeIdx)
                    }
                }
            }
        }

        if (maxBytes != null && queriedSize > maxBytes) {
            val msg = if (maxBytes == MAX_TRANSFER_FILE_BYTES) {
                "单个文件不能超过 ${formatFileSize(maxBytes)}"
            } else {
                "文件超过 ${formatFileSize(maxBytes)} 剪贴板同步上限，请改选同步网络节点传输"
            }
            throw NonRetryableSyncException(msg)
        }
        if (queriedSize > 0L && queriedSize + MIN_FREE_SPACE_BUFFER_BYTES > transferDir.usableSpace) {
            throw IOException("本地缓存空间不足，无法暂存该文件")
        }

        val rawName = queriedName ?: uri.lastPathSegment?.substringAfterLast('/')
        val detectedMime = resolver.getType(uri)?.takeIf { it.isNotBlank() }
            ?: guessMimeType(rawName.orEmpty())
        val baseSafeName = sanitizeTransferFileName(rawName, detectedMime, index)
        val uniqueName = deduplicateFileName(baseSafeName, usedNames)

        // 使用固定短 ASCII 暂存文件名，避免超长多字节原名触发 ENAMETOOLONG
        val stageFile = File(transferDir, "${STAGE_PREFIX}${UUID.randomUUID()}.tmp")
        var copied = 0L
        var nextSpaceCheck = SPACE_CHECK_INTERVAL_BYTES
        try {
            val input = resolver.openInputStream(uri)
                ?: throw IOException("无法读取所选文件：$uniqueName")
            input.use { stream ->
                stageFile.outputStream().buffered().use { output ->
                    val buffer = ByteArray(32 * 1024)
                    while (true) {
                        val read = stream.read(buffer)
                        if (read <= 0) break
                        copied += read
                        if (maxBytes != null && copied > maxBytes) {
                            val msg = if (maxBytes == MAX_TRANSFER_FILE_BYTES) {
                                "单个文件不能超过 ${formatFileSize(maxBytes)}"
                            } else {
                                "文件超过 ${formatFileSize(maxBytes)} 剪贴板同步上限，请改选同步网络节点传输"
                            }
                            throw NonRetryableSyncException(msg)
                        }
                        output.write(buffer, 0, read)
                        if (copied >= nextSpaceCheck) {
                            if (transferDir.usableSpace < MIN_FREE_SPACE_BUFFER_BYTES) {
                                throw IOException("本地缓存空间不足，已中止读取")
                            }
                            nextSpaceCheck += SPACE_CHECK_INTERVAL_BYTES
                        }
                    }
                }
            }
        } catch (e: Exception) {
            stageFile.delete()
            throw e
        }

        val (resolvedMime, resolvedIsImage) = resolveEffectiveMimeAndIsImage(
            file = stageFile,
            fileName = uniqueName,
            declaredImage = detectedMime.startsWith("image/", ignoreCase = true)
        )
        val finalMime = if (detectedMime != "application/octet-stream") detectedMime else resolvedMime

        return StagedFile(
            file = stageFile,
            safeName = uniqueName,
            mimeType = finalMime,
            isImage = resolvedIsImage || finalMime.startsWith("image/", ignoreCase = true),
            size = copied
        )
    }

    private fun ensureTransferCacheDir(context: Context): File {
        val dir = File(context.cacheDir, TRANSFER_CACHE_DIR)
        if (!dir.exists() && !dir.mkdirs()) {
            throw IOException("无法创建传输缓存目录：${dir.absolutePath}")
        }
        return dir
    }

    private fun pruneOtherDownloadedFiles(transferDir: File, keepFile: File) {
        val keepCanonical = runCatching { keepFile.canonicalFile }.getOrDefault(keepFile)
        transferDir.listFiles()?.forEach { file ->
            if (!file.isFile) return@forEach
            if (file.name.startsWith(STAGE_PREFIX) || file.name.endsWith(".tmp")) return@forEach
            val fileCanonical = runCatching { file.canonicalFile }.getOrDefault(file)
            if (fileCanonical != keepCanonical) {
                file.delete()
            }
        }
    }

    /**
     * 校验远端 WebDAV 单段文件名：不做静默 trim，避免破坏真实带首尾空格的远端路径名。
     */
    internal fun validateWebDavEntryName(rawName: String): String {
        if (rawName.isEmpty() || rawName == "." || rawName == ".." ||
            rawName.contains('/') || rawName.contains('\\') || rawName.contains('\u0000')
        ) {
            throw NonRetryableSyncException("非法远端文件名：$rawName")
        }
        return rawName
    }

    internal fun sanitizeTransferFileName(
        rawName: String?,
        mimeType: String? = null,
        index: Int = 0
    ): String {
        val cleaned = rawName.orEmpty()
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .replace(Regex("[\\u0000-\\u001F<>:\"/\\\\|?*]"), "_")
            .trim()
            .trimStart('.')
            .trim()

        val fallbackExt = extensionForMimeType(mimeType)
        val base = if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") {
            val ts = SimpleDateFormat("yyyyMMdd_HHmmss", Locale.ROOT).format(Date())
            val suffix = if (index > 0) "_${index + 1}" else ""
            if (fallbackExt != null) "echoime_${ts}${suffix}.$fallbackExt" else "echoime_${ts}${suffix}.bin"
        } else if (!cleaned.contains('.') && fallbackExt != null) {
            "$cleaned.$fallbackExt"
        } else {
            cleaned
        }

        return truncateUtf8PreservingExtension(base, MAX_UTF8_FILENAME_BYTES)
    }

    private fun truncateUtf8PreservingExtension(name: String, maxBytes: Int): String {
        if (name.toByteArray(Charsets.UTF_8).size <= maxBytes) return name
        val dotIdx = name.lastIndexOf('.')
        val ext = if (dotIdx in 1 until name.length - 1) {
            val candidateExt = name.substring(dotIdx)
            if (candidateExt.toByteArray(Charsets.UTF_8).size <= 24) candidateExt else ""
        } else {
            ""
        }
        val stem = if (ext.isNotEmpty()) name.substring(0, dotIdx) else name
        val budget = (maxBytes - ext.toByteArray(Charsets.UTF_8).size).coerceAtLeast(8)
        val sb = StringBuilder()
        var used = 0
        var i = 0
        while (i < stem.length) {
            val cp = stem.codePointAt(i)
            val charCount = Character.charCount(cp)
            val piece = stem.substring(i, i + charCount)
            val pieceBytes = piece.toByteArray(Charsets.UTF_8).size
            if (used + pieceBytes > budget) break
            sb.append(piece)
            used += pieceBytes
            i += charCount
        }
        val safeStem = sb.toString().trimEnd('.', ' ').ifEmpty { "file" }
        return safeStem + ext
    }

    internal fun deduplicateFileName(name: String, usedNames: MutableSet<String>): String {
        if (usedNames.add(name)) return name
        val dotIdx = name.lastIndexOf('.')
        val stem = if (dotIdx > 0) name.substring(0, dotIdx) else name
        val ext = if (dotIdx > 0) name.substring(dotIdx) else ""
        var counter = 2
        while (true) {
            val candidate = truncateUtf8PreservingExtension("${stem}_$counter$ext", MAX_UTF8_FILENAME_BYTES)
            if (usedNames.add(candidate)) return candidate
            counter++
        }
    }

    /**
     * 结合扩展名与文件魔数解析有效 MIME 与是否为图片：
     * 避免远端 Type=Image 但无扩展名时误以 application/octet-stream 插入 MediaStore.Images 抛出异常。
     */
    internal fun resolveEffectiveMimeAndIsImage(
        file: File,
        fileName: String,
        declaredImage: Boolean
    ): Pair<String, Boolean> {
        val byName = guessMimeType(fileName)
        if (byName.startsWith("image/")) {
            return byName to true
        }
        val byMagic = detectImageMimeFromMagicBytes(file)
        if (byMagic != null) {
            return byMagic to true
        }
        if (declaredImage && byName == "application/octet-stream") {
            return byName to false
        }
        return byName to false
    }

    internal fun detectImageMimeFromMagicBytes(file: File): String? {
        if (!file.isFile || file.length() < 4L) return null
        val header = ByteArray(16)
        val read = runCatching {
            file.inputStream().use { it.read(header) }
        }.getOrDefault(0)
        if (read < 4) return null

        if (read >= 8 &&
            header[0] == 0x89.toByte() && header[1] == 0x50.toByte() &&
            header[2] == 0x4E.toByte() && header[3] == 0x47.toByte()
        ) return "image/png"

        if (header[0] == 0xFF.toByte() && header[1] == 0xD8.toByte() && header[2] == 0xFF.toByte()) {
            return "image/jpeg"
        }

        if (read >= 6 &&
            header[0] == 'G'.code.toByte() && header[1] == 'I'.code.toByte() &&
            header[2] == 'F'.code.toByte() && header[3] == '8'.code.toByte()
        ) return "image/gif"

        if (read >= 12 &&
            header[0] == 'R'.code.toByte() && header[1] == 'I'.code.toByte() &&
            header[2] == 'F'.code.toByte() && header[3] == 'F'.code.toByte() &&
            header[8] == 'W'.code.toByte() && header[9] == 'E'.code.toByte() &&
            header[10] == 'B'.code.toByte() && header[11] == 'P'.code.toByte()
        ) return "image/webp"

        if (header[0] == 'B'.code.toByte() && header[1] == 'M'.code.toByte()) {
            return "image/bmp"
        }

        if (read >= 12 &&
            header[4] == 'f'.code.toByte() && header[5] == 't'.code.toByte() &&
            header[6] == 'y'.code.toByte() && header[7] == 'p'.code.toByte()
        ) {
            val brand = String(header, 8, 4, Charsets.US_ASCII).lowercase(Locale.ROOT)
            when (brand) {
                "avif", "avis" -> return "image/avif"
                "heic", "heix", "hevc", "hevx", "mif1", "msf1" -> return "image/heic"
            }
        }
        return null
    }

    fun guessMimeType(fileName: String): String {
        val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
        return when (ext) {
            "png" -> "image/png"
            "jpg", "jpeg", "jfif" -> "image/jpeg"
            "webp" -> "image/webp"
            "gif" -> "image/gif"
            "bmp" -> "image/bmp"
            "heic" -> "image/heic"
            "heif" -> "image/heif"
            "avif" -> "image/avif"
            "tif", "tiff" -> "image/tiff"
            "ico" -> "image/x-icon"
            "svg" -> "image/svg+xml"
            "pdf" -> "application/pdf"
            "txt", "log", "md", "yaml", "yml" -> "text/plain"
            "json" -> "application/json"
            "csv" -> "text/csv"
            "zip" -> "application/zip"
            "7z" -> "application/x-7z-compressed"
            "rar" -> "application/vnd.rar"
            "tar" -> "application/x-tar"
            "gz" -> "application/gzip"
            "mp4" -> "video/mp4"
            "mkv" -> "video/x-matroska"
            "mov" -> "video/quicktime"
            "mp3" -> "audio/mpeg"
            "wav" -> "audio/wav"
            "m4a" -> "audio/mp4"
            "flac" -> "audio/flac"
            "apk" -> "application/vnd.android.package-archive"
            "doc" -> "application/msword"
            "docx" -> "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            "xls" -> "application/vnd.ms-excel"
            "xlsx" -> "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            "ppt" -> "application/vnd.ms-powerpoint"
            "pptx" -> "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            else -> "application/octet-stream"
        }
    }

    private fun extensionForMimeType(mimeType: String?): String? {
        return when (mimeType?.substringBefore(';')?.trim()?.lowercase(Locale.ROOT)) {
            "image/png" -> "png"
            "image/jpeg", "image/jpg" -> "jpg"
            "image/webp" -> "webp"
            "image/gif" -> "gif"
            "image/bmp" -> "bmp"
            "image/heic" -> "heic"
            "image/avif" -> "avif"
            "application/pdf" -> "pdf"
            "text/plain" -> "txt"
            "application/json" -> "json"
            "application/zip" -> "zip"
            "video/mp4" -> "mp4"
            "audio/mpeg" -> "mp3"
            "application/vnd.android.package-archive" -> "apk"
            else -> null
        }
    }

    fun isImageMimeOrName(mimeType: String?, fileName: String): Boolean {
        if (mimeType?.startsWith("image/", ignoreCase = true) == true) return true
        return guessMimeType(fileName).startsWith("image/")
    }

    fun formatFileSize(bytes: Long): String {
        if (bytes < 0L) return "未知大小"
        if (bytes < 1024L) return "$bytes B"
        val kb = bytes / 1024.0
        if (kb < 1024.0) return String.format(Locale.ROOT, "%.1f KB", kb)
        val mb = kb / 1024.0
        if (mb < 1024.0) return String.format(Locale.ROOT, "%.2f MB", mb)
        val gb = mb / 1024.0
        return String.format(Locale.ROOT, "%.2f GB", gb)
    }

    private fun parseHttpDateMillis(raw: String?): Long {
        if (raw.isNullOrBlank()) return 0L
        val trimmed = raw.trim()
        val rfc1123 = runCatching {
            SimpleDateFormat("EEE, dd MMM yyyy HH:mm:ss zzz", Locale.US).parse(trimmed)?.time
        }.getOrNull()
        if (rfc1123 != null) return rfc1123
        val isoUtc = runCatching {
            SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.US).apply {
                timeZone = TimeZone.getTimeZone("UTC")
            }.parse(trimmed)?.time
        }.getOrNull()
        return isoUtc ?: 0L
    }

    private fun currentSyncClipboardConfig(): EndpointConfig =
        EchoSyncEndpoints.resolveClipboardConfig(echoPrefs)

    private fun currentWebDavConfig(): EndpointConfig =
        EchoSyncEndpoints.resolveWebDavConfig(echoPrefs)
}
