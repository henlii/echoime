/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import com.k2fsa.sherpa.onnx.FeatureConfig
import com.k2fsa.sherpa.onnx.OfflineModelConfig
import com.k2fsa.sherpa.onnx.OfflineMoonshineModelConfig
import com.k2fsa.sherpa.onnx.OfflineRecognizer
import com.k2fsa.sherpa.onnx.OfflineRecognizerConfig
import com.k2fsa.sherpa.onnx.OfflineSenseVoiceModelConfig
import com.k2fsa.sherpa.onnx.OnlineModelConfig
import com.k2fsa.sherpa.onnx.OnlineRecognizer
import com.k2fsa.sherpa.onnx.OnlineRecognizerConfig
import com.k2fsa.sherpa.onnx.OnlineTransducerModelConfig
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrModelArch
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineAsrModelLocator
import timber.log.Timber

/**
 * 运行在独立 :voice 子进程中的 sherpa-onnx 端侧语音识别引擎：
 * 同一时刻仅驻留 1 个原生模型实例，切换模型或闲置超时后立即释放原生内存。
 */
class EchoOfflineAsrEngine {

    private val lock = Any()
    private var loadedModelId: String? = null
    private var onlineRecognizer: OnlineRecognizer? = null
    private var offlineRecognizer: OfflineRecognizer? = null

    fun transcribePcm(
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles,
        pcmBytes: ByteArray
    ): String = synchronized(lock) {
        if (pcmBytes.size < 2) return@synchronized ""
        ensureLoadedLocked(modelId, files)
        val samples = pcm16LeToFloatArray(pcmBytes)
        return@synchronized when (files.arch) {
            EchoAsrModelArch.ONLINE_TRANSDUCER -> {
                val rec = onlineRecognizer ?: error("OnlineRecognizer 未初始化")
                val stream = rec.createStream()
                try {
                    stream.acceptWaveform(samples, SAMPLE_RATE)
                    // 末尾补 0.5 秒静音以便流式 Transducer 完整冲刷尾音
                    stream.acceptWaveform(FloatArray(SAMPLE_RATE / 2), SAMPLE_RATE)
                    stream.inputFinished()
                    while (rec.isReady(stream)) {
                        rec.decode(stream)
                    }
                    rec.getResult(stream).text.trim()
                } finally {
                    stream.release()
                }
            }
            EchoAsrModelArch.OFFLINE_SENSE_VOICE,
            EchoAsrModelArch.OFFLINE_MOONSHINE_V2 -> {
                val rec = offlineRecognizer ?: error("OfflineRecognizer 未初始化")
                val stream = rec.createStream()
                try {
                    stream.acceptWaveform(samples, SAMPLE_RATE)
                    rec.decode(stream)
                    rec.getResult(stream).text.trim()
                } finally {
                    stream.release()
                }
            }
        }
    }

    fun unload() = synchronized(lock) {
        runCatching { onlineRecognizer?.release() }
        runCatching { offlineRecognizer?.release() }
        onlineRecognizer = null
        offlineRecognizer = null
        loadedModelId = null
        Timber.i("EchoOfflineAsrEngine unloaded native model")
    }

    private fun ensureLoadedLocked(
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ) {
        if (loadedModelId == modelId && (onlineRecognizer != null || offlineRecognizer != null)) {
            return
        }
        unload()
        val threads = Runtime.getRuntime().availableProcessors().coerceIn(2, 4)
        when (files.arch) {
            EchoAsrModelArch.ONLINE_TRANSDUCER -> {
                val config = OnlineRecognizerConfig(
                    featConfig = FeatureConfig(sampleRate = SAMPLE_RATE, featureDim = 80),
                    modelConfig = OnlineModelConfig(
                        transducer = OnlineTransducerModelConfig(
                            encoder = files.encoderPath,
                            decoder = files.decoderPath,
                            joiner = files.joinerPath
                        ),
                        tokens = files.tokensPath,
                        numThreads = threads,
                        provider = "cpu",
                        modelType = ""
                    ),
                    enableEndpoint = false,
                    decodingMethod = "greedy_search"
                )
                onlineRecognizer = OnlineRecognizer(assetManager = null, config = config)
            }
            EchoAsrModelArch.OFFLINE_SENSE_VOICE -> {
                val config = OfflineRecognizerConfig(
                    featConfig = FeatureConfig(sampleRate = SAMPLE_RATE, featureDim = 80),
                    modelConfig = OfflineModelConfig(
                        senseVoice = OfflineSenseVoiceModelConfig(
                            model = files.singleModelPath,
                            language = "auto",
                            useInverseTextNormalization = true
                        ),
                        tokens = files.tokensPath,
                        numThreads = threads,
                        provider = "cpu"
                    ),
                    decodingMethod = "greedy_search"
                )
                offlineRecognizer = OfflineRecognizer(assetManager = null, config = config)
            }
            EchoAsrModelArch.OFFLINE_MOONSHINE_V2 -> {
                val config = OfflineRecognizerConfig(
                    featConfig = FeatureConfig(sampleRate = SAMPLE_RATE, featureDim = 80),
                    modelConfig = OfflineModelConfig(
                        moonshine = OfflineMoonshineModelConfig(
                            encoder = files.encoderPath,
                            mergedDecoder = files.mergedDecoderPath
                        ),
                        tokens = files.tokensPath,
                        numThreads = threads,
                        provider = "cpu"
                    ),
                    decodingMethod = "greedy_search"
                )
                offlineRecognizer = OfflineRecognizer(assetManager = null, config = config)
            }
        }
        loadedModelId = modelId
        Timber.i("EchoOfflineAsrEngine loaded model=%s arch=%s threads=%d", modelId, files.arch, threads)
    }

    companion object {
        private const val SAMPLE_RATE = 16_000

        /**
         * 将 16-bit Little-Endian 单声道 PCM 字节转换为 [-1.0f, 1.0f] 浮点采样数组。
         */
        fun pcm16LeToFloatArray(pcmBytes: ByteArray): FloatArray {
            val sampleCount = pcmBytes.size / 2
            val out = FloatArray(sampleCount)
            var i = 0
            var idx = 0
            while (idx < sampleCount) {
                val lo = pcmBytes[i].toInt() and 0xFF
                val hi = pcmBytes[i + 1].toInt()
                val sample = (hi shl 8) or lo
                out[idx] = (sample / 32768.0f).coerceIn(-1.0f, 1.0f)
                i += 2
                idx++
            }
            return out
        }
    }
}
