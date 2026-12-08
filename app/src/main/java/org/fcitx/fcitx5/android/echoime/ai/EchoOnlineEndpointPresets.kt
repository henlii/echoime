/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import java.net.URI
import java.util.Locale
import java.util.UUID

enum class EchoOnlineEndpointKind {
    ASR,
    LLM
}

/**
 * 在线模型端点预设（同时覆盖 ASR 语音识别与 LLM 大模型）。
 * 内置公开模板仅作快速填表，自定义预设持久化在应用私有偏好中。
 */
@Serializable
data class EchoOnlineEndpointPreset(
    val id: String,
    val kind: EchoOnlineEndpointKind,
    val name: String,
    val primaryUrl: String,
    val backupUrl: String = "",
    val apiKey: String = "",
    val model: String = "",
    val language: String = "",
    val prompt: String = "",
    val timeoutSec: Int = 25,
    val builtIn: Boolean = false,
    val note: String = ""
)

/**
 * 常用公开在线端点模板目录与安全辅助方法（全可配置、不绑定单一厂商）。
 */
object EchoOnlineEndpointCatalog {

    val BUILTIN_ASR_PRESETS: List<EchoOnlineEndpointPreset> = listOf(
        EchoOnlineEndpointPreset(
            id = "builtin_asr_groq",
            kind = EchoOnlineEndpointKind.ASR,
            name = "Groq Whisper（极速）",
            primaryUrl = "https://api.groq.com/openai/v1",
            model = "whisper-large-v3-turbo",
            language = "zh",
            timeoutSec = 20,
            builtIn = true,
            note = "OpenAI 兼容，延迟低"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_asr_siliconflow",
            kind = EchoOnlineEndpointKind.ASR,
            name = "硅基流动 SenseVoice",
            primaryUrl = "https://api.siliconflow.cn/v1",
            model = "FunAudioLLM/SenseVoiceSmall",
            language = "zh",
            timeoutSec = 25,
            builtIn = true,
            note = "国内直连，中文准确度高"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_asr_openai",
            kind = EchoOnlineEndpointKind.ASR,
            name = "OpenAI Transcribe",
            primaryUrl = "https://api.openai.com/v1",
            model = "gpt-4o-mini-transcribe",
            language = "zh",
            timeoutSec = 25,
            builtIn = true,
            note = "OpenAI 官方语音接口"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_asr_selfhosted",
            kind = EchoOnlineEndpointKind.ASR,
            name = "自建 Whisper / FunASR 网关示例",
            primaryUrl = "http://192.168.1.10:8000/v1",
            model = "whisper-1",
            language = "zh",
            timeoutSec = 20,
            builtIn = true,
            note = "请改为你的局域网或自建服务地址"
        )
    )

    val BUILTIN_LLM_PRESETS: List<EchoOnlineEndpointPreset> = listOf(
        EchoOnlineEndpointPreset(
            id = "builtin_llm_deepseek",
            kind = EchoOnlineEndpointKind.LLM,
            name = "DeepSeek Chat",
            primaryUrl = "https://api.deepseek.com/v1",
            model = "deepseek-chat",
            timeoutSec = 20,
            builtIn = true,
            note = "国内直连，中文润色自然"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_llm_siliconflow",
            kind = EchoOnlineEndpointKind.LLM,
            name = "硅基流动 Qwen2.5-7B",
            primaryUrl = "https://api.siliconflow.cn/v1",
            model = "Qwen/Qwen2.5-7B-Instruct",
            timeoutSec = 20,
            builtIn = true,
            note = "轻量快响应，适合短句续写与润色"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_llm_bigmodel",
            kind = EchoOnlineEndpointKind.LLM,
            name = "智谱 GLM-4-Flash",
            primaryUrl = "https://open.bigmodel.cn/api/paas/v4",
            model = "glm-4-flash",
            timeoutSec = 20,
            builtIn = true,
            note = "快模型，国内直连"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_llm_groq",
            kind = EchoOnlineEndpointKind.LLM,
            name = "Groq Llama-3.3-70B",
            primaryUrl = "https://api.groq.com/openai/v1",
            model = "llama-3.3-70b-versatile",
            timeoutSec = 15,
            builtIn = true,
            note = "极速推理"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_llm_openai",
            kind = EchoOnlineEndpointKind.LLM,
            name = "OpenAI GPT-4o-mini",
            primaryUrl = "https://api.openai.com/v1",
            model = "gpt-4o-mini",
            timeoutSec = 20,
            builtIn = true,
            note = "OpenAI 官方轻量模型"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_llm_openrouter",
            kind = EchoOnlineEndpointKind.LLM,
            name = "OpenRouter",
            primaryUrl = "https://openrouter.ai/api/v1",
            model = "openai/gpt-4o-mini",
            timeoutSec = 20,
            builtIn = true,
            note = "多模型聚合路由"
        ),
        EchoOnlineEndpointPreset(
            id = "builtin_llm_selfhosted",
            kind = EchoOnlineEndpointKind.LLM,
            name = "自建 Ollama / vLLM 网关示例",
            primaryUrl = "http://192.168.1.10:11434/v1",
            model = "qwen2.5:7b",
            timeoutSec = 20,
            builtIn = true,
            note = "请改为你的自建 OpenAI 兼容网关地址"
        )
    )

    fun builtInPresetsFor(kind: EchoOnlineEndpointKind): List<EchoOnlineEndpointPreset> =
        when (kind) {
            EchoOnlineEndpointKind.ASR -> BUILTIN_ASR_PRESETS
            EchoOnlineEndpointKind.LLM -> BUILTIN_LLM_PRESETS
        }

    fun isValidHttpUrl(url: String): Boolean {
        val trimmed = url.trim()
        val hasScheme = trimmed.startsWith("http://", ignoreCase = true) ||
            trimmed.startsWith("https://", ignoreCase = true)
        return hasScheme && extractHost(trimmed).isNotEmpty()
    }

    fun extractHost(url: String): String {
        val trimmed = url.trim()
        if (trimmed.isEmpty()) return ""
        return runCatching {
            val uri = URI(trimmed)
            val host = uri.host?.lowercase(Locale.ROOT).orEmpty()
            if (host.isEmpty()) "" else if (uri.port > 0) "$host:${uri.port}" else host
        }.getOrDefault("")
    }

    /**
     * 套用预设时决定 API Key：
     * - 自定义预设直接使用预设自身保存的 Key；
     * - 内置公开模板若与当前主地址同主机则保留现 Key，跨主机则清空以防把 A 厂商密钥误发给 B 厂商。
     */
    fun resolveApiKeyForApply(
        preset: EchoOnlineEndpointPreset,
        currentPrimaryUrl: String,
        currentApiKey: String
    ): String {
        if (!preset.builtIn) return preset.apiKey.trim()
        val oldHost = extractHost(currentPrimaryUrl)
        val newHost = extractHost(preset.primaryUrl)
        return if (oldHost.isNotEmpty() && oldHost == newHost) currentApiKey.trim() else ""
    }
}

/**
 * 在线端点预设持久化与套用工具。
 */
object EchoOnlinePresetStore {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    fun parseCustomPresets(rawJson: String): List<EchoOnlineEndpointPreset> {
        val trimmed = rawJson.trim()
        if (trimmed.isEmpty()) return emptyList()
        return runCatching {
            json.decodeFromString<List<EchoOnlineEndpointPreset>>(trimmed)
                .map { it.copy(builtIn = false) }
        }.getOrDefault(emptyList())
    }

    fun encodeCustomPresets(list: List<EchoOnlineEndpointPreset>): String {
        return json.encodeToString(list.map { it.copy(builtIn = false) })
    }

    fun upsertPreset(
        list: List<EchoOnlineEndpointPreset>,
        preset: EchoOnlineEndpointPreset
    ): List<EchoOnlineEndpointPreset> {
        val normalized = preset.copy(
            id = preset.id.trim().ifEmpty { "custom_${UUID.randomUUID()}" },
            name = preset.name.trim(),
            primaryUrl = preset.primaryUrl.trim(),
            backupUrl = preset.backupUrl.trim(),
            apiKey = preset.apiKey.trim(),
            model = preset.model.trim(),
            language = preset.language.trim(),
            prompt = preset.prompt.trim(),
            timeoutSec = preset.timeoutSec.coerceIn(5, 120),
            builtIn = false
        )
        val idx = list.indexOfFirst { it.id == normalized.id }
        return if (idx >= 0) {
            list.toMutableList().apply { set(idx, normalized) }
        } else {
            list + normalized
        }
    }

    fun deletePreset(
        list: List<EchoOnlineEndpointPreset>,
        id: String
    ): List<EchoOnlineEndpointPreset> = list.filterNot { it.id == id }

    fun allPresetsFor(
        kind: EchoOnlineEndpointKind,
        customList: List<EchoOnlineEndpointPreset>
    ): List<EchoOnlineEndpointPreset> {
        val customs = customList.filter { it.kind == kind }
        val builtIns = EchoOnlineEndpointCatalog.builtInPresetsFor(kind)
        return customs + builtIns
    }

    fun findPresetById(
        id: String,
        kind: EchoOnlineEndpointKind,
        customList: List<EchoOnlineEndpointPreset>
    ): EchoOnlineEndpointPreset? {
        if (id.isBlank()) return null
        return allPresetsFor(kind, customList).firstOrNull { it.id == id }
    }

    fun loadCustom(voicePrefs: AppPrefs.EchoVoice): List<EchoOnlineEndpointPreset> =
        parseCustomPresets(voicePrefs.onlineEndpointPresetsJson.getValue())

    fun saveCustom(voicePrefs: AppPrefs.EchoVoice, preset: EchoOnlineEndpointPreset): EchoOnlineEndpointPreset {
        val current = loadCustom(voicePrefs)
        val targetId = preset.id.trim().ifEmpty { "custom_${UUID.randomUUID()}" }
        val updated = upsertPreset(current, preset.copy(id = targetId))
        voicePrefs.onlineEndpointPresetsJson.setValue(encodeCustomPresets(updated))
        return updated.first { it.id == targetId }
    }

    fun removeCustom(voicePrefs: AppPrefs.EchoVoice, id: String) {
        val current = loadCustom(voicePrefs)
        val updated = deletePreset(current, id)
        voicePrefs.onlineEndpointPresetsJson.setValue(encodeCustomPresets(updated))
        if (voicePrefs.activeAsrPresetId.getValue() == id) {
            voicePrefs.activeAsrPresetId.setValue("")
        }
        if (voicePrefs.activeLlmPresetId.getValue() == id) {
            voicePrefs.activeLlmPresetId.setValue("")
        }
    }

    /**
     * 套用 ASR 预设到当前生效配置；返回 true 表示需要提醒用户补充 API Key。
     */
    fun applyAsrPreset(
        voicePrefs: AppPrefs.EchoVoice,
        preset: EchoOnlineEndpointPreset
    ): Boolean {
        val resolvedKey = EchoOnlineEndpointCatalog.resolveApiKeyForApply(
            preset = preset,
            currentPrimaryUrl = voicePrefs.asrPrimaryUrl.getValue(),
            currentApiKey = voicePrefs.asrApiKey.getValue()
        )
        voicePrefs.asrPrimaryUrl.setValue(preset.primaryUrl.trim())
        voicePrefs.asrBackupUrl.setValue(preset.backupUrl.trim())
        voicePrefs.asrApiKey.setValue(resolvedKey)
        voicePrefs.asrModel.setValue(preset.model.trim())
        if (preset.language.isNotBlank() || !preset.builtIn) {
            voicePrefs.asrLanguage.setValue(preset.language.trim())
        }
        if (!preset.builtIn) {
            voicePrefs.asrPrompt.setValue(preset.prompt.trim())
        }
        voicePrefs.asrTimeoutSec.setValue(preset.timeoutSec.coerceIn(5, 120))
        voicePrefs.activeAsrPresetId.setValue(preset.id)
        return preset.builtIn && resolvedKey.isEmpty()
    }

    /**
     * 套用 LLM 预设到当前生效配置；返回 true 表示需要提醒用户补充 API Key。
     */
    fun applyLlmPreset(
        voicePrefs: AppPrefs.EchoVoice,
        preset: EchoOnlineEndpointPreset
    ): Boolean {
        val resolvedKey = EchoOnlineEndpointCatalog.resolveApiKeyForApply(
            preset = preset,
            currentPrimaryUrl = voicePrefs.llmPrimaryUrl.getValue(),
            currentApiKey = voicePrefs.llmApiKey.getValue()
        )
        voicePrefs.llmPrimaryUrl.setValue(preset.primaryUrl.trim())
        voicePrefs.llmBackupUrl.setValue(preset.backupUrl.trim())
        voicePrefs.llmApiKey.setValue(resolvedKey)
        voicePrefs.llmModel.setValue(preset.model.trim())
        voicePrefs.llmTimeoutSec.setValue(preset.timeoutSec.coerceIn(5, 120))
        voicePrefs.activeLlmPresetId.setValue(preset.id)
        return preset.builtIn && resolvedKey.isEmpty()
    }

    fun snapshotCurrentAsPreset(
        voicePrefs: AppPrefs.EchoVoice,
        kind: EchoOnlineEndpointKind,
        name: String,
        existingId: String? = null
    ): EchoOnlineEndpointPreset {
        val id = existingId?.takeIf { it.isNotBlank() } ?: "custom_${UUID.randomUUID()}"
        return when (kind) {
            EchoOnlineEndpointKind.ASR -> EchoOnlineEndpointPreset(
                id = id,
                kind = EchoOnlineEndpointKind.ASR,
                name = name.trim(),
                primaryUrl = voicePrefs.asrPrimaryUrl.getValue().trim(),
                backupUrl = voicePrefs.asrBackupUrl.getValue().trim(),
                apiKey = voicePrefs.asrApiKey.getValue().trim(),
                model = voicePrefs.asrModel.getValue().trim(),
                language = voicePrefs.asrLanguage.getValue().trim(),
                prompt = voicePrefs.asrPrompt.getValue().trim(),
                timeoutSec = voicePrefs.asrTimeoutSec.getValue().coerceIn(5, 120),
                builtIn = false
            )
            EchoOnlineEndpointKind.LLM -> EchoOnlineEndpointPreset(
                id = id,
                kind = EchoOnlineEndpointKind.LLM,
                name = name.trim(),
                primaryUrl = voicePrefs.llmPrimaryUrl.getValue().trim(),
                backupUrl = voicePrefs.llmBackupUrl.getValue().trim(),
                apiKey = voicePrefs.llmApiKey.getValue().trim(),
                model = voicePrefs.llmModel.getValue().trim(),
                timeoutSec = voicePrefs.llmTimeoutSec.getValue().coerceIn(5, 120),
                builtIn = false
            )
        }
    }

    fun describeActiveEndpoint(
        voicePrefs: AppPrefs.EchoVoice,
        kind: EchoOnlineEndpointKind
    ): String {
        val customs = loadCustom(voicePrefs)
        val url = when (kind) {
            EchoOnlineEndpointKind.ASR -> voicePrefs.asrPrimaryUrl.getValue().trim()
            EchoOnlineEndpointKind.LLM -> voicePrefs.llmPrimaryUrl.getValue().trim()
        }
        val model = when (kind) {
            EchoOnlineEndpointKind.ASR -> voicePrefs.asrModel.getValue().trim()
            EchoOnlineEndpointKind.LLM -> voicePrefs.llmModel.getValue().trim()
        }
        if (url.isEmpty()) return "未配置"
        val activeId = when (kind) {
            EchoOnlineEndpointKind.ASR -> voicePrefs.activeAsrPresetId.getValue()
            EchoOnlineEndpointKind.LLM -> voicePrefs.activeLlmPresetId.getValue()
        }
        val preset = findPresetById(activeId, kind, customs)
        val label = preset?.name ?: EchoOnlineEndpointCatalog.extractHost(url).ifEmpty { url }
        return if (model.isNotEmpty()) "$label · $model" else label
    }
}
