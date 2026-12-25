/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import okhttp3.Credentials
import okhttp3.OkHttpClient
import okhttp3.Response
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * 表示明确不应触发主备故障转移的客户端/认证/校验错误（如 401/403、SHA-256 校验失败、超限等）。
 */
class NonRetryableSyncException(
    message: String,
    cause: Throwable? = null
) : IOException(message, cause)

data class EndpointConfig(
    val primaryUrl: String,
    val backupUrl: String? = null,
    val username: String = "",
    val password: String = ""
) {
    val normalizedPrimary: String = primaryUrl.trim()
    val normalizedBackup: String? = backupUrl?.trim()?.takeIf { it.isNotEmpty() && it != normalizedPrimary }

    fun isConfigured(): Boolean = normalizedPrimary.isNotEmpty()

    fun authorizationHeader(): String? {
        if (username.isNotBlank()) {
            return Credentials.basic(username, password, Charsets.UTF_8)
        }
        val trimmedToken = password.trim()
        if (trimmedToken.isNotEmpty()) {
            return "Bearer $trimmedToken"
        }
        return null
    }

    fun basicAuthHeader(): String? = authorizationHeader()
}

object EchoHttpClients {
    val shared: OkHttpClient by lazy {
        OkHttpClient.Builder()
            .connectTimeout(3, TimeUnit.SECONDS)
            .readTimeout(15, TimeUnit.SECONDS)
            .writeTimeout(15, TimeUnit.SECONDS)
            .retryOnConnectionFailure(true)
            .build()
    }

    /** 轻量剪贴板元数据通道（SyncClipboard.json），短超时+断链重试，避免唤醒后僵死连接卡住 60 秒。 */
    val clipboard: OkHttpClient by lazy {
        shared.newBuilder()
            .connectTimeout(4, TimeUnit.SECONDS)
            .readTimeout(8, TimeUnit.SECONDS)
            .writeTimeout(8, TimeUnit.SECONDS)
            .retryOnConnectionFailure(true)
            .build()
    }

    val transfer: OkHttpClient by lazy {
        shared.newBuilder()
            .connectTimeout(6, TimeUnit.SECONDS)
            .readTimeout(60, TimeUnit.SECONDS)
            .writeTimeout(60, TimeUnit.SECONDS)
            .retryOnConnectionFailure(true)
            .build()
    }

    val sse: OkHttpClient by lazy {
        shared.newBuilder()
            .connectTimeout(4, TimeUnit.SECONDS)
            .readTimeout(45, TimeUnit.SECONDS)
            .writeTimeout(15, TimeUnit.SECONDS)
            .retryOnConnectionFailure(false)
            .build()
    }

    fun evictIdleConnections() {
        runCatching { shared.connectionPool.evictAll() }
    }
}

/**
 * 主备端点自动故障转移器：
 * 1. 优先尝试主地址；仅遇到网络 IOException 或 HTTP 5xx 自动切换至备用地址。
 * 2. 遇到 NonRetryableSyncException（401/403、校验失败等）立即终止，不误切备用。
 * 3. 仅在 handleResponse 成功返回后才更新粘滞窗口，避免错误响应刷新备用优先状态。
 */
class EndpointFailover(
    private val config: EndpointConfig,
    private val stickyDurationMs: Long = 60_000L,
    private val clock: () -> Long = System::currentTimeMillis
) {
    data class AttemptResult<T>(
        val value: T,
        val endpointUrl: String,
        val usedBackup: Boolean
    )

    @Volatile
    private var preferBackupUntilMs: Long = 0L

    private data class Candidate(val url: String, val isBackup: Boolean)

    private fun orderedCandidates(): List<Candidate> {
        val primary = config.normalizedPrimary
        require(primary.isNotEmpty()) { "未配置主服务器地址" }
        val backup = config.normalizedBackup ?: return listOf(Candidate(primary, isBackup = false))
        return if (clock() < preferBackupUntilMs) {
            listOf(
                Candidate(backup, isBackup = true),
                Candidate(primary, isBackup = false)
            )
        } else {
            listOf(
                Candidate(primary, isBackup = false),
                Candidate(backup, isBackup = true)
            )
        }
    }

    /**
     * 执行 HTTP 请求并对结果进行解析；response 的关闭由本方法统一负责。
     */
    fun <T> execute(
        requestBlock: (baseUrl: String) -> Response,
        handleResponse: (response: Response, endpointUrl: String, usedBackup: Boolean) -> T
    ): AttemptResult<T> {
        val candidates = orderedCandidates()
        var lastException: IOException? = null

        for (index in candidates.indices) {
            val candidate = candidates[index]
            val hasNext = index < candidates.lastIndex
            try {
                val response = requestBlock(candidate.url)
                if (response.code in 500..599 && hasNext) {
                    val code = response.code
                    response.close()
                    lastException = IOException("服务端返回 HTTP $code（${candidate.url}）")
                    continue
                }
                response.use { res ->
                    val parsed = handleResponse(res, candidate.url, candidate.isBackup)
                    if (res.code !in 500..599) {
                        recordSuccess(candidate.isBackup)
                    }
                    return AttemptResult(parsed, candidate.url, candidate.isBackup)
                }
            } catch (e: NonRetryableSyncException) {
                throw e
            } catch (e: IOException) {
                lastException = e
                if (!hasNext) {
                    throw e
                }
            }
        }
        throw lastException ?: IOException("所有配置端点均不可达")
    }

    private fun recordSuccess(usedBackup: Boolean) {
        preferBackupUntilMs = if (usedBackup) {
            clock() + stickyDurationMs
        } else {
            0L
        }
    }

    fun isPreferringBackup(): Boolean = clock() < preferBackupUntilMs
}
