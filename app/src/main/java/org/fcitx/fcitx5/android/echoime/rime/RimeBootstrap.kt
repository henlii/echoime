/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.rime

import android.content.Context
import android.content.res.AssetManager
import org.fcitx.fcitx5.android.BuildConfig
import org.fcitx.fcitx5.android.FcitxApplication
import timber.log.Timber
import java.io.File
import java.io.FileNotFoundException
import java.security.SecureRandom
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.zip.ZipInputStream

/**
 * 负责 Rime 用户目录路径管理、首次启动雾凇拼音（rime-ice）自动解压，
 * 以及 default.custom.yaml / installation.yaml 的幂等引导。
 */
object RimeBootstrap {

    private const val ASSET_RIME_ICE_ZIP = "echoime/rime-ice.zip"
    private const val ASSET_WOWTYPE_DATA_ZIP = "echoime/wowtype-data.zip"
    private const val FILE_WOWTYPE_READY = ".wowtype_data_ready"
    private const val WOWTYPE_DATA_MARKER = "v0.7.18-rime-ice-2026.12.04.8-daily1"
    private const val FILE_RIME_ICE_SCHEMA = "rime_ice.schema.yaml"
    private const val FILE_RIME_ICE_READY = ".rime_ice_ready"
    private const val FILE_DEFAULT_CUSTOM = "default.custom.yaml"
    private const val FILE_INSTALLATION = "installation.yaml"
    private const val RIME_VERSION = "1.12.0"

    private val INSTALLATION_ID_LINE_REGEX = Regex("""^\s*installation_id\s*:\s*(.*)$""")
    private val INSTALLATION_ID_VALUE_REGEX = Regex("""^\s*["']?([^"'\r\n#]*?)["']?\s*(?:#.*)?$""")

    // 禁止 '.' 或 '-' 开头，彻底阻断 "."、".." 及隐藏目录穿越
    private val VALID_INSTALLATION_ID_REGEX = Regex("""^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$""")

    private val lock = Any()

    fun resolveExtDataDir(context: Context = FcitxApplication.getInstance().directBootAwareContext): File {
        return context.getExternalFilesDir(null) ?: context.filesDir
    }

    fun rimeUserDir(extDataDir: File = resolveExtDataDir()): File {
        return File(extDataDir, "data/rime")
    }

    fun rimeSyncDir(extDataDir: File = resolveExtDataDir()): File {
        return File(rimeUserDir(extDataDir), "sync")
    }

    fun wowtypeDataDir(extDataDir: File = resolveExtDataDir()): File {
        return File(extDataDir, "data/wowtype-data")
    }

    fun wowtypeUserDir(extDataDir: File = resolveExtDataDir()): File {
        return File(extDataDir, "data/wowtype")
    }

    /**
     * 在 Fcitx5 内核启动前执行，确保内置 WowType 词库与语言模型、用户配置及同步设备 ID 已就绪。
     */
    fun ensureInitialized(
        extDataDir: File,
        assets: AssetManager,
        preferredInstallationId: String? = null
    ) {
        synchronized(lock) {
            val rimeDir = rimeUserDir(extDataDir)
            if (!rimeDir.exists() && !rimeDir.mkdirs()) {
                Timber.w("Failed to create Rime dir: ${rimeDir.absolutePath}")
            }

            // 1. 解压内置 WowType 数据包（lexicon.tsv / words.lm / nnlm.bin / english.txt / s2t.tsv）
            val wtDataDir = wowtypeDataDir(extDataDir)
            if (!wtDataDir.exists()) wtDataDir.mkdirs()
            val wtReady = File(wtDataDir, FILE_WOWTYPE_READY)
            val wtLex = File(wtDataDir, "lexicon.tsv")
            val readyContent = if (wtReady.isFile) runCatching { wtReady.readText(Charsets.UTF_8).trim() }.getOrDefault("") else ""
            if (readyContent != WOWTYPE_DATA_MARKER || !wtLex.isFile) {
                extractBundledArchive(assets, ASSET_WOWTYPE_DATA_ZIP, wtDataDir, wtReady, WOWTYPE_DATA_MARKER, overwrite = true)
            }

            // 2. 初始化 WowType 用户目录与 config.ini（一次性迁移旧版 Rime 方案/模糊音，并恢复默认开启原生纠错）
            val wtUserDir = wowtypeUserDir(extDataDir)
            if (!wtUserDir.exists()) wtUserDir.mkdirs()
            val migrated = runCatching {
                org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance()
                    .echoVoice.wowtypeCorrectionMigratedV1.getValue()
            }.getOrDefault(true)
            if (!migrated) {
                runCatching {
                    val prefs = org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance().echoVoice
                    prefs.spellingCorrectionEnabled.setValue(true)
                    prefs.wowtypeCorrectionMigratedV1.setValue(true)
                }
            }
            val cfgFile = File(wtUserDir, "config.ini")
            if (!cfgFile.isFile || !migrated) {
                val schema = RimeGrammarManager.readActiveSchema(extDataDir)
                val fuzzy = RimeGrammarManager.readFuzzyFlags(extDataDir)
                val typoOn = runCatching {
                    org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance()
                        .echoVoice.spellingCorrectionEnabled.getValue()
                }.getOrDefault(true)
                RimeGrammarManager.writeWowTypeConfigIni(extDataDir, schema, fuzzy, typoOn)
            }

            // 2b. 将随包预置的分类词库初始副本（如 daily_chat）初始化到本地 packs/ 并合并到 extra_dicts.tsv
            runCatching {
                val appCtx = FcitxApplication.getInstance().directBootAwareContext
                EchoDictPackManager.ensureBundledSeedPacks(appCtx, extDataDir, triggerReload = false)
            }.onFailure {
                Timber.w(it, "Failed to initialize bundled seed dict packs")
            }

            ensureInstallationYaml(extDataDir, preferredInstallationId)
        }
    }

    fun readInstallationId(extDataDir: File = resolveExtDataDir()): String? {
        val file = File(rimeUserDir(extDataDir), FILE_INSTALLATION)
        if (!file.isFile) return null
        return runCatching {
            file.useLines { lines ->
                lines.firstNotNullOfOrNull { line ->
                    parseInstallationIdLine(line)
                }
            }
        }.onFailure {
            Timber.w(it, "Failed to read installation_id from ${file.absolutePath}")
        }.getOrNull()
    }

    internal fun parseInstallationIdLine(line: String): String? {
        val rawTail = INSTALLATION_ID_LINE_REGEX.matchEntire(line)?.groupValues?.get(1) ?: return null
        val value = INSTALLATION_ID_VALUE_REGEX.matchEntire(rawTail)?.groupValues?.get(1)?.trim()
        return value?.takeIf { it.isNotEmpty() }
    }

    fun isValidInstallationId(id: String): Boolean {
        val trimmed = id.trim()
        if (trimmed != id) return false
        if (trimmed == "." || trimmed == "..") return false
        if (trimmed.equals("echoime-transfer", ignoreCase = true)) return false
        return VALID_INSTALLATION_ID_REGEX.matches(trimmed)
    }

    /**
     * 更新 installation.yaml 中的 installation_id，同时保留其他既有字段并兼容空值行。
     */
    fun updateInstallationId(
        newId: String,
        extDataDir: File = resolveExtDataDir()
    ): Result<String> = synchronized(lock) {
        val normalized = newId.trim()
        if (!isValidInstallationId(normalized)) {
            return Result.failure(
                IllegalArgumentException("设备 ID 须以字母或数字开头，长度 1 至 64 位，仅含字母、数字、点、下划线或连字符")
            )
        }
        val rimeDir = rimeUserDir(extDataDir)
        if (!rimeDir.exists() && !rimeDir.mkdirs()) {
            return Result.failure(IllegalStateException("无法创建 Rime 目录：${rimeDir.absolutePath}"))
        }
        val file = File(rimeDir, FILE_INSTALLATION)
        return runCatching {
            if (!file.isFile) {
                writeInstallationYaml(file, normalized)
            } else {
                val lines = file.readLines(Charsets.UTF_8)
                var replaced = false
                val updated = lines.map { line ->
                    if (INSTALLATION_ID_LINE_REGEX.matches(line)) {
                        replaced = true
                        "installation_id: \"$normalized\""
                    } else {
                        line
                    }
                }.toMutableList()
                if (!replaced) {
                    updated.add("installation_id: \"$normalized\"")
                }
                atomicWriteText(file, updated.joinToString(separator = "\n", postfix = "\n"))
            }
            normalized
        }
    }

    fun generateDefaultInstallationId(): String {
        val bytes = ByteArray(4)
        SecureRandom().nextBytes(bytes)
        val suffix = bytes.joinToString(separator = "") { "%02x".format(Locale.ROOT, it) }
        return "echoime-android-$suffix"
    }

    private fun extractBundledArchive(
        assets: AssetManager,
        assetName: String,
        targetDir: File,
        readyMarker: File,
        markerText: String,
        overwrite: Boolean
    ) {
        val inputStream = try {
            assets.open(assetName)
        } catch (_: FileNotFoundException) {
            Timber.w("Bundled asset not found: $assetName")
            return
        } catch (e: Exception) {
            Timber.w(e, "Failed to open $assetName")
            return
        }

        Timber.i("Extracting $assetName to ${targetDir.absolutePath}")
        val canonicalRoot = targetDir.canonicalFile
        val rootPrefix = canonicalRoot.path + File.separator
        var extractedFiles = 0

        try {
            ZipInputStream(inputStream.buffered()).use { zis ->
                val buffer = ByteArray(16 * 1024)
                var entry = zis.nextEntry
                while (entry != null) {
                    val target = File(canonicalRoot, entry.name).canonicalFile
                    if (target != canonicalRoot && !target.path.startsWith(rootPrefix)) {
                        throw SecurityException("Blocked zip-slip entry: ${entry.name}")
                    }
                    if (entry.isDirectory) {
                        if (!target.exists() && !target.mkdirs()) {
                            Timber.w("Failed to create dir: ${target.absolutePath}")
                        }
                    } else {
                        target.parentFile?.let { parent ->
                            if (!parent.exists()) parent.mkdirs()
                        }
                        if (overwrite || !target.exists()) {
                            val tmpFile = File(target.parentFile, "${target.name}.tmp")
                            try {
                                tmpFile.outputStream().buffered().use { out ->
                                    while (true) {
                                        val read = zis.read(buffer)
                                        if (read <= 0) break
                                        out.write(buffer, 0, read)
                                    }
                                }
                                if (!tmpFile.renameTo(target)) {
                                    tmpFile.copyTo(target, overwrite = true)
                                    tmpFile.delete()
                                }
                                extractedFiles++
                            } catch (e: Exception) {
                                tmpFile.delete()
                                throw e
                            }
                        }
                    }
                    zis.closeEntry()
                    entry = zis.nextEntry
                }
            }
            atomicWriteText(readyMarker, "$markerText\n")
            Timber.i("Extracted $extractedFiles files from $assetName to ${targetDir.absolutePath}")
        } catch (e: Exception) {
            Timber.e(e, "Failed to extract $assetName")
        }
    }

    private fun writeDefaultCustomYaml(file: File) {
        val content = """
            patch:
              schema_list:
                - schema: rime_ice
              menu/page_size: 5
        """.trimIndent() + "\n"
        runCatching {
            atomicWriteText(file, content)
            Timber.i("Created default Rime schema config: ${file.absolutePath}")
        }.onFailure {
            Timber.e(it, "Failed to write ${file.absolutePath}")
        }
    }

    private fun ensureInstallationYaml(extDataDir: File, preferredInstallationId: String?): String {
        val existingId = readInstallationId(extDataDir)
        if (existingId != null && isValidInstallationId(existingId)) {
            return existingId
        }
        val id = preferredInstallationId
            ?.trim()
            ?.takeIf { isValidInstallationId(it) }
            ?: generateDefaultInstallationId()
        updateInstallationId(id, extDataDir)
            .onSuccess {
                Timber.i("Ensured Rime installation.yaml with installation_id=$it")
            }
            .onFailure {
                Timber.e(it, "Failed to ensure Rime installation.yaml")
            }
        return id
    }

    private fun writeInstallationYaml(file: File, installationId: String) {
        val installTime = SimpleDateFormat("EEE MMM dd HH:mm:ss yyyy", Locale.US).format(Date())
        val content = """
            distribution_code_name: EchoIME
            distribution_name: EchoIME
            distribution_version: "${BuildConfig.VERSION_NAME}"
            install_time: "$installTime"
            installation_id: "$installationId"
            rime_version: "$RIME_VERSION"
        """.trimIndent() + "\n"
        atomicWriteText(file, content)
    }

    private fun atomicWriteText(target: File, content: String) {
        target.parentFile?.let { parent ->
            if (!parent.exists()) parent.mkdirs()
        }
        val tmpFile = File(target.parentFile, "${target.name}.tmp")
        try {
            tmpFile.writeText(content, Charsets.UTF_8)
            if (!tmpFile.renameTo(target)) {
                tmpFile.copyTo(target, overwrite = true)
                tmpFile.delete()
            }
        } catch (e: Exception) {
            tmpFile.delete()
            throw e
        }
    }
}
