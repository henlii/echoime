/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.Request
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import java.io.IOException

/**
 * 统一同步服务器配置解析与旧双端点平滑迁移入口。
 */
object EchoSyncEndpoints {

    data class LegacyMigrationInput(
        val serverPrimary: String,
        val serverBackup: String,
        val serverUser: String,
        val serverPass: String,
        val useSeparate: Boolean,
        val scPrimary: String,
        val scBackup: String,
        val scUser: String,
        val scPass: String,
        val rimePrimary: String,
        val rimeBackup: String,
        val rimeUser: String,
        val rimePass: String
    )

    data class LegacyMigrationResult(
        val changed: Boolean,
        val serverPrimary: String,
        val serverBackup: String,
        val serverUser: String,
        val serverPass: String,
        val useSeparate: Boolean
    )

    internal fun computeLegacyMigration(input: LegacyMigrationInput): LegacyMigrationResult {
        if (input.serverPrimary.trim().isNotEmpty()) {
            return LegacyMigrationResult(
                changed = false,
                serverPrimary = input.serverPrimary.trim(),
                serverBackup = input.serverBackup.trim(),
                serverUser = input.serverUser,
                serverPass = input.serverPass,
                useSeparate = input.useSeparate
            )
        }
        val scP = input.scPrimary.trim()
        val rimeP = input.rimePrimary.trim()
        if (scP.isEmpty() && rimeP.isEmpty()) {
            return LegacyMigrationResult(
                changed = false,
                serverPrimary = "",
                serverBackup = "",
                serverUser = "",
                serverPass = "",
                useSeparate = input.useSeparate
            )
        }
        if (scP.isNotEmpty() && rimeP.isEmpty()) {
            return LegacyMigrationResult(
                changed = true,
                serverPrimary = scP,
                serverBackup = input.scBackup.trim(),
                serverUser = input.scUser,
                serverPass = input.scPass,
                useSeparate = false
            )
        }
        if (rimeP.isNotEmpty() && scP.isEmpty()) {
            return LegacyMigrationResult(
                changed = true,
                serverPrimary = rimeP,
                serverBackup = input.rimeBackup.trim(),
                serverUser = input.rimeUser,
                serverPass = input.rimePass,
                useSeparate = false
            )
        }
        val samePrimary = scP.trimEnd('/').equals(rimeP.trimEnd('/'), ignoreCase = true)
        val sameUser = input.scUser.trim() == input.rimeUser.trim()
        val samePass = input.scPass == input.rimePass
        return if (samePrimary && sameUser && samePass) {
            LegacyMigrationResult(
                changed = true,
                serverPrimary = rimeP,
                serverBackup = input.rimeBackup.trim().ifEmpty { input.scBackup.trim() },
                serverUser = input.rimeUser,
                serverPass = input.rimePass.ifEmpty { input.scPass },
                useSeparate = false
            )
        } else {
            LegacyMigrationResult(
                changed = true,
                serverPrimary = rimeP,
                serverBackup = input.rimeBackup.trim(),
                serverUser = input.rimeUser,
                serverPass = input.rimePass,
                useSeparate = true
            )
        }
    }

    fun ensureMigrated(prefs: AppPrefs.EchoSync = AppPrefs.getInstance().echoSync) {
        val result = computeLegacyMigration(
            LegacyMigrationInput(
                serverPrimary = prefs.serverPrimaryUrl.getValue(),
                serverBackup = prefs.serverBackupUrl.getValue(),
                serverUser = prefs.serverUsername.getValue(),
                serverPass = prefs.serverPassword.getValue(),
                useSeparate = prefs.useSeparateEndpoints.getValue(),
                scPrimary = prefs.scPrimaryUrl.getValue(),
                scBackup = prefs.scBackupUrl.getValue(),
                scUser = prefs.scUsername.getValue(),
                scPass = prefs.scPassword.getValue(),
                rimePrimary = prefs.rimePrimaryUrl.getValue(),
                rimeBackup = prefs.rimeBackupUrl.getValue(),
                rimeUser = prefs.rimeUsername.getValue(),
                rimePass = prefs.rimePassword.getValue()
            )
        )
        if (!result.changed) return
        prefs.serverPrimaryUrl.setValue(result.serverPrimary)
        prefs.serverBackupUrl.setValue(result.serverBackup)
        prefs.serverUsername.setValue(result.serverUser)
        prefs.serverPassword.setValue(result.serverPass)
        prefs.useSeparateEndpoints.setValue(result.useSeparate)
    }

    fun resolveUnifiedConfig(prefs: AppPrefs.EchoSync = AppPrefs.getInstance().echoSync): EndpointConfig {
        ensureMigrated(prefs)
        return EndpointConfig(
            primaryUrl = prefs.serverPrimaryUrl.getValue(),
            backupUrl = prefs.serverBackupUrl.getValue(),
            username = prefs.serverUsername.getValue(),
            password = prefs.serverPassword.getValue()
        )
    }

    fun resolveClipboardConfig(prefs: AppPrefs.EchoSync = AppPrefs.getInstance().echoSync): EndpointConfig {
        ensureMigrated(prefs)
        if (prefs.useSeparateEndpoints.getValue() && prefs.scPrimaryUrl.getValue().isNotBlank()) {
            return EndpointConfig(
                primaryUrl = prefs.scPrimaryUrl.getValue(),
                backupUrl = prefs.scBackupUrl.getValue(),
                username = prefs.scUsername.getValue(),
                password = prefs.scPassword.getValue()
            )
        }
        return resolveUnifiedConfig(prefs)
    }

    fun resolveWebDavConfig(prefs: AppPrefs.EchoSync = AppPrefs.getInstance().echoSync): EndpointConfig {
        ensureMigrated(prefs)
        if (prefs.useSeparateEndpoints.getValue() && prefs.rimePrimaryUrl.getValue().isNotBlank()) {
            return EndpointConfig(
                primaryUrl = prefs.rimePrimaryUrl.getValue(),
                backupUrl = prefs.rimeBackupUrl.getValue(),
                username = prefs.rimeUsername.getValue(),
                password = prefs.rimePassword.getValue()
            )
        }
        return resolveUnifiedConfig(prefs)
    }

    suspend fun testUnifiedConnection(
        prefs: AppPrefs.EchoSync = AppPrefs.getInstance().echoSync
    ): Result<String> = withContext(Dispatchers.IO) {
        val config = resolveUnifiedConfig(prefs)
        if (!config.isConfigured()) {
            return@withContext Result.failure(IllegalStateException("请先配置同步服务器主地址"))
        }
        val failover = EndpointFailover(config)
        val probe = runCatching {
            failover.execute(
                requestBlock = { baseUrl ->
                    val parsed = baseUrl.trim().trimEnd('/').toHttpUrlOrNull()
                        ?: throw NonRetryableSyncException("服务器地址格式无效：$baseUrl")
                    val url = parsed.newBuilder()
                        .addPathSegment("api")
                        .addPathSegment("v1")
                        .addPathSegment("health")
                        .build()
                    val builder = Request.Builder().url(url).get()
                    config.authorizationHeader()?.let { builder.header("Authorization", it) }
                    EchoHttpClients.shared.newCall(builder.build()).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        200 -> {
                            val body = response.body?.string().orEmpty()
                            val hasSse = body.contains("\"sse\"")
                            val route = if (usedBackup) "备用地址" else "主地址"
                            val detail = if (hasSse) "统一同步服务，支持实时推送" else "统一同步服务"
                            "连接成功（$route：$endpointUrl，$detail）"
                        }
                        401, 403 -> throw NonRetryableSyncException("认证失败（HTTP ${response.code}），请检查账号密码或令牌")
                        404, 405 -> null
                        in 400..499 -> throw NonRetryableSyncException("服务端拒绝请求（HTTP ${response.code}）")
                        else -> throw IOException("服务端错误（HTTP ${response.code}）")
                    }
                }
            ).value
        }

        probe.fold(
            onSuccess = { msg ->
                if (msg != null) {
                    prefs.serverLastStatus.setValue(msg)
                    Result.success(msg)
                } else {
                    // 回退：兼容第三方 WebDAV/SyncClipboard 服务端
                    val scRes = SyncClipboardClient(config).testConnection()
                    val davRes = WebDavClient(config).testConnection()
                    val parts = mutableListOf<String>()
                    scRes.onSuccess { parts += "剪贴板 HTTP ${it.httpCode}" }
                    davRes.onSuccess { parts += "WebDAV HTTP ${it.httpCode}" }
                    if (parts.isNotEmpty()) {
                        val summary = "连接成功（兼容模式：${parts.joinToString(" / ")}）"
                        prefs.serverLastStatus.setValue(summary)
                        Result.success(summary)
                    } else {
                        val err = scRes.exceptionOrNull() ?: davRes.exceptionOrNull()
                            ?: IOException("连接失败")
                        val failMsg = "连接失败：${err.message ?: err.javaClass.simpleName}"
                        prefs.serverLastStatus.setValue(failMsg)
                        Result.failure(err)
                    }
                }
            },
            onFailure = { err ->
                val failMsg = "连接失败：${err.message ?: err.javaClass.simpleName}"
                prefs.serverLastStatus.setValue(failMsg)
                Result.failure(err)
            }
        )
    }
}
