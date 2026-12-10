/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime

import org.apache.commons.compress.archivers.tar.TarArchiveEntry
import org.apache.commons.compress.archivers.tar.TarArchiveOutputStream
import org.apache.commons.compress.compressors.bzip2.BZip2CompressorOutputStream
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrModelArch
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineAsrModelLocator
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.rime.RimeGrammarManager
import org.fcitx.fcitx5.android.echoime.voice.EchoOfflineAsrEngine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class EchoOfflineModelsTest {

    @Test
    fun resolveDownloadUrlNormalizesMirrorPrefix() {
        val raw = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/demo.tar.bz2"
        assertEquals(raw, EchoOfflineModelCatalog.resolveDownloadUrl(raw, ""))
        assertEquals(raw, EchoOfflineModelCatalog.resolveDownloadUrl(raw, "ftp://bad-mirror"))
        assertEquals(
            "https://mirror.example.com/$raw",
            EchoOfflineModelCatalog.resolveDownloadUrl(raw, "https://mirror.example.com")
        )
        assertEquals(
            "https://mirror.example.com/$raw",
            EchoOfflineModelCatalog.resolveDownloadUrl(raw, "https://mirror.example.com/")
        )
    }

    @Test
    fun modelLocatorResolvesAllThreeAsrArchitectures() {
        val root = Files.createTempDirectory("echoime-asr-locator").toFile()
        try {
            // 1. ONLINE_TRANSDUCER prefers int8 over fp32
            val tDir = File(root, "transducer/nested").apply { mkdirs() }
            File(tDir, "tokens.txt").writeText("a 1\n")
            File(tDir, "encoder-epoch-99.onnx").writeText("fp32")
            File(tDir, "encoder-epoch-99.int8.onnx").writeText("int8")
            File(tDir, "decoder-epoch-99.onnx").writeText("dec")
            File(tDir, "joiner-epoch-99.onnx").writeText("fp32")
            File(tDir, "joiner-epoch-99.int8.onnx").writeText("int8")

            val tRes = EchoOfflineAsrModelLocator.locate(File(root, "transducer"), EchoAsrModelArch.ONLINE_TRANSDUCER)
            assertNotNull(tRes)
            assertTrue(tRes!!.encoderPath.endsWith("encoder-epoch-99.int8.onnx"))
            assertTrue(tRes.joinerPath.endsWith("joiner-epoch-99.int8.onnx"))

            // 2. OFFLINE_SENSE_VOICE
            val sDir = File(root, "sensevoice/sub").apply { mkdirs() }
            File(sDir, "tokens.txt").writeText("b 1\n")
            File(sDir, "model.int8.onnx").writeText("sv")
            val sRes = EchoOfflineAsrModelLocator.locate(File(root, "sensevoice"), EchoAsrModelArch.OFFLINE_SENSE_VOICE)
            assertNotNull(sRes)
            assertTrue(sRes!!.singleModelPath.endsWith("model.int8.onnx"))

            // 3. OFFLINE_MOONSHINE_V2
            val mDir = File(root, "moonshine/sub").apply { mkdirs() }
            File(mDir, "tokens.txt").writeText("c 1\n")
            File(mDir, "encoder_model.ort").writeText("enc")
            File(mDir, "decoder_model_merged.ort").writeText("dec")
            val mRes = EchoOfflineAsrModelLocator.locate(File(root, "moonshine"), EchoAsrModelArch.OFFLINE_MOONSHINE_V2)
            assertNotNull(mRes)
            assertTrue(mRes!!.encoderPath.endsWith("encoder_model.ort"))
            assertTrue(mRes.mergedDecoderPath.endsWith("decoder_model_merged.ort"))

            // 4. Missing tokens -> null
            val badDir = File(root, "empty").apply { mkdirs() }
            assertNull(EchoOfflineAsrModelLocator.locate(badDir, EchoAsrModelArch.OFFLINE_SENSE_VOICE))
        } finally {
            root.deleteRecursively()
        }
    }

    @Test
    fun rimeGrammarPatchPreservesUserConfigAndCleansUp() {
        val fresh = RimeGrammarManager.buildPatchedYaml(null, "wanxiang-lts-zh-hans")
        assertTrue(fresh.contains("patch:"))
        assertTrue(fresh.contains("grammar/language: wanxiang-lts-zh-hans"))
        assertTrue(fresh.contains("grammar/collocation_max_length: 6"))
        assertTrue(fresh.contains("grammar/collocation_penalty: -14"))
        assertTrue(fresh.contains("translator/max_homophones: 8"))

        val withComment = "patch: # user custom\n  menu/page_size: 7\n"
        val corrEnabled = RimeGrammarManager.buildPatchedSpellingCorrectionYaml(withComment, true)
        assertTrue(corrEnabled.contains("menu/page_size: 7"))
        assertTrue(corrEnabled.contains("translator/enable_correction: true"))
        val corrDisabled = RimeGrammarManager.buildPatchedSpellingCorrectionYaml(corrEnabled, false)
        assertFalse(corrDisabled.contains("translator/enable_correction: true"))
        assertTrue(corrDisabled.contains("translator/enable_correction: false"))

        val withUser = """
            patch:
              menu/page_size: 7
        """.trimIndent() + "\n"
        val merged = RimeGrammarManager.buildPatchedYaml(withUser, "wanxiang-lts-zh-hans")
        assertTrue(merged.contains("menu/page_size: 7"))
        assertTrue(merged.contains("grammar/language: wanxiang-lts-zh-hans"))

        val switched = RimeGrammarManager.buildPatchedYaml(merged, "wanxiang-lts-zh-hant")
        assertFalse(switched.contains("wanxiang-lts-zh-hans"))
        assertTrue(switched.contains("grammar/language: wanxiang-lts-zh-hant"))
        assertTrue(switched.contains("menu/page_size: 7"))

        val removedKeepUser = RimeGrammarManager.buildPatchedYaml(switched, null)
        assertFalse(removedKeepUser.contains("grammar/language"))
        assertTrue(removedKeepUser.contains("menu/page_size: 7"))

        val removedEmpty = RimeGrammarManager.buildPatchedYaml(fresh, null)
        assertEquals("", removedEmpty)
    }

    @Test
    fun pcm16LeToFloatArrayConvertsSignedLittleEndianSamples() {
        // 0, +32767 (0x7FFF -> FF 7F), -32768 (0x8000 -> 00 80)
        val pcm = byteArrayOf(0x00, 0x00, 0xFF.toByte(), 0x7F, 0x00, 0x80.toByte())
        val floats = EchoOfflineAsrEngine.pcm16LeToFloatArray(pcm)
        assertEquals(3, floats.size)
        assertEquals(0.0f, floats[0], 0.0001f)
        assertEquals(32767f / 32768f, floats[1], 0.001f)
        assertEquals(-1.0f, floats[2], 0.0001f)
    }

    @Test
    fun extractTarBz2SafelyBlocksTarSlipAndPrunesFp32() {
        val root = Files.createTempDirectory("echoime-tar-test").toFile()
        try {
            val goodArchive = File(root, "good.tar.bz2")
            writeTarBz2(
                goodArchive,
                mapOf(
                    "pkg/tokens.txt" to "tok",
                    "pkg/encoder.int8.onnx" to "i8",
                    "pkg/encoder.onnx" to "fp32",
                    "pkg/test.wav" to "wav"
                )
            )
            val outDir = File(root, "out").apply { mkdirs() }
            EchoOfflineModelManager.extractTarBz2Safely(goodArchive, outDir)
            EchoOfflineModelManager.pruneNonInt8Weights(outDir)
            assertTrue(File(outDir, "pkg/encoder.int8.onnx").isFile)
            assertFalse(File(outDir, "pkg/encoder.onnx").exists())
            assertFalse(File(outDir, "pkg/test.wav").exists())

            val evilArchive = File(root, "evil.tar.bz2")
            writeTarBz2(evilArchive, mapOf("../escape.txt" to "bad"))
            val evilOut = File(root, "evil_out").apply { mkdirs() }
            var blocked = false
            try {
                EchoOfflineModelManager.extractTarBz2Safely(evilArchive, evilOut)
            } catch (_: SecurityException) {
                blocked = true
            }
            assertTrue(blocked)
            assertFalse(File(root, "escape.txt").exists())
        } finally {
            root.deleteRecursively()
        }
    }

    private fun writeTarBz2(dest: File, entries: Map<String, String>) {
        dest.outputStream().buffered().use { fos ->
            BZip2CompressorOutputStream(fos).use { bz2 ->
                TarArchiveOutputStream(bz2).use { tar ->
                    for ((name, content) in entries) {
                        val bytes = content.toByteArray(Charsets.UTF_8)
                        val entry = TarArchiveEntry(name).apply { size = bytes.size.toLong() }
                        tar.putArchiveEntry(entry)
                        tar.write(bytes)
                        tar.closeArchiveEntry()
                    }
                }
            }
        }
    }
}
