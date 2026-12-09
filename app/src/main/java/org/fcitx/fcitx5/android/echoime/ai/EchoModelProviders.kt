/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.fcitx.fcitx5.android.data.prefs.AppPrefs

@Serializable
data class EchoModelProvider(
    val id: String,
    val name: String,
    val baseUrl: String,
    val backupUrl: String = "",
    val apiKey: String = "",
    val llmModels: List<String> = emptyList(),
    val asrModels: List<String> = emptyList(),
    val supportsLlm: Boolean = true,
    val supportsAsr: Boolean = false,
    val language: String = "zh",
    val timeoutSec: Int = 20,
    val builtIn: Boolean = false,
    val note: String = ""
)

/**
 * 与桌面端逐项对齐的 11 家内置公开 Provider 目录（全可配置、不绑定单一厂商）。
 */
object EchoModelProviderCatalog {

    val BUILTIN_PROVIDERS: List<EchoModelProvider> = listOf(
        EchoModelProvider(
            id = "siliconflow",
            name = "硅基流动 SiliconFlow",
            baseUrl = "https://api.siliconflow.cn/v1",
            llmModels = listOf("Qwen/Qwen2.5-7B-Instruct", "deepseek-ai/DeepSeek-V3", "Qwen/Qwen3-8B"),
            asrModels = listOf("FunAudioLLM/SenseVoiceSmall", "TeleAI/TeleSpeechASR"),
            supportsAsr = true,
            builtIn = true,
            note = "国内直连，同时支持语音识别与大模型"
        ),
        EchoModelProvider(
            id = "deepseek",
            name = "DeepSeek",
            baseUrl = "https://api.deepseek.com/v1",
            llmModels = listOf("deepseek-chat", "deepseek-reasoner"),
            builtIn = true,
            note = "国内直连，中文润色自然"
        ),
        EchoModelProvider(
            id = "openai",
            name = "OpenAI",
            baseUrl = "https://api.openai.com/v1",
            llmModels = listOf("gpt-4o-mini", "gpt-4.1-mini", "gpt-4.1-nano"),
            asrModels = listOf("gpt-4o-mini-transcribe", "whisper-1"),
            supportsAsr = true,
            builtIn = true,
            note = "OpenAI 官方兼容接口"
        ),
        EchoModelProvider(
            id = "groq",
            name = "Groq",
            baseUrl = "https://api.groq.com/openai/v1",
            llmModels = listOf("llama-3.3-70b-versatile", "qwen-qwq-32b"),
            asrModels = listOf("whisper-large-v3-turbo", "whisper-large-v3"),
            supportsAsr = true,
            builtIn = true,
            note = "超低延迟推理与语音识别"
        ),
        EchoModelProvider(
            id = "dashscope",
            name = "阿里百炼 DashScope",
            baseUrl = "https://dashscope.aliyuncs.com/compatible-mode/v1",
            llmModels = listOf("qwen-turbo", "qwen-plus", "qwen-max"),
            builtIn = true,
            note = "阿里云通义千问 OpenAI 兼容模式"
        ),
        EchoModelProvider(
            id = "bigmodel",
            name = "智谱 BigModel",
            baseUrl = "https://open.bigmodel.cn/api/paas/v4",
            llmModels = listOf("glm-4-flash", "glm-4-air", "glm-4-plus"),
            builtIn = true,
            note = "国内直连，轻量快模型"
        ),
        EchoModelProvider(
            id = "volcengine",
            name = "火山方舟 Ark",
            baseUrl = "https://ark.cn-beijing.volces.com/api/v3",
            llmModels = listOf("doubao-1-5-lite-32k-250115", "doubao-1-5-pro-32k-250115"),
            builtIn = true,
            note = "字节豆包（可填推理接入点 ep-...）"
        ),
        EchoModelProvider(
            id = "moonshot",
            name = "Moonshot Kimi",
            baseUrl = "https://api.moonshot.cn/v1",
            llmModels = listOf("moonshot-v1-8k", "kimi-k2-0711-preview"),
            builtIn = true,
            note = "国内直连，长文润色友好"
        ),
        EchoModelProvider(
            id = "gemini",
            name = "Google Gemini",
            baseUrl = "https://generativelanguage.googleapis.com/v1beta/openai",
            llmModels = listOf("gemini-2.5-flash", "gemini-2.0-flash"),
            builtIn = true,
            note = "Google OpenAI 兼容端点"
        ),
        EchoModelProvider(
            id = "openrouter",
            name = "OpenRouter",
            baseUrl = "https://openrouter.ai/api/v1",
            llmModels = listOf(
                "openai/gpt-4o-mini",
                "google/gemini-2.5-flash",
                "anthropic/claude-3.5-haiku"
            ),
            builtIn = true,
            note = "多厂商模型聚合网关"
        ),
        EchoModelProvider(
            id = "ollama",
            name = "Ollama / 本地服务",
            baseUrl = "http://127.0.0.1:11434/v1",
            llmModels = listOf("qwen2.5:7b", "llama3.2:latest", "gemma3:4b"),
            asrModels = listOf("whisper-1"),
            supportsAsr = true,
            builtIn = true,
            note = "本地或局域网自建 OpenAI 兼容服务"
        )
    )

    fun maskApiKey(key: String): String {
        val trimmed = key.trim()
        if (trimmed.isEmpty()) return ""
        if (trimmed.length <= 8) return "••••"
        return "${trimmed.take(3)}••••${trimmed.takeLast(4)}"
    }
}

object EchoModelProviderStore {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    fun parseStoredProviders(raw: String): List<EchoModelProvider> {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return emptyList()
        return runCatching { json.decodeFromString<List<EchoModelProvider>>(trimmed) }
            .getOrDefault(emptyList())
    }

    fun encodeStoredProviders(list: List<EchoModelProvider>): String =
        json.encodeToString(list)

    fun loadAll(prefs: AppPrefs.EchoVoice): List<EchoModelProvider> {
        val savedList = parseStoredProviders(prefs.modelProvidersJson.getValue())
        val merged = EchoModelProviderCatalog.BUILTIN_PROVIDERS.toMutableList()

        for (saved in savedList) {
            val idx = merged.indexOfFirst { it.id == saved.id }
            if (idx >= 0) {
                val base = merged[idx]
                merged[idx] = base.copy(
                    baseUrl = saved.baseUrl.trim().ifEmpty { base.baseUrl },
                    backupUrl = saved.backupUrl.trim(),
                    apiKey = saved.apiKey.trim(),
                    llmModels = saved.llmModels.ifEmpty { base.llmModels },
                    asrModels = saved.asrModels.ifEmpty { base.asrModels },
                    supportsAsr = saved.supportsAsr,
                    language = saved.language.trim().ifEmpty { base.language },
                    timeoutSec = saved.timeoutSec.coerceIn(5, 120),
                    builtIn = true
                )
            } else {
                merged.add(saved.copy(builtIn = false))
            }
        }

        val anyConfigured = merged.any { it.apiKey.isNotBlank() || !it.builtIn }
        if (!anyConfigured) {
            attachLegacyEndpoint(
                merged,
                prefs.llmPrimaryUrl.getValue(),
                prefs.llmApiKey.getValue(),
                prefs.llmModel.getValue(),
                isAsr = false
            )
            attachLegacyEndpoint(
                merged,
                prefs.asrPrimaryUrl.getValue(),
                prefs.asrApiKey.getValue(),
                prefs.asrModel.getValue(),
                isAsr = true
            )
        }
        return merged
    }

    private fun attachLegacyEndpoint(
        merged: MutableList<EchoModelProvider>,
        url: String,
        key: String,
        model: String,
        isAsr: Boolean
    ) {
        val host = EchoOnlineEndpointCatalog.extractHost(url)
        if (host.isEmpty()) return
        val idx = merged.indexOfFirst { EchoOnlineEndpointCatalog.extractHost(it.baseUrl) == host }
        if (idx >= 0) {
            val p = merged[idx]
            val newKey = p.apiKey.ifBlank { key.trim() }
            val m = model.trim()
            val newLlm = if (!isAsr && m.isNotEmpty() && m !in p.llmModels) listOf(m) + p.llmModels else p.llmModels
            val newAsr = if (isAsr && m.isNotEmpty() && m !in p.asrModels) listOf(m) + p.asrModels else p.asrModels
            merged[idx] = p.copy(
                apiKey = newKey,
                llmModels = newLlm,
                asrModels = newAsr,
                supportsAsr = p.supportsAsr || isAsr
            )
        } else if (merged.none { it.id == "legacy_custom" }) {
            merged.add(
                EchoModelProvider(
                    id = "legacy_custom",
                    name = "已有自定义服务 ($host)",
                    baseUrl = url.trim(),
                    apiKey = key.trim(),
                    llmModels = if (!isAsr && model.isNotBlank()) listOf(model.trim()) else emptyList(),
                    asrModels = if (isAsr && model.isNotBlank()) listOf(model.trim()) else emptyList(),
                    supportsAsr = isAsr,
                    builtIn = false,
                    note = "从已有端点配置自动迁移"
                )
            )
        }
    }

    fun upsertProvider(prefs: AppPrefs.EchoVoice, provider: EchoModelProvider): EchoModelProvider {
        val list = parseStoredProviders(prefs.modelProvidersJson.getValue()).toMutableList()
        val id = provider.id.trim().ifEmpty { "custom_${System.currentTimeMillis()}" }
        val isBuiltIn = EchoModelProviderCatalog.BUILTIN_PROVIDERS.any { it.id == id }
        val normalized = provider.copy(
            id = id,
            name = provider.name.trim().ifEmpty { id },
            baseUrl = provider.baseUrl.trim(),
            backupUrl = provider.backupUrl.trim(),
            apiKey = provider.apiKey.trim(),
            language = provider.language.trim().ifEmpty { "zh" },
            timeoutSec = provider.timeoutSec.coerceIn(5, 120),
            builtIn = isBuiltIn
        )
        val idx = list.indexOfFirst { it.id == id }
        if (idx >= 0) list[idx] = normalized else list.add(normalized)
        prefs.modelProvidersJson.setValue(encodeStoredProviders(list))

        if (prefs.activeLlmProviderId.getValue() == id) {
            prefs.llmPrimaryUrl.setValue(normalized.baseUrl)
            prefs.llmBackupUrl.setValue(normalized.backupUrl)
            prefs.llmApiKey.setValue(normalized.apiKey)
            prefs.llmTimeoutSec.setValue(normalized.timeoutSec)
        }
        if (prefs.activeAsrProviderId.getValue() == id) {
            prefs.asrPrimaryUrl.setValue(normalized.baseUrl)
            prefs.asrBackupUrl.setValue(normalized.backupUrl)
            prefs.asrApiKey.setValue(normalized.apiKey)
            prefs.asrLanguage.setValue(normalized.language)
            prefs.asrTimeoutSec.setValue(normalized.timeoutSec)
        }
        return normalized
    }

    fun deleteOrResetProvider(prefs: AppPrefs.EchoVoice, id: String) {
        val isBuiltIn = EchoModelProviderCatalog.BUILTIN_PROVIDERS.any { it.id == id }
        val list = parseStoredProviders(prefs.modelProvidersJson.getValue()).filterNot { it.id == id }
        prefs.modelProvidersJson.setValue(encodeStoredProviders(list))
        if (!isBuiltIn) {
            if (prefs.activeLlmProviderId.getValue() == id) {
                prefs.activeLlmProviderId.setValue("")
            }
            if (prefs.activeAsrProviderId.getValue() == id) {
                prefs.activeAsrProviderId.setValue("")
            }
        }
    }

    fun activateAsLlm(prefs: AppPrefs.EchoVoice, provider: EchoModelProvider, model: String) {
        val m = model.trim().ifEmpty { provider.llmModels.firstOrNull().orEmpty() }
        val nextModels = if (m.isNotEmpty() && m !in provider.llmModels) {
            listOf(m) + provider.llmModels
        } else {
            provider.llmModels
        }
        val saved = upsertProvider(prefs, provider.copy(llmModels = nextModels))
        prefs.llmPrimaryUrl.setValue(saved.baseUrl)
        prefs.llmBackupUrl.setValue(saved.backupUrl)
        prefs.llmApiKey.setValue(saved.apiKey)
        prefs.llmModel.setValue(m)
        prefs.llmTimeoutSec.setValue(saved.timeoutSec)
        prefs.activeLlmProviderId.setValue(saved.id)
    }

    fun activateAsAsr(
        prefs: AppPrefs.EchoVoice,
        provider: EchoModelProvider,
        model: String,
        language: String = provider.language
    ) {
        val m = model.trim().ifEmpty { provider.asrModels.firstOrNull() ?: "whisper-1" }
        val nextModels = if (m.isNotEmpty() && m !in provider.asrModels) {
            listOf(m) + provider.asrModels
        } else {
            provider.asrModels
        }
        val saved = upsertProvider(
            prefs,
            provider.copy(
                supportsAsr = true,
                asrModels = nextModels,
                language = language.trim().ifEmpty { "zh" }
            )
        )
        prefs.asrEngineMode.setValue("online")
        prefs.asrPrimaryUrl.setValue(saved.baseUrl)
        prefs.asrBackupUrl.setValue(saved.backupUrl)
        prefs.asrApiKey.setValue(saved.apiKey)
        prefs.asrModel.setValue(m)
        prefs.asrLanguage.setValue(saved.language)
        prefs.asrTimeoutSec.setValue(saved.timeoutSec)
        prefs.activeAsrProviderId.setValue(saved.id)
    }

    fun describeActiveLlm(prefs: AppPrefs.EchoVoice): String {
        val url = prefs.llmPrimaryUrl.getValue().trim()
        if (url.isEmpty()) return "未配置"
        val id = prefs.activeLlmProviderId.getValue().trim()
        val name = loadAll(prefs).firstOrNull { it.id == id }?.name
            ?: EchoOnlineEndpointCatalog.extractHost(url).ifEmpty { url }
        val model = prefs.llmModel.getValue().trim().ifEmpty { "默认模型" }
        return "$name · $model"
    }

    fun describeActiveAsr(prefs: AppPrefs.EchoVoice): String {
        if (prefs.asrEngineMode.getValue() == "offline") {
            val id = prefs.offlineAsrModelId.getValue().trim().ifEmpty { "未选择模型" }
            return "离线端侧 · $id"
        }
        val url = prefs.asrPrimaryUrl.getValue().trim()
        if (url.isEmpty()) return "在线 API · 未配置"
        val id = prefs.activeAsrProviderId.getValue().trim()
        val name = loadAll(prefs).firstOrNull { it.id == id }?.name
            ?: EchoOnlineEndpointCatalog.extractHost(url).ifEmpty { url }
        val model = prefs.asrModel.getValue().trim().ifEmpty { "whisper-1" }
        return "在线 · $name · $model"
    }
}
