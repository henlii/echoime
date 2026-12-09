/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.fcitx.fcitx5.android.echoime.sync.NonRetryableSyncException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.TimeUnit

class EchoModelProvidersTest {

    @Test
    fun builtinProvidersHaveValidUrlsAndModels() {
        val list = EchoModelProviderCatalog.BUILTIN_PROVIDERS
        assertEquals(11, list.size)
        for (p in list) {
            assertTrue("Invalid URL: ${p.baseUrl}", EchoOnlineEndpointCatalog.isValidHttpUrl(p.baseUrl))
            assertTrue("Empty LLM models: ${p.id}", p.llmModels.isNotEmpty())
        }
    }

    @Test
    fun apiKeyMaskingAndJsonRoundTrip() {
        assertEquals("", EchoModelProviderCatalog.maskApiKey(""))
        assertEquals("••••", EchoModelProviderCatalog.maskApiKey("123456"))
        assertEquals("sk-••••abcd", EchoModelProviderCatalog.maskApiKey("sk-1234567890abcd"))

        val custom = EchoModelProvider(
            id = "custom_1",
            name = "My Gateway",
            baseUrl = "https://api.example.com/v1",
            apiKey = "sk-test-12345678",
            llmModels = listOf("gpt-4o-mini"),
            supportsAsr = true,
            asrModels = listOf("whisper-1")
        )
        val encoded = EchoModelProviderStore.encodeStoredProviders(listOf(custom))
        val decoded = EchoModelProviderStore.parseStoredProviders(encoded)
        assertEquals(1, decoded.size)
        assertEquals("custom_1", decoded[0].id)
        assertEquals("https://api.example.com/v1", decoded[0].baseUrl)
    }

    @Test
    fun modelsUrlNormalizationAndJsonParsing() {
        assertEquals(
            "https://api.example.com/v1/models",
            EchoAsrClient.buildModelsUrl("https://api.example.com/v1/")
        )
        assertEquals(
            "https://api.example.com/v1/models",
            EchoAsrClient.buildModelsUrl("https://api.example.com/v1/chat/completions")
        )
        assertEquals(
            "https://api.example.com/v1/models",
            EchoAsrClient.buildModelsUrl("https://api.example.com/v1/models")
        )

        val openAiModels = EchoLlmClient.parseModelsListJson(
            """{"object":"list","data":[{"id":"gpt-4o-mini"},{"id":"deepseek-chat"},{"id":"gpt-4o-mini"}]}"""
        )
        assertEquals(listOf("deepseek-chat", "gpt-4o-mini"), openAiModels)

        val geminiModels = EchoLlmClient.parseModelsListJson(
            """{"models":[{"name":"models/gemini-2.5-flash"},{"id":"gemini-2.0-flash"}]}"""
        )
        assertEquals(listOf("gemini-2.0-flash", "gemini-2.5-flash"), geminiModels)

        assertTrue(EchoLlmClient.isLikelyAsrModel("whisper-large-v3-turbo"))
        assertTrue(EchoLlmClient.isLikelyAsrModel("FunAudioLLM/SenseVoiceSmall"))
        assertTrue(EchoLlmClient.isLikelyAsrModel("gpt-4o-mini-transcribe"))
        assertFalse(EchoLlmClient.isLikelyAsrModel("deepseek-chat"))
        assertFalse(EchoLlmClient.isLikelyAsrModel("gpt-4o-mini"))
    }

    @Test
    fun fetchModelsSupportsBearerFailoverAndAuthError() {
        val primary = MockWebServer()
        val backup = MockWebServer()
        primary.start()
        backup.start()
        try {
            val http = OkHttpClient.Builder()
                .connectTimeout(2, TimeUnit.SECONDS)
                .readTimeout(2, TimeUnit.SECONDS)
                .build()
            val client = EchoLlmClient(
                primaryUrl = primary.url("/v1").toString(),
                backupUrl = backup.url("/v1").toString(),
                apiKey = "sk-demo-key",
                timeoutSec = 5,
                baseHttpClient = http
            )

            // 主地址 503，自动切备用地址返回模型列表
            primary.enqueue(MockResponse().setResponseCode(503))
            backup.enqueue(
                MockResponse()
                    .setResponseCode(200)
                    .setBody("""{"data":[{"id":"qwen-turbo"},{"id":"whisper-1"}]}""")
            )
            val fetched = client.fetchModels().getOrThrow()
            assertEquals(listOf("qwen-turbo", "whisper-1"), fetched)
            val req = backup.takeRequest()
            assertEquals("/v1/models", req.path)
            assertEquals("Bearer sk-demo-key", req.getHeader("Authorization"))

            // 401 鉴权失败直接返回 NonRetryableSyncException
            val authClient = EchoLlmClient(
                primaryUrl = primary.url("/v1").toString(),
                apiKey = "bad-key",
                timeoutSec = 5,
                baseHttpClient = http
            )
            primary.enqueue(MockResponse().setResponseCode(401))
            val authRes = authClient.fetchModels()
            assertTrue(authRes.isFailure)
            assertTrue(authRes.exceptionOrNull() is NonRetryableSyncException)
        } finally {
            primary.shutdown()
            backup.shutdown()
        }
    }
}
