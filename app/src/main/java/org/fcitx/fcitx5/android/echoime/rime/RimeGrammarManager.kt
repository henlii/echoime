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

    private fun isPatchHeader(line: String): Boolean {
        val trimmed = line.trim()
        if (!trimmed.startsWith("patch:")) return false
        val rest = trimmed.removePrefix("patch:").trim()
        return rest.isEmpty() || rest.startsWith("#")
    }

    /**
     * 构造更新后的 rime_ice.custom.yaml 内容；若移除托管块后无其他有效配置则返回空串。
     */
    fun buildPatchedYaml(existingContent: String?, grammarLanguage: String?): String {
        val cleanedLines = stripManagedBlock(existingContent.orEmpty())
        val lang = grammarLanguage?.trim().orEmpty()
        if (lang.isEmpty()) {
            val nonEmpty = cleanedLines.filter { it.isNotBlank() }
            if (nonEmpty.isEmpty() || (nonEmpty.size == 1 && isPatchHeader(nonEmpty[0]))) {
                return ""
            }
            return cleanedLines.joinToString("\n").trimEnd() + "\n"
        }

        val blockLines = listOf(
            "  $BLOCK_BEGIN",
            "  grammar/language: $lang",
            "  grammar/collocation_max_length: 6",
            "  grammar/collocation_min_length: 2",
            "  grammar/collocation_penalty: -14",
            "  grammar/non_collocation_penalty: -6",
            "  grammar/weak_collocation_penalty: -100",
            "  grammar/rear_penalty: -18",
            "  translator/contextual_suggestions: true",
            "  translator/max_homophones: 8",
            "  translator/max_homographs: 8",
            "  $BLOCK_END"
        )

        val patchIdx = cleanedLines.indexOfFirst { isPatchHeader(it) }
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

    /**
     * 构造更新 `translator/enable_correction` 后的 rime_ice.custom.yaml 内容。
     */
    fun buildPatchedSpellingCorrectionYaml(existingContent: String?, enabled: Boolean): String {
        val lines = existingContent.orEmpty().lines().filterNot { line ->
            val trimmed = line.trim().trimStart('"', '\'')
            trimmed.startsWith("translator/enable_correction:") ||
                trimmed.startsWith("translator/enable_correction\":") ||
                trimmed.startsWith("translator/enable_correction':")
        }.toMutableList()
        while (lines.isNotEmpty() && lines.last().isBlank()) {
            lines.removeAt(lines.lastIndex)
        }
        val entry = "  translator/enable_correction: $enabled"
        val patchIdx = lines.indexOfFirst { isPatchHeader(it) }
        if (patchIdx >= 0) {
            lines.add(patchIdx + 1, entry)
        } else {
            if (lines.isNotEmpty() && lines.last().isNotBlank()) {
                lines.add("")
            }
            lines.add("patch:")
            lines.add(entry)
        }
        return lines.joinToString("\n").trimEnd() + "\n"
    }

    private fun readCurrentPunctAndTypoPrefs(defaultTypo: Boolean = true): Triple<Boolean, Boolean, Boolean> {
        val voice = runCatching {
            org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance().echoVoice
        }.getOrNull()
        val typoOn = runCatching { voice?.spellingCorrectionEnabled?.getValue() }.getOrNull() ?: defaultTypo
        val autoConvert = runCatching { voice?.autoConvertSymbol?.getValue() }.getOrNull() ?: true
        val autoPair = runCatching { voice?.autoPairPunct?.getValue() }.getOrNull() ?: true
        return Triple(typoOn, autoConvert, autoPair)
    }

    fun setSpellingCorrection(
        enabled: Boolean,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> = synchronized(lock) {
        runCatching {
            val (latestTypo, autoConvert, autoPair) = readCurrentPunctAndTypoPrefs(defaultTypo = enabled)
            val file = customYamlFile(extDataDir)
            val existing = if (file.isFile) file.readText(Charsets.UTF_8) else null
            val updated = buildPatchedSpellingCorrectionYaml(existing, latestTypo)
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
            Timber.i("Updated spelling correction: enabled=%s", latestTypo)
            val schema = readActiveSchema(extDataDir)
            val fuzzy = readFuzzyFlags(extDataDir)
            writeWowTypeConfigIni(
                extDataDir = extDataDir,
                schemaId = schema,
                enabledFuzzyKeys = fuzzy,
                typoCorrection = latestTypo,
                autoConvertSymbol = autoConvert,
                autoPairPunct = autoPair
            )
        }
    }

    suspend fun setSpellingCorrectionAndDeploy(
        enabled: Boolean,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> {
        val applied = setSpellingCorrection(enabled, extDataDir)
        if (applied.isFailure) return applied
        return RimeSyncController.triggerDeploy()
    }

    suspend fun syncPunctSettingsAndReload(
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> {
        val applied = synchronized(lock) {
            runCatching {
                val schema = readActiveSchema(extDataDir)
                val fuzzy = readFuzzyFlags(extDataDir)
                val (typoOn, autoConvertSymbol, autoPairPunct) = readCurrentPunctAndTypoPrefs()
                writeWowTypeConfigIni(
                    extDataDir = extDataDir,
                    schemaId = schema,
                    enabledFuzzyKeys = fuzzy,
                    typoCorrection = typoOn,
                    autoConvertSymbol = autoConvertSymbol,
                    autoPairPunct = autoPairPunct
                )
            }
        }
        if (applied.isFailure) return applied
        return RimeSyncController.triggerReloadPunct()
    }

    suspend fun setPunctSettingsAndDeploy(
        @Suppress("UNUSED_PARAMETER") autoConvertSymbol: Boolean,
        @Suppress("UNUSED_PARAMETER") autoPairPunct: Boolean,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> = syncPunctSettingsAndReload(extDataDir)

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

    data class InputSchemaOption(val id: String, val label: String)
    data class FuzzyPairOption(val key: String, val label: String, val rules: List<String>)

    val SUPPORTED_SCHEMAS: List<InputSchemaOption> = listOf(
        InputSchemaOption("rime_ice", "全拼（雾凇拼音）"),
        InputSchemaOption("double_pinyin_flypy", "小鹤双拼"),
        InputSchemaOption("double_pinyin", "自然码双拼"),
        InputSchemaOption("double_pinyin_mspy", "微软双拼"),
        InputSchemaOption("double_pinyin_sogou", "搜狗双拼"),
        InputSchemaOption("double_pinyin_abc", "智能 ABC 双拼"),
        InputSchemaOption("double_pinyin_jiajia", "拼音加加双拼"),
        InputSchemaOption("double_pinyin_ziguang", "紫光双拼")
    )

    val FUZZY_PAIRS: List<FuzzyPairOption> = listOf(
        FuzzyPairOption("zh_ch_sh", "z/c/s ↔ zh/ch/sh", listOf("derive/^([zcs])h/\$1/", "derive/^([zcs])([^h])/\$1h\$2/")),
        FuzzyPairOption("l_n", "l ↔ n", listOf("derive/^l/n/", "derive/^n/l/")),
        FuzzyPairOption("f_h", "f ↔ h", listOf("derive/^f/h/", "derive/^h/f/")),
        FuzzyPairOption("r_l", "r ↔ l", listOf("derive/^l/r/", "derive/^r/l/")),
        FuzzyPairOption("an_ang", "an ↔ ang", listOf("derive/ang\$/an/", "derive/an\$/ang/")),
        FuzzyPairOption("en_eng", "en ↔ eng", listOf("derive/eng\$/en/", "derive/en\$/eng/")),
        FuzzyPairOption("in_ing", "in ↔ ing", listOf("derive/in\$/ing/", "derive/ing\$/in/")),
        FuzzyPairOption("ian_iang", "ian ↔ iang", listOf("derive/ian\$/iang/", "derive/iang\$/ian/")),
        FuzzyPairOption("uan_uang", "uan ↔ uang", listOf("derive/uan\$/uang/", "derive/uang\$/uan/"))
    )

    private const val FUZZY_BEGIN = "# echoime-fuzzy:begin"
    private const val FUZZY_END = "# echoime-fuzzy:end"

    fun fuzzyMaskForKeys(enabledKeys: Set<String>): Int {
        var mask = 0
        if ("zh_ch_sh" in enabledKeys) mask = mask or (1 or 2 or 4)
        if ("l_n" in enabledKeys) mask = mask or 8
        if ("f_h" in enabledKeys) mask = mask or 16
        if ("r_l" in enabledKeys) mask = mask or 32
        if ("an_ang" in enabledKeys) mask = mask or 64
        if ("en_eng" in enabledKeys) mask = mask or 128
        if ("in_ing" in enabledKeys) mask = mask or 256
        if ("ian_iang" in enabledKeys) mask = mask or 512
        if ("uan_uang" in enabledKeys) mask = mask or 1024
        return mask
    }

    fun fuzzyKeysFromMask(mask: Int): Set<String> {
        val out = mutableSetOf<String>()
        if ((mask and (1 or 2 or 4)) != 0) out.add("zh_ch_sh")
        if ((mask and 8) != 0) out.add("l_n")
        if ((mask and 16) != 0) out.add("f_h")
        if ((mask and 32) != 0) out.add("r_l")
        if ((mask and 64) != 0) out.add("an_ang")
        if ((mask and 128) != 0) out.add("en_eng")
        if ((mask and 256) != 0) out.add("in_ing")
        if ((mask and 512) != 0) out.add("ian_iang")
        if ((mask and 1024) != 0) out.add("uan_uang")
        return out
    }

    fun writeWowTypeConfigIni(
        extDataDir: File,
        schemaId: String,
        enabledFuzzyKeys: Set<String>,
        typoCorrection: Boolean,
        autoConvertSymbol: Boolean = runCatching {
            org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance()
                .echoVoice.autoConvertSymbol.getValue()
        }.getOrDefault(true),
        autoPairPunct: Boolean = runCatching {
            org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance()
                .echoVoice.autoPairPunct.getValue()
        }.getOrDefault(true)
    ) {
        val wtDir = RimeBootstrap.wowtypeUserDir(extDataDir)
        if (!wtDir.exists()) wtDir.mkdirs()
        val cfgFile = File(wtDir, "config.ini")
        val safeSchema = if (SUPPORTED_SCHEMAS.any { it.id == schemaId }) schemaId else "rime_ice"
        val content = buildString {
            appendLine("# EchoIME WowType runtime config")
            appendLine("schema=$safeSchema")
            appendLine("fuzzy_mask=${fuzzyMaskForKeys(enabledFuzzyKeys)}")
            appendLine("typo_correction=${if (typoCorrection) 1 else 0}")
            appendLine("auto_convert_symbol=${if (autoConvertSymbol) 1 else 0}")
            appendLine("auto_pair_punct=${if (autoPairPunct) 1 else 0}")
        }
        writeAtomic(cfgFile, content)
    }

    fun readActiveSchema(extDataDir: File = RimeBootstrap.resolveExtDataDir()): String {
        val wtCfg = File(RimeBootstrap.wowtypeUserDir(extDataDir), "config.ini")
        if (wtCfg.isFile) {
            val text = runCatching { wtCfg.readText(Charsets.UTF_8) }.getOrDefault("")
            val m = Regex("""(?m)^schema\s*=\s*([A-Za-z0-9_]+)""").find(text)
            val id = m?.groupValues?.getOrNull(1)?.trim().orEmpty()
            if (SUPPORTED_SCHEMAS.any { it.id == id }) return id
        }
        val file = File(RimeBootstrap.rimeUserDir(extDataDir), "default.custom.yaml")
        if (!file.isFile) return "rime_ice"
        val text = runCatching { file.readText(Charsets.UTF_8) }.getOrDefault("")
        val m = Regex("""-\s*schema:\s*([A-Za-z0-9_]+)""").find(text)
        val id = m?.groupValues?.getOrNull(1)?.trim().orEmpty()
        return if (SUPPORTED_SCHEMAS.any { it.id == id }) id else "rime_ice"
    }

    fun readFuzzyFlags(extDataDir: File = RimeBootstrap.resolveExtDataDir()): Set<String> {
        val wtCfg = File(RimeBootstrap.wowtypeUserDir(extDataDir), "config.ini")
        if (wtCfg.isFile) {
            val text = runCatching { wtCfg.readText(Charsets.UTF_8) }.getOrDefault("")
            val m = Regex("""(?m)^fuzzy_mask\s*=\s*(\d+)""").find(text)
            val mask = m?.groupValues?.getOrNull(1)?.toIntOrNull()
            if (mask != null) return fuzzyKeysFromMask(mask)
        }
        val file = customYamlFile(extDataDir)
        if (!file.isFile) return emptySet()
        val text = runCatching { file.readText(Charsets.UTF_8) }.getOrDefault("")
        return FUZZY_PAIRS.filter { opt -> opt.rules.any { r -> text.contains(r) } }.map { it.key }.toSet()
    }

    internal fun buildPatchedFuzzyYaml(existingContent: String?, enabledKeys: Set<String>): String {
        val out = mutableListOf<String>()
        var skipping = false
        for (line in existingContent.orEmpty().lines()) {
            val trimmed = line.trim()
            if (trimmed == FUZZY_BEGIN) {
                skipping = true
                continue
            }
            if (skipping) {
                if (trimmed == FUZZY_END) skipping = false
                continue
            }
            out.add(line)
        }
        while (out.isNotEmpty() && out.last().isBlank()) out.removeAt(out.lastIndex)

        val rules = FUZZY_PAIRS.filter { it.key in enabledKeys }.flatMap { it.rules }
        if (rules.isEmpty()) {
            val nonEmpty = out.filter { it.isNotBlank() }
            if (nonEmpty.isEmpty() || (nonEmpty.size == 1 && isPatchHeader(nonEmpty[0]))) return ""
            return out.joinToString("\n").trimEnd() + "\n"
        }

        val block = mutableListOf("  $FUZZY_BEGIN", "  speller/algebra/+:")
        for (r in rules) {
            block.add("    - $r")
        }
        block.add("  $FUZZY_END")

        val patchIdx = out.indexOfFirst { isPatchHeader(it) }
        if (patchIdx >= 0) {
            out.addAll(patchIdx + 1, block)
        } else {
            if (out.isNotEmpty() && out.last().isNotBlank()) out.add("")
            out.add("patch:")
            out.addAll(block)
        }
        return out.joinToString("\n").trimEnd() + "\n"
    }

    private fun writeAtomic(file: File, content: String) {
        file.parentFile?.let { if (!it.exists()) it.mkdirs() }
        val tmp = File(file.parentFile, "${file.name}.tmp")
        try {
            tmp.writeText(content, Charsets.UTF_8)
            if (!tmp.renameTo(file)) {
                tmp.copyTo(file, overwrite = true)
                tmp.delete()
            }
        } catch (e: Exception) {
            tmp.delete()
            throw e
        }
    }

    fun applySchemaAndFuzzy(
        schemaId: String,
        enabledFuzzyKeys: Set<String>,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> = synchronized(lock) {
        runCatching {
            val safeSchema = if (SUPPORTED_SCHEMAS.any { it.id == schemaId }) schemaId else "rime_ice"
            val rimeDir = RimeBootstrap.rimeUserDir(extDataDir)
            if (!rimeDir.exists()) rimeDir.mkdirs()

            // 1. 更新 default.custom.yaml 中的 schema_list（保留其他已有 patch 键）
            val defFile = File(rimeDir, "default.custom.yaml")
            val defExisting = if (defFile.isFile) defFile.readText(Charsets.UTF_8) else ""
            val keptLines = mutableListOf<String>()
            var skippingSchemas = false
            for (line in defExisting.lines()) {
                val trimmed = line.trim()
                if (trimmed == "schema_list:") {
                    skippingSchemas = true
                    continue
                }
                if (skippingSchemas) {
                    if (trimmed.isEmpty() || trimmed.startsWith("- ") || trimmed.startsWith("schema:")) {
                        continue
                    }
                    skippingSchemas = false
                }
                keptLines.add(line)
            }
            while (keptLines.isNotEmpty() && keptLines.last().isBlank()) keptLines.removeAt(keptLines.lastIndex)
            val schemaLines = mutableListOf("  schema_list:", "    - schema: $safeSchema")
            if (safeSchema != "rime_ice") {
                schemaLines.add("    - schema: rime_ice")
            }
            val patchIdx = keptLines.indexOfFirst { isPatchHeader(it) }
            if (patchIdx >= 0) {
                keptLines.addAll(patchIdx + 1, schemaLines)
            } else {
                if (keptLines.isNotEmpty() && keptLines.last().isNotBlank()) keptLines.add("")
                keptLines.add("patch:")
                keptLines.addAll(schemaLines)
            }
            writeAtomic(defFile, keptLines.joinToString("\n").trimEnd() + "\n")

            // 2. 更新 rime_ice.custom.yaml 的模糊音块（全清后若为空则删除旧文件）
            val iceFile = customYamlFile(extDataDir)
            val iceExisting = if (iceFile.isFile) iceFile.readText(Charsets.UTF_8) else null
            val iceUpdated = buildPatchedFuzzyYaml(iceExisting, enabledFuzzyKeys)
            if (iceUpdated.isNotEmpty()) {
                writeAtomic(iceFile, iceUpdated)
            } else if (iceFile.isFile) {
                iceFile.delete()
            }

            // 3. 若启用双拼，将 rime_ice.custom.yaml 的配置同步到对应双拼 custom.yaml
            if (safeSchema != "rime_ice") {
                val dpFile = File(rimeDir, "$safeSchema.custom.yaml")
                if (iceFile.isFile) {
                    writeAtomic(dpFile, iceFile.readText(Charsets.UTF_8))
                } else if (dpFile.isFile) {
                    dpFile.delete()
                }
            }

            // 4. 同步写入 WowType config.ini（支持实时热重载）
            val (typoOn, autoConvert, autoPair) = readCurrentPunctAndTypoPrefs()
            writeWowTypeConfigIni(
                extDataDir = extDataDir,
                schemaId = safeSchema,
                enabledFuzzyKeys = enabledFuzzyKeys,
                typoCorrection = typoOn,
                autoConvertSymbol = autoConvert,
                autoPairPunct = autoPair
            )
        }
    }

    suspend fun applySchemaAndFuzzyAndDeploy(
        schemaId: String,
        enabledFuzzyKeys: Set<String>,
        extDataDir: File = RimeBootstrap.resolveExtDataDir()
    ): Result<Unit> {
        val applied = applySchemaAndFuzzy(schemaId, enabledFuzzyKeys, extDataDir)
        if (applied.isFailure) return applied
        return RimeSyncController.triggerDeploy()
    }
}
