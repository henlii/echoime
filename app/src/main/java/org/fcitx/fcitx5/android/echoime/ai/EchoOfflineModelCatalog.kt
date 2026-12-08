/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import java.io.File

enum class EchoOfflineModelCategory {
    ASR,
    RIME_GRAMMAR
}

enum class EchoAsrModelArch {
    ONLINE_TRANSDUCER,
    OFFLINE_SENSE_VOICE,
    OFFLINE_MOONSHINE_V2
}

enum class EchoArchiveFormat {
    TAR_BZ2,
    RAW_FILE
}

/**
 * 可在客户端离线模型管理页下载、启用和删除的模型规格描述。
 */
data class EchoOfflineModelSpec(
    val id: String,
    val category: EchoOfflineModelCategory,
    val displayName: String,
    val shortBadge: String,
    val description: String,
    val downloadUrl: String,
    val approxSizeMb: Int,
    val archiveFormat: EchoArchiveFormat,
    val asrArch: EchoAsrModelArch? = null,
    val pruneNonInt8: Boolean = false,
    val grammarFileName: String? = null,
    val grammarLanguage: String? = null,
    val recommended: Boolean = false
)

/**
 * 精选端侧离线模型目录（4 个 sherpa-onnx 中文/双语语音模型 + 2 个万象 Rime 语法模型）。
 */
object EchoOfflineModelCatalog {

    val MODELS: List<EchoOfflineModelSpec> = listOf(
        EchoOfflineModelSpec(
            id = "asr_x_asr_160ms_zh_en_punct",
            category = EchoOfflineModelCategory.ASR,
            displayName = "X-ASR 160ms 中英流式+标点",
            shortBadge = "流式 · 自带标点 · 推荐",
            description = "主力推荐：160ms 低延迟实时流式识别，支持中英混读并原生输出标点。",
            downloadUrl = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05.tar.bz2",
            approxSizeMb = 128,
            archiveFormat = EchoArchiveFormat.TAR_BZ2,
            asrArch = EchoAsrModelArch.ONLINE_TRANSDUCER,
            recommended = true
        ),
        EchoOfflineModelSpec(
            id = "asr_sense_voice_funasr_nano",
            category = EchoOfflineModelCategory.ASR,
            displayName = "SenseVoice FunASR-Nano（多语种）",
            shortBadge = "离线整句 · 自带标点",
            description = "高准度抗口音与噪声，支持中英日韩粤多语种，适合说完一整段转写。",
            downloadUrl = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-funasr-nano-int8-2025-12-17.tar.bz2",
            approxSizeMb = 179,
            archiveFormat = EchoArchiveFormat.TAR_BZ2,
            asrArch = EchoAsrModelArch.OFFLINE_SENSE_VOICE
        ),
        EchoOfflineModelSpec(
            id = "asr_moonshine_base_zh",
            category = EchoOfflineModelCategory.ASR,
            displayName = "Moonshine Base 中文量化版",
            shortBadge = "离线整句 · 轻量",
            description = "不足 100 MB 的轻量化中文整句模型，短语音识别快且省空间。",
            downloadUrl = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-moonshine-base-zh-quantized-2026-02-27.tar.bz2",
            approxSizeMb = 95,
            archiveFormat = EchoArchiveFormat.TAR_BZ2,
            asrArch = EchoAsrModelArch.OFFLINE_MOONSHINE_V2
        ),
        EchoOfflineModelSpec(
            id = "asr_zipformer_zh_14m",
            category = EchoOfflineModelCategory.ASR,
            displayName = "Zipformer-zh-14M（超轻流式）",
            shortBadge = "流式 · 精简约 25 MB",
            description = "极省空间与内存的中文流式模型，安装时自动剔除冗余权重（无标点）。",
            downloadUrl = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23.tar.bz2",
            approxSizeMb = 74,
            archiveFormat = EchoArchiveFormat.TAR_BZ2,
            asrArch = EchoAsrModelArch.ONLINE_TRANSDUCER,
            pruneNonInt8 = true
        ),
        EchoOfflineModelSpec(
            id = "rime_wanxiang_lts_zh_hans",
            category = EchoOfflineModelCategory.RIME_GRAMMAR,
            displayName = "万象简体拼音语法模型",
            shortBadge = "雾凇长句增强 · 推荐",
            description = "为雾凇拼音启用 8 字内 Octagram 语境重排，显著提升长句首选准确度。",
            downloadUrl = "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hans.gram",
            approxSizeMb = 364,
            archiveFormat = EchoArchiveFormat.RAW_FILE,
            grammarFileName = "wanxiang-lts-zh-hans.gram",
            grammarLanguage = "wanxiang-lts-zh-hans",
            recommended = true
        ),
        EchoOfflineModelSpec(
            id = "rime_wanxiang_lts_zh_hant",
            category = EchoOfflineModelCategory.RIME_GRAMMAR,
            displayName = "万象繁体拼音语法模型",
            shortBadge = "繁体长句增强",
            description = "面向繁体中文输入的万象 Octagram 语法模型，安装后自动重新部署 Rime。",
            downloadUrl = "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hant.gram",
            approxSizeMb = 366,
            archiveFormat = EchoArchiveFormat.RAW_FILE,
            grammarFileName = "wanxiang-lts-zh-hant.gram",
            grammarLanguage = "wanxiang-lts-zh-hant"
        )
    )

    val ASR_MODELS: List<EchoOfflineModelSpec> = MODELS.filter { it.category == EchoOfflineModelCategory.ASR }
    val RIME_GRAMMAR_MODELS: List<EchoOfflineModelSpec> = MODELS.filter { it.category == EchoOfflineModelCategory.RIME_GRAMMAR }

    fun findById(id: String): EchoOfflineModelSpec? = MODELS.firstOrNull { it.id == id }

    /**
     * 按可选镜像前缀重写下载地址（仅接受 http:// 或 https:// 前缀）。
     */
    fun resolveDownloadUrl(rawUrl: String, mirrorPrefix: String): String {
        val prefix = mirrorPrefix.trim()
        if (prefix.isEmpty()) return rawUrl
        if (!prefix.startsWith("http://", ignoreCase = true) &&
            !prefix.startsWith("https://", ignoreCase = true)
        ) {
            return rawUrl
        }
        val normalized = if (prefix.endsWith("/")) prefix else "$prefix/"
        return if (rawUrl.startsWith(normalized, ignoreCase = true)) {
            rawUrl
        } else {
            normalized + rawUrl
        }
    }
}

/**
 * 端侧语音模型目录文件自动定位器：
 * 兼容解压后带单层子目录的情况，优先挑选 INT8 量化权重。
 */
object EchoOfflineAsrModelLocator {

    data class ResolvedAsrModelFiles(
        val arch: EchoAsrModelArch,
        val tokensPath: String,
        val encoderPath: String = "",
        val decoderPath: String = "",
        val joinerPath: String = "",
        val mergedDecoderPath: String = "",
        val singleModelPath: String = ""
    )

    fun locate(modelDir: File, arch: EchoAsrModelArch): ResolvedAsrModelFiles? {
        if (!modelDir.isDirectory) return null
        val files = modelDir.walkTopDown().filter { it.isFile }.toList()
        if (files.isEmpty()) return null

        val tokens = files.firstOrNull { it.name.equals("tokens.txt", ignoreCase = true) }
            ?: return null

        return when (arch) {
            EchoAsrModelArch.ONLINE_TRANSDUCER -> {
                val encoder = pickPreferred(files, "encoder", ".onnx") ?: return null
                val decoder = pickPreferred(files, "decoder", ".onnx") ?: return null
                val joiner = pickPreferred(files, "joiner", ".onnx") ?: return null
                ResolvedAsrModelFiles(
                    arch = arch,
                    tokensPath = tokens.absolutePath,
                    encoderPath = encoder.absolutePath,
                    decoderPath = decoder.absolutePath,
                    joinerPath = joiner.absolutePath
                )
            }
            EchoAsrModelArch.OFFLINE_SENSE_VOICE -> {
                val model = files.firstOrNull { it.name.equals("model.int8.onnx", ignoreCase = true) }
                    ?: files.firstOrNull { it.name.endsWith(".int8.onnx", ignoreCase = true) }
                    ?: files.firstOrNull { it.name.equals("model.onnx", ignoreCase = true) }
                    ?: files.firstOrNull { it.name.endsWith(".onnx", ignoreCase = true) }
                    ?: return null
                ResolvedAsrModelFiles(
                    arch = arch,
                    tokensPath = tokens.absolutePath,
                    singleModelPath = model.absolutePath
                )
            }
            EchoAsrModelArch.OFFLINE_MOONSHINE_V2 -> {
                val encoder = files.firstOrNull { it.name.equals("encoder_model.ort", ignoreCase = true) }
                    ?: pickPreferred(files, "encoder", ".ort")
                    ?: pickPreferred(files, "encoder", ".onnx")
                    ?: return null
                val merged = files.firstOrNull { it.name.equals("decoder_model_merged.ort", ignoreCase = true) }
                    ?: files.firstOrNull {
                        it.name.contains("decoder", ignoreCase = true) &&
                            it.name.contains("merged", ignoreCase = true) &&
                            (it.name.endsWith(".ort", ignoreCase = true) || it.name.endsWith(".onnx", ignoreCase = true))
                    }
                    ?: pickPreferred(files, "decoder", ".ort")
                    ?: pickPreferred(files, "decoder", ".onnx")
                    ?: return null
                ResolvedAsrModelFiles(
                    arch = arch,
                    tokensPath = tokens.absolutePath,
                    encoderPath = encoder.absolutePath,
                    mergedDecoderPath = merged.absolutePath
                )
            }
        }
    }

    private fun pickPreferred(files: List<File>, keyword: String, ext: String): File? {
        val candidates = files.filter {
            it.name.contains(keyword, ignoreCase = true) && it.name.endsWith(ext, ignoreCase = true)
        }
        return candidates.firstOrNull { it.name.contains(".int8.", ignoreCase = true) }
            ?: candidates.firstOrNull()
    }
}
