/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime

import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointKind
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointPreset
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlinePresetStore
import org.fcitx.fcitx5.android.echoime.voice.EchoAudioRecorder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EchoOnlineEndpointPresetsTest {

    @Test
    fun builtInPresetsHaveValidHttpUrlsAndDistinctIds() {
        val asr = EchoOnlineEndpointCatalog.BUILTIN_ASR_PRESETS
        val llm = EchoOnlineEndpointCatalog.BUILTIN_LLM_PRESETS
        assertTrue(asr.isNotEmpty())
        assertTrue(llm.isNotEmpty())

        val all = asr + llm
        assertEquals(all.size, all.map { it.id }.toSet().size)
        for (preset in all) {
            assertTrue("Invalid URL: ${preset.primaryUrl}", EchoOnlineEndpointCatalog.isValidHttpUrl(preset.primaryUrl))
            assertTrue(preset.name.isNotBlank())
            assertTrue(preset.builtIn)
        }
    }

    @Test
    fun resolveApiKeyClearsOnCrossHostBuiltInTemplateAndPreservesSameHostOrCustom() {
        val groqBuiltIn = EchoOnlineEndpointCatalog.BUILTIN_ASR_PRESETS.first { it.id == "builtin_asr_groq" }
        // 跨主机套用内置模板：清空旧厂商 Key
        assertEquals(
            "",
            EchoOnlineEndpointCatalog.resolveApiKeyForApply(
                preset = groqBuiltIn,
                currentPrimaryUrl = "https://api.openai.com/v1",
                currentApiKey = "sk-openai-secret"
            )
        )
        // 同主机套用内置模板：保留当前 Key
        assertEquals(
            "gsk-same-host",
            EchoOnlineEndpointCatalog.resolveApiKeyForApply(
                preset = groqBuiltIn,
                currentPrimaryUrl = "https://api.groq.com/openai/v1",
                currentApiKey = "gsk-same-host"
            )
        )
        // 自定义预设：直接使用自定义预设内保存的 Key
        val custom = EchoOnlineEndpointPreset(
            id = "custom_1",
            kind = EchoOnlineEndpointKind.ASR,
            name = "我的网关",
            primaryUrl = "https://asr.example.com/v1",
            apiKey = "my-custom-key",
            model = "whisper-1",
            builtIn = false
        )
        assertEquals(
            "my-custom-key",
            EchoOnlineEndpointCatalog.resolveApiKeyForApply(
                preset = custom,
                currentPrimaryUrl = "https://api.openai.com/v1",
                currentApiKey = "sk-old"
            )
        )
    }

    @Test
    fun presetStoreRoundTripsUpsertsDeletesAndOrdersCustomFirst() {
        assertTrue(EchoOnlinePresetStore.parseCustomPresets("").isEmpty())
        assertTrue(EchoOnlinePresetStore.parseCustomPresets("{broken json").isEmpty())

        val p1 = EchoOnlineEndpointPreset(
            id = "custom_asr_1",
            kind = EchoOnlineEndpointKind.ASR,
            name = "自建 ASR",
            primaryUrl = "http://192.168.1.10:8000/v1",
            apiKey = "tok-1",
            model = "whisper-1",
            language = "zh",
            timeoutSec = 15,
            builtIn = true // 应被强制归一化为 false
        )
        var list = EchoOnlinePresetStore.upsertPreset(emptyList(), p1)
        assertEquals(1, list.size)
        assertFalse(list.first().builtIn)

        val encoded = EchoOnlinePresetStore.encodeCustomPresets(list)
        val decoded = EchoOnlinePresetStore.parseCustomPresets(encoded)
        assertEquals(1, decoded.size)
        assertEquals("自建 ASR", decoded.first().name)
        assertEquals("tok-1", decoded.first().apiKey)

        // 更新同 id
        list = EchoOnlinePresetStore.upsertPreset(decoded, p1.copy(name = "自建 ASR v2", timeoutSec = 200))
        assertEquals(1, list.size)
        assertEquals("自建 ASR v2", list.first().name)
        assertEquals(120, list.first().timeoutSec)

        // 合并排序：自定义排在内置模板前
        val merged = EchoOnlinePresetStore.allPresetsFor(EchoOnlineEndpointKind.ASR, list)
        assertEquals("custom_asr_1", merged.first().id)
        assertTrue(merged.size == 1 + EchoOnlineEndpointCatalog.BUILTIN_ASR_PRESETS.size)

        // 删除
        val afterDelete = EchoOnlinePresetStore.deletePreset(list, "custom_asr_1")
        assertTrue(afterDelete.isEmpty())
    }

    @Test
    fun recorderStopWithoutWavReturnsEmptyWhenIdle() {
        val recorder = EchoAudioRecorder()
        assertEquals(EchoAudioRecorder.StopResult.Empty, recorder.stop(encodeWav = false))
        assertEquals(EchoAudioRecorder.StopResult.Empty, recorder.stopAndEncodeWav())
    }
}
