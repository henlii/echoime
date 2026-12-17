/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import android.os.SystemClock
import com.k2fsa.sherpa.onnx.FeatureConfig
import com.k2fsa.sherpa.onnx.OfflineModelConfig
import com.k2fsa.sherpa.onnx.OfflineMoonshineModelConfig
import com.k2fsa.sherpa.onnx.OfflineRecognizer
import com.k2fsa.sherpa.onnx.OfflineRecognizerConfig
import com.k2fsa.sherpa.onnx.OfflineSenseVoiceModelConfig
import com.k2fsa.sherpa.onnx.OnlineModelConfig
import com.k2fsa.sherpa.onnx.OnlineRecognizer
import com.k2fsa.sherpa.onnx.OnlineRecognizerConfig
import com.k2fsa.sherpa.onnx.OnlineStream
import com.k2fsa.sherpa.onnx.OnlineTransducerModelConfig
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrModelArch
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineAsrModelLocator
import timber.log.Timber

data class OfflineTranscribeResult(
    val text: String,
    val loadMs: Long,
    val decodeMs: Long
)

/**
 * 运行在独立 :voice 子进程中的 sherpa-onnx 端侧语音识别引擎：
 * 同一时刻仅驻留 1 个原生模型实例，支持预热、真流式增量解码与闲置自动卸载。
 */
class EchoOfflineAsrEngine {

    private val lock = Any()
    private var loadedModelId: String? = null
    private var onlineRecognizer: OnlineRecognizer? = null
    private var offlineRecognizer: OfflineRecognizer? = null

    private var activeStreamSessionId: String? = null
    private var activeStream: OnlineStream? = null
    private var activeStreamLoadMs: Long = 0L
    private var activeStreamDecodeMs: Long = 0L
    private var activeStreamLastPartial: String = ""

    fun warmup(
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ): Long = synchronized(lock) {
        ensureLoadedLocked(modelId, files)
    }

    fun transcribePcm(
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles,
        pcmBytes: ByteArray
    ): String = transcribePcmTimed(modelId, files, pcmBytes).text

    fun transcribePcmTimed(
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles,
        pcmBytes: ByteArray
    ): OfflineTranscribeResult = synchronized(lock) {
        if (pcmBytes.size < 2) return@synchronized OfflineTranscribeResult("", 0L, 0L)
        val loadMs = ensureLoadedLocked(modelId, files)
        val decodeStart = SystemClock.elapsedRealtime()
        val samples = pcm16LeToFloatArray(pcmBytes)
        val text = when (files.arch) {
            EchoAsrModelArch.ONLINE_TRANSDUCER -> {
                val rec = onlineRecognizer ?: error("OnlineRecognizer 未初始化")
                val stream = rec.createStream()
                try {
                    stream.acceptWaveform(samples, SAMPLE_RATE)
                    // 末尾补 0.35 秒静音以便流式 Transducer 冲刷尾音
                    stream.acceptWaveform(FloatArray(TAIL_SILENCE_SAMPLES), SAMPLE_RATE)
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
        val decodeMs = (SystemClock.elapsedRealtime() - decodeStart).coerceAtLeast(0L)
        OfflineTranscribeResult(text = text, loadMs = loadMs, decodeMs = decodeMs)
    }

    fun startStream(
        sessionId: String,
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ): Long = synchronized(lock) {
        releaseActiveStreamLocked()
        val loadMs = ensureLoadedLocked(modelId, files)
        require(files.arch == EchoAsrModelArch.ONLINE_TRANSDUCER) {
            "当前模型架构 ${files.arch} 不支持流式会话"
        }
        val rec = onlineRecognizer ?: error("OnlineRecognizer 未初始化")
        activeStream = rec.createStream()
        activeStreamSessionId = sessionId
        activeStreamLoadMs = loadMs
        activeStreamDecodeMs = 0L
        activeStreamLastPartial = ""
        loadMs
    }

    fun feedStreamChunk(
        sessionId: String,
        pcmBytes: ByteArray,
        wantPartial: Boolean
    ): String? = synchronized(lock) {
        val stream = activeStream
        val rec = onlineRecognizer
        if (activeStreamSessionId != sessionId || stream == null || rec == null) {
            return@synchronized null
        }
        if (pcmBytes.size >= 2) {
            val decodeStart = SystemClock.elapsedRealtime()
            val samples = pcm16LeToFloatArray(pcmBytes)
            stream.acceptWaveform(samples, SAMPLE_RATE)
            while (rec.isReady(stream)) {
                rec.decode(stream)
            }
            activeStreamDecodeMs += (SystemClock.elapsedRealtime() - decodeStart).coerceAtLeast(0L)
        }
        if (!wantPartial) return@synchronized null
        val text = rec.getResult(stream).text.trim()
        if (text.isNotEmpty() && text != activeStreamLastPartial) {
            activeStreamLastPartial = text
            text
        } else {
            null
        }
    }

    fun finishStream(
        sessionId: String,
        tailPcmBytes: ByteArray
    ): OfflineTranscribeResult = synchronized(lock) {
        val stream = activeStream
        val rec = onlineRecognizer
        if (activeStreamSessionId != sessionId || stream == null || rec == null) {
            throw IllegalStateException("流式会话未初始化或已失效")
        }
        try {
            val decodeStart = SystemClock.elapsedRealtime()
            if (tailPcmBytes.size >= 2) {
                stream.acceptWaveform(pcm16LeToFloatArray(tailPcmBytes), SAMPLE_RATE)
            }
            stream.acceptWaveform(FloatArray(TAIL_SILENCE_SAMPLES), SAMPLE_RATE)
            stream.inputFinished()
            while (rec.isReady(stream)) {
                rec.decode(stream)
            }
            activeStreamDecodeMs += (SystemClock.elapsedRealtime() - decodeStart).coerceAtLeast(0L)
            val text = rec.getResult(stream).text.trim()
            OfflineTranscribeResult(
                text = text,
                loadMs = activeStreamLoadMs,
                decodeMs = activeStreamDecodeMs
            )
        } finally {
            releaseActiveStreamLocked()
        }
    }

    fun cancelStream(sessionId: String?) = synchronized(lock) {
        if (sessionId == null || activeStreamSessionId == sessionId) {
            releaseActiveStreamLocked()
        }
    }

    fun unload() = synchronized(lock) {
        releaseActiveStreamLocked()
        runCatching { onlineRecognizer?.release() }
        runCatching { offlineRecognizer?.release() }
        onlineRecognizer = null
        offlineRecognizer = null
        loadedModelId = null
        Timber.i("EchoOfflineAsrEngine unloaded native model")
    }

    private fun releaseActiveStreamLocked() {
        runCatching { activeStream?.release() }
        activeStream = null
        activeStreamSessionId = null
        activeStreamLoadMs = 0L
        activeStreamDecodeMs = 0L
        activeStreamLastPartial = ""
    }

    private fun ensureLoadedLocked(
        modelId: String,
        files: EchoOfflineAsrModelLocator.ResolvedAsrModelFiles
    ): Long {
        val hwFile = files.hotwordsPath.takeIf { it.isNotBlank() }?.let { java.io.File(it) }?.takeIf { it.isFile && it.length() > 0L }
        val effectiveKey = if (hwFile != null) {
            "$modelId|hw:${hwFile.absolutePath}:${hwFile.lastModified()}:${hwFile.length()}"
        } else {
            modelId
        }
        if (loadedModelId == effectiveKey && (onlineRecognizer != null || offlineRecognizer != null)) {
            return 0L
        }
        unload()
        val loadStart = SystemClock.elapsedRealtime()
        val threads = Runtime.getRuntime().availableProcessors().coerceIn(2, 4)
        var hotwordsApplied = false
        when (files.arch) {
            EchoAsrModelArch.ONLINE_TRANSDUCER -> {
                val hasBpeVocab = files.bpeVocabPath.isNotBlank() && java.io.File(files.bpeVocabPath).isFile
                val baseModelConfig = OnlineModelConfig(
                    transducer = OnlineTransducerModelConfig(
                        encoder = files.encoderPath,
                        decoder = files.decoderPath,
                        joiner = files.joinerPath
                    ),
                    tokens = files.tokensPath,
                    numThreads = threads,
                    provider = "cpu",
                    modelType = ""
                )
                val recognizer = if (hwFile != null) {
                    runCatching {
                        val hwModelConfig = if (hasBpeVocab) {
                            baseModelConfig.copy(
                                modelingUnit = "cjkchar+bpe",
                                bpeVocab = files.bpeVocabPath
                            )
                        } else {
                            baseModelConfig
                        }
                        val hwConfig = OnlineRecognizerConfig(
                            featConfig = FeatureConfig(sampleRate = SAMPLE_RATE, featureDim = 80),
                            modelConfig = hwModelConfig,
                            enableEndpoint = false,
                            decodingMethod = "modified_beam_search",
                            maxActivePaths = 4,
                            hotwordsFile = hwFile.absolutePath,
                            hotwordsScore = 1.5f
                        )
                        OnlineRecognizer(assetManager = null, config = hwConfig)
                    }.onFailure { err ->
                        Timber.w(err, "EchoOfflineAsrEngine hotwords init failed, falling back to greedy_search")
                    }.getOrNull()
                } else {
                    null
                }
                hotwordsApplied = recognizer != null
                onlineRecognizer = recognizer ?: OnlineRecognizer(
                    assetManager = null,
                    config = OnlineRecognizerConfig(
                        featConfig = FeatureConfig(sampleRate = SAMPLE_RATE, featureDim = 80),
                        modelConfig = baseModelConfig,
                        enableEndpoint = false,
                        decodingMethod = "greedy_search"
                    )
                )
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
        loadedModelId = effectiveKey
        val loadMs = (SystemClock.elapsedRealtime() - loadStart).coerceAtLeast(0L)
        Timber.i(
            "EchoOfflineAsrEngine loaded model=%s arch=%s hotwords=%s threads=%d in %dms",
            modelId,
            files.arch,
            hotwordsApplied,
            threads,
            loadMs
        )
        return loadMs
    }

    companion object {
        private const val SAMPLE_RATE = 16_000
        private const val TAIL_SILENCE_SAMPLES = SAMPLE_RATE * 35 / 100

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
