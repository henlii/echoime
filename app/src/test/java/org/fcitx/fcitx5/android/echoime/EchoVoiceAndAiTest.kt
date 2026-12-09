/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime

import com.sun.net.httpserver.HttpServer
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoLocalPredictor
import org.fcitx.fcitx5.android.echoime.sync.NonRetryableSyncException
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import org.fcitx.fcitx5.android.echoime.voice.EchoAudioRecorder
import org.fcitx.fcitx5.android.input.keyboard.AlphabetKey
import org.fcitx.fcitx5.android.input.keyboard.CapsKey
import org.fcitx.fcitx5.android.input.keyboard.KeyAction
import org.fcitx.fcitx5.android.input.keyboard.KeyDef
import org.fcitx.fcitx5.android.input.keyboard.TextKeyboard
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetSocketAddress
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicInteger

class EchoVoiceAndAiTest {

    @Test
    fun encodeWavProducesValid16kMonoPcmHeader() {
        val pcm = ByteArray(3200) { (it % 127).toByte() } // 100ms @ 16kHz 16-bit mono
        val wav = EchoAudioRecorder.encodeWav(pcm, 16_000)
        assertEquals(44 + pcm.size, wav.size)
        assertEquals("RIFF", String(wav, 0, 4, Charsets.US_ASCII))
        assertEquals("WAVE", String(wav, 8, 4, Charsets.US_ASCII))
        assertEquals("fmt ", String(wav, 12, 4, Charsets.US_ASCII))
        assertEquals("data", String(wav, 36, 4, Charsets.US_ASCII))

        val bb = ByteBuffer.wrap(wav).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(36 + pcm.size, bb.getInt(4))
        assertEquals(1.toShort(), bb.getShort(20)) // PCM
        assertEquals(1.toShort(), bb.getShort(22)) // Mono
        assertEquals(16_000, bb.getInt(24)) // SampleRate
        assertEquals(32_000, bb.getInt(28)) // ByteRate
        assertEquals(16.toShort(), bb.getShort(34)) // BitsPerSample
        assertEquals(pcm.size, bb.getInt(40)) // DataSize
    }

    @Test
    fun urlBuildersNormalizeBaseAndFullEndpoints() {
        assertEquals(
            "https://api.example.com/v1/audio/transcriptions",
            EchoAsrClient.buildTranscriptionsUrl("https://api.example.com/v1/")
        )
        assertEquals(
            "https://api.example.com/v1/audio/transcriptions",
            EchoAsrClient.buildTranscriptionsUrl("https://api.example.com/v1/audio/transcriptions")
        )
        assertEquals(
            "https://api.example.com/v1/chat/completions",
            EchoLlmClient.buildChatCompletionsUrl("https://api.example.com/v1")
        )
        assertEquals(
            "https://api.example.com/v1/chat/completions",
            EchoLlmClient.buildChatCompletionsUrl("https://api.example.com/v1/chat/completions")
        )
    }

    @Test
    fun asrClientTranscribesAndFailsOverOn5xxButNot401() {
        val primaryHits = AtomicInteger(0)
        val backupHits = AtomicInteger(0)
        val primary = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val backup = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        try {
            primary.createContext("/v1/audio/transcriptions") { ex ->
                primaryHits.incrementAndGet()
                val auth = ex.requestHeaders.getFirst("Authorization")
                if (auth == "Bearer bad-key") {
                    ex.sendResponseHeaders(401, -1)
                } else {
                    ex.sendResponseHeaders(502, -1)
                }
                ex.close()
            }
            backup.createContext("/v1/audio/transcriptions") { ex ->
                backupHits.incrementAndGet()
                val body = ex.requestBody.readBytes().toString(Charsets.UTF_8)
                assertTrue(body.contains("whisper-1"))
                assertTrue(body.contains("voice.wav"))
                val resp = """{"text":"你好，回响输入法。"}""".toByteArray(Charsets.UTF_8)
                ex.responseHeaders.add("Content-Type", "application/json")
                ex.sendResponseHeaders(200, resp.size.toLong())
                ex.responseBody.use { it.write(resp) }
            }
            primary.start()
            backup.start()

            val pUrl = "http://127.0.0.1:${primary.address.port}/v1"
            val bUrl = "http://127.0.0.1:${backup.address.port}/v1"
            val wav = EchoAudioRecorder.encodeWav(ByteArray(320))

            // 502 on primary -> automatic failover to backup
            val okClient = EchoAsrClient(primaryUrl = pUrl, backupUrl = bUrl, apiKey = "ok-key")
            val res = okClient.transcribeWav(wav, model = "whisper-1", language = "zh").getOrThrow()
            assertEquals("你好，回响输入法。", res.text)
            assertTrue(res.usedBackup)
            assertEquals(1, backupHits.get())

            // 401 on primary -> NonRetryableSyncException, must NOT hit backup
            val badClient = EchoAsrClient(primaryUrl = pUrl, backupUrl = bUrl, apiKey = "bad-key")
            val err = badClient.transcribeWav(wav, model = "whisper-1").exceptionOrNull()
            assertTrue(err is NonRetryableSyncException)
            assertEquals(1, backupHits.get())
        } finally {
            primary.stop(0)
            backup.stop(0)
        }
    }

    @Test
    fun llmClientPolishesTextCleanly() {
        val srv = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        try {
            srv.createContext("/v1/chat/completions") { ex ->
                val reqBody = ex.requestBody.readBytes().toString(Charsets.UTF_8)
                assertTrue(reqBody.contains("demo-model"))
                val resp = """{"choices":[{"message":{"role":"assistant","content":"今天天气不错，我们出发吧。"}}]}"""
                    .toByteArray(Charsets.UTF_8)
                ex.responseHeaders.add("Content-Type", "application/json")
                ex.sendResponseHeaders(200, resp.size.toLong())
                ex.responseBody.use { it.write(resp) }
            }
            srv.start()

            val client = EchoLlmClient(
                primaryUrl = "http://127.0.0.1:${srv.address.port}/v1",
                apiKey = "test-key"
            )
            val polished = client.polishVoiceText(
                rawText = "嗯今天天气不错那个我们出发吧",
                model = "demo-model",
                systemPrompt = "去口癖加标点"
            ).getOrThrow()
            assertEquals("今天天气不错，我们出发吧。", polished)
        } finally {
            srv.stop(0)
        }
    }

    @Test
    fun snapshotWavReturnsNullWhenNotRecording() {
        val recorder = EchoAudioRecorder()
        assertNull(recorder.snapshotWav())
    }

    @Test
    fun weTypeLayoutRowWidthsAndAlphabetSwipeActionsAreValid() {
        val layout = TextKeyboard.Layout
        assertEquals(4, layout.size)
        assertEquals(10, layout[0].size)
        assertEquals(9, layout[1].size)
        assertEquals(9, layout[2].size)
        assertEquals(6, layout[3].size)

        assertEquals(1.0f, layout[0].sumOf { it.appearance.percentWidth.toDouble() }.toFloat(), 0.001f)
        assertEquals(0.9f, layout[1].sumOf { it.appearance.percentWidth.toDouble() }.toFloat(), 0.001f)
        assertEquals(1.0f, layout[2].sumOf { it.appearance.percentWidth.toDouble() }.toFloat(), 0.001f)
        // Row 4: SpaceKey uses 0f (fill remaining), non-space keys sum to 0.655f leaving 0.345f
        assertEquals(0.655f, layout[3].sumOf { it.appearance.percentWidth.toDouble() }.toFloat(), 0.001f)

        val asciiSwipe = AlphabetKey("A", "-").behaviors
            .filterIsInstance<KeyDef.Behavior.Swipe>().single().action
        assertTrue(asciiSwipe is KeyAction.FcitxKeyAction)

        val unicodeSwipe = AlphabetKey("M", "…").behaviors
            .filterIsInstance<KeyDef.Behavior.Swipe>().single().action
        assertTrue(unicodeSwipe is KeyAction.CommitAction)
        assertEquals("…", (unicodeSwipe as KeyAction.CommitAction).text)

        val swipeDown = AlphabetKey("Q", "1").behaviors
            .filterIsInstance<KeyDef.Behavior.SwipeDown>().single().action
        assertTrue(swipeDown is KeyAction.FcitxKeyAction)
        assertEquals("Q", (swipeDown as KeyAction.FcitxKeyAction).act)

        assertTrue(CapsKey().behaviors.none { it is KeyDef.Behavior.DoubleTap })
    }

    @Test
    fun clipboardSuggestionDedupPreventsRetriggerForSameContent() {
        val sigA = org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardTextSignature(1000L, "hello-token-123")
        val sigASame = org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardTextSignature(1000L, "hello-token-123")
        val sigARecopied = org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardTextSignature(2000L, "hello-token-123")
        val sigB = org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardTextSignature(2000L, "new-content-456")

        assertEquals(sigA, sigASame)
        assertTrue(!sigA.contains("hello-token-123"))
        assertTrue(
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowClipboardSuggestion(sigA, "")
        )
        assertTrue(
            !org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowClipboardSuggestion(sigASame, sigA)
        )
        assertTrue(
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowClipboardSuggestion(sigARecopied, sigA)
        )
        assertTrue(
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowClipboardSuggestion(sigB, sigA)
        )

        assertEquals(
            2500L,
            org.fcitx.fcitx5.android.data.clipboard.resolveRefreshedClipboardTimestamp(2500L, 1000L, nowMs = 3000L)
        )
        assertEquals(
            1000L,
            org.fcitx.fcitx5.android.data.clipboard.resolveRefreshedClipboardTimestamp(1000L, 1000L, nowMs = 3000L)
        )
        assertEquals(
            1000L,
            org.fcitx.fcitx5.android.data.clipboard.resolveRefreshedClipboardTimestamp(500L, 1000L, nowMs = 3000L)
        )
        assertEquals(
            3000L,
            org.fcitx.fcitx5.android.data.clipboard.resolveRefreshedClipboardTimestamp(0L, 1000L, nowMs = 3000L)
        )
        assertEquals(
            1001L,
            org.fcitx.fcitx5.android.data.clipboard.resolveRefreshedClipboardTimestamp(0L, 1000L, nowMs = 800L)
        )

        val memAttachment = org.fcitx.fcitx5.android.echoime.sync.SyncClipboardCoordinator.RemoteAttachment(
            fileName = "demo.png",
            localFile = java.io.File("/tmp/demo.png"),
            mimeType = "image/png",
            size = 1024L,
            isImage = true,
            hash = "ABCDEF123456",
            updatedAtMs = 5000L
        )
        val redownloadedAttachment = memAttachment.copy(updatedAtMs = 9000L, hash = "abcdef123456")
        val differentHashAttachment = memAttachment.copy(hash = "999999999999")
        val diskFallbackA = memAttachment.copy(hash = "", updatedAtMs = 5000L)
        val diskFallbackB = memAttachment.copy(hash = "", updatedAtMs = 9000L)

        val attSig = org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardAttachmentSignature(memAttachment)
        assertEquals(
            attSig,
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardAttachmentSignature(redownloadedAttachment)
        )
        assertTrue(
            attSig != org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardAttachmentSignature(differentHashAttachment)
        )
        assertEquals(
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardAttachmentSignature(diskFallbackA),
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.clipboardAttachmentSignature(diskFallbackB)
        )
        assertTrue(
            !org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowAttachmentSuggestion(
                redownloadedAttachment,
                dismissedSignature = attSig,
                dismissedHash = ""
            )
        )
        assertTrue(
            !org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowAttachmentSuggestion(
                redownloadedAttachment,
                dismissedSignature = "",
                dismissedHash = "ABCDEF123456"
            )
        )
        assertTrue(
            org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent.shouldShowAttachmentSuggestion(
                differentHashAttachment,
                dismissedSignature = attSig,
                dismissedHash = "ABCDEF123456"
            )
        )
    }

    @Test
    fun capsStateCyclesNoneOnceLockNoneOnConsecutiveClicks() {
        val s1 = TextKeyboard.nextCapsState(TextKeyboard.CapsState.None, lock = false)
        assertEquals(TextKeyboard.CapsState.Once, s1)
        val s2 = TextKeyboard.nextCapsState(s1, lock = false)
        assertEquals(TextKeyboard.CapsState.Lock, s2)
        val s3 = TextKeyboard.nextCapsState(s2, lock = false)
        assertEquals(TextKeyboard.CapsState.None, s3)

        assertEquals(
            TextKeyboard.CapsState.Lock,
            TextKeyboard.nextCapsState(TextKeyboard.CapsState.None, lock = true)
        )
        assertEquals(
            TextKeyboard.CapsState.None,
            TextKeyboard.nextCapsState(TextKeyboard.CapsState.Lock, lock = true)
        )
    }

    @Test
    fun toolbarCatalogParsesTogglesAndReordersPinnedIds() {
        val parsed = EchoToolbarCatalog.parsePinnedIds(" emoji, clipboard , emoji, , undo ")
        assertEquals(listOf("emoji", "clipboard", "undo"), parsed)

        val added = EchoToolbarCatalog.togglePinnedId(parsed, "theme")
        assertEquals(listOf("emoji", "clipboard", "undo", "theme"), added)

        val removed = EchoToolbarCatalog.togglePinnedId(added, "clipboard")
        assertEquals(listOf("emoji", "undo", "theme"), removed)

        val moved = EchoToolbarCatalog.movePinnedId(removed, 0, 2)
        assertEquals(listOf("undo", "theme", "emoji"), moved)
        assertEquals("undo,theme,emoji", EchoToolbarCatalog.serializePinnedIds(moved))
    }

    @Test
    fun localPredictorExtractsTrailingChineseClauseAndLearnPair() {
        assertEquals("今天天气", EchoLocalPredictor.extractTrailingChineseClause("你好，今天天气"))
        assertEquals("你好", EchoLocalPredictor.extractTrailingChineseClause("hello 你好"))
        assertEquals("", EchoLocalPredictor.extractTrailingChineseClause("今天天气！"))
        assertEquals("", EchoLocalPredictor.extractTrailingChineseClause("hello world"))
        assertEquals("测试", EchoLocalPredictor.extractTrailingChineseClause("测试\u200B"))
        assertEquals(
            "五六七八",
            EchoLocalPredictor.extractTrailingChineseClause("一二三四五六七八", maxChars = 4)
        )

        assertEquals(
            "今天天气" to "真不错",
            EchoLocalPredictor.buildLearnPair("今天天气", "真不错")
        )
        assertEquals(
            "五六七八" to "九十",
            EchoLocalPredictor.buildLearnPair("一二三四五六七八", "九十")
        )
        assertNull(EchoLocalPredictor.buildLearnPair("", "不错"))
        assertNull(EchoLocalPredictor.buildLearnPair("今天", " "))
    }
}
