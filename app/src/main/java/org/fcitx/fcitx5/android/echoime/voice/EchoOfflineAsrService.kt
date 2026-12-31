/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import android.app.Service
import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.Message
import android.os.Messenger
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrModelArch
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineAsrModelLocator
import timber.log.Timber
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong

/**
 * 独立 :voice 子进程离线语音识别服务：
 * - 通过 Messenger 接收主进程传来的模型路径与音频数据（小包直传，大包走临时文件）；
 * - 支持预热、真流式增量解码（边说边算）、预览防堵与 5 分钟闲置自动卸载释放内存。
 */
class EchoOfflineAsrService : Service() {

    private val engine = EchoOfflineAsrEngine()
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "echoime-offline-asr")
    }
    private val mainHandler = Handler(Looper.getMainLooper())
    private val finalRequestEpoch = AtomicLong(0L)
    private val cancelledLock = Any()
    private val cancelledOrder = ArrayDeque<String>(MAX_CANCELLED_SESSIONS)
    private val cancelledSessions = HashSet<String>()

    private fun markSessionCancelled(sessionId: String) {
        synchronized(cancelledLock) {
            if (cancelledSessions.add(sessionId)) {
                while (cancelledOrder.size >= MAX_CANCELLED_SESSIONS) {
                    val oldest = cancelledOrder.removeFirst()
                    cancelledSessions.remove(oldest)
                }
                cancelledOrder.addLast(sessionId)
            }
        }
    }

    private fun unmarkSessionCancelled(sessionId: String) {
        synchronized(cancelledLock) {
            if (cancelledSessions.remove(sessionId)) {
                cancelledOrder.remove(sessionId)
            }
        }
    }

    private fun isSessionCancelled(sessionId: String): Boolean = synchronized(cancelledLock) {
        cancelledSessions.contains(sessionId)
    }

    private fun clearCancelledSessions() {
        synchronized(cancelledLock) {
            cancelledSessions.clear()
            cancelledOrder.clear()
        }
    }

    private fun deleteTempPcmSafely(pcmPath: String) {
        if (pcmPath.isBlank()) return
        runCatching {
            val allowedDir = File(cacheDir, "echoime-voice").canonicalFile
            val target = File(pcmPath).canonicalFile
            if (target.path.startsWith(allowedDir.path + File.separator) && target.isFile) {
                target.delete()
            }
        }
    }

    @Volatile
    private var destroyed = false

    private val idleUnloadRunnable = Runnable {
        if (!destroyed && !worker.isShutdown) {
            runCatching {
                worker.execute {
                    engine.unload()
                }
            }
        }
    }

    private val incomingHandler = object : Handler(Looper.getMainLooper()) {
        override fun handleMessage(msg: Message) {
            when (msg.what) {
                MSG_TRANSCRIBE -> handleTranscribe(msg.data, msg.replyTo)
                MSG_UNLOAD -> {
                    mainHandler.removeCallbacks(idleUnloadRunnable)
                    if (!worker.isShutdown) {
                        runCatching { worker.execute { engine.unload() } }
                    }
                }
                MSG_WARMUP -> handleWarmup(msg.data)
                MSG_STREAM_START -> handleStreamStart(msg.data)
                MSG_STREAM_CHUNK -> handleStreamChunk(msg.data, msg.replyTo)
                MSG_STREAM_FINISH -> handleStreamFinish(msg.data, msg.replyTo)
                MSG_STREAM_CANCEL -> handleStreamCancel(msg.data)
                else -> super.handleMessage(msg)
            }
        }
    }

    private val messenger = Messenger(incomingHandler)

    override fun onBind(intent: Intent?): IBinder = messenger.binder

    private fun parseModelFiles(data: Bundle): EchoOfflineAsrModelLocator.ResolvedAsrModelFiles {
        val arch = EchoAsrModelArch.valueOf(data.getString(KEY_ARCH).orEmpty())
        return EchoOfflineAsrModelLocator.ResolvedAsrModelFiles(
            arch = arch,
            tokensPath = data.getString(KEY_TOKENS_PATH).orEmpty(),
            encoderPath = data.getString(KEY_ENCODER_PATH).orEmpty(),
            decoderPath = data.getString(KEY_DECODER_PATH).orEmpty(),
            joinerPath = data.getString(KEY_JOINER_PATH).orEmpty(),
            mergedDecoderPath = data.getString(KEY_MERGED_DECODER_PATH).orEmpty(),
            singleModelPath = data.getString(KEY_SINGLE_MODEL_PATH).orEmpty(),
            bpeVocabPath = data.getString(KEY_BPE_VOCAB_PATH).orEmpty(),
            hotwordsPath = data.getString(KEY_HOTWORDS_PATH).orEmpty()
        )
    }

    private fun scheduleIdleUnload() {
        if (!destroyed && !worker.isShutdown) {
            mainHandler.removeCallbacks(idleUnloadRunnable)
            mainHandler.postDelayed(idleUnloadRunnable, IDLE_UNLOAD_DELAY_MS)
        }
    }

    private fun handleWarmup(data: Bundle?) {
        if (data == null || destroyed || worker.isShutdown) return
        val modelId = data.getString(KEY_MODEL_ID).orEmpty()
        if (modelId.isEmpty()) return
        mainHandler.removeCallbacks(idleUnloadRunnable)
        runCatching {
            worker.execute {
                try {
                    val files = parseModelFiles(data)
                    engine.warmup(modelId, files)
                } catch (t: Throwable) {
                    Timber.w(t, "EchoOfflineAsrService warmup failed")
                } finally {
                    scheduleIdleUnload()
                }
            }
        }
    }

    private fun handleStreamStart(data: Bundle?) {
        if (data == null || destroyed || worker.isShutdown) return
        val sessionId = data.getString(KEY_SESSION_ID).orEmpty()
        val modelId = data.getString(KEY_MODEL_ID).orEmpty()
        if (sessionId.isEmpty() || modelId.isEmpty()) return
        unmarkSessionCancelled(sessionId)
        mainHandler.removeCallbacks(idleUnloadRunnable)
        runCatching {
            worker.execute {
                if (isSessionCancelled(sessionId)) return@execute
                try {
                    val files = parseModelFiles(data)
                    engine.startStream(sessionId, modelId, files)
                } catch (t: Throwable) {
                    Timber.w(t, "EchoOfflineAsrService startStream failed")
                }
            }
        }
    }

    private fun handleStreamChunk(data: Bundle?, replyTo: Messenger?) {
        if (data == null || destroyed || worker.isShutdown) return
        val sessionId = data.getString(KEY_SESSION_ID).orEmpty()
        val pcmBytes = data.getByteArray(KEY_PCM_BYTES) ?: return
        if (sessionId.isEmpty() || isSessionCancelled(sessionId)) return
        val wantPartial = data.getBoolean(KEY_WANT_PARTIAL, false)
        mainHandler.removeCallbacks(idleUnloadRunnable)
        runCatching {
            worker.execute {
                if (isSessionCancelled(sessionId)) return@execute
                try {
                    val partial = engine.feedStreamChunk(sessionId, pcmBytes, wantPartial)
                    if (!partial.isNullOrEmpty() && replyTo != null && !isSessionCancelled(sessionId)) {
                        val bundle = Bundle().apply {
                            putString(KEY_SESSION_ID, sessionId)
                            putString(KEY_TEXT, partial)
                        }
                        runCatching {
                            replyTo.send(Message.obtain(null, MSG_STREAM_PARTIAL).apply {
                                this.data = bundle
                            })
                        }
                    }
                } catch (t: Throwable) {
                    Timber.w(t, "EchoOfflineAsrService feedStreamChunk failed")
                }
            }
        }
    }

    private fun handleStreamFinish(data: Bundle?, replyTo: Messenger?) {
        if (data == null || replyTo == null || destroyed || worker.isShutdown) return
        val sessionId = data.getString(KEY_SESSION_ID).orEmpty()
        val tailPcm = data.getByteArray(KEY_PCM_BYTES) ?: ByteArray(0)
        finalRequestEpoch.incrementAndGet()
        mainHandler.removeCallbacks(idleUnloadRunnable)
        runCatching {
            worker.execute {
                val replyBundle = Bundle().apply {
                    putString(KEY_REQUEST_ID, sessionId)
                }
                try {
                    val res = engine.finishStream(sessionId, tailPcm)
                    replyBundle.putBoolean(KEY_SUCCESS, true)
                    replyBundle.putString(KEY_TEXT, res.text)
                    replyBundle.putLong(KEY_LOAD_MS, res.loadMs)
                    replyBundle.putLong(KEY_DECODE_MS, res.decodeMs)
                } catch (t: Throwable) {
                    Timber.w(t, "EchoOfflineAsrService finishStream failed")
                    replyBundle.putBoolean(KEY_SUCCESS, false)
                    replyBundle.putString(KEY_ERROR, t.message ?: t.javaClass.simpleName)
                } finally {
                    unmarkSessionCancelled(sessionId)
                    scheduleIdleUnload()
                }
                runCatching {
                    replyTo.send(Message.obtain(null, MSG_REPLY).apply {
                        this.data = replyBundle
                    })
                }
            }
        }
    }

    private fun handleStreamCancel(data: Bundle?) {
        if (data == null || destroyed || worker.isShutdown) return
        val sessionId = data.getString(KEY_SESSION_ID).orEmpty()
        if (sessionId.isNotEmpty()) {
            markSessionCancelled(sessionId)
        }
        runCatching {
            worker.execute {
                try {
                    engine.cancelStream(sessionId.ifEmpty { null })
                } finally {
                    scheduleIdleUnload()
                }
            }
        }
    }

    private fun handleTranscribe(data: Bundle?, replyTo: Messenger?) {
        if (data == null || replyTo == null || destroyed || worker.isShutdown) return
        val requestId = data.getString(KEY_REQUEST_ID).orEmpty()
        val modelId = data.getString(KEY_MODEL_ID).orEmpty()
        val isPreview = data.getBoolean(KEY_IS_PREVIEW, false)
        val capturedEpoch = if (isPreview) {
            finalRequestEpoch.get()
        } else {
            finalRequestEpoch.incrementAndGet()
        }

        mainHandler.removeCallbacks(idleUnloadRunnable)
        val pcmPathForCleanup = data.getString(KEY_PCM_PATH).orEmpty()
        runCatching {
            worker.execute {
                val replyBundle = Bundle().apply {
                    putString(KEY_REQUEST_ID, requestId)
                }
                if (isPreview && capturedEpoch != finalRequestEpoch.get()) {
                    deleteTempPcmSafely(pcmPathForCleanup)
                    replyBundle.putBoolean(KEY_SUCCESS, false)
                    replyBundle.putString(KEY_ERROR, "预览请求已过期")
                    runCatching {
                        replyTo.send(Message.obtain(null, MSG_REPLY).apply {
                            this.data = replyBundle
                        })
                    }
                    return@execute
                }
                try {
                    val files = parseModelFiles(data)
                    val inlineBytes = data.getByteArray(KEY_PCM_BYTES)
                    val pcmBytes = if (inlineBytes != null) {
                        inlineBytes
                    } else {
                        val pcmFile = File(pcmPathForCleanup)
                        if (!pcmFile.isFile) {
                            throw IllegalStateException("临时音频文件不存在")
                        }
                        try {
                            pcmFile.readBytes()
                        } finally {
                            deleteTempPcmSafely(pcmPathForCleanup)
                        }
                    }
                    val res = engine.transcribePcmTimed(modelId, files, pcmBytes)
                    replyBundle.putBoolean(KEY_SUCCESS, true)
                    replyBundle.putString(KEY_TEXT, res.text)
                    replyBundle.putLong(KEY_LOAD_MS, res.loadMs)
                    replyBundle.putLong(KEY_DECODE_MS, res.decodeMs)
                } catch (t: Throwable) {
                    Timber.w(t, "EchoOfflineAsrService transcribe failed")
                    replyBundle.putBoolean(KEY_SUCCESS, false)
                    replyBundle.putString(KEY_ERROR, t.message ?: t.javaClass.simpleName)
                } finally {
                    deleteTempPcmSafely(pcmPathForCleanup)
                    scheduleIdleUnload()
                }

                runCatching {
                    val replyMsg = Message.obtain(null, MSG_REPLY).apply {
                        this.data = replyBundle
                    }
                    replyTo.send(replyMsg)
                }
            }
        }
    }

    override fun onDestroy() {
        destroyed = true
        mainHandler.removeCallbacks(idleUnloadRunnable)
        clearCancelledSessions()
        if (!worker.isShutdown) {
            runCatching { worker.execute { engine.unload() } }
            worker.shutdown()
        }
        super.onDestroy()
    }

    companion object {
        const val MSG_TRANSCRIBE = 1
        const val MSG_UNLOAD = 2
        const val MSG_WARMUP = 3
        const val MSG_STREAM_START = 4
        const val MSG_STREAM_CHUNK = 5
        const val MSG_STREAM_FINISH = 6
        const val MSG_STREAM_CANCEL = 7
        const val MSG_REPLY = 100
        const val MSG_STREAM_PARTIAL = 101

        const val KEY_REQUEST_ID = "request_id"
        const val KEY_SESSION_ID = "session_id"
        const val KEY_MODEL_ID = "model_id"
        const val KEY_ARCH = "arch"
        const val KEY_TOKENS_PATH = "tokens_path"
        const val KEY_ENCODER_PATH = "encoder_path"
        const val KEY_DECODER_PATH = "decoder_path"
        const val KEY_JOINER_PATH = "joiner_path"
        const val KEY_MERGED_DECODER_PATH = "merged_decoder_path"
        const val KEY_SINGLE_MODEL_PATH = "single_model_path"
        const val KEY_BPE_VOCAB_PATH = "bpe_vocab_path"
        const val KEY_HOTWORDS_PATH = "hotwords_path"
        const val KEY_PCM_PATH = "pcm_path"
        const val KEY_PCM_BYTES = "pcm_bytes"
        const val KEY_WANT_PARTIAL = "want_partial"
        const val KEY_IS_PREVIEW = "is_preview"

        const val KEY_SUCCESS = "success"
        const val KEY_TEXT = "text"
        const val KEY_ERROR = "error"
        const val KEY_LOAD_MS = "load_ms"
        const val KEY_DECODE_MS = "decode_ms"

        private const val IDLE_UNLOAD_DELAY_MS = 300_000L
        private const val MAX_CANCELLED_SESSIONS = 64
    }
}
