/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.asRequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList

class EchoDirectTransferTest {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    @Test
    fun directServerHandlesAuthConnectMessageAndFileSafely() {
        val root = Files.createTempDirectory("echoime-direct-android-test").toFile()
        val connectedPeers = CopyOnWriteArrayList<DirectConnectPayload>()
        val receivedMsgs = CopyOnWriteArrayList<TransferChatMessage>()
        val server = EchoDirectTransferServer(
            selfNodeIdProvider = { "phone-recv" },
            selfDisplayNameProvider = { "Test\"Phone" },
            receiveDir = root,
            onConnected = { connectedPeers.add(it) },
            onMessage = { receivedMsgs.add(it) }
        )
        try {
            val port = server.start()
            val base = "http://127.0.0.1:$port"
            val client = OkHttpClient()

            // 1. 无效 Token 必须 401
            val badReq = Request.Builder()
                .url("$base/echoime/v1/ping")
                .header("Authorization", "Bearer wrong-token")
                .get()
                .build()
            client.newCall(badReq).execute().use { resp ->
                assertEquals(401, resp.code)
            }

            // 2. 合法 /ping 返回可解析 JSON（含引号转义）
            val pingReq = Request.Builder()
                .url("$base/echoime/v1/ping")
                .header("Authorization", "Bearer ${server.token}")
                .get()
                .build()
            client.newCall(pingReq).execute().use { resp ->
                assertEquals(200, resp.code)
                val parsed = json.decodeFromString<DirectPingResponse>(resp.body!!.string())
                assertTrue(parsed.ok)
                assertEquals("Test\"Phone", parsed.displayName)
            }

            // 3. /connect 握手
            val hello = DirectConnectPayload("pc-1", "MyPC", "windows")
            val jsonMt = "application/json; charset=utf-8".toMediaType()
            val connReq = Request.Builder()
                .url("$base/echoime/v1/connect")
                .header("Authorization", "Bearer ${server.token}")
                .post(json.encodeToString(hello).toByteArray().toRequestBody(jsonMt))
                .build()
            client.newCall(connReq).execute().use { assertEquals(200, it.code) }
            assertEquals(1, connectedPeers.size)
            assertEquals("pc-1", connectedPeers[0].fromNodeId)

            // 4. /message 文本
            val txtMsg = TransferChatMessage(
                id = "m1",
                peerNodeId = "phone-recv",
                senderNodeId = "pc-1",
                senderName = "MyPC",
                direction = "out",
                kind = "text",
                text = "你好直连"
            )
            val msgReq = Request.Builder()
                .url("$base/echoime/v1/message")
                .header("Authorization", "Bearer ${server.token}")
                .post(json.encodeToString(txtMsg).toByteArray().toRequestBody(jsonMt))
                .build()
            client.newCall(msgReq).execute().use { assertEquals(200, it.code) }

            // 5. /file 路径穿越清洗与落盘
            val src = File(root, "src.txt").apply { writeText("direct file content") }
            val meta = DirectFileMeta(
                id = "f1",
                fromNodeId = "pc-1",
                fromDisplayName = "MyPC",
                kind = "file",
                fileName = "../../escape.txt",
                mimeType = "text/plain"
            )
            val metaB64 = json.encodeToString(meta).toByteArray().toByteString().base64()
            val fileReq = Request.Builder()
                .url("$base/echoime/v1/file")
                .header("Authorization", "Bearer ${server.token}")
                .header("X-Echo-Meta", metaB64)
                .post(src.asRequestBody("application/octet-stream".toMediaType()))
                .build()
            client.newCall(fileReq).execute().use { assertEquals(200, it.code) }

            assertEquals(2, receivedMsgs.size)
            assertEquals("你好直连", receivedMsgs[0].text)
            assertFalse(receivedMsgs[1].fileName.contains(".."))
            assertEquals("direct file content", File(receivedMsgs[1].localPath).readText())
        } finally {
            server.stop()
            root.deleteRecursively()
        }
    }

    @Test
    fun chatStorePersistsAndTracksUnread() {
        val file = Files.createTempFile("echoime-chat-store", ".json").toFile()
        file.delete()
        try {
            EchoTransferChatStore.initFile(file)
            EchoTransferChatStore.clearSession("pc-test")
            val msg = TransferChatMessage(
                id = "t1",
                peerNodeId = "pc-test",
                senderNodeId = "pc-test",
                senderName = "PC",
                direction = "in",
                kind = "text",
                text = "hello"
            )
            assertTrue(EchoTransferChatStore.appendMessage(msg, markUnread = true))
            assertFalse(EchoTransferChatStore.appendMessage(msg, markUnread = true))
            assertEquals(1, EchoTransferChatStore.unreadCount("pc-test"))
            EchoTransferChatStore.markRead("pc-test")
            assertEquals(0, EchoTransferChatStore.unreadCount("pc-test"))
            assertTrue(EchoTransferChatStore.deleteMessage("pc-test", "t1"))
            assertTrue(EchoTransferChatStore.messagesFor("pc-test").isEmpty())
        } finally {
            file.delete()
        }
    }

    @Test
    fun relayTtlAndOnlineAndUnifiedSizeLimit() {
        assertEquals(256L * 1024 * 1024, EchoFileTransferEngine.MAX_TRANSFER_FILE_BYTES)
        assertEquals(1796800000123L, EchoFileTransferEngine.extractRelayTimestampMs("msg_1796800000123_txt_1.json"))
        assertEquals(1796800000456L, EchoFileTransferEngine.extractRelayTimestampMs("f_1796800000456_0_photo.png"))
        assertEquals(null, EchoFileTransferEngine.extractRelayTimestampMs("random.bin"))

        val now = 1796800000000L
        val onlineNode = SyncNetworkNode("pc-on", "PC", "windows", lastSeenMs = now - 60_000L)
        val offlineNode = SyncNetworkNode("pc-off", "PC", "windows", lastSeenMs = now - 20 * 60_000L)
        assertTrue(EchoFileTransferEngine.isNodeOnline(onlineNode, now))
        assertFalse(EchoFileTransferEngine.isNodeOnline(offlineNode, now))
        assertFalse(EchoFileTransferEngine.isPeerConnected("never-connected-peer", now))
    }
}
