/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.content.Context
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import kotlinx.coroutines.delay
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import timber.log.Timber
import java.io.IOException
import java.util.UUID
import java.util.concurrent.TimeUnit

class RimeSyncWorker(
    appContext: Context,
    params: WorkerParameters
) : CoroutineWorker(appContext, params) {

    override suspend fun doWork(): Result {
        val prefs = AppPrefs.getInstance().echoSync
        if (!EchoSyncEndpoints.resolveWebDavConfig(prefs).isConfigured()) {
            Timber.d("RimeSyncWorker skipped: WebDAV server URL is empty")
            return Result.success()
        }
        val manual = inputData.getBoolean(KEY_MANUAL, false)
        if (!manual) {
            var waitedMs = 0L
            while (RimeWebDavSyncEngine.isUserActivelyTyping(5_000L)) {
                if (waitedMs >= 60_000L) {
                    Timber.d("RimeSyncWorker deferred: user is actively typing")
                    return Result.retry()
                }
                delay(2_000L)
                waitedMs += 2_000L
            }
        }
        val result = RimeWebDavSyncEngine.syncNow()
        return result.fold(
            onSuccess = { Result.success() },
            onFailure = { err ->
                if (err is IOException && runAttemptCount < 2) {
                    Result.retry()
                } else {
                    Result.failure()
                }
            }
        )
    }

    companion object {
        const val UNIQUE_PERIODIC_WORK_NAME = "echoime_rime_sync"
        const val UNIQUE_ONETIME_WORK_NAME = "echoime_rime_sync_once"
        private const val KEY_MANUAL = "manual"
        private const val MIN_INTERVAL_MINUTES = 15L
        private const val MAX_INTERVAL_MINUTES = 1440L

        private fun connectedConstraints(): Constraints = Constraints.Builder()
            .setRequiredNetworkType(NetworkType.CONNECTED)
            .build()

        fun syncScheduleFromPrefs(context: Context) {
            val prefs = AppPrefs.getInstance().echoSync
            val workManager = WorkManager.getInstance(context.applicationContext)
            if (!prefs.rimeSyncEnabled.getValue() || !EchoSyncEndpoints.resolveWebDavConfig(prefs).isConfigured()) {
                workManager.cancelUniqueWork(UNIQUE_PERIODIC_WORK_NAME)
                Timber.d("Cancelled periodic Rime WebDAV sync work")
                return
            }
            val intervalMin = prefs.rimeSyncIntervalMin.getValue()
                .toLong()
                .coerceIn(MIN_INTERVAL_MINUTES, MAX_INTERVAL_MINUTES)
            val request = PeriodicWorkRequestBuilder<RimeSyncWorker>(intervalMin, TimeUnit.MINUTES)
                .setConstraints(connectedConstraints())
                .build()
            workManager.enqueueUniquePeriodicWork(
                UNIQUE_PERIODIC_WORK_NAME,
                ExistingPeriodicWorkPolicy.UPDATE,
                request
            )
            Timber.i("Scheduled periodic Rime WebDAV sync every $intervalMin minutes")
        }

        fun enqueueOneTimeSync(context: Context): UUID {
            val request = OneTimeWorkRequestBuilder<RimeSyncWorker>()
                .setConstraints(connectedConstraints())
                .setInputData(workDataOf(KEY_MANUAL to true))
                .build()
            WorkManager.getInstance(context.applicationContext).enqueueUniqueWork(
                UNIQUE_ONETIME_WORK_NAME,
                ExistingWorkPolicy.KEEP,
                request
            )
            return request.id
        }
    }
}
