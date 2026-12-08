/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime

import com.sun.net.httpserver.HttpServer
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionMode
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionSpec
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionStore
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoStyleBucket
import org.fcitx.fcitx5.android.echoime.ai.InputScene
import org.fcitx.fcitx5.android.echoime.ai.UserStyleSamples
import org.fcitx.fcitx5.android.echoime.sync.NonRetryableSyncException
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetSocketAddress
import java.util.concurrent.atomic.AtomicInteger

class EchoAiAssistantTest {

    @Test
    fun defaultToolbarIncludesAiAndExcludesTheme() {
        val defaults = EchoToolbarCatalog.parsePinnedIds(EchoToolbarCatalog.DEFAULT_PINNED_IDS)
        assertTrue(EchoToolbarCatalog.ID_AI_ASSISTANT in defaults)
        assertFalse(EchoToolbarCatalog.ID_THEME in defaults)
    }

    @Test
    fun parseSseDeltaChunkHandlesDeltaFallbackDoneAndMalformed() {
        assertEquals("你好", EchoLlmClient.parseSseDeltaChunk("""{"choices":[{"delta":{"content":"你好"}}]}"""))
        assertEquals("完整内容", EchoLlmClient.parseSseDeltaChunk("""{"choices":[{"message":{"role":"assistant","content":"完整内容"}}]}"""))
        assertNull(EchoLlmClient.parseSseDeltaChunk("[DONE]"))
        assertNull(EchoLlmClient.parseSseDeltaChunk(""))
        assertNull(EchoLlmClient.parseSseDeltaChunk("{broken"))
    }

    @Test
    fun streamChatCompletionHandlesSseJsonFallbackAndFailover() {
        val sseServer = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val jsonServer = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val fail502Server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        val backupHits = AtomicInteger(0)
        try {
            sseServer.createContext("/v1/chat/completions") { ex ->
                val sse = buildString {
                    append("data: {\"choices\":[{\"delta\":{\"content\":\"今天\"}}]}\n\n")
                    append("data: {\"choices\":[{\"delta\":{\"content\":\"天气不错\"}}]}\n\n")
                    append("data: [DONE]\n\n")
                }.toByteArray(Charsets.UTF_8)
                ex.responseHeaders.add("Content-Type", "text/event-stream; charset=utf-8")
                ex.sendResponseHeaders(200, sse.size.toLong())
                ex.responseBody.use { it.write(sse) }
            }
            jsonServer.createContext("/v1/chat/completions") { ex ->
                backupHits.incrementAndGet()
                val body = """{"choices":[{"message":{"role":"assistant","content":"整包回退结果"}}]}"""
                    .toByteArray(Charsets.UTF_8)
                ex.responseHeaders.add("Content-Type", "application/json")
                ex.sendResponseHeaders(200, body.size.toLong())
                ex.responseBody.use { it.write(body) }
            }
            fail502Server.createContext("/v1/chat/completions") { ex ->
                val auth = ex.requestHeaders.getFirst("Authorization")
                ex.sendResponseHeaders(if (auth == "Bearer bad") 401 else 502, -1)
                ex.close()
            }
            sseServer.start()
            jsonServer.start()
            fail502Server.start()

            val deltas = mutableListOf<String>()
            val sseClient = EchoLlmClient(primaryUrl = "http://127.0.0.1:${sseServer.address.port}/v1")
            val sseText = sseClient.streamChatCompletion(
                systemPrompt = "sys",
                userContent = "hi",
                model = "demo",
                onDelta = { deltas.add(it) }
            ).getOrThrow()
            assertEquals("今天天气不错", sseText)
            assertEquals(listOf("今天", "今天天气不错"), deltas)

            // 502 主站自动切到返回非流式 JSON 的备站
            val failoverClient = EchoLlmClient(
                primaryUrl = "http://127.0.0.1:${fail502Server.address.port}/v1",
                backupUrl = "http://127.0.0.1:${jsonServer.address.port}/v1",
                apiKey = "ok"
            )
            val fallbackText = failoverClient.streamChatCompletion(
                systemPrompt = "sys",
                userContent = "hi",
                model = "demo",
                onDelta = {}
            ).getOrThrow()
            assertEquals("整包回退结果", fallbackText)
            assertEquals(1, backupHits.get())

            // 401 不切备站
            val unauthClient = EchoLlmClient(
                primaryUrl = "http://127.0.0.1:${fail502Server.address.port}/v1",
                backupUrl = "http://127.0.0.1:${jsonServer.address.port}/v1",
                apiKey = "bad"
            )
            val err = unauthClient.streamChatCompletion(
                systemPrompt = "sys",
                userContent = "hi",
                model = "demo",
                onDelta = {}
            ).exceptionOrNull()
            assertTrue(err is NonRetryableSyncException)
            assertEquals(1, backupHits.get())
        } finally {
            sseServer.stop(0)
            jsonServer.stop(0)
            fail502Server.stop(0)
        }
    }

    @Test
    fun styleBucketResolvesMixedChatByMessageToneAndAppPrior() {
        // 微信混聊场景：老板消息 -> WORK，朋友消息 -> CASUAL
        val mixedHistory = listOf("收到我看下", "笑死我了", "麻烦确认下方案", "晚上吃火锅不")
        assertEquals(
            EchoStyleBucket.WORK,
            EchoAiActionCatalog.resolveEffectiveStyleBucket(
                requested = EchoStyleBucket.AUTO,
                incomingMessage = "麻烦把下午会议纪要发我确认一下",
                appPhrases = mixedHistory
            )
        )
        assertEquals(
            EchoStyleBucket.CASUAL,
            EchoAiActionCatalog.resolveEffectiveStyleBucket(
                requested = EchoStyleBucket.AUTO,
                incomingMessage = "笑死，今晚吃啥火锅走起吗",
                appPhrases = mixedHistory
            )
        )

        // 中性消息在工作型 App 里按历史占比归纳为 WORK
        val workAppHistory = listOf("收到谢谢", "麻烦确认方案", "稍后同步进度", "好的已核对", "行吧")
        assertEquals(
            EchoStyleBucket.WORK,
            EchoAiActionCatalog.resolveEffectiveStyleBucket(
                requested = EchoStyleBucket.AUTO,
                incomingMessage = "在吗？",
                appPhrases = workAppHistory
            )
        )

        // 手动指定优先级最高
        assertEquals(
            EchoStyleBucket.WORK,
            EchoAiActionCatalog.resolveEffectiveStyleBucket(
                requested = EchoStyleBucket.WORK,
                incomingMessage = "哈哈吃啥",
                appPhrases = emptyList()
            )
        )
    }

    @Test
    fun buildUserStyleContextPrefersSavedProfileOverRawHistory() {
        val samples = UserStyleSamples(
            appPhrases = listOf("收到稍后发你", "好的麻烦核对下"),
            globalPhrases = emptyList()
        )
        val withProfile = EchoAiActionCatalog.buildUserStyleContext(
            requestedBucket = EchoStyleBucket.AUTO,
            incomingMessage = "麻烦确认下项目排期",
            appPackage = "com.example.chat",
            inputScene = InputScene.CHAT,
            samples = samples,
            savedWorkProfile = "极简干脆，常用收到/我看下",
            savedCasualProfile = ""
        )
        assertEquals(EchoStyleBucket.WORK, withProfile.bucket)
        assertTrue(withProfile.matchedPersonalStyle)
        assertEquals("已用工作画像", withProfile.sourceTag)
        assertTrue(withProfile.instruction.contains("极简干脆"))
        assertFalse(withProfile.instruction.contains("收到稍后发你"))

        val withoutProfile = EchoAiActionCatalog.buildUserStyleContext(
            requestedBucket = EchoStyleBucket.AUTO,
            incomingMessage = "麻烦确认下项目排期",
            appPackage = "com.example.chat",
            inputScene = InputScene.CHAT,
            samples = samples,
            savedWorkProfile = "",
            savedCasualProfile = ""
        )
        assertTrue(withoutProfile.matchedPersonalStyle)
        assertEquals("本应用·工作习惯", withoutProfile.sourceTag)
        assertTrue(withoutProfile.instruction.contains("收到稍后发你"))
    }

    @Test
    fun parseSmartRepliesAndSummarizedProfilesHandleCommonFormats() {
        val replies = EchoAiActionCatalog.parseSmartReplies(
            """
            [习惯] 收到，我下午发你
            [正式] 好的，我核对完后下午发给您。
            [轻松] 好嘞，一会弄完发你呀
            """.trimIndent()
        )
        assertEquals(3, replies.size)
        assertEquals("你的习惯", replies[0].tag)
        assertEquals("收到，我下午发你", replies[0].text)
        assertEquals("礼貌正式", replies[1].tag)
        assertEquals("轻松口语", replies[2].tag)

        val (work, casual) = EchoAiActionCatalog.parseSummarizedStyleProfiles(
            """
            [工作] 简短干脆，常用收到、我看下
            [熟人] 口语轻松，4到8字短句
            """.trimIndent()
        )
        assertEquals("简短干脆，常用收到、我看下", work)
        assertEquals("口语轻松，4到8字短句", casual)
    }

    @Test
    fun customActionStoreRoundTripsAndOrdersCustomFirst() {
        assertTrue(EchoAiActionStore.parseCustomActions("{bad").isEmpty())
        val custom = EchoAiActionSpec(
            id = "custom_1",
            label = "转注释",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "转为中文代码注释",
            builtIn = true
        )
        val saved = EchoAiActionStore.upsertAction(emptyList(), custom)
        assertEquals(1, saved.size)
        assertFalse(saved.first().builtIn)
        val decoded = EchoAiActionStore.parseCustomActions(EchoAiActionStore.encodeCustomActions(saved))
        assertEquals("转注释", decoded.first().label)

        val all = EchoAiActionStore.allActions(decoded)
        assertEquals("custom_1", all.first().id)
        assertEquals(1 + EchoAiActionCatalog.BUILTIN_ACTIONS.size, all.size)

        assertTrue(EchoAiActionStore.deleteAction(decoded, "custom_1").isEmpty())
    }
}
