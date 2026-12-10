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
import java.net.Inet4Address
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.Executors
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
    private val onMessage: (TransferChatMessage) -> Unit
) {
    companion object {
        private const val MAX_HEADER_BYTES = 32 * 1024
        private const val MAX_JSON_BODY_BYTES = 256 * 1024
        private const val MAX_FILE_BYTES = EchoFileTransferEngine.MAX_TRANSFER_FILE_BYTES

        private val json = Json {
            ignoreUnknownKeys = true
            encodeDefaults = true
        }

        fun generateToken(): String {
            val bytes = ByteArray(32)
            SecureRandom().nextBytes(bytes)
            return bytes.joinToString("") { "%02x".format(it) }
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
    private var serverSocket: ServerSocket? = null
    private val executor = Executors.newCachedThreadPool()

    val port: Int get() = serverSocket?.localPort ?: 0

    fun endpoints(): List<String> {
        val p = port
        if (p <= 0) return emptyList()
        return discoverLocalIpv4s().map { "http://$it:$p" }
    }

    fun start(): Int {
        if (running.getAndSet(true)) return port
        val ss = ServerSocket(0)
        serverSocket = ss
        executor.execute {
            while (running.get() && !ss.isClosed) {
                try {
                    val client = ss.accept()
                    executor.execute { handleClient(client) }
                } catch (_: Exception) {
                    if (!running.get()) break
                }
            }
        }
        return ss.localPort
    }

    fun stop() {
        running.set(false)
        runCatching { serverSocket?.close() }
        serverSocket = null
    }

    private fun handleClient(socket: Socket) {
        socket.use { sock ->
            sock.soTimeout = 30_000
            val input = BufferedInputStream(sock.getInputStream())
            val output = sock.getOutputStream()

            val requestLine = readLineLimited(input, 4096) ?: return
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
                val line = readLineLimited(input, 8192) ?: break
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

            val auth = headers["authorization"].orEmpty()
            val bearer = auth.removePrefix("Bearer ").trim()
            if (!MessageDigest.isEqual(bearer.toByteArray(Charsets.UTF_8), token.toByteArray(Charsets.UTF_8))) {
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
                    if (payload == null) {
                        writeJson(output, "400 Bad Request", """{"ok":false}""")
                        return
                    }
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
                    if (rawMsg == null) {
                        writeJson(output, "400 Bad Request", """{"ok":false}""")
                        return
                    }
                    val msg = rawMsg.copy(
                        peerNodeId = rawMsg.senderNodeId,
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
                    if (meta == null) {
                        writeJson(output, "400 Bad Request", """{"ok":false,"error":"bad meta"}""")
                        return
                    }
                    val safeName = sanitizeFileName(meta.fileName)
                    if (!receiveDir.exists()) receiveDir.mkdirs()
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
                        peerNodeId = meta.fromNodeId,
                        senderNodeId = meta.fromNodeId,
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
    }

    private fun readLineLimited(input: BufferedInputStream, maxLen: Int): String? {
        val baos = ByteArrayOutputStream()
        while (baos.size() < maxLen) {
            val b = input.read()
            if (b == -1) {
                return if (baos.size() == 0) null else baos.toString(Charsets.UTF_8.name())
            }
            if (b == '\n'.code) break
            if (b != '\r'.code) baos.write(b)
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
