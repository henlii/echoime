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

@Serializable
enum class EchoModelKind {
    LLM,
    ASR
}

enum class EchoModelUsage {
    LLM,
    ASR,
    VOICE_POLISH,
    CLOUD_PRED
}

@Serializable
data class EchoConfiguredModel(
    val id: String,
    val name: String,
    val kind: EchoModelKind = EchoModelKind.LLM,
    val providerId: String = "",
    val providerName: String = "",
    val baseUrl: String,
    val backupUrl: String = "",
    val apiKey: String = "",
    val model: String,
    val language: String = "zh",
    val timeoutSec: Int = 20
)

/**
 * 统一单模型配置仓库：每条记录对应「一个供应商的一个模型」，与使用处解耦。
 */
object EchoConfiguredModelStore {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    fun parseList(raw: String): List<EchoConfiguredModel> {
        val trimmed = raw.trim()
        if (trimmed.isEmpty()) return emptyList()
        return runCatching { json.decodeFromString<List<EchoConfiguredModel>>(trimmed) }
            .getOrDefault(emptyList())
    }

    fun encodeList(list: List<EchoConfiguredModel>): String = json.encodeToString(list)

    fun loadAll(prefs: AppPrefs.EchoVoice): List<EchoConfiguredModel> {
        val raw = prefs.configuredModelsJson.getValue().trim()
        if (raw.isNotEmpty()) {
            return parseList(raw)
        }
        val migrated = migrateFromLegacy(prefs)
        if (migrated.isNotEmpty()) {
            prefs.configuredModelsJson.setValue(encodeList(migrated))
            syncFlatFields(prefs, migrated)
        }
        return migrated
    }

    private fun migrateFromLegacy(prefs: AppPrefs.EchoVoice): List<EchoConfiguredModel> {
        val list = mutableListOf<EchoConfiguredModel>()
        var seq = 1
        fun pushUnique(
            kind: EchoModelKind,
            providerId: String,
            providerName: String,
            baseUrl: String,
            backupUrl: String,
            apiKey: String,
            model: String,
            language: String,
            timeoutSec: Int
        ): String? {
            val u = baseUrl.trim()
            val m = model.trim()
            if (u.isEmpty() || m.isEmpty()) return null
            val existing = list.firstOrNull {
                it.kind == kind && it.baseUrl.equals(u, ignoreCase = true) && it.model == m
            }
            if (existing != null) return existing.id
            val pname = providerName.trim().ifEmpty { EchoOnlineEndpointCatalog.extractHost(u) }
            val id = "mdl_mig_${seq++}"
            list.add(
                EchoConfiguredModel(
                    id = id,
                    name = if (pname.isNotEmpty()) "$pname · $m" else m,
                    kind = kind,
                    providerId = providerId.trim(),
                    providerName = pname,
                    baseUrl = u,
                    backupUrl = backupUrl.trim(),
                    apiKey = apiKey.trim(),
                    model = m,
                    language = language.trim().ifEmpty { "zh" },
                    timeoutSec = timeoutSec.coerceIn(5, 120)
                )
            )
            return id
        }

        val activeLlmProv = prefs.activeLlmProviderId.getValue().trim()
        val activeAsrProv = prefs.activeAsrProviderId.getValue().trim()
        val savedProviders = EchoModelProviderStore.parseStoredProviders(prefs.modelProvidersJson.getValue())
        for (p in savedProviders) {
            val baseTpl = EchoModelProviderCatalog.BUILTIN_PROVIDERS.firstOrNull { it.id == p.id }
            val pname = p.name.trim().ifEmpty { baseTpl?.name ?: p.id }
            val isActLlm = activeLlmProv.isNotEmpty() && activeLlmProv == p.id
            val isActAsr = activeAsrProv.isNotEmpty() && activeAsrProv == p.id
            if (p.apiKey.isBlank() && p.builtIn && !isActLlm && !isActAsr) continue
            if (isActLlm) {
                val m = prefs.llmModel.getValue().trim().ifEmpty { p.llmModels.firstOrNull().orEmpty() }
                pushUnique(EchoModelKind.LLM, p.id, pname, p.baseUrl, p.backupUrl, p.apiKey, m, p.language, p.timeoutSec)
                    ?.let { prefs.selectedLlmModelId.setValue(it) }
            } else {
                p.llmModels.firstOrNull()?.let { m ->
                    pushUnique(EchoModelKind.LLM, p.id, pname, p.baseUrl, p.backupUrl, p.apiKey, m, p.language, p.timeoutSec)
                }
            }
            if (isActAsr) {
                val m = prefs.asrModel.getValue().trim().ifEmpty { p.asrModels.firstOrNull().orEmpty() }
                pushUnique(EchoModelKind.ASR, p.id, pname, p.baseUrl, p.backupUrl, p.apiKey, m, p.language, p.timeoutSec)
                    ?.let { prefs.selectedAsrModelId.setValue(it) }
            } else if (p.supportsAsr) {
                p.asrModels.firstOrNull()?.let { m ->
                    pushUnique(EchoModelKind.ASR, p.id, pname, p.baseUrl, p.backupUrl, p.apiKey, m, p.language, p.timeoutSec)
                }
            }
        }

        val llmUrl = prefs.llmPrimaryUrl.getValue().trim()
        val llmModel = prefs.llmModel.getValue().trim()
        if (llmUrl.isNotEmpty() && llmModel.isNotEmpty()) {
            val host = EchoOnlineEndpointCatalog.extractHost(llmUrl)
            val tpl = EchoModelProviderCatalog.BUILTIN_PROVIDERS.firstOrNull {
                EchoOnlineEndpointCatalog.extractHost(it.baseUrl) == host
            }
            pushUnique(
                EchoModelKind.LLM,
                tpl?.id ?: "custom",
                tpl?.name ?: host,
                llmUrl,
                prefs.llmBackupUrl.getValue(),
                prefs.llmApiKey.getValue(),
                llmModel,
                "zh",
                prefs.llmTimeoutSec.getValue()
            )?.let {
                if (prefs.selectedLlmModelId.getValue().isBlank()) prefs.selectedLlmModelId.setValue(it)
            }
        }

        val asrUrl = prefs.asrPrimaryUrl.getValue().trim()
        val asrModel = prefs.asrModel.getValue().trim()
        if (asrUrl.isNotEmpty() && asrModel.isNotEmpty()) {
            val host = EchoOnlineEndpointCatalog.extractHost(asrUrl)
            val tpl = EchoModelProviderCatalog.BUILTIN_PROVIDERS.firstOrNull {
                EchoOnlineEndpointCatalog.extractHost(it.baseUrl) == host
            }
            pushUnique(
                EchoModelKind.ASR,
                tpl?.id ?: "custom",
                tpl?.name ?: host,
                asrUrl,
                prefs.asrBackupUrl.getValue(),
                prefs.asrApiKey.getValue(),
                asrModel,
                prefs.asrLanguage.getValue(),
                prefs.asrTimeoutSec.getValue()
            )?.let {
                if (prefs.selectedAsrModelId.getValue().isBlank()) prefs.selectedAsrModelId.setValue(it)
            }
        }
        return list
    }

    fun upsert(prefs: AppPrefs.EchoVoice, item: EchoConfiguredModel): EchoConfiguredModel {
        val list = loadAll(prefs).toMutableList()
        val id = item.id.trim().ifEmpty { "mdl_${System.currentTimeMillis()}" }
        val pname = item.providerName.trim()
        val mdl = item.model.trim()
        val displayName = item.name.trim().ifEmpty {
            if (pname.isNotEmpty()) "$pname · $mdl" else mdl
        }
        val normalized = item.copy(
            id = id,
            name = displayName,
            providerId = item.providerId.trim(),
            providerName = pname,
            baseUrl = item.baseUrl.trim(),
            backupUrl = item.backupUrl.trim(),
            apiKey = item.apiKey.trim(),
            model = mdl,
            language = item.language.trim().ifEmpty { "zh" },
            timeoutSec = item.timeoutSec.coerceIn(5, 120)
        )
        val idx = list.indexOfFirst { it.id == id }
        if (idx >= 0) list[idx] = normalized else list.add(normalized)
        prefs.configuredModelsJson.setValue(encodeList(list))
        syncFlatFields(prefs, list)
        return normalized
    }

    fun delete(prefs: AppPrefs.EchoVoice, id: String) {
        val list = loadAll(prefs).filterNot { it.id == id }
        prefs.configuredModelsJson.setValue(encodeList(list))
        if (prefs.selectedLlmModelId.getValue() == id) {
            prefs.selectedLlmModelId.setValue("")
            prefs.llmPrimaryUrl.setValue("")
            prefs.llmBackupUrl.setValue("")
            prefs.llmApiKey.setValue("")
            prefs.llmModel.setValue("")
        }
        if (prefs.selectedAsrModelId.getValue() == id) {
            prefs.selectedAsrModelId.setValue("")
            prefs.asrPrimaryUrl.setValue("")
            prefs.asrBackupUrl.setValue("")
            prefs.asrApiKey.setValue("")
            prefs.asrModel.setValue("")
        }
        if (prefs.selectedVoicePolishModelId.getValue() == id) {
            prefs.selectedVoicePolishModelId.setValue("")
        }
        if (prefs.selectedCloudPredModelId.getValue() == id) {
            prefs.selectedCloudPredModelId.setValue("")
        }
    }

    fun selectForUsage(prefs: AppPrefs.EchoVoice, usage: EchoModelUsage, modelId: String) {
        val id = modelId.trim()
        val list = loadAll(prefs)
        when (usage) {
            EchoModelUsage.LLM -> {
                prefs.selectedLlmModelId.setValue(id)
                if (id.isEmpty()) {
                    prefs.llmPrimaryUrl.setValue("")
                    prefs.llmBackupUrl.setValue("")
                    prefs.llmApiKey.setValue("")
                    prefs.llmModel.setValue("")
                }
            }
            EchoModelUsage.ASR -> {
                prefs.selectedAsrModelId.setValue(id)
                if (id.isEmpty()) {
                    prefs.asrPrimaryUrl.setValue("")
                    prefs.asrBackupUrl.setValue("")
                    prefs.asrApiKey.setValue("")
                    prefs.asrModel.setValue("")
                } else {
                    prefs.asrEngineMode.setValue("online")
                }
            }
            EchoModelUsage.VOICE_POLISH -> prefs.selectedVoicePolishModelId.setValue(id)
            EchoModelUsage.CLOUD_PRED -> prefs.selectedCloudPredModelId.setValue(id)
        }
        syncFlatFields(prefs, list)
    }

    fun resolveForUsage(prefs: AppPrefs.EchoVoice, usage: EchoModelUsage): EchoConfiguredModel? {
        val list = loadAll(prefs)
        return when (usage) {
            EchoModelUsage.ASR -> {
                val id = prefs.selectedAsrModelId.getValue().trim()
                list.firstOrNull { it.id == id && it.kind == EchoModelKind.ASR }
            }
            EchoModelUsage.LLM -> {
                val id = prefs.selectedLlmModelId.getValue().trim()
                list.firstOrNull { it.id == id && it.kind == EchoModelKind.LLM }
            }
            EchoModelUsage.VOICE_POLISH -> {
                val id = prefs.selectedVoicePolishModelId.getValue().trim()
                list.firstOrNull { it.id == id && it.kind == EchoModelKind.LLM }
                    ?: resolveForUsage(prefs, EchoModelUsage.LLM)
            }
            EchoModelUsage.CLOUD_PRED -> {
                val id = prefs.selectedCloudPredModelId.getValue().trim()
                list.firstOrNull { it.id == id && it.kind == EchoModelKind.LLM }
                    ?: resolveForUsage(prefs, EchoModelUsage.LLM)
            }
        }
    }

    fun describeSelection(prefs: AppPrefs.EchoVoice, usage: EchoModelUsage): String {
        if (usage == EchoModelUsage.ASR && prefs.asrEngineMode.getValue() == "offline") {
            val id = prefs.offlineAsrModelId.getValue().trim()
            return if (id.isEmpty()) "离线端侧（未选择模型）" else "离线端侧 · $id"
        }
        val explicitId = when (usage) {
            EchoModelUsage.LLM -> prefs.selectedLlmModelId.getValue().trim()
            EchoModelUsage.ASR -> prefs.selectedAsrModelId.getValue().trim()
            EchoModelUsage.VOICE_POLISH -> prefs.selectedVoicePolishModelId.getValue().trim()
            EchoModelUsage.CLOUD_PRED -> prefs.selectedCloudPredModelId.getValue().trim()
        }
        val list = loadAll(prefs)
        val exact = list.firstOrNull { it.id == explicitId }
        if (exact != null) return exact.name
        if (usage == EchoModelUsage.VOICE_POLISH || usage == EchoModelUsage.CLOUD_PRED) {
            val fallback = resolveForUsage(prefs, EchoModelUsage.LLM)
            return if (fallback != null) "跟随 AI 助手（${fallback.name}）" else "跟随 AI 助手（未选择）"
        }
        return "未选择"
    }

    private fun syncFlatFields(prefs: AppPrefs.EchoVoice, list: List<EchoConfiguredModel>) {
        val llmId = prefs.selectedLlmModelId.getValue().trim()
        list.firstOrNull { it.id == llmId && it.kind == EchoModelKind.LLM }?.let { m ->
            prefs.llmPrimaryUrl.setValue(m.baseUrl)
            prefs.llmBackupUrl.setValue(m.backupUrl)
            prefs.llmApiKey.setValue(m.apiKey)
            prefs.llmModel.setValue(m.model)
            prefs.llmTimeoutSec.setValue(m.timeoutSec.coerceIn(5, 120))
        }
        val asrId = prefs.selectedAsrModelId.getValue().trim()
        list.firstOrNull { it.id == asrId && it.kind == EchoModelKind.ASR }?.let { m ->
            prefs.asrPrimaryUrl.setValue(m.baseUrl)
            prefs.asrBackupUrl.setValue(m.backupUrl)
            prefs.asrApiKey.setValue(m.apiKey)
            prefs.asrModel.setValue(m.model)
            prefs.asrLanguage.setValue(m.language.ifBlank { "zh" })
            prefs.asrTimeoutSec.setValue(m.timeoutSec.coerceIn(5, 120))
        }
    }
}
