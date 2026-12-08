/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.rime

import timber.log.Timber
import java.io.File

/**
 * Rime Octagram 拼音语法模型配置管理器：
 * 通过在 rime_ice.custom.yaml 中维护带起止标记的 patch 块启用/停用万象语法模型，
 * 不破坏用户已有的其他自定义配置，修改后自动触发 Rime 重新部署。
 */
object RimeGrammarManager {

    private const val CUSTOM_YAML_NAME = "rime_ice.custom.yaml"
    private const val BLOCK_BEGIN = "# echoime-grammar:begin"
    private const val BLOCK_END = "# echoime-grammar:end"
    private val lock = Any()

    fun grammarFile(
        fileName: String,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): File = File(RimeBootstrap.rimeUserDir(extDataDir), fileName)

    fun customYamlFile(extDataDir: File = RimeBootstrap.resolveExtDataDir()): File =
        File(RimeBootstrap.rimeUserDir(extDataDir), CUSTOM_YAML_NAME)

    /**
     * 构造更新后的 rime_ice.custom.yaml 内容；若移除托管块后无其他有效配置则返回空串。
     */
    fun buildPatchedYaml(existingContent: String?, grammarLanguage: String?): String {
        val cleanedLines = stripManagedBlock(existingContent.orEmpty())
        val lang = grammarLanguage?.trim().orEmpty()
        if (lang.isEmpty()) {
            val nonEmpty = cleanedLines.filter { it.isNotBlank() }
            if (nonEmpty.isEmpty() || (nonEmpty.size == 1 && nonEmpty[0].trim() == "patch:")) {
                return ""
            }
            return cleanedLines.joinToString("\n").trimEnd() + "\n"
        }

        val blockLines = listOf(
            "  $BLOCK_BEGIN",
            "  grammar/language: $lang",
            "  grammar/collocation_max_length: 5",
            "  grammar/collocation_min_length: 2",
            "  translator/contextual_suggestions: true",
            "  translator/max_homophones: 7",
            "  translator/max_homographs: 7",
            "  $BLOCK_END"
        )

        val patchIdx = cleanedLines.indexOfFirst { it.trim() == "patch:" }
        val result = if (patchIdx >= 0) {
            val out = cleanedLines.toMutableList()
            out.addAll(patchIdx + 1, blockLines)
            out
        } else {
            val out = cleanedLines.toMutableList()
            if (out.isNotEmpty() && out.last().isNotBlank()) {
                out.add("")
            }
            out.add("patch:")
            out.addAll(blockLines)
            out
        }
        return result.joinToString("\n").trimEnd() + "\n"
    }

    private fun stripManagedBlock(content: String): List<String> {
        if (content.isBlank()) return emptyList()
        val out = mutableListOf<String>()
        var skipping = false
        for (line in content.lines()) {
            val trimmed = line.trim()
            if (trimmed == BLOCK_BEGIN) {
                skipping = true
                continue
            }
            if (skipping) {
                if (trimmed == BLOCK_END) {
                    skipping = false
                }
                continue
            }
            out.add(line)
        }
        while (out.isNotEmpty() && out.last().isBlank()) {
            out.removeAt(out.lastIndex)
        }
        return out
    }

    fun applyGrammar(
        grammarLanguage: String?,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> = synchronized(lock) {
        runCatching {
            val file = customYamlFile(extDataDir)
            val existing = if (file.isFile) file.readText(Charsets.UTF_8) else null
            val updated = buildPatchedYaml(existing, grammarLanguage)
            if (updated.isEmpty()) {
                if (file.isFile) {
                    file.delete()
                }
                return@runCatching
            }
            file.parentFile?.let { parent ->
                if (!parent.exists()) parent.mkdirs()
            }
            val tmp = File(file.parentFile, "${file.name}.tmp")
            try {
                tmp.writeText(updated, Charsets.UTF_8)
                if (!tmp.renameTo(file)) {
                    tmp.copyTo(file, overwrite = true)
                    tmp.delete()
                }
            } catch (e: Exception) {
                tmp.delete()
                throw e
            }
            Timber.i("Updated Rime grammar config: language=%s", grammarLanguage ?: "<disabled>")
        }
    }

    suspend fun enableAndDeploy(
        grammarLanguage: String,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> {
        val applied = applyGrammar(grammarLanguage, extDataDir)
        if (applied.isFailure) return applied
        return RimeSyncController.triggerDeploy()
    }

    suspend fun disableAndDeploy(
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> {
        val applied = applyGrammar(null, extDataDir)
        if (applied.isFailure) return applied
        return RimeSyncController.triggerDeploy()
    }
}
