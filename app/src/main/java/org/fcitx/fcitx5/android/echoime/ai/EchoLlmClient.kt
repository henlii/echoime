/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull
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
    private data class StreamChatRequest(
        val model: String,
        val temperature: Double = 0.3,
        val stream: Boolean = true,
        @SerialName("max_tokens")
        val maxTokens: Int? = null,
        val messages: List<ChatMessage>
    )

    @Serializable
    private data class StreamDelta(
        val content: String? = null
    )

    @Serializable
    private data class StreamChoice(
        val delta: StreamDelta? = null,
        val message: ChatMessage? = null
    )

    @Serializable
    private data class StreamChunkResponse(
        val choices: List<StreamChoice> = emptyList()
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
        systemPrompt: String,
        onCancelReady: ((() -> Unit) -> Unit)? = null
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
                val call = httpClient.newCall(req)
                onCancelReady?.invoke { call.cancel() }
                try {
                    call.execute()
                } catch (e: IOException) {
                    if (call.isCanceled()) {
                        throw NonRetryableSyncException("已取消生成", e)
                    }
                    throw e
                }
            },
            handleResponse = { response, _, _ ->
                when (response.code) {
                    in 200..299 -> {
                        val raw = readBodyBoundedUtf8(response.body, MAX_LLM_RESPONSE_BYTES)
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
                        val raw = readBodyBoundedUtf8(response.body, MAX_LLM_RESPONSE_BYTES)
                        val parsed = json.decodeFromString<ChatResponse>(raw)
                        val content = parsed.choices.firstOrNull()?.message?.content.orEmpty()
                        parsePredictionLines(
                            raw = content,
                            beforeText = maskedBefore,
                            afterPrefix = ctx.afterPrefix,
                            previousClause = EchoPredictionContextParser.maskSensitiveForCloud(ctx.previousClause),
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

    /**
     * 通用 OpenAI 兼容流式对话接口（SSE `stream: true`）：
     * - 支持标准 text/event-stream 逐片流式回调；
     * - 遇到不兼容流式而返回整包 JSON 的网关时自动无缝回退；
     * - 通过 onCancelReady 暴露取消回调供上层随时中断，避免 UI 层直接依赖 OkHttp 类型。
     */
    fun streamChatCompletion(
        systemPrompt: String,
        userContent: String,
        model: String,
        temperature: Double = 0.3,
        maxTokens: Int? = null,
        onCancelReady: ((() -> Unit) -> Unit)? = null,
        onDelta: (accumulatedText: String) -> Unit
    ): Result<String> = runCatching {
        require(userContent.isNotBlank()) { "输入内容为空" }
        val effectiveModel = model.trim()
        require(effectiveModel.isNotEmpty()) { "未配置大模型名称" }

        val reqPayload = StreamChatRequest(
            model = effectiveModel,
            temperature = temperature,
            stream = true,
            maxTokens = maxTokens,
            messages = listOf(
                ChatMessage("system", systemPrompt.trim()),
                ChatMessage("user", userContent.trim())
            )
        )
        val bodyBytes = json.encodeToString(reqPayload).toByteArray(Charsets.UTF_8)

        val attempt = failover.execute(
            requestBlock = { baseUrl ->
                val url = buildChatCompletionsUrl(baseUrl)
                val req = Request.Builder()
                    .url(url)
                    .header("Accept", "text/event-stream, application/json")
                    .post(bodyBytes.toRequestBody(MEDIA_TYPE_JSON))
                    .applyBearerAuth(apiKey)
                    .build()
                val call = httpClient.newCall(req)
                onCancelReady?.invoke { call.cancel() }
                try {
                    call.execute()
                } catch (e: IOException) {
                    if (call.isCanceled()) {
                        throw NonRetryableSyncException("已取消生成", e)
                    }
                    throw e
                }
            },
            handleResponse = { response, _, _ ->
                when (response.code) {
                    in 200..299 -> {
                        val contentType = response.header("Content-Type").orEmpty()
                        val body = response.body ?: throw IOException("LLM 响应体为空")
                        val acc = StringBuilder()
                        if (contentType.contains("text/event-stream", ignoreCase = true)) {
                            val bounded = BoundedInputStream(body.byteStream(), MAX_LLM_RESPONSE_BYTES)
                            java.io.BufferedReader(
                                java.io.InputStreamReader(bounded, Charsets.UTF_8)
                            ).use { reader ->
                                while (true) {
                                    if (Thread.currentThread().isInterrupted) {
                                        throw IOException("已取消生成")
                                    }
                                    val line = reader.readLine() ?: break
                                    val trimmed = line.trim()
                                    if (!trimmed.startsWith("data:")) continue
                                    val payload = trimmed.removePrefix("data:").trim()
                                    if (payload == "[DONE]") break
                                    val piece = parseSseDeltaChunk(payload)
                                    if (!piece.isNullOrEmpty()) {
                                        acc.append(piece)
                                        onDelta(acc.toString())
                                    }
                                }
                            }
                        } else {
                            val raw = readBodyBoundedUtf8(body, MAX_LLM_RESPONSE_BYTES)
                            if (raw.trimStart().startsWith("data:")) {
                                for (line in raw.lineSequence()) {
                                    val trimmed = line.trim()
                                    if (!trimmed.startsWith("data:")) continue
                                    val payload = trimmed.removePrefix("data:").trim()
                                    if (payload == "[DONE]") break
                                    val piece = parseSseDeltaChunk(payload)
                                    if (!piece.isNullOrEmpty()) {
                                        acc.append(piece)
                                    }
                                }
                                if (acc.isNotEmpty()) {
                                    onDelta(acc.toString())
                                }
                            } else {
                                val parsed = json.decodeFromString<ChatResponse>(raw)
                                val content = parsed.choices.firstOrNull()?.message?.content.orEmpty()
                                if (content.isNotEmpty()) {
                                    acc.append(content)
                                    onDelta(acc.toString())
                                }
                            }
                        }
                        val finalText = acc.toString().trim()
                        if (finalText.isEmpty()) {
                            throw IOException("大模型返回内容为空")
                        }
                        finalText
                    }
                    401, 403 -> throw NonRetryableSyncException("LLM 认证失败（HTTP ${response.code}），请检查 API Key")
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

    fun fetchModels(): Result<List<String>> = runCatching {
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
            handleResponse = { response, _, _ ->
                when (response.code) {
                    in 200..299 -> {
                        val raw = readBodyBoundedUtf8(response.body, MAX_MODELS_RESPONSE_BYTES)
                        val models = parseModelsListJson(raw)
                        if (models.isEmpty()) {
                            throw NonRetryableSyncException("接口已连通，但未返回任何模型")
                        }
                        models
                    }
                    401, 403 -> throw NonRetryableSyncException("认证失败（HTTP ${response.code}），请检查 API Key")
                    404, 405 -> throw NonRetryableSyncException("该服务商未开放 /models 列表接口（HTTP ${response.code}），可手动输入模型名")
                    in 400..499 -> throw NonRetryableSyncException("获取模型列表失败（HTTP ${response.code}）")
                    else -> throw IOException("服务异常（HTTP ${response.code}）")
                }
            }
        )
        attempt.value
    }

    private class BoundedInputStream(
        private val delegate: java.io.InputStream,
        private val maxBytes: Int
    ) : java.io.InputStream() {
        private var readBytes = 0

        override fun read(): Int {
            val b = delegate.read()
            if (b != -1) {
                readBytes++
                if (readBytes > maxBytes) throw IOException("LLM 响应体超过上限")
            }
            return b
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            val n = delegate.read(b, off, len)
            if (n > 0) {
                readBytes += n
                if (readBytes > maxBytes) throw IOException("LLM 响应体超过上限")
            }
            return n
        }

        override fun close() {
            delegate.close()
        }
    }

    private fun readBodyBoundedUtf8(body: okhttp3.ResponseBody?, maxBytes: Int): String {
        if (body == null) return ""
        val contentLength = body.contentLength()
        if (contentLength > maxBytes) {
            throw IOException("LLM 响应体超过上限")
        }
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(16 * 1024)
        var total = 0
        body.byteStream().use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                total += n
                if (total > maxBytes) {
                    throw IOException("LLM 响应体超过上限")
                }
                out.write(buf, 0, n)
            }
        }
        return out.toString(Charsets.UTF_8.name())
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

        private val THINK_BLOCK_REGEX = Regex("""<think>[\s\S]*?(?:</think>|$)""", RegexOption.IGNORE_CASE)
        private val TRAILING_PUNCT_TRIM = charArrayOf('，', ',', '。', '.', '！', '!', '？', '?', '；', ';', '：', ':', '、', ' ')

        fun parsePredictionLines(
            raw: String,
            beforeText: String,
            afterPrefix: String = "",
            previousClause: String = "",
            maxResults: Int = 4
        ): List<String> {
            if (raw.isBlank() || maxResults <= 0) return emptyList()
            val cleanedRaw = THINK_BLOCK_REGEX.replace(raw, "").trim()
            if (cleanedRaw.isEmpty()) return emptyList()

            val results = LinkedHashSet<String>()
            val pieces = cleanedRaw.split('\n', '\r', '|')
            val trimmedBefore = beforeText.trim()
            val strippedBefore = trimmedBefore.trimEnd(*TRAILING_PUNCT_TRIM)
            val strippedPrev = previousClause.trim().trimEnd(*TRAILING_PUNCT_TRIM)
            val tailWindow = strippedBefore.takeLast(24)

            for (piece in pieces) {
                if (results.size >= maxResults) break
                var line = LEADING_BULLET_REGEX.replace(piece, "").trim()
                line = line.trim('"', '\'', '“', '”', '‘', '’', '「', '」', '`', ' ')
                if (line.isEmpty()) continue

                // 整句/前句等长复读直接丢弃
                val lineNoPunct = line.trim(*TRAILING_PUNCT_TRIM)
                if (lineNoPunct.isEmpty()) continue
                if (strippedPrev.isNotEmpty() && lineNoPunct == strippedPrev) continue
                if (strippedBefore.isNotEmpty() && lineNoPunct == strippedBefore) continue

                // 去除模型偶然复读的上文末尾（含标点变体）
                if (trimmedBefore.isNotEmpty() && line.startsWith(trimmedBefore)) {
                    line = line.substring(trimmedBefore.length).trimStart(*TRAILING_PUNCT_TRIM).trim()
                } else if (strippedBefore.isNotEmpty() && line.startsWith(strippedBefore)) {
                    line = line.substring(strippedBefore.length).trimStart(*TRAILING_PUNCT_TRIM).trim()
                } else if (strippedPrev.length >= 2 && line.startsWith(strippedPrev)) {
                    line = line.substring(strippedPrev.length).trimStart(*TRAILING_PUNCT_TRIM).trim()
                } else if (tailWindow.isNotEmpty()) {
                    for (len in tailWindow.length downTo 2) {
                        val suffix = tailWindow.takeLast(len)
                        if (line.startsWith(suffix)) {
                            line = line.substring(suffix.length).trimStart(*TRAILING_PUNCT_TRIM).trim()
                            break
                        }
                    }
                }

                if (line.length !in 2..18) continue
                if (afterPrefix.isNotEmpty() && afterPrefix.startsWith(line)) continue
                results.add(line)
            }
            return results.toList()
        }

        fun parseSseDeltaChunk(dataPayload: String): String? {
            val trimmed = dataPayload.trim()
            if (trimmed.isEmpty() || trimmed == "[DONE]") return null
            val parsed = runCatching {
                json.decodeFromString<StreamChunkResponse>(trimmed)
            }.getOrNull() ?: return null
            val choice = parsed.choices.firstOrNull() ?: return null
            return choice.delta?.content ?: choice.message?.content
        }

        private const val MAX_LLM_RESPONSE_BYTES = 1 * 1024 * 1024
        private const val MAX_MODELS_RESPONSE_BYTES = 2 * 1024 * 1024
        private val ASR_MODEL_REGEX = Regex(
            "whisper|asr|transcribe|sensevoice|speech|audio|stt|paraformer|funasr|telespeech|voxtral",
            RegexOption.IGNORE_CASE
        )

        fun isLikelyAsrModel(modelId: String): Boolean = ASR_MODEL_REGEX.containsMatchIn(modelId)

        fun parseModelsListJson(raw: String): List<String> {
            val trimmed = raw.trim()
            if (trimmed.isEmpty()) return emptyList()
            val root = runCatching { json.parseToJsonElement(trimmed) }.getOrNull()
                ?: throw NonRetryableSyncException("模型列表 JSON 解析失败")
            val array: JsonArray = when (root) {
                is JsonArray -> root
                is JsonObject -> {
                    (root["data"] as? JsonArray)
                        ?: (root["models"] as? JsonArray)
                        ?: throw NonRetryableSyncException("响应中未找到模型列表字段（data / models）")
                }
                else -> throw NonRetryableSyncException("模型列表响应格式不支持")
            }
            val seen = LinkedHashSet<String>()
            for (elem in array) {
                val id = when (elem) {
                    is JsonPrimitive -> elem.contentOrNull?.trim()
                    is JsonObject -> {
                        val directId = (elem["id"] as? JsonPrimitive)?.contentOrNull?.trim()
                        if (!directId.isNullOrEmpty()) {
                            directId
                        } else {
                            (elem["name"] as? JsonPrimitive)?.contentOrNull?.trim()
                                ?.removePrefix("models/")
                                ?.trim()
                        }
                    }
                    else -> null
                }
                if (!id.isNullOrEmpty()) {
                    seen.add(id)
                }
            }
            return seen.sortedWith(compareBy<String> { it.lowercase() }.thenBy { it })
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
