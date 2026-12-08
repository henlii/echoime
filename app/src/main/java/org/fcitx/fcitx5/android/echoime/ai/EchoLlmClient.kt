/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.SerialName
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
    private data class PredictChatRequest(
        val model: String,
        val temperature: Double = 0.3,
        @SerialName("max_tokens")
        val maxTokens: Int = 96,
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

    private val fastPredictHttpClient: OkHttpClient = baseHttpClient.newBuilder()
        .connectTimeout(3L, TimeUnit.SECONDS)
        .readTimeout(4L, TimeUnit.SECONDS)
        .writeTimeout(3L, TimeUnit.SECONDS)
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

    /**
     * 第四层：调用用户自配的 OpenAI 兼容快模型异步预测 3～4 条中文短句。
     * 所有上文与可选剪贴板在发出前均做敏感字段脱敏。
     */
    fun predictShortSentences(
        ctx: PredictionContextSnapshot,
        model: String,
        includeClipboard: Boolean,
        localHints: List<String> = emptyList(),
        maxResults: Int = 4
    ): Result<List<String>> = runCatching {
        val effectiveModel = model.trim()
        require(effectiveModel.isNotEmpty()) { "未配置大模型名称" }
        val maskedBefore = EchoPredictionContextParser.maskSensitiveForCloud(ctx.rawBefore)
        require(maskedBefore.isNotBlank()) { "预测上文为空" }

        val userPrompt = buildString {
            append("场景：").append(ctx.scene.zhLabel).append('\n')
            append("上文：").append(maskedBefore)
            if (ctx.afterPrefix.isNotEmpty()) {
                append("\n光标后文：").append(EchoPredictionContextParser.maskSensitiveForCloud(ctx.afterPrefix))
            }
            if (localHints.isNotEmpty()) {
                val maskedHints = localHints.take(2)
                    .map { EchoPredictionContextParser.maskSensitiveForCloud(it) }
                    .filter { it.isNotBlank() }
                if (maskedHints.isNotEmpty()) {
                    append("\n常用表达参考：").append(maskedHints.joinToString("、"))
                }
            }
            if (includeClipboard) {
                val clip = ctx.clipboardSnippets.firstOrNull()?.text?.trim().orEmpty()
                if (clip.isNotEmpty() && !EchoPredictionContextParser.hasSecretPattern(clip)) {
                    val maskedClip = EchoPredictionContextParser.maskSensitiveForCloud(clip.take(100))
                    append("\n最近剪贴板：").append(maskedClip)
                }
            }
        }

        val reqPayload = PredictChatRequest(
            model = effectiveModel,
            temperature = 0.3,
            maxTokens = 96,
            messages = listOf(
                ChatMessage("system", SHORT_SENTENCE_SYSTEM_PROMPT),
                ChatMessage("user", userPrompt)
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
                fastPredictHttpClient.newCall(req).execute()
            },
            handleResponse = { response, _, _ ->
                when (response.code) {
                    in 200..299 -> {
                        val raw = response.body?.string().orEmpty()
                        val parsed = json.decodeFromString<ChatResponse>(raw)
                        val content = parsed.choices.firstOrNull()?.message?.content.orEmpty()
                        parsePredictionLines(
                            raw = content,
                            beforeText = ctx.rawBefore,
                            afterPrefix = ctx.afterPrefix,
                            maxResults = maxResults
                        )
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

        private const val SHORT_SENTENCE_SYSTEM_PROMPT =
            "你是中文手机输入法的短句预测引擎。根据用户当前输入框里的上文（可能以标点结尾）、输入场景及可选参考信息，直接预测用户接下来最可能继续输入的 3 到 4 条自然中文短句。要求：每条 3 到 14 个字，直接衔接上文不重复上文末尾，口语自然简洁，每行一条，不要编号、不要引号、不要解释。"

        private val LEADING_BULLET_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*|[-*•·]\s*)+""")

        fun parsePredictionLines(
            raw: String,
            beforeText: String,
            afterPrefix: String = "",
            maxResults: Int = 4
        ): List<String> {
            if (raw.isBlank() || maxResults <= 0) return emptyList()
            val results = LinkedHashSet<String>()
            val pieces = raw.split('\n', '\r', '|', '；')
            val tailWindow = beforeText.takeLast(12)

            for (piece in pieces) {
                if (results.size >= maxResults) break
                var line = LEADING_BULLET_REGEX.replace(piece, "").trim()
                line = line.trim('"', '\'', '“', '”', '‘', '’', '「', '」', '`', ' ')
                if (line.isEmpty()) continue

                // 去除模型偶然复读的上文末尾
                if (tailWindow.isNotEmpty()) {
                    var stripped = false
                    for (len in tailWindow.length downTo 2) {
                        val suffix = tailWindow.takeLast(len)
                        if (line.startsWith(suffix) && line.length > suffix.length) {
                            line = line.substring(suffix.length).trim()
                            stripped = true
                            break
                        }
                    }
                    if (!stripped && beforeText.isNotEmpty() && line.startsWith(beforeText) && line.length > beforeText.length) {
                        line = line.substring(beforeText.length).trim()
                    }
                }

                if (line.length !in 2..18) continue
                if (afterPrefix.isNotEmpty() && afterPrefix.startsWith(line)) continue
                results.add(line)
            }
            return results.toList()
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
