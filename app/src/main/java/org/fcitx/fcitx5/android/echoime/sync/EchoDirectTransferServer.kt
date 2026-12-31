/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okio.ByteString.Companion.decodeBase64
import timber.log.Timber
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

@Serializable
data class DirectPingResponse(
    val ok: Boolean,
    val nodeId: String,
    val displayName: String,
    val platform: String
)

@Serializable
data class DirectConnectPayload(
    val fromNodeId: String,
    val fromDisplayName: String,
    val fromPlatform: String,
    val fromEndpoints: List<String> = emptyList(),
    val fromToken: String = ""
)

@Serializable
data class DirectFileMeta(
    val id: String,
    val fromNodeId: String,
    val fromDisplayName: String,
    val kind: String,
    val fileName: String,
    val mimeType: String = "",
    val timestampMs: Long = 0L
)

/**
 * Android 端轻量 HTTP/1.1 直连接收服务（标准 ServerSocket，零外部依赖）：
 * 支持 /echoime/v1/ping、/connect、/message、/file，全端点要求 Bearer Token 鉴权。
 */
class EchoDirectTransferServer(
    private val selfNodeIdProvider: () -> String,
    private val selfDisplayNameProvider: () -> String,
    private val receiveDir: File,
    private val onConnected: (DirectConnectPayload) -> Unit,
    private val onMessage: (TransferChatMessage) -> Unit,
    private val knownPeerIdsProvider: (() -> Set<String>)? = null
) {
    companion object {
        private const val MAX_HEADER_BYTES = 32 * 1024
        private const val MAX_JSON_BODY_BYTES = 256 * 1024
        private const val MAX_FILE_BYTES = EchoFileTransferEngine.MAX_TRANSFER_FILE_BYTES
        private const val HEADER_READ_TIMEOUT_MS = 10_000L
        private const val BODY_SOCKET_TIMEOUT_MS = 30_000
        private const val MAX_WORKER_THREADS = 12
        private const val MAX_PENDING_CONNECTIONS = 24
        internal const val MIN_FREE_SPACE_BUFFER_BYTES = 32L * 1024 * 1024
        private const val MAX_RECEIVE_CACHE_TOTAL_BYTES = 512L * 1024 * 1024
        private const val STALE_PART_TTL_MS = 60L * 60 * 1000
        private const val MAX_NODE_ID_LEN = 128

        private val json = Json {
            ignoreUnknownKeys = true
            encodeDefaults = true
        }

        private class LineTooLongException : IOException("HTTP line exceeds limit")

        fun generateToken(): String {
            val bytes = ByteArray(32)
            SecureRandom().nextBytes(bytes)
            return bytes.joinToString("") { "%02x".format(it) }
        }

        private fun isPrivateOrLoopbackIpv4Bytes(o0: Int, o1: Int): Boolean {
            return o0 == 127 ||
                (o0 == 169 && o1 == 254) ||
                o0 == 10 ||
                (o0 == 172 && o1 in 16..31) ||
                (o0 == 192 && o1 == 168) ||
                (o0 == 100 && o1 in 64..127)
        }

        internal fun isPrivateOrLoopbackAddress(addr: InetAddress?): Boolean {
            if (addr == null) return false
            if (addr.isLoopbackAddress || addr.isLinkLocalAddress) return true
            if (addr is Inet4Address) {
                val b = addr.address
                return isPrivateOrLoopbackIpv4Bytes(b[0].toInt() and 0xFF, b[1].toInt() and 0xFF)
            }
            if (addr is Inet6Address) {
                val b = addr.address
                if (b.size == 16) {
                    if ((b[0].toInt() and 0xFE) == 0xFC) return true
                    // IPv4-mapped IPv6 (::ffff:0:0/96)
                    val isMappedV4 = (0..9).all { b[it].toInt() == 0 } &&
                        (b[10].toInt() and 0xFF) == 0xFF &&
                        (b[11].toInt() and 0xFF) == 0xFF
                    if (isMappedV4) {
                        return isPrivateOrLoopbackIpv4Bytes(b[12].toInt() and 0xFF, b[13].toInt() and 0xFF)
                    }
                }
            }
            return false
        }

        internal fun isValidSenderNodeId(raw: String): Boolean {
            val trimmed = raw.trim()
            if (trimmed.isEmpty() || trimmed.length > MAX_NODE_ID_LEN) return false
            if (trimmed == "." || trimmed == "..") return false
            return trimmed.none { ch ->
                ch.code < 0x20 || ch.code == 0x7F || ch == '/' || ch == '\\'
            }
        }

        private val storageEvictLock = Any()

        /**
         * 接收文件前检查磁盘可用余量与传输缓存目录总配额，超配额或空间紧张时按修改时间从旧到新淘汰旧缓存。
         */
        internal fun prepareReceiveStorage(dir: File, incomingBytes: Long): Boolean {
            if (incomingBytes < 0L || incomingBytes > MAX_FILE_BYTES) return false
            synchronized(storageEvictLock) {
                if (!dir.exists() && !dir.mkdirs()) return false
                val now = System.currentTimeMillis()
                val files = dir.listFiles()?.filter { it.isFile }.orEmpty()
                val evictable = mutableListOf<File>()
                var totalBytes = 0L
                for (f in files) {
                    if (f.name.endsWith(".part")) {
                        if (now - f.lastModified() > STALE_PART_TTL_MS) {
                            f.delete()
                        } else {
                            totalBytes += f.length()
                        }
                    } else {
                        totalBytes += f.length()
                        evictable.add(f)
                    }
                }
                evictable.sortBy { it.lastModified() }
                var idx = 0
                while (idx < evictable.size &&
                    (totalBytes + incomingBytes > MAX_RECEIVE_CACHE_TOTAL_BYTES ||
                        dir.usableSpace < incomingBytes + MIN_FREE_SPACE_BUFFER_BYTES)
                ) {
                    val victim = evictable[idx++]
                    val sz = victim.length()
                    if (victim.delete()) {
                        totalBytes = (totalBytes - sz).coerceAtLeast(0L)
                    }
                }
                return dir.usableSpace >= incomingBytes + MIN_FREE_SPACE_BUFFER_BYTES
            }
        }

        fun discoverLocalIpv4s(): List<String> {
            val out = mutableListOf<String>()
            runCatching {
                val ifaces = NetworkInterface.getNetworkInterfaces() ?: return emptyList()
                while (ifaces.hasMoreElements()) {
                    val nif = ifaces.nextElement()
                    if (!nif.isUp || nif.isLoopback) continue
                    val addrs = nif.inetAddresses
                    while (addrs.hasMoreElements()) {
                        val addr = addrs.nextElement()
                        if (addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress) {
                            val b = addr.address
                            val o0 = b[0].toInt() and 0xFF
                            val o1 = b[1].toInt() and 0xFF
                            val usable = o0 == 10 ||
                                (o0 == 172 && o1 in 16..31) ||
                                (o0 == 192 && o1 == 168) ||
                                (o0 == 100 && o1 in 64..127)
                            if (usable) {
                                val host = addr.hostAddress
                                if (!host.isNullOrBlank() && host !in out) out.add(host)
                            }
                        }
                    }
                }
            }
            return out
        }

        internal fun sanitizeFileName(raw: String): String {
            val base = raw.replace('\\', '/').substringAfterLast('/')
            val cleaned = base.replace(Regex("""[<>:"/\\|?*\u0000-\u001F]"""), "_").trim().trimStart('.')
            return cleaned.ifEmpty { "file_${System.currentTimeMillis()}.bin" }.take(160)
        }
    }

    val token: String = generateToken()
    private val running = AtomicBoolean(false)
    @Volatile
    private var serverSocket: ServerSocket? = null
    @Volatile
    private var acceptThread: Thread? = null
    private val activeClients = ConcurrentHashMap.newKeySet<Socket>()
    private val registeredPeers = ConcurrentHashMap.newKeySet<String>()
    @Volatile
    private var executor: ThreadPoolExecutor? = null

    private fun ensureExecutor(): ThreadPoolExecutor {
        val current = executor
        if (current != null && !current.isShutdown) return current
        val created = ThreadPoolExecutor(
            2,
            MAX_WORKER_THREADS,
            30L,
            TimeUnit.SECONDS,
            ArrayBlockingQueue(MAX_PENDING_CONNECTIONS)
        ).apply {
            allowCoreThreadTimeOut(true)
        }
        executor = created
        return created
    }

    val port: Int get() = serverSocket?.localPort ?: 0

    fun endpoints(): List<String> {
        val p = port
        if (p <= 0) return emptyList()
        return discoverLocalIpv4s().map { "http://$it:$p" }
    }

    fun start(): Int {
        if (running.getAndSet(true)) return port
        val pool = ensureExecutor()
        val ss = ServerSocket(0)
        serverSocket = ss
        val t = Thread({
            while (running.get() && !ss.isClosed) {
                try {
                    val client = ss.accept()
                    try {
                        pool.execute { handleClient(client) }
                    } catch (_: RejectedExecutionException) {
                        // 队列满时绝不在 acceptThread 阻塞写回包，避免慢读连接卡死接入线程
                        runCatching { client.close() }
                    }
                } catch (_: Exception) {
                    if (!running.get()) break
                }
            }
        }, "echoime-direct-accept").apply {
            isDaemon = true
        }
        acceptThread = t
        t.start()
        return ss.localPort
    }

    fun stop() {
        running.set(false)
        runCatching { serverSocket?.close() }
        serverSocket = null
        acceptThread?.interrupt()
        acceptThread = null
        val clients = activeClients.toList()
        activeClients.clear()
        for (sock in clients) {
            runCatching { sock.close() }
        }
        executor?.shutdownNow()
        executor = null
    }

    private fun isAllowedSenderNodeId(senderNodeId: String): Boolean {
        if (!isValidSenderNodeId(senderNodeId)) return false
        val known = HashSet<String>()
        known.addAll(registeredPeers)
        knownPeerIdsProvider?.invoke()?.let { known.addAll(it) }
        if (known.isEmpty()) return true
        return known.any { it.equals(senderNodeId, ignoreCase = true) }
    }

    private fun handleClient(socket: Socket) {
        activeClients.add(socket)
        try {
            socket.use { sock ->
                val output = sock.getOutputStream()
                if (!isPrivateOrLoopbackAddress(sock.inetAddress)) {
                    runCatching {
                        sock.soTimeout = 2_000
                        writeJson(output, "403 Forbidden", """{"ok":false,"error":"forbidden"}""")
                    }
                    return
                }

                val headerDeadlineMs = System.currentTimeMillis() + HEADER_READ_TIMEOUT_MS
                val input = BufferedInputStream(sock.getInputStream())

                val requestLine = try {
                    readLineLimited(sock, input, 4096, headerDeadlineMs)
                } catch (_: LineTooLongException) {
                    runCatching { writeJson(output, "431 Request Header Fields Too Large", """{"ok":false}""") }
                    return
                } catch (_: SocketTimeoutException) {
                    runCatching { writeJson(output, "408 Request Timeout", """{"ok":false}""") }
                    return
                } ?: return

                val parts = requestLine.trim().split(Regex("\\s+"))
                if (parts.size < 2) {
                    writeJson(output, "400 Bad Request", """{"ok":false}""")
                    return
                }
                val method = parts[0]
                val path = parts[1]

                val headers = HashMap<String, String>()
                var hdrBytes = requestLine.length
                while (true) {
                    val line = try {
                        readLineLimited(sock, input, 8192, headerDeadlineMs)
                    } catch (_: LineTooLongException) {
                        runCatching { writeJson(output, "431 Request Header Fields Too Large", """{"ok":false}""") }
                        return
                    } catch (_: SocketTimeoutException) {
                        runCatching { writeJson(output, "408 Request Timeout", """{"ok":false}""") }
                        return
                    } ?: break
                    if (line.isEmpty()) break
                    hdrBytes += line.length
                    if (hdrBytes > MAX_HEADER_BYTES) {
                        writeJson(output, "431 Request Header Fields Too Large", """{"ok":false}""")
                        return
                    }
                    val colon = line.indexOf(':')
                    if (colon > 0) {
                        headers[line.substring(0, colon).trim().lowercase()] = line.substring(colon + 1).trim()
                    }
                }

                sock.soTimeout = BODY_SOCKET_TIMEOUT_MS

                val auth = headers["authorization"].orEmpty()
                val bearer = if (auth.startsWith("Bearer ")) {
                    auth.substring("Bearer ".length).trim()
                } else {
                    ""
                }
                if (bearer.isEmpty() ||
                    !MessageDigest.isEqual(bearer.toByteArray(Charsets.UTF_8), token.toByteArray(Charsets.UTF_8))
                ) {
                    writeJson(output, "401 Unauthorized", """{"ok":false,"error":"unauthorized"}""")
                    return
                }

                val contentLen = headers["content-length"]?.toLongOrNull()?.coerceAtLeast(0L) ?: 0L

                when ("$method $path") {
                    "GET /echoime/v1/ping" -> {
                        val body = json.encodeToString(
                            DirectPingResponse(
                                ok = true,
                                nodeId = selfNodeIdProvider(),
                                displayName = selfDisplayNameProvider(),
                                platform = "android"
                            )
                        )
                        writeJson(output, "200 OK", body)
                    }
                    "POST /echoime/v1/connect" -> {
                        if (contentLen > MAX_JSON_BODY_BYTES) {
                            writeJson(output, "413 Payload Too Large", """{"ok":false}""")
                            return
                        }
                        val bodyBytes = readExact(input, contentLen.toInt()) ?: return
                        val payload = runCatching {
                            json.decodeFromString<DirectConnectPayload>(bodyBytes.toString(Charsets.UTF_8))
                        }.getOrNull()
                        if (payload == null || !isValidSenderNodeId(payload.fromNodeId)) {
                            writeJson(output, "400 Bad Request", """{"ok":false}""")
                            return
                        }
                        registeredPeers.add(payload.fromNodeId.trim())
                        onConnected(payload)
                        writeJson(output, "200 OK", """{"ok":true,"accepted":true}""")
                    }
                    "POST /echoime/v1/message" -> {
                        if (contentLen > MAX_JSON_BODY_BYTES) {
                            writeJson(output, "413 Payload Too Large", """{"ok":false}""")
                            return
                        }
                        val bodyBytes = readExact(input, contentLen.toInt()) ?: return
                        val rawMsg = runCatching {
                            json.decodeFromString<TransferChatMessage>(bodyBytes.toString(Charsets.UTF_8))
                        }.getOrNull()
                        if (rawMsg == null || !isValidSenderNodeId(rawMsg.senderNodeId)) {
                            writeJson(output, "400 Bad Request", """{"ok":false}""")
                            return
                        }
                        val senderId = rawMsg.senderNodeId.trim()
                        if (!isAllowedSenderNodeId(senderId)) {
                            writeJson(output, "403 Forbidden", """{"ok":false,"error":"unknown sender"}""")
                            return
                        }
                        val msg = rawMsg.copy(
                            peerNodeId = senderId,
                            senderNodeId = senderId,
                            direction = "in",
                            transport = "direct",
                            status = "received",
                            timestampMs = if (rawMsg.timestampMs > 0L) rawMsg.timestampMs else System.currentTimeMillis()
                        )
                        onMessage(msg)
                        writeJson(output, "200 OK", """{"ok":true}""")
                    }
                    "POST /echoime/v1/file" -> {
                        if (contentLen > MAX_FILE_BYTES) {
                            writeJson(output, "413 Payload Too Large", """{"ok":false}""")
                            return
                        }
                        val metaB64 = headers["x-echo-meta"].orEmpty()
                        val meta = runCatching {
                            val decoded = metaB64.decodeBase64()?.toByteArray() ?: return@runCatching null
                            json.decodeFromString<DirectFileMeta>(decoded.toString(Charsets.UTF_8))
                        }.getOrNull()
                        if (meta == null || !isValidSenderNodeId(meta.fromNodeId)) {
                            writeJson(output, "400 Bad Request", """{"ok":false,"error":"bad meta"}""")
                            return
                        }
                        val senderId = meta.fromNodeId.trim()
                        if (!isAllowedSenderNodeId(senderId)) {
                            writeJson(output, "403 Forbidden", """{"ok":false,"error":"unknown sender"}""")
                            return
                        }
                        if (!prepareReceiveStorage(receiveDir, contentLen)) {
                            writeJson(output, "507 Insufficient Storage", """{"ok":false,"error":"insufficient storage"}""")
                            return
                        }
                        val safeName = sanitizeFileName(meta.fileName)
                        var dest = File(receiveDir, safeName)
                        if (dest.exists()) {
                            dest = File(receiveDir, "${System.currentTimeMillis()}_$safeName")
                        }
                        val tmp = File(receiveDir, "${dest.name}.part")
                        try {
                            FileOutputStream(tmp).use { fos ->
                                var rem = contentLen
                                val buf = ByteArray(64 * 1024)
                                while (rem > 0L) {
                                    val toRead = minOf(rem, buf.size.toLong()).toInt()
                                    val n = input.read(buf, 0, toRead)
                                    if (n <= 0) throw java.io.EOFException("truncated")
                                    fos.write(buf, 0, n)
                                    rem -= n
                                }
                            }
                            if (!tmp.renameTo(dest)) {
                                tmp.copyTo(dest, overwrite = true)
                                tmp.delete()
                            }
                        } catch (e: Exception) {
                            tmp.delete()
                            Timber.w(e, "Direct file receive failed")
                            writeJson(output, "400 Bad Request", """{"ok":false}""")
                            return
                        }
                        val isImg = meta.kind == "image" || safeName.substringAfterLast('.', "").lowercase() in setOf("png", "jpg", "jpeg", "webp", "gif", "bmp")
                        val msg = TransferChatMessage(
                            id = meta.id,
                            peerNodeId = senderId,
                            senderNodeId = senderId,
                            senderName = meta.fromDisplayName,
                            direction = "in",
                            kind = if (isImg) "image" else "file",
                            fileName = safeName,
                            fileSize = contentLen,
                            mimeType = meta.mimeType,
                            localPath = dest.absolutePath,
                            transport = "direct",
                            status = "received",
                            timestampMs = if (meta.timestampMs > 0L) meta.timestampMs else System.currentTimeMillis()
                        )
                        onMessage(msg)
                        writeJson(output, "200 OK", """{"ok":true}""")
                    }
                    else -> writeJson(output, "404 Not Found", """{"ok":false}""")
                }
            }
        } finally {
            activeClients.remove(socket)
        }
    }

    private fun readLineLimited(
        sock: Socket,
        input: BufferedInputStream,
        maxLen: Int,
        deadlineMs: Long
    ): String? {
        val baos = ByteArrayOutputStream()
        while (true) {
            val remaining = (deadlineMs - System.currentTimeMillis()).toInt()
            if (remaining <= 0) throw SocketTimeoutException("Header read timeout")
            sock.soTimeout = remaining
            val b = input.read()
            if (b == -1) {
                return if (baos.size() == 0) null else baos.toString(Charsets.UTF_8.name())
            }
            if (b == '\n'.code) break
            if (b != '\r'.code) {
                if (baos.size() >= maxLen) throw LineTooLongException()
                baos.write(b)
            }
        }
        return baos.toString(Charsets.UTF_8.name())
    }

    private fun readExact(input: BufferedInputStream, len: Int): ByteArray? {
        val buf = ByteArray(len)
        var off = 0
        while (off < len) {
            val n = input.read(buf, off, len - off)
            if (n <= 0) return null
            off += n
        }
        return buf
    }

    private fun writeJson(output: java.io.OutputStream, status: String, body: String) {
        val bodyBytes = body.toByteArray(Charsets.UTF_8)
        val hdr = "HTTP/1.1 $status\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: ${bodyBytes.size}\r\nConnection: close\r\n\r\n"
        output.write(hdr.toByteArray(Charsets.US_ASCII))
        output.write(bodyBytes)
        output.flush()
    }
}
