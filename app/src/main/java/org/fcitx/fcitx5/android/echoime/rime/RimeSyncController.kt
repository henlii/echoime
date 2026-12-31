/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.rime

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.fcitx.fcitx5.android.core.RawConfig
import org.fcitx.fcitx5.android.daemon.FcitxDaemon
import timber.log.Timber

/**
 * 零 JNI 触发 Rime 部署与同步：
 * 复用上游 fcitx5-rime 的 RimeEngine::setSubConfig("deploy" | "sync")。
 */
object RimeSyncController {

    private const val CLIENT_NAME = "echoime-rime-controller"
    private const val TIMEOUT_MS = 60_000L

    private val mutex = Mutex()

    suspend fun triggerSync(): Result<Unit> = executeSubConfig("sync")

    suspend fun triggerDeploy(): Result<Unit> = executeSubConfig("deploy")

    suspend fun triggerReloadPunct(): Result<Unit> = executeSubConfig("reload_punct")

    private suspend fun executeSubConfig(path: String): Result<Unit> = mutex.withLock {
        withContext(Dispatchers.IO) {
            runCatching {
                val connection = FcitxDaemon.connect(CLIENT_NAME)
                try {
                    withTimeout(TIMEOUT_MS) {
                        connection.runOnReady {
                            Timber.i("Triggering WowType addon subconfig: $path")
                            setAddonSubConfig("wowtype", path, RawConfig())
                        }
                    }
                } finally {
                    FcitxDaemon.disconnect(CLIENT_NAME)
                }
            }
        }
    }
}
