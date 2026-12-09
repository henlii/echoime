/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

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
}
