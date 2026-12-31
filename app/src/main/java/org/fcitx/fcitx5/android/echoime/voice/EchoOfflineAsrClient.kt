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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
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
 * 主进程访问 :voice 离线语音识别服务的 IPC 客户端：
 * - 小于等于 192 KB 的短语音直接经 Binder 传递，零磁盘 I/O；长录音回退临时文件；
 * - 支持预热与 FIFO 真流式会话（边录边发 160ms 块，松手直接冲刷尾音）。
 */
object EchoOfflineAsrClient {

    private const val TRANSCRIBE_TIMEOUT_MS = 30_000L
    private const val BIND_TIMEOUT_MS = 5_000L
    private const val INLINE_PCM_LIMIT_BYTES = 192 * 1024
    private const val STALE_PCM_FILE_TTL_MS = 5L * 60L * 1000L

    private val clientScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val bindMutex = Mutex()
    private val pending = ConcurrentHashMap<String, CompletableDeferred<Result<OfflineTranscribeResult>>>()
    private val partialListeners = ConcurrentHashMap<String, (String) -> Unit>()

    @Volatile
    private var serviceMessenger: Messenger? = null
    @Volatile
    private var connectDeferred: CompletableDeferred<Messenger>? = null
    @Volatile
    private var boundAppContext: Context? = null

    private val replyHandler = object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) {
            when (msg.what) {
                EchoOfflineAsrService.MSG_REPLY -> {
                    val data = msg.data ?: return
                    val reqId = data.getString(EchoOfflineAsrService.KEY_REQUEST_ID).orEmpty()
                    val deferred = pending.remove(reqId) ?: return
                    val ok = data.getBoolean(EchoOfflineAsrService.KEY_SUCCESS, false)
                    if (ok) {
                        val res = OfflineTranscribeResult(
                            text = data.getString(EchoOfflineAsrService.KEY_TEXT).orEmpty(),
                            loadMs = data.getLong(EchoOfflineAsrService.KEY_LOAD_MS, 0L),
                            decodeMs = data.getLong(EchoOfflineAsrService.KEY_DECODE_MS, 0L)
                        )
                        deferred.complete(Result.success(res))
                    } else {
                        val err = data.getString(EchoOfflineAsrService.KEY_ERROR).orEmpty().ifBlank { "离线识别失败" }
                        deferred.complete(Result.failure(IllegalStateException(err)))
                    }
                }
                EchoOfflineAsrService.MSG_STREAM_PARTIAL -> {
                    val data = msg.data ?: return
                    val sessionId = data.getString(EchoOfflineAsrService.KEY_SESSION_ID).orEmpty()
                    val text = data.getString(EchoOfflineAsrService.KEY_TEXT).orEmpty()
                    if (sessionId.isNotEmpty() && text.isNotEmpty()) {
                        partialListeners[sessionId]?.invoke(text)
                    }
                }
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
            val pendingConnect = connectDeferred
            connectDeferred = null
            pendingConnect?.completeExceptionally(IllegalStateException("离线语音进程已重启，请重试"))
            partialListeners.clear()
            failAllPending("离线语音进程已重启，请重试")
        }

        override fun onBindingDied(name: ComponentName?) {
            unbindSafely()
            partialListeners.clear()
            failAllPending("离线语音进程已断开，请重试")
        }
    }

    private sealed interface StreamEvent {
        data class Chunk(val pcmBytes: ByteArray, val wantPartial: Boolean) : StreamEvent
        data class Finish(
            val tailPcmBytes: ByteArray,
            val reply: CompletableDeferred<Result<OfflineTranscribeResult>>
        ) : StreamEvent
        data object Cancel : StreamEvent
    }

    class StreamSession internal constructor(
        val sessionId: String,
        private val appCtx: Context,
        private val modelSpec: EchoOfflineModelSpec,
        private val files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ) {
        private val channel = Channel<StreamEvent>(Channel.UNLIMITED)

        @Volatile
        private var cancelled = false

        @Volatile
        private var finished = false

        init {
            clientScope.launch {
                runLoop()
            }
        }

        fun offerChunk(pcmBytes: ByteArray, wantPartial: Boolean) {
            if (cancelled || finished || pcmBytes.isEmpty()) return
            channel.trySend(StreamEvent.Chunk(pcmBytes, wantPartial))
        }

        fun cancel() {
            if (cancelled) return
            cancelled = true
            partialListeners.remove(sessionId)
            channel.trySend(StreamEvent.Cancel)
        }

        suspend fun finish(tailPcmBytes: ByteArray): Result<OfflineTranscribeResult> {
            if (cancelled) {
                return Result.failure(IllegalStateException("流式会话已取消"))
            }
            finished = true
            val reply = CompletableDeferred<Result<OfflineTranscribeResult>>()
            channel.trySend(StreamEvent.Finish(tailPcmBytes, reply))
            return try {
                withTimeout(TRANSCRIBE_TIMEOUT_MS) {
                    reply.await()
                }
            } catch (e: CancellationException) {
                pending.remove(sessionId)
                throw e
            } catch (t: Throwable) {
                pending.remove(sessionId)
                Result.failure(t)
            } finally {
                partialListeners.remove(sessionId)
            }
        }

        private suspend fun runLoop() {
            var remote: Messenger? = null
            var failReason: Throwable? = null
            try {
                remote = ensureConnected(appCtx)
                if (cancelled) {
                    sendCancelSafe(remote)
                    return
                }
                val startBundle = buildModelBundle(appCtx, modelSpec, files).apply {
                    putString(EchoOfflineAsrService.KEY_SESSION_ID, sessionId)
                }
                remote.send(Message.obtain(null, EchoOfflineAsrService.MSG_STREAM_START).apply {
                    data = startBundle
                })

                for (ev in channel) {
                    when (ev) {
                        is StreamEvent.Chunk -> {
                            if (cancelled) continue
                            sendChunkSliced(remote, ev.pcmBytes, ev.wantPartial)
                        }
                        StreamEvent.Cancel -> {
                            sendCancelSafe(remote)
                            break
                        }
                        is StreamEvent.Finish -> {
                            if (cancelled) {
                                ev.reply.complete(Result.failure(IllegalStateException("流式会话已取消")))
                                sendCancelSafe(remote)
                                break
                            }
                            val tail = if (ev.tailPcmBytes.size > INLINE_PCM_LIMIT_BYTES) {
                                val splitOffset = ev.tailPcmBytes.size - INLINE_PCM_LIMIT_BYTES
                                sendChunkSliced(remote, ev.tailPcmBytes.copyOfRange(0, splitOffset), wantPartial = false)
                                ev.tailPcmBytes.copyOfRange(splitOffset, ev.tailPcmBytes.size)
                            } else {
                                ev.tailPcmBytes
                            }
                            pending[sessionId] = ev.reply
                            val finishBundle = Bundle().apply {
                                putString(EchoOfflineAsrService.KEY_SESSION_ID, sessionId)
                                putByteArray(EchoOfflineAsrService.KEY_PCM_BYTES, tail)
                            }
                            remote.send(Message.obtain(null, EchoOfflineAsrService.MSG_STREAM_FINISH).apply {
                                data = finishBundle
                                replyTo = replyMessenger
                            })
                            break
                        }
                    }
                }
            } catch (e: RemoteException) {
                unbindSafely()
                failReason = e
            } catch (t: Throwable) {
                failReason = t
            } finally {
                val drainErr = failReason ?: if (cancelled) IllegalStateException("流式会话已取消") else null
                if (drainErr != null) {
                    partialListeners.remove(sessionId)
                    pending.remove(sessionId)?.complete(Result.failure(drainErr))
                }
                while (true) {
                    val next = channel.tryReceive().getOrNull() ?: break
                    if (next is StreamEvent.Finish) {
                        next.reply.complete(
                            Result.failure(drainErr ?: IllegalStateException("流式会话已结束"))
                        )
                    }
                }
                channel.close()
            }
        }

        private fun sendChunkSliced(remote: Messenger, pcmBytes: ByteArray, wantPartial: Boolean) {
            if (pcmBytes.size <= INLINE_PCM_LIMIT_BYTES) {
                val chunkBundle = Bundle().apply {
                    putString(EchoOfflineAsrService.KEY_SESSION_ID, sessionId)
                    putByteArray(EchoOfflineAsrService.KEY_PCM_BYTES, pcmBytes)
                    putBoolean(EchoOfflineAsrService.KEY_WANT_PARTIAL, wantPartial)
                }
                remote.send(Message.obtain(null, EchoOfflineAsrService.MSG_STREAM_CHUNK).apply {
                    data = chunkBundle
                    replyTo = replyMessenger
                })
                return
            }
            var offset = 0
            while (offset < pcmBytes.size && !cancelled) {
                val end = minOf(offset + INLINE_PCM_LIMIT_BYTES, pcmBytes.size)
                val isLast = end >= pcmBytes.size
                val slice = pcmBytes.copyOfRange(offset, end)
                val chunkBundle = Bundle().apply {
                    putString(EchoOfflineAsrService.KEY_SESSION_ID, sessionId)
                    putByteArray(EchoOfflineAsrService.KEY_PCM_BYTES, slice)
                    putBoolean(EchoOfflineAsrService.KEY_WANT_PARTIAL, wantPartial && isLast)
                }
                remote.send(Message.obtain(null, EchoOfflineAsrService.MSG_STREAM_CHUNK).apply {
                    data = chunkBundle
                    replyTo = replyMessenger
                })
                offset = end
            }
        }

        private fun sendCancelSafe(remote: Messenger?) {
            if (remote == null) return
            runCatching {
                val bundle = Bundle().apply {
                    putString(EchoOfflineAsrService.KEY_SESSION_ID, sessionId)
                }
                remote.send(Message.obtain(null, EchoOfflineAsrService.MSG_STREAM_CANCEL).apply {
                    data = bundle
                })
            }
        }
    }

    fun warmup(
        context: Context,
        modelSpec: EchoOfflineModelSpec,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ) {
        val appCtx = context.applicationContext
        clientScope.launch {
            try {
                val remote = ensureConnected(appCtx)
                val msg = Message.obtain(null, EchoOfflineAsrService.MSG_WARMUP).apply {
                    data = buildModelBundle(appCtx, modelSpec, files)
                }
                try {
                    remote.send(msg)
                } catch (e: RemoteException) {
                    unbindSafely()
                    Timber.w(e, "EchoOfflineAsrClient.warmup send failed")
                }
            } catch (t: Throwable) {
                Timber.w(t, "EchoOfflineAsrClient.warmup failed")
            }
        }
    }

    fun beginStreamSession(
        context: Context,
        modelSpec: EchoOfflineModelSpec,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles,
        onPartial: ((String) -> Unit)? = null
    ): StreamSession {
        val sessionId = UUID.randomUUID().toString()
        if (onPartial != null) {
            partialListeners[sessionId] = onPartial
        }
        return StreamSession(
            sessionId = sessionId,
            appCtx = context.applicationContext,
            modelSpec = modelSpec,
            files = files
        )
    }

    suspend fun transcribePcm(
        context: Context,
        modelSpec: EchoOfflineModelSpec,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles,
        pcmBytes: ByteArray,
        isPreview: Boolean = false
    ): Result<OfflineTranscribeResult> = withContext(Dispatchers.IO) {
        val appCtx = context.applicationContext
        val reqId = UUID.randomUUID().toString()
        var tempFile: File? = null
        var sentToService = false
        try {
            val remote = ensureConnected(appCtx)
            val deferred = CompletableDeferred<Result<OfflineTranscribeResult>>()
            pending[reqId] = deferred

            val bundle = buildModelBundle(appCtx, modelSpec, files).apply {
                putString(EchoOfflineAsrService.KEY_REQUEST_ID, reqId)
                putBoolean(EchoOfflineAsrService.KEY_IS_PREVIEW, isPreview)
                if (pcmBytes.size <= INLINE_PCM_LIMIT_BYTES) {
                    putByteArray(EchoOfflineAsrService.KEY_PCM_BYTES, pcmBytes)
                } else {
                    val cacheDir = File(appCtx.cacheDir, "echoime-voice").apply { mkdirs() }
                    cleanupStaleTempPcmFiles(cacheDir)
                    val file = File(cacheDir, "req_$reqId.pcm")
                    file.writeBytes(pcmBytes)
                    tempFile = file
                    putString(EchoOfflineAsrService.KEY_PCM_PATH, file.absolutePath)
                }
            }
            val msg = Message.obtain(null, EchoOfflineAsrService.MSG_TRANSCRIBE).apply {
                data = bundle
                replyTo = replyMessenger
            }
            try {
                remote.send(msg)
                sentToService = true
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
            // 已成功发给 :voice 时由服务端读完即删，避免超时/取消时提前删文件导致竞态
            if (!sentToService) {
                tempFile?.delete()
            }
        }
    }

    private fun cleanupStaleTempPcmFiles(cacheDir: File) {
        val cutoff = System.currentTimeMillis() - STALE_PCM_FILE_TTL_MS
        runCatching {
            cacheDir.listFiles()?.forEach { f ->
                if (f.isFile && f.name.startsWith("req_") && f.name.endsWith(".pcm") && f.lastModified() < cutoff) {
                    f.delete()
                }
            }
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

    private fun buildModelBundle(
        appCtx: Context,
        modelSpec: EchoOfflineModelSpec,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ): Bundle {
        val hotwordsPath = files.hotwordsPath.ifBlank {
            if (files.arch == org.fcitx.fcitx5.android.echoime.ai.EchoAsrModelArch.ONLINE_TRANSDUCER) {
                val userEnglish = org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper
                    .loadUserEnglishWords(limit = 35)
                org.fcitx.fcitx5.android.echoime.ai.EchoBilingualVoiceHelper
                    .prepareTransducerHotwordsFile(
                        modelId = modelSpec.id,
                        tokensPath = files.tokensPath,
                        bpeVocabPath = files.bpeVocabPath,
                        userEnglish = userEnglish,
                        cacheDir = appCtx.cacheDir
                    )
            } else {
                ""
            }
        }
        return Bundle().apply {
            putString(EchoOfflineAsrService.KEY_MODEL_ID, modelSpec.id)
            putString(EchoOfflineAsrService.KEY_ARCH, files.arch.name)
            putString(EchoOfflineAsrService.KEY_TOKENS_PATH, files.tokensPath)
            putString(EchoOfflineAsrService.KEY_ENCODER_PATH, files.encoderPath)
            putString(EchoOfflineAsrService.KEY_DECODER_PATH, files.decoderPath)
            putString(EchoOfflineAsrService.KEY_JOINER_PATH, files.joinerPath)
            putString(EchoOfflineAsrService.KEY_MERGED_DECODER_PATH, files.mergedDecoderPath)
            putString(EchoOfflineAsrService.KEY_SINGLE_MODEL_PATH, files.singleModelPath)
            putString(EchoOfflineAsrService.KEY_BPE_VOCAB_PATH, files.bpeVocabPath)
            putString(EchoOfflineAsrService.KEY_HOTWORDS_PATH, hotwordsPath)
        }
    }

    private fun unbindSafely() {
        serviceMessenger = null
        val pendingConnect = connectDeferred
        connectDeferred = null
        pendingConnect?.completeExceptionally(IllegalStateException("离线语音服务已断开"))
        val ctx = boundAppContext
        boundAppContext = null
        if (ctx != null) {
            runCatching { ctx.unbindService(connection) }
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
