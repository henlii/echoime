/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient.Companion.applyBearerAuth
import org.fcitx.fcitx5.android.echoime.sync.EchoHttpClients
import org.fcitx.fcitx5.android.echoime.sync.EndpointConfig
import org.fcitx.fcitx5.android.echoime.sync.EndpointFailover
import org.fcitx.fcitx5.android.echoime.sync.NonRetryableSyncException
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * 全可配置 OpenAI 兼容大模型客户端（POST /chat/completions）：
 * 用于语音转写后的口语顺句、去口癖与补标点；调用失败时由上层自动回退原始转写。
 */
class EchoLlmClient(
    private val primaryUrl: String,
    private val backupUrl: String = "",
    private val apiKey: String = "",
    timeoutSec: Int = 20,
    baseHttpClient: OkHttpClient = EchoHttpClients.shared
) {

    @Serializable
    private data class ChatMessage(
        val role: String,
        val content: String
    )

    @Serializable
    private data class ChatRequest(
        val model: String,
        val temperature: Double = 0.2,
        val messages: List<ChatMessage>
    )

    @Serializable
    private data class ChatChoice(
        val message: ChatMessage? = null
    )

    @Serializable
    private data class ChatResponse(
        val choices: List<ChatChoice> = emptyList()
    )

    private val httpClient: OkHttpClient = baseHttpClient.newBuilder()
        .connectTimeout(minOf(timeoutSec, 10).coerceAtLeast(3).toLong(), TimeUnit.SECONDS)
        .readTimeout(timeoutSec.coerceIn(5, 120).toLong(), TimeUnit.SECONDS)
        .writeTimeout(timeoutSec.coerceIn(5, 120).toLong(), TimeUnit.SECONDS)
        .build()

    private val failover = EndpointFailover(
        EndpointConfig(
            primaryUrl = primaryUrl,
            backupUrl = backupUrl
        )
    )

    fun polishVoiceText(
        rawText: String,
        model: String,
        systemPrompt: String
    ): Result<String> = runCatching {
        require(rawText.isNotBlank()) { "待润色文本为空" }
        val effectiveModel = model.trim()
        require(effectiveModel.isNotEmpty()) { "未配置大模型名称" }

        val reqPayload = ChatRequest(
            model = effectiveModel,
            temperature = 0.2,
            messages = listOf(
                ChatMessage("system", systemPrompt.trim()),
                ChatMessage("user", rawText.trim())
            )
        )
        val bodyBytes = json.encodeToString(reqPayload).toByteArray(Charsets.UTF_8)

        val attempt = failover.execute(
            requestBlock = { baseUrl ->
                val url = buildChatCompletionsUrl(baseUrl)
                val req = Request.Builder()
                    .url(url)
                    .post(bodyBytes.toRequestBody(MEDIA_TYPE_JSON))
                    .applyBearerAuth(apiKey)
                    .build()
                httpClient.newCall(req).execute()
            },
            handleResponse = { response, _, _ ->
                when (response.code) {
                    in 200..299 -> {
                        val raw = response.body?.string().orEmpty()
                        val parsed = json.decodeFromString<ChatResponse>(raw)
                        val content = parsed.choices.firstOrNull()?.message?.content?.trim().orEmpty()
                        if (content.isEmpty()) rawText else content
                    }
                    401, 403 -> throw NonRetryableSyncException("LLM 认证失败（HTTP ${response.code}）")
                    in 400..499 -> throw NonRetryableSyncException("LLM 请求失败（HTTP ${response.code}）")
                    else -> throw IOException("LLM 服务异常（HTTP ${response.code}）")
                }
            }
        )
        attempt.value
    }

    fun testConnection(): Result<String> = runCatching {
        val attempt = failover.execute(
            requestBlock = { baseUrl ->
                val url = EchoAsrClient.buildModelsUrl(baseUrl)
                val req = Request.Builder()
                    .url(url)
                    .get()
                    .applyBearerAuth(apiKey)
                    .build()
                httpClient.newCall(req).execute()
            },
            handleResponse = { response, endpointUrl, usedBackup ->
                val route = if (usedBackup) "备用地址" else "主地址"
                when (response.code) {
                    in 200..299 -> "连接成功（$route：$endpointUrl，HTTP ${response.code}）"
                    401, 403 -> throw NonRetryableSyncException("认证失败（HTTP ${response.code}），请检查 API Key")
                    404, 405 -> "服务可达（$route：$endpointUrl，HTTP ${response.code}）"
                    in 400..499 -> throw NonRetryableSyncException("请求失败（HTTP ${response.code}）")
                    else -> throw IOException("服务异常（HTTP ${response.code}）")
                }
            }
        )
        attempt.value
    }

    companion object {
        private val MEDIA_TYPE_JSON = "application/json; charset=utf-8".toMediaType()
        private val json = Json {
            ignoreUnknownKeys = true
            encodeDefaults = true
        }

        fun buildChatCompletionsUrl(baseUrl: String): String {
            val trimmed = baseUrl.trim().trimEnd('/')
            require(trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
                "接口地址须以 http:// 或 https:// 开头"
            }
            return if (trimmed.endsWith("/chat/completions", ignoreCase = true)) {
                trimmed
            } else {
                "$trimmed/chat/completions"
            }
        }
    }
}
