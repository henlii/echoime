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

/**
 * 独立 :voice 子进程离线语音识别服务：
 * - 通过 Messenger 接收主进程传来的模型路径与临时 PCM 文件路径，不跨进程读 SharedPreferences；
 * - 串行执行 sherpa-onnx 推理，闲置 90 秒后自动卸载原生模型释放内存。
 */
class EchoOfflineAsrService : Service() {

    private val engine = EchoOfflineAsrEngine()
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "echoime-offline-asr")
    }
    private val mainHandler = Handler(Looper.getMainLooper())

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
                    worker.execute { engine.unload() }
                }
                else -> super.handleMessage(msg)
            }
        }
    }

    private val messenger = Messenger(incomingHandler)

    override fun onBind(intent: Intent?): IBinder = messenger.binder

    private fun handleTranscribe(data: Bundle?, replyTo: Messenger?) {
        if (data == null || replyTo == null) return
        val requestId = data.getString(KEY_REQUEST_ID).orEmpty()
        val modelId = data.getString(KEY_MODEL_ID).orEmpty()
        val archName = data.getString(KEY_ARCH).orEmpty()
        val pcmPath = data.getString(KEY_PCM_PATH).orEmpty()

        mainHandler.removeCallbacks(idleUnloadRunnable)
        worker.execute {
            val replyBundle = Bundle().apply {
                putString(KEY_REQUEST_ID, requestId)
            }
            try {
                val arch = EchoAsrModelArch.valueOf(archName)
                val files = EchoOfflineAsrModelLocator.ResolvedAsrModelFiles(
                    arch = arch,
                    tokensPath = data.getString(KEY_TOKENS_PATH).orEmpty(),
                    encoderPath = data.getString(KEY_ENCODER_PATH).orEmpty(),
                    decoderPath = data.getString(KEY_DECODER_PATH).orEmpty(),
                    joinerPath = data.getString(KEY_JOINER_PATH).orEmpty(),
                    mergedDecoderPath = data.getString(KEY_MERGED_DECODER_PATH).orEmpty(),
                    singleModelPath = data.getString(KEY_SINGLE_MODEL_PATH).orEmpty()
                )
                val pcmFile = File(pcmPath)
                if (!pcmFile.isFile) {
                    throw IllegalStateException("临时音频文件不存在")
                }
                val pcmBytes = pcmFile.readBytes()
                val text = engine.transcribePcm(modelId, files, pcmBytes)
                replyBundle.putBoolean(KEY_SUCCESS, true)
                replyBundle.putString(KEY_TEXT, text)
            } catch (t: Throwable) {
                Timber.w(t, "EchoOfflineAsrService transcribe failed")
                replyBundle.putBoolean(KEY_SUCCESS, false)
                replyBundle.putString(KEY_ERROR, t.message ?: t.javaClass.simpleName)
            } finally {
                if (!destroyed && !worker.isShutdown) {
                    mainHandler.postDelayed(idleUnloadRunnable, IDLE_UNLOAD_DELAY_MS)
                }
            }

            runCatching {
                val replyMsg = Message.obtain(null, MSG_REPLY).apply {
                    this.data = replyBundle
                }
                replyTo.send(replyMsg)
            }
        }
    }

    override fun onDestroy() {
        destroyed = true
        mainHandler.removeCallbacks(idleUnloadRunnable)
        if (!worker.isShutdown) {
            runCatching { worker.execute { engine.unload() } }
            worker.shutdown()
        }
        super.onDestroy()
    }

    companion object {
        const val MSG_TRANSCRIBE = 1
        const val MSG_UNLOAD = 2
        const val MSG_REPLY = 100

        const val KEY_REQUEST_ID = "request_id"
        const val KEY_MODEL_ID = "model_id"
        const val KEY_ARCH = "arch"
        const val KEY_TOKENS_PATH = "tokens_path"
        const val KEY_ENCODER_PATH = "encoder_path"
        const val KEY_DECODER_PATH = "decoder_path"
        const val KEY_JOINER_PATH = "joiner_path"
        const val KEY_MERGED_DECODER_PATH = "merged_decoder_path"
        const val KEY_SINGLE_MODEL_PATH = "single_model_path"
        const val KEY_PCM_PATH = "pcm_path"

        const val KEY_SUCCESS = "success"
        const val KEY_TEXT = "text"
        const val KEY_ERROR = "error"

        private const val IDLE_UNLOAD_DELAY_MS = 90_000L
    }
}
