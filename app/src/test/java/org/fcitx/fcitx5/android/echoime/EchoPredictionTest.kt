/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime

import com.sun.net.httpserver.HttpServer
import org.fcitx.fcitx5.android.echoime.ai.ClipboardSnippet
import org.fcitx.fcitx5.android.echoime.ai.EchoClipboardPredictor
import org.fcitx.fcitx5.android.echoime.ai.EchoColloquialPhraseBank
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionContextParser
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionHistoryLogic
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionMerger
import org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel
import org.fcitx.fcitx5.android.echoime.ai.InputScene
import org.fcitx.fcitx5.android.echoime.ai.TrailingPunctuation
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.net.InetSocketAddress

class EchoPredictionTest {

    @Test
    fun contextParserHandlesPunctuationAndDualClause() {
        val commaCtx = EchoPredictionContextParser.parse("今天下雨了，", afterCursor = "吧")
        assertEquals(TrailingPunctuation.COMMA_PAUSE, commaCtx.trailingPunctuation)
        assertEquals('，', commaCtx.trailingPunctChar)
        assertEquals("", commaCtx.currentClause)
        assertEquals("今天下雨了", commaCtx.previousClause)
        assertEquals("吧", commaCtx.afterPrefix)
        assertTrue(commaCtx.canTrigger)

        val qCtx = EchoPredictionContextParser.parse("周末有空吗？ ")
        assertEquals(TrailingPunctuation.SENTENCE_END, qCtx.trailingPunctuation)
        assertEquals('？', qCtx.trailingPunctChar)
        assertEquals("周末有空吗", qCtx.previousClause)
        assertTrue(qCtx.canTrigger)

        val midCtx = EchoPredictionContextParser.parse("你好，今天天气\u200B")
        assertEquals(TrailingPunctuation.NONE, midCtx.trailingPunctuation)
        assertEquals("今天天气", midCtx.currentClause)
        assertEquals("你好", midCtx.previousClause)
        assertTrue(midCtx.canTrigger)

        val engCtx = EchoPredictionContextParser.parse("hello world")
        assertFalse(engCtx.canTrigger)
    }

    @Test
    fun sanitizerRejectsAndMasksSensitivePatterns() {
        assertTrue(EchoPredictionContextParser.isSensitiveForHistory("验证码是12345678"))
        assertTrue(EchoPredictionContextParser.isSensitiveForHistory("访问 https://example.com"))
        assertTrue(EchoPredictionContextParser.isSensitiveForHistory("联系 test@example.com"))
        assertTrue(EchoPredictionContextParser.isSensitiveForHistory("sk-abcdefgh123456"))
        assertFalse(EchoPredictionContextParser.isSensitiveForHistory("今天下雨了"))

        val masked = EchoPredictionContextParser.maskSensitiveForCloud(
            "我的手机号13812345678邮箱a@b.com密钥sk-1234567890ab"
        )
        assertFalse(masked.contains("13812345678"))
        assertFalse(masked.contains("a@b.com"))
        assertFalse(masked.contains("sk-1234567890ab"))
        assertTrue(masked.contains("[数字]"))
        assertTrue(masked.contains("[邮箱]"))
        assertTrue(masked.contains("[已脱敏]"))
    }

    @Test
    fun clipboardPredictorExtractsStructuredEntitiesAndDeduplicates() {
        val now = 1_000_000L
        val clips = listOf(
            ClipboardSnippet("您的验证码是 482910，5分钟内有效", now),
            ClipboardSnippet("张三 13912345678 北京市海淀区中关村大街1号楼3室", now - 1000),
            ClipboardSnippet("请查看 https://example.com/doc/123", now - 2000),
            ClipboardSnippet("邮箱 user@example.com", now - 3000),
            ClipboardSnippet("顺丰单号 SF1234567890123", now - 4000)
        )

        val otpCtx = EchoPredictionContextParser.parse("验证码：", clipboardSnippets = clips)
        assertEquals(listOf("482910"), EchoClipboardPredictor.predict(otpCtx))

        val phoneCtx = EchoPredictionContextParser.parse("我手机号是", clipboardSnippets = clips)
        assertEquals(listOf("13912345678"), EchoClipboardPredictor.predict(phoneCtx))

        val urlCtx = EchoPredictionContextParser.parse("链接发你：", clipboardSnippets = clips)
        assertEquals(listOf("https://example.com/doc/123"), EchoClipboardPredictor.predict(urlCtx))

        val emailCtx = EchoPredictionContextParser.parse("发到邮箱", clipboardSnippets = clips)
        assertEquals(listOf("user@example.com"), EchoClipboardPredictor.predict(emailCtx))

        val trackCtx = EchoPredictionContextParser.parse("快递单号：", clipboardSnippets = clips)
        assertEquals(listOf("SF1234567890123"), EchoClipboardPredictor.predict(trackCtx))

        val addrCtx = EchoPredictionContextParser.parse("寄到地址：", clipboardSnippets = clips)
        assertTrue(EchoClipboardPredictor.predict(addrCtx).first().contains("海淀区"))

        // 已经在输入框里出现过的不再重复推荐
        val dupCtx = EchoPredictionContextParser.parse("验证码：482910", clipboardSnippets = clips)
        assertTrue(EchoClipboardPredictor.predict(dupCtx).isEmpty())
    }

    @Test
    fun historyLogicExtractsClausesTransitionsAndScoresRecency() {
        val extracted = EchoPredictionHistoryLogic.extractRecords("不好意思，刚看到消息。一会回复你")
        assertEquals(listOf("不好意思", "刚看到消息", "一会回复你"), extracted.phrases)
        assertTrue(
            extracted.transitions.any {
                it.prevKey == "不好意思" &&
                    it.punctGroup == "COMMA_PAUSE" &&
                    it.nextClause == "刚看到消息"
            }
        )
        assertTrue(
            extracted.transitions.any {
                it.prevKey == "刚看到消息" &&
                    it.punctGroup == "SENTENCE_END" &&
                    it.nextClause == "一会回复你"
            }
        )

        val now = 100L * 86_400_000L
        val recentSameApp = EchoPredictionHistoryLogic.score(3, now - 3600_000L, now, 1.0, sameApp = true)
        val oldOtherApp = EchoPredictionHistoryLogic.score(3, now - 30L * 86_400_000L, now, 1.0, sameApp = false)
        assertTrue(recentSameApp > oldOtherApp)
        assertEquals("""100\%\_test\\""", EchoPredictionHistoryLogic.escapeLikePrefix("""100%_test\"""))
    }

    @Test
    fun colloquialBankPredictsAfterPunctuationAndMidClause() {
        val commaCtx = EchoPredictionContextParser.parse("不好意思，")
        val commaPreds = EchoColloquialPhraseBank.predict(commaCtx)
        assertTrue(commaPreds.contains("刚看到消息"))
        assertTrue(commaPreds.contains("让你久等了"))

        val rainCtx = EchoPredictionContextParser.parse("今天下雨了，")
        assertTrue(EchoColloquialPhraseBank.predict(rainCtx).contains("记得带伞"))

        val qCtx = EchoPredictionContextParser.parse("周末有空吗？")
        assertTrue(EchoColloquialPhraseBank.predict(qCtx).contains("一起吃个饭"))

        val midCtx = EchoPredictionContextParser.parse("我觉得")
        assertTrue(EchoColloquialPhraseBank.predict(midCtx).contains("可以"))
    }

    @Test
    fun mergerRespectsLayerPriorityAndDeduplicates() {
        val local = EchoPredictionMerger.mergeLocal(
            clipboard = listOf("482910"),
            history = listOf("刚看到消息", "晚点回你"),
            colloquial = listOf("刚看到消息", "让你久等了"),
            libime = listOf("好的", "没问题"),
            afterPrefix = "晚点回你",
            maxResults = 6
        )
        assertEquals("482910", local[0])
        assertEquals("刚看到消息", local[1])
        assertFalse(local.contains("晚点回你"))
        assertTrue(local.contains("让你久等了"))

        val withCloud = EchoPredictionMerger.mergeWithCloud(
            clipboard = listOf("482910"),
            cloud = listOf("记得带伞", "出门小心点"),
            history = listOf("记得带伞", "早点回家"),
            colloquial = listOf("注意保暖"),
            libime = listOf("今天"),
            maxResults = 6
        )
        assertEquals(listOf("482910", "记得带伞", "出门小心点", "早点回家", "注意保暖", "今天"), withCloud)
    }

    @Test
    fun llmClientPredictsShortSentencesAndStripsEchoAndMasksSecrets() {
        val srv = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        var capturedBody = ""
        try {
            srv.createContext("/v1/chat/completions") { ex ->
                capturedBody = ex.requestBody.readBytes().toString(Charsets.UTF_8)
                val resp = """{"choices":[{"message":{"role":"assistant","content":"1. 今天下雨了，记得带伞\n2. \"出门注意安全\"\n- 懒得出门了"}}]}"""
                    .toByteArray(Charsets.UTF_8)
                ex.responseHeaders.add("Content-Type", "application/json")
                ex.sendResponseHeaders(200, resp.size.toLong())
                ex.responseBody.use { it.write(resp) }
            }
            srv.start()

            val ctx = EchoPredictionContextParser.parse(
                beforeCursor = "手机号13812345678今天下雨了，",
                scene = InputScene.CHAT,
                clipboardSnippets = listOf(ClipboardSnippet("外头风挺大的", 1L))
            )
            val client = EchoLlmClient(
                primaryUrl = "http://127.0.0.1:${srv.address.port}/v1",
                apiKey = "test-key"
            )
            val preds = client.predictShortSentences(
                ctx = ctx,
                model = "fast-demo",
                includeClipboard = true,
                maxResults = 4
            ).getOrThrow()

            assertFalse(capturedBody.contains("13812345678"))
            assertTrue(capturedBody.contains("[数字]"))
            assertTrue(capturedBody.contains("外头风挺大的"))
            assertEquals(listOf("记得带伞", "出门注意安全", "懒得出门了"), preds)
        } finally {
            srv.stop(0)
        }
    }

    @Test
    fun mergerAndParserBlockClauseCopyAndThinkTags() {
        val merged = EchoPredictionMerger.mergeLocal(
            clipboard = emptyList(),
            history = listOf("今天下雨了", "今天下雨了。", "记得带伞"),
            colloquial = listOf("今天下雨了，", "出门小心"),
            libime = listOf("下雨了", "早点回家"),
            previousClause = "今天下雨了",
            currentClause = "",
            rawBefore = "今天下雨了，",
            maxResults = 6
        )
        assertFalse(merged.contains("今天下雨了"))
        assertFalse(merged.contains("今天下雨了。"))
        assertFalse(merged.contains("今天下雨了，"))
        assertFalse(merged.contains("下雨了"))
        assertTrue(merged.contains("记得带伞"))
        assertTrue(merged.contains("出门小心"))

        val parsed = EchoLlmClient.parsePredictionLines(
            raw = "<think>思考过程\n忽略</think>\n今天去公园。\n明天去公园；顺便散步\n<think>未闭合思考",
            beforeText = "今天去公园，",
            previousClause = "今天去公园",
            maxResults = 4
        )
        assertFalse(parsed.any { it.contains("思考") })
        assertFalse(parsed.contains("今天去公园。"))
        assertEquals(listOf("明天去公园；顺便散步"), parsed)
    }

    @Test
    fun colloquialBankAvoidsFalseSubstringMatchAndCapsResults() {
        val bankCtx = EchoPredictionContextParser.parse("我去银行，")
        assertTrue(EchoColloquialPhraseBank.predict(bankCtx).isEmpty())

        val okCtx = EchoPredictionContextParser.parse("没问题，")
        val okPreds = EchoColloquialPhraseBank.predict(okCtx)
        assertFalse(okPreds.contains("没问题"))
        assertTrue(okPreds.size <= 2)

        val searchQ = EchoPredictionContextParser.parse("今天是什么日子？", scene = InputScene.SEARCH)
        assertTrue(EchoColloquialPhraseBank.predict(searchQ).isEmpty())

        val selfLoop = EchoPredictionHistoryLogic.extractRecords("今天下雨了，今天下雨了")
        assertTrue(selfLoop.transitions.isEmpty())
        val keys = EchoPredictionHistoryLogic.buildTransitionQueryKeys("今天天气真不错")
        assertFalse(keys.any { it.first.length <= 2 })
    }

    @Test
    fun midClauseColloquialOnlyExactMatchAndNeuralTakesPriority() {
        val longMidToday = EchoPredictionContextParser.parse("我以为今天")
        assertTrue(EchoColloquialPhraseBank.predict(longMidToday).isEmpty())

        val longMidPrepare = EchoPredictionContextParser.parse("我把文件准备")
        assertTrue(EchoColloquialPhraseBank.predict(longMidPrepare).isEmpty())

        val exactMid = EchoPredictionContextParser.parse("我觉得")
        assertTrue(EchoColloquialPhraseBank.predict(exactMid).contains("可以"))

        val merged = EchoPredictionMerger.mergeLocal(
            clipboard = listOf("482910"),
            history = listOf("历史一", "历史二", "历史三", "历史四", "历史五"),
            colloquial = listOf("口语兜底"),
            libime = listOf("神经一", "神经二"),
            maxResults = 24,
            preferNeuralOverColloquial = true
        )
        assertEquals(
            listOf("482910", "历史一", "历史二", "神经一", "神经二", "口语兜底"),
            merged
        )
    }

    @Test
    fun spatialTouchModelComputesBorderAltsAndLearnsPersonalizedOffset() {
        EchoSpatialTouchModel.resetForTest()
        val boxes = mapOf(
            'w' to EchoSpatialTouchModel.KeyBox('w', 0f, 0f, 100f, 100f),
            'e' to EchoSpatialTouchModel.KeyBox('e', 100f, 0f, 200f, 100f),
            'r' to EchoSpatialTouchModel.KeyBox('r', 200f, 0f, 300f, 100f)
        )
        // 正中点按 e (150, 50)：不产生近邻噪声
        assertEquals("", EchoSpatialTouchModel.onLetterTap('e', 150f, 50f, boxes, nowMs = 1_000L))

        // 靠近 e/r 边界点按 (195, 50)：应产出低代价邻键 r（<= 2200，可与 e 公平竞逐）
        val borderSpec = EchoSpatialTouchModel.onLetterTap('e', 195f, 50f, boxes, nowMs = 1_200L)
        assertTrue("borderSpec=$borderSpec", borderSpec.startsWith("r:"))
        val rCost = borderSpec.substringAfter("r:").substringBefore(",").toInt()
        assertTrue("expected near-border cost <= 2200, got $rCost", rCost <= 2200)

        // 连续习惯偏右点按 e 并确认：个人键心 offsetX 应正向收敛且被限幅在 0.26 以内
        var t = 2_000L
        repeat(20) {
            EchoSpatialTouchModel.onLetterTap('e', 175f, 50f, boxes, nowMs = t)
            t += 100L
        }
        EchoSpatialTouchModel.confirmPendingTap()
        val (dx, _) = EchoSpatialTouchModel.offsetOf('e')
        assertTrue("expected positive learned offsetX, got $dx", dx in 0.05f..0.26f)

        // 按错 r 后立刻退格并改按 e：e 的键心应进一步向误触方向微调
        val beforeRetypeDx = EchoSpatialTouchModel.offsetOf('e').first
        EchoSpatialTouchModel.onLetterTap('r', 205f, 50f, boxes, nowMs = t + 100L)
        EchoSpatialTouchModel.onBackspacePressed(nowMs = t + 250L)
        EchoSpatialTouchModel.onLetterTap('e', 150f, 50f, boxes, nowMs = t + 400L)
        val afterRetypeDx = EchoSpatialTouchModel.offsetOf('e').first
        assertTrue(
            "expected retype pull to increase offsetX: before=$beforeRetypeDx after=$afterRetypeDx",
            afterRetypeDx > beforeRetypeDx
        )
        EchoSpatialTouchModel.resetForTest()
    }

    @Test
    fun mixedCnEnContextTriggersAndNeuralPrioritizesOverColloquial() {
        val dockerCtx = EchoPredictionContextParser.parse("我准备用Docker")
        assertTrue(dockerCtx.canTrigger)
        assertEquals("我准备用Docker", dockerCtx.currentClause)

        val numCtx = EchoPredictionContextParser.parse("我买了3")
        assertTrue(numCtx.canTrigger)

        val pureEng = EchoPredictionContextParser.parse("hello world")
        assertFalse(pureEng.canTrigger)

        val otpTrailing = EchoPredictionContextParser.parse("验证码：482910")
        assertFalse(otpTrailing.canTrigger)

        val merged = EchoPredictionMerger.mergeLocal(
            clipboard = listOf("clip1", "clip2"),
            history = listOf("hist1", "hist2", "hist3", "hist4"),
            colloquial = listOf("套话一", "套话二"),
            libime = listOf("神经一", "神经二", "神经三"),
            maxResults = 8,
            preferNeuralOverColloquial = true
        )
        // 神经优先模式：剪贴板至多 1、历史至多 2，神经联想直接排在静态口语库之前
        assertEquals(listOf("clip1", "hist1", "hist2", "神经一", "神经二", "神经三", "套话一", "套话二"), merged)
    }
}
