/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import android.os.RemoteException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineAsrModelLocator
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelSpec
import timber.log.Timber
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * 主进程访问 :voice 离线语音识别服务的 IPC 客户端。
 * 通过临时 PCM 文件传递音频，避免长录音触发 Binder 1 MB 事务上限。
 */
object EchoOfflineAsrClient {

    private const val TRANSCRIBE_TIMEOUT_MS = 30_000L
    private const val BIND_TIMEOUT_MS = 5_000L

    private val bindMutex = Mutex()
    private val pending = ConcurrentHashMap<String, CompletableDeferred<Result<String>>>()

    @Volatile
    private var serviceMessenger: Messenger? = null
    @Volatile
    private var connectDeferred: CompletableDeferred<Messenger>? = null
    @Volatile
    private var boundAppContext: Context? = null

    private val replyHandler = object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) {
            if (msg.what != EchoOfflineAsrService.MSG_REPLY) return
            val data = msg.data ?: return
            val reqId = data.getString(EchoOfflineAsrService.KEY_REQUEST_ID).orEmpty()
            val deferred = pending.remove(reqId) ?: return
            val ok = data.getBoolean(EchoOfflineAsrService.KEY_SUCCESS, false)
            if (ok) {
                deferred.complete(Result.success(data.getString(EchoOfflineAsrService.KEY_TEXT).orEmpty()))
            } else {
                val err = data.getString(EchoOfflineAsrService.KEY_ERROR).orEmpty().ifBlank { "离线识别失败" }
                deferred.complete(Result.failure(IllegalStateException(err)))
            }
        }
    }

    private val replyMessenger = Messenger(replyHandler)

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, service: IBinder?) {
            val messenger = service?.let { Messenger(it) }
            serviceMessenger = messenger
            if (messenger != null) {
                connectDeferred?.complete(messenger)
            } else {
                connectDeferred?.completeExceptionally(IllegalStateException("无法连接 :voice 服务"))
            }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            serviceMessenger = null
            connectDeferred = null
            failAllPending("离线语音进程已重启，请重试")
        }

        override fun onBindingDied(name: ComponentName?) {
            unbindSafely()
            failAllPending("离线语音进程已断开，请重试")
        }
    }

    private fun unbindSafely() {
        serviceMessenger = null
        connectDeferred = null
        val ctx = boundAppContext
        boundAppContext = null
        if (ctx != null) {
            runCatching { ctx.unbindService(connection) }
        }
    }

    suspend fun transcribePcm(
        context: Context,
        modelSpec: EchoOfflineModelSpec,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles,
        pcmBytes: ByteArray
    ): Result<String> = withContext(Dispatchers.IO) {
        val appCtx = context.applicationContext
        val cacheDir = File(appCtx.cacheDir, "echoime-voice").apply { mkdirs() }
        val reqId = UUID.randomUUID().toString()
        val pcmFile = File(cacheDir, "req_$reqId.pcm")
        try {
            pcmFile.writeBytes(pcmBytes)
            val remote = ensureConnected(appCtx)
            val deferred = CompletableDeferred<Result<String>>()
            pending[reqId] = deferred

            val bundle = Bundle().apply {
                putString(EchoOfflineAsrService.KEY_REQUEST_ID, reqId)
                putString(EchoOfflineAsrService.KEY_MODEL_ID, modelSpec.id)
                putString(EchoOfflineAsrService.KEY_ARCH, files.arch.name)
                putString(EchoOfflineAsrService.KEY_TOKENS_PATH, files.tokensPath)
                putString(EchoOfflineAsrService.KEY_ENCODER_PATH, files.encoderPath)
                putString(EchoOfflineAsrService.KEY_DECODER_PATH, files.decoderPath)
                putString(EchoOfflineAsrService.KEY_JOINER_PATH, files.joinerPath)
                putString(EchoOfflineAsrService.KEY_MERGED_DECODER_PATH, files.mergedDecoderPath)
                putString(EchoOfflineAsrService.KEY_SINGLE_MODEL_PATH, files.singleModelPath)
                putString(EchoOfflineAsrService.KEY_PCM_PATH, pcmFile.absolutePath)
            }
            val msg = Message.obtain(null, EchoOfflineAsrService.MSG_TRANSCRIBE).apply {
                data = bundle
                replyTo = replyMessenger
            }
            try {
                remote.send(msg)
            } catch (e: RemoteException) {
                unbindSafely()
                throw e
            }
            withTimeout(TRANSCRIBE_TIMEOUT_MS) {
                deferred.await()
            }
        } catch (e: CancellationException) {
            pending.remove(reqId)
            throw e
        } catch (t: Throwable) {
            pending.remove(reqId)
            Timber.w(t, "EchoOfflineAsrClient.transcribePcm failed")
            Result.failure(t)
        } finally {
            pcmFile.delete()
        }
    }

    fun unloadModel(context: Context) {
        val remote = serviceMessenger ?: return
        runCatching {
            remote.send(Message.obtain(null, EchoOfflineAsrService.MSG_UNLOAD))
        }.onFailure {
            serviceMessenger = null
        }
    }

    private suspend fun ensureConnected(appCtx: Context): Messenger = bindMutex.withLock {
        serviceMessenger?.let { return it }
        val deferred = CompletableDeferred<Messenger>()
        connectDeferred = deferred
        boundAppContext = appCtx
        val intent = Intent(appCtx, EchoOfflineAsrService::class.java)
        val bound = appCtx.bindService(intent, connection, Context.BIND_AUTO_CREATE)
        if (!bound) {
            unbindSafely()
            throw IllegalStateException("绑定离线语音服务失败")
        }
        try {
            withTimeout(BIND_TIMEOUT_MS) {
                deferred.await()
            }
        } catch (e: Throwable) {
            unbindSafely()
            throw e
        }
    }

    private fun failAllPending(reason: String) {
        val keys = pending.keys.toList()
        for (k in keys) {
            pending.remove(k)?.complete(Result.failure(IllegalStateException(reason)))
        }
    }
}
