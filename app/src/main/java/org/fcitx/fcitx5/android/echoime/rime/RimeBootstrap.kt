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

    /**
     * 在 Fcitx5 内核启动前执行，确保雾凇拼音资源与基础配置已经就绪。
     */
    fun ensureInitialized(
        extDataDir: File,
        assets: AssetManager,
        preferredInstallationId: String? = null
    ) {
        synchronized(lock) {
            val rimeDir = rimeUserDir(extDataDir)
            if (!rimeDir.exists() && !rimeDir.mkdirs()) {
                Timber.w("Failed to create Rime user directory: ${rimeDir.absolutePath}")
                return
            }

            val readyMarker = File(rimeDir, FILE_RIME_ICE_READY)
            val schemaFile = File(rimeDir, FILE_RIME_ICE_SCHEMA)
            if (!readyMarker.exists() || !schemaFile.exists()) {
                extractBundledRimeIce(assets, rimeDir, readyMarker)
            }

            val defaultCustomFile = File(rimeDir, FILE_DEFAULT_CUSTOM)
            if (!defaultCustomFile.exists() && schemaFile.exists()) {
                writeDefaultCustomYaml(defaultCustomFile)
            }

            val iceCustomFile = RimeGrammarManager.customYamlFile(extDataDir)
            if (schemaFile.exists()) {
                val migrated = runCatching {
                    org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance()
                        .echoVoice.spellingCorrectionMigratedV2.getValue()
                }.getOrDefault(true)
                if (!migrated) {
                    val hasLegacyTrue = iceCustomFile.isFile && runCatching {
                        val txt = iceCustomFile.readText(Charsets.UTF_8)
                        Regex("""["']?translator/enable_correction["']?\s*:\s*true\b""").containsMatchIn(txt)
                    }.getOrDefault(false)
                    if (hasLegacyTrue) {
                        RimeGrammarManager.setSpellingCorrection(false, extDataDir)
                    }
                    runCatching {
                        val prefs = org.fcitx.fcitx5.android.data.prefs.AppPrefs.getInstance().echoVoice
                        prefs.spellingCorrectionEnabled.setValue(false)
                        prefs.spellingCorrectionMigratedV2.setValue(true)
                    }
                }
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

    private fun extractBundledRimeIce(assets: AssetManager, rimeDir: File, readyMarker: File) {
        val inputStream = try {
            assets.open(ASSET_RIME_ICE_ZIP)
        } catch (_: FileNotFoundException) {
            Timber.w("Bundled rime-ice asset not found: $ASSET_RIME_ICE_ZIP")
            return
        } catch (e: Exception) {
            Timber.w(e, "Failed to open $ASSET_RIME_ICE_ZIP")
            return
        }

        Timber.i("Extracting bundled rime-ice archive to ${rimeDir.absolutePath}")
        val canonicalRoot = rimeDir.canonicalFile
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
                        if (!target.exists()) {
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
            atomicWriteText(readyMarker, "ok\n")
            Timber.i("Extracted $extractedFiles rime-ice files to ${rimeDir.absolutePath}")
        } catch (e: Exception) {
            Timber.e(e, "Failed to extract bundled rime-ice archive")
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
