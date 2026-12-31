/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import org.fcitx.fcitx5.android.echoime.sync.EchoHttpClients
import org.fcitx.fcitx5.android.echoime.sync.EndpointConfig
import org.fcitx.fcitx5.android.echoime.sync.EndpointFailover
import org.fcitx.fcitx5.android.echoime.sync.NonRetryableSyncException
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * 全可配置 OpenAI 兼容语音识别客户端（POST /audio/transcriptions）：
 * 支持主备端点故障转移（401/403 不误切），兼容标准 JSON {"text":"..."} 与纯文本响应。
 */
class EchoAsrClient(
    private val primaryUrl: String,
    private val backupUrl: String = "",
    private val apiKey: String = "",
    timeoutSec: Int = 25,
    baseHttpClient: OkHttpClient = EchoHttpClients.shared
) {

    data class TranscriptionResult(
        val text: String,
        val endpoint: String,
        val usedBackup: Boolean
    )

    @Serializable
    private data class OpenAiTranscriptionResponse(
        val text: String = ""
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

    fun transcribeWav(
        wavBytes: ByteArray,
        model: String,
        language: String = "",
        prompt: String = "",
        fileName: String = "voice.wav",
        onCancelReady: ((() -> Unit) -> Unit)? = null
    ): Result<TranscriptionResult> = runCatching {
        require(wavBytes.isNotEmpty()) { "音频数据为空" }
        val effectiveModel = model.trim().ifEmpty { "whisper-1" }

        val attempt = failover.execute(
            requestBlock = { baseUrl ->
                val url = buildTranscriptionsUrl(baseUrl)
                val multipart = MultipartBody.Builder()
                    .setType(MultipartBody.FORM)
                    .addFormDataPart(
                        "file",
                        fileName,
                        wavBytes.toRequestBody(MEDIA_TYPE_WAV)
                    )
                    .addFormDataPart("model", effectiveModel)
                    .addFormDataPart("response_format", "json")
                    .apply {
                        val lang = language.trim()
                        if (lang.isNotEmpty() && !lang.equals("auto", ignoreCase = true)) {
                            addFormDataPart("language", lang)
                        }
                        if (prompt.isNotBlank()) {
                            addFormDataPart("prompt", prompt.trim())
                        }
                    }
                    .build()

                val req = Request.Builder()
                    .url(url)
                    .post(multipart)
                    .applyBearerAuth(apiKey)
                    .build()
                val call = httpClient.newCall(req)
                onCancelReady?.invoke { call.cancel() }
                try {
                    call.execute()
                } catch (e: IOException) {
                    if (call.isCanceled()) {
                        throw NonRetryableSyncException("已取消转写", e)
                    }
                    throw e
                }
            },
            handleResponse = { response, endpointUrl, usedBackup ->
                when (response.code) {
                    in 200..299 -> {
                        val raw = readBodyBoundedUtf8(response.body, MAX_JSON_RESPONSE_BYTES).trim()
                        val text = parseTranscriptionText(raw)
                        TranscriptionResult(
                            text = text,
                            endpoint = endpointUrl,
                            usedBackup = usedBackup
                        )
                    }
                    401, 403 -> throw NonRetryableSyncException("ASR 认证失败（HTTP ${response.code}），请检查 API Key")
                    in 400..499 -> {
                        val errSnippet = readBodyBoundedUtf8(
                            response.body,
                            MAX_ERROR_BODY_BYTES,
                            throwOnExceed = false
                        ).take(160)
                        throw NonRetryableSyncException("ASR 请求失败（HTTP ${response.code}）：$errSnippet")
                    }
                    else -> throw IOException("ASR 服务异常（HTTP ${response.code}）")
                }
            }
        )
        attempt.value
    }

    fun testConnection(): Result<String> = runCatching {
        val attempt = failover.execute(
            requestBlock = { baseUrl ->
                val url = buildModelsUrl(baseUrl)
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
                    404, 405 -> "服务可达（$route：$endpointUrl，HTTP ${response.code}，请确认兼容 /audio/transcriptions）"
                    in 400..499 -> throw NonRetryableSyncException("请求失败（HTTP ${response.code}）")
                    else -> throw IOException("服务异常（HTTP ${response.code}）")
                }
            }
        )
        attempt.value
    }

    private fun readBodyBoundedUtf8(
        body: okhttp3.ResponseBody?,
        maxBytes: Int,
        throwOnExceed: Boolean = true
    ): String {
        if (body == null) return ""
        val contentLength = body.contentLength()
        if (throwOnExceed && contentLength > maxBytes) {
            throw IOException("ASR 响应体超过上限")
        }
        val out = java.io.ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        body.byteStream().use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                if (total + n > maxBytes) {
                    if (throwOnExceed) {
                        throw IOException("ASR 响应体超过上限")
                    }
                    val allow = maxBytes - total
                    if (allow > 0) out.write(buf, 0, allow)
                    break
                }
                out.write(buf, 0, n)
                total += n
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }

    companion object {
        private const val MAX_JSON_RESPONSE_BYTES = 2 * 1024 * 1024
        private const val MAX_ERROR_BODY_BYTES = 4 * 1024
        private val MEDIA_TYPE_WAV = "audio/wav".toMediaType()
        private val json = Json { ignoreUnknownKeys = true }

        fun buildTranscriptionsUrl(baseUrl: String): String {
            val trimmed = baseUrl.trim().trimEnd('/')
            require(trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
                "接口地址须以 http:// 或 https:// 开头"
            }
            return if (trimmed.endsWith("/audio/transcriptions", ignoreCase = true)) {
                trimmed
            } else {
                "$trimmed/audio/transcriptions"
            }
        }

        fun buildModelsUrl(baseUrl: String): String {
            val trimmed = baseUrl.trim().trimEnd('/')
            require(trimmed.startsWith("http://") || trimmed.startsWith("https://")) {
                "接口地址须以 http:// 或 https:// 开头"
            }
            val lower = trimmed.lowercase()
            val stripped = when {
                lower.endsWith("/audio/transcriptions") ->
                    trimmed.dropLast("/audio/transcriptions".length)
                lower.endsWith("/chat/completions") ->
                    trimmed.dropLast("/chat/completions".length)
                lower.endsWith("/models") ->
                    trimmed.dropLast("/models".length)
                else -> trimmed
            }.trimEnd('/')
            return "$stripped/models"
        }

        internal fun parseTranscriptionText(raw: String): String {
            if (raw.isBlank()) return ""
            if (raw.startsWith("{")) {
                val parsed = runCatching {
                    json.decodeFromString<OpenAiTranscriptionResponse>(raw)
                }.getOrNull()
                if (parsed != null) return parsed.text.trim()
            }
            return raw.trim()
        }

        internal fun Request.Builder.applyBearerAuth(apiKey: String): Request.Builder {
            val key = apiKey.trim()
            if (key.isNotEmpty()) {
                header("Authorization", "Bearer $key")
            }
            return this
        }
    }
}
