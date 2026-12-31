/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.voice

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.sqrt

/**
 * 16 kHz / 16-bit / 单声道 PCM 录音器与标准 RIFF/WAVE 编码器。
 * 硬上限 60 秒防止异常占用内存；录音期间按约 50ms 回调归一化音量（0..1）。
 */
class EchoAudioRecorder {

    sealed interface StopResult {
        data class Ready(
            val wavBytes: ByteArray,
            val pcmBytes: ByteArray,
            val durationMs: Long
        ) : StopResult
        data object TooShort : StopResult
        data object Empty : StopResult
    }

    data class WavSnapshot(
        val wavBytes: ByteArray,
        val pcmBytes: ByteArray,
        val pcmBytesCount: Int,
        val durationMs: Long
    )

    private val recording = AtomicBoolean(false)
    private var audioRecord: AudioRecord? = null
    private var workerThread: Thread? = null
    private val pcmBuffer = ByteArrayOutputStream(32 * 1024)
    private val lock = Any()
    private var startedAtMs: Long = 0L

    @SuppressLint("MissingPermission")
    fun start(
        onAmplitude: (level: Float, elapsedMs: Long) -> Unit,
        onAutoLimitReached: () -> Unit = {},
        onPcmChunk: ((chunk: ByteArray, length: Int) -> Unit)? = null
    ): Result<Unit> = runCatching {
        synchronized(lock) {
            if (recording.get()) {
                return@runCatching
            }
            pcmBuffer.reset()
            val minBuf = AudioRecord.getMinBufferSize(
                SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT
            )
            require(minBuf > 0) { "设备不支持 16kHz 单声道录音" }
            val bufferBytes = maxOf(minBuf * 2, SAMPLE_RATE / 5 * BYTES_PER_SAMPLE)

            val rec = createAudioRecord(bufferBytes)
                ?: throw IllegalStateException("麦克风初始化失败，可能正被其他应用占用")

            try {
                rec.startRecording()
            } catch (e: Throwable) {
                runCatching { rec.release() }
                throw e
            }
            audioRecord = rec
            startedAtMs = System.currentTimeMillis()
            recording.set(true)

            val thread = Thread({
                val chunk = ByteArray(FRAME_BYTES)
                var totalBytes = 0
                try {
                    while (recording.get()) {
                        val read = rec.read(chunk, 0, chunk.size)
                        if (read > 0) {
                            var toWrite = 0
                            synchronized(lock) {
                                val remaining = MAX_PCM_BYTES - totalBytes
                                toWrite = minOf(read, remaining)
                                if (toWrite > 0) {
                                    pcmBuffer.write(chunk, 0, toWrite)
                                    totalBytes += toWrite
                                }
                            }
                            if (onPcmChunk != null && toWrite > 0) {
                                onPcmChunk.invoke(chunk.copyOf(toWrite), toWrite)
                            }
                            val level = computeNormalizedRms(chunk, read)
                            val elapsed = (System.currentTimeMillis() - startedAtMs).coerceAtLeast(0L)
                            onAmplitude(level, elapsed)
                            if (totalBytes >= MAX_PCM_BYTES) {
                                recording.set(false)
                                onAutoLimitReached()
                                break
                            }
                        } else if (read < 0) {
                            break
                        }
                    }
                } catch (_: Throwable) {
                    // 停录或释放时的正常中断
                }
            }, "echoime-voice-rec")
            workerThread = thread
            thread.start()
        }
    }

    fun stopAndEncodeWav(minDurationMs: Long = MIN_DURATION_MS): StopResult =
        stop(minDurationMs = minDurationMs, encodeWav = true)

    fun stop(minDurationMs: Long = MIN_DURATION_MS, encodeWav: Boolean = true): StopResult {
        val rec: AudioRecord?
        val t: Thread?
        synchronized(lock) {
            if (!recording.getAndSet(false) && audioRecord == null) {
                return StopResult.Empty
            }
            rec = audioRecord
            audioRecord = null
            t = workerThread
            workerThread = null
        }
        // 在锁外停止与等待录音线程退出，避免与线程内写 pcmBuffer 形成互锁
        runCatching { rec?.stop() }
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(500L) }
        }
        runCatching { rec?.release() }

        val rawPcm: ByteArray
        val durationMs: Long
        synchronized(lock) {
            rawPcm = pcmBuffer.toByteArray()
            pcmBuffer.reset()
            durationMs = (rawPcm.size.toLong() * 1000L) / (SAMPLE_RATE * BYTES_PER_SAMPLE)
        }
        if (rawPcm.isEmpty()) return StopResult.Empty
        if (durationMs < minDurationMs) return StopResult.TooShort
        val wav = if (encodeWav) encodeWav(rawPcm, SAMPLE_RATE) else ByteArray(0)
        return StopResult.Ready(wav, rawPcm, durationMs)
    }

    fun cancel() {
        val rec: AudioRecord?
        val t: Thread?
        synchronized(lock) {
            recording.set(false)
            rec = audioRecord
            audioRecord = null
            t = workerThread
            workerThread = null
        }
        runCatching { rec?.stop() }
        if (t != null && t !== Thread.currentThread()) {
            runCatching { t.join(500L) }
        }
        runCatching { rec?.release() }
        synchronized(lock) {
            pcmBuffer.reset()
        }
    }

    fun isRecording(): Boolean = recording.get()

    fun snapshotWav(minDurationMs: Long = 900L): WavSnapshot? {
        val minBytes = (SAMPLE_RATE * BYTES_PER_SAMPLE * minDurationMs) / 1000L
        val pcmCopy: ByteArray
        synchronized(lock) {
            if (!recording.get() || pcmBuffer.size() < minBytes) {
                return null
            }
            pcmCopy = pcmBuffer.toByteArray()
        }
        val durationMs = (pcmCopy.size.toLong() * 1000L) / (SAMPLE_RATE * BYTES_PER_SAMPLE)
        return WavSnapshot(
            wavBytes = encodeWav(pcmCopy, SAMPLE_RATE),
            pcmBytes = pcmCopy,
            pcmBytesCount = pcmCopy.size,
            durationMs = durationMs
        )
    }

    @SuppressLint("MissingPermission")
    private fun createAudioRecord(bufferBytes: Int): AudioRecord? {
        val sources = intArrayOf(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            MediaRecorder.AudioSource.MIC
        )
        for (source in sources) {
            val rec = runCatching {
                AudioRecord(
                    source,
                    SAMPLE_RATE,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    bufferBytes
                )
            }.getOrNull()
            if (rec != null) {
                if (rec.state == AudioRecord.STATE_INITIALIZED) {
                    return rec
                }
                runCatching { rec.release() }
            }
        }
        return null
    }

    companion object {
        const val SAMPLE_RATE = 16_000
        const val CHANNELS = 1
        const val BITS_PER_SAMPLE = 16
        const val BYTES_PER_SAMPLE = BITS_PER_SAMPLE / 8
        const val MAX_RECORD_SECONDS = 60
        const val MAX_PCM_BYTES = SAMPLE_RATE * CHANNELS * BYTES_PER_SAMPLE * MAX_RECORD_SECONDS
        const val MIN_DURATION_MS = 350L
        private const val FRAME_BYTES = SAMPLE_RATE / 25 * BYTES_PER_SAMPLE // ~40ms

        fun encodeWav(pcmBytes: ByteArray, sampleRate: Int = SAMPLE_RATE): ByteArray {
            val byteRate = sampleRate * CHANNELS * BYTES_PER_SAMPLE
            val blockAlign = CHANNELS * BYTES_PER_SAMPLE
            val dataSize = pcmBytes.size
            val chunkSize = 36 + dataSize

            val out = ByteArray(44 + dataSize)
            val bb = ByteBuffer.wrap(out).order(ByteOrder.LITTLE_ENDIAN)
            bb.put('R'.code.toByte()); bb.put('I'.code.toByte()); bb.put('F'.code.toByte()); bb.put('F'.code.toByte())
            bb.putInt(chunkSize)
            bb.put('W'.code.toByte()); bb.put('A'.code.toByte()); bb.put('V'.code.toByte()); bb.put('E'.code.toByte())
            bb.put('f'.code.toByte()); bb.put('m'.code.toByte()); bb.put('t'.code.toByte()); bb.put(' '.code.toByte())
            bb.putInt(16) // PCM subchunk size
            bb.putShort(1) // PCM format
            bb.putShort(CHANNELS.toShort())
            bb.putInt(sampleRate)
            bb.putInt(byteRate)
            bb.putShort(blockAlign.toShort())
            bb.putShort(BITS_PER_SAMPLE.toShort())
            bb.put('d'.code.toByte()); bb.put('a'.code.toByte()); bb.put('t'.code.toByte()); bb.put('a'.code.toByte())
            bb.putInt(dataSize)
            System.arraycopy(pcmBytes, 0, out, 44, dataSize)
            return out
        }

        internal fun computeNormalizedRms(pcm: ByteArray, len: Int): Float {
            if (len < 2) return 0f
            var sumSq = 0.0
            var samples = 0
            var i = 0
            while (i + 1 < len) {
                val lo = pcm[i].toInt() and 0xFF
                val hi = pcm[i + 1].toInt()
                val sample = (hi shl 8) or lo
                sumSq += sample.toDouble() * sample.toDouble()
                samples++
                i += 2
            }
            if (samples == 0) return 0f
            val rms = sqrt(sumSq / samples) / 32768.0
            return (rms * 4.5).toFloat().coerceIn(0f, 1f)
        }
    }
}
