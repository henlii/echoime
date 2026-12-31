/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.rime

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient
import okhttp3.Request
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelCatalog
import timber.log.Timber
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * EchoIME Android 分类词库与自动更新管理器：
 * - 定期静默拉取 dict-manifest.json（支持镜像前缀与自定义清单地址）
 * - 按需下载分类词库并做 SHA-256 校验与原子替换
 * - 合并已启用分类词库到 data/wowtype/extra_dicts.tsv，通过 wowtype reload 即时生效，不污染 user.tsv
 */
object EchoDictPackManager {

    const val DEFAULT_MANIFEST_URL =
        "https://github.com/henlii/echoime/releases/download/dict-packs-latest/dict-manifest.json"
    private const val CHECK_INTERVAL_MS = 24L * 60L * 60L * 1000L

    @Serializable
    data class DictPackMeta(
        val id: String,
        val name: String,
        val description: String = "",
        val defaultEnabled: Boolean = false,
        val version: String = "",
        val updatedAt: String = "",
        val wordCount: Int = 0,
        val size: Long = 0L,
        val sha256: String = "",
        val url: String = ""
    )

    @Serializable
    data class DictManifest(
        val schemaVersion: Int = 1,
        val releaseTag: String = "dict-packs-latest",
        val updatedAt: String = "",
        val lastCategoryAddedAt: String = "",
        val packs: List<DictPackMeta> = emptyList()
    )

    data class DictPackView(
        val id: String,
        val name: String,
        val description: String,
        val enabled: Boolean,
        val installed: Boolean,
        val downloading: Boolean,
        val wordCount: Int,
        val size: Long,
        val version: String
    )

    data class UiState(
        val packs: List<DictPackView> = emptyList(),
        val syncing: Boolean = false,
        val downloadingId: String? = null,
        val statusMessage: String = ""
    )

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val httpClient by lazy {
        OkHttpClient.Builder()
            .connectTimeout(15, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .followRedirects(true)
            .build()
    }

    private val bgScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val syncingFlag = AtomicBoolean(false)
    private val prefsLock = Any()
    private val rebuildMutex = Mutex()

    private val _state = MutableStateFlow(UiState())
    val state: StateFlow<UiState> = _state.asStateFlow()

    private val defaultPackIds = listOf("daily_chat", "hotwords")

    private fun rootDir(ctx: Context): File = File(ctx.applicationContext.dataDir, "data/dict-packs")
    private fun packsDir(ctx: Context): File = File(rootDir(ctx), "packs")
    private fun manifestFile(ctx: Context): File = File(rootDir(ctx), "manifest.json")
    private fun extraDictsFile(
        ctx: Context,
        extDataDir: File = RimeBootstrap.resolveExtDataDir(ctx.applicationContext)
    ): File = File(RimeBootstrap.wowtypeUserDir(extDataDir), "extra_dicts.tsv")

    private fun packFile(ctx: Context, id: String): File {
        val safe = id.filter { it.isLetterOrDigit() || it == '_' || it == '-' }
        return File(packsDir(ctx), "$safe.tsv")
    }

    private fun seedManifest(): DictManifest {
        val base = "https://github.com/henlii/echoime/releases/download/dict-packs-latest"
        fun mk(id: String, name: String, desc: String, defaultEnabled: Boolean) = DictPackMeta(
            id = id,
            name = name,
            description = desc,
            defaultEnabled = defaultEnabled,
            url = "$base/$id.tsv"
        )
        return DictManifest(
            packs = listOf(
                mk(
                    "daily_chat",
                    "日常口语与常用语",
                    "日常聊天回应、生活出行、外卖网购、数码软件与职场沟通高频口语短语",
                    true
                ),
                mk("hotwords", "网络热词与新词", "近期流行网络热词、AI 与科技新词，每周自动整理", true),
                mk("tech_it", "科技与开发", "计算机、软件工程、互联网与开发常用术语", false),
                mk("finance", "财经与商业", "金融、证券、财会与商业职场高频词汇", false),
                mk("medical", "医学与健康", "临床医学、常见疾病、药品与健康词汇", false),
                mk("law", "法律与政务", "法律法规、司法诉讼与政务公文常用词", false),
                mk("idiom_poetry", "成语诗词与文史", "成语典故、古诗词名句与历史人物词汇", false),
                mk("life_travel", "地名与美食", "全国地名、景点与各地特色美食词汇", false)
            )
        )
    }

    private fun loadCachedManifest(ctx: Context): DictManifest {
        val seed = seedManifest()
        val f = manifestFile(ctx)
        if (f.isFile) {
            runCatching {
                val m = json.decodeFromString<DictManifest>(f.readText(Charsets.UTF_8))
                if (m.packs.isNotEmpty()) {
                    val existing = m.packs.map { it.id }.toSet()
                    val missing = seed.packs.filter { it.id !in existing }
                    return if (missing.isEmpty()) m else m.copy(packs = missing + m.packs)
                }
            }
        }
        return seed
    }

    /**
     * 首次启动或升级后，将随包预置的分类词库初始副本复制到本地 packs/（已有则不覆盖，保留后续云端热更新版），
     * 并合并生成 extra_dicts.tsv。
     */
    fun ensureBundledSeedPacks(
        ctx: Context,
        extDataDir: File = RimeBootstrap.resolveExtDataDir(ctx.applicationContext),
        triggerReload: Boolean = false
    ) {
        val appCtx = ctx.applicationContext
        val prefs = AppPrefs.getInstance().internal
        val seed = seedManifest()
        val enabled = synchronized(prefsLock) {
            val curEnabled = loadIdList(prefs.enabledDictPacksJson.getValue(), defaultPackIds)
            val known = loadIdList(prefs.knownDictPacksJson.getValue(), defaultPackIds)
            var prefChanged = false
            for (p in seed.packs) {
                if (p.id !in known) {
                    known.add(p.id)
                    prefChanged = true
                    if (p.defaultEnabled && p.id !in curEnabled) {
                        curEnabled.add(p.id)
                    }
                }
            }
            if (prefChanged) {
                prefs.knownDictPacksJson.setValue(saveIdList(known))
                prefs.enabledDictPacksJson.setValue(saveIdList(curEnabled))
            }
            curEnabled
        }

        val seedDir = File(RimeBootstrap.wowtypeDataDir(extDataDir), "seed-packs")
        var seededAny = false
        for (id in enabled) {
            val safe = id.filter { it.isLetterOrDigit() || it == '_' || it == '-' }
            val dst = packFile(appCtx, id)
            if (!dst.isFile) {
                val src = File(seedDir, "$safe.tsv")
                if (src.isFile) {
                    writeAtomic(dst, src.readBytes())
                    seededAny = true
                }
            }
        }

        val targetExtra = extraDictsFile(appCtx, extDataDir)
        if (seededAny || !targetExtra.isFile) {
            if (triggerReload) {
                bgScope.launch { rebuildExtraDictsAndReload(appCtx, extDataDir) }
            } else {
                writeMergedExtraDicts(appCtx, enabled, targetExtra)
            }
        }
    }

    private fun loadIdList(raw: String, fallback: List<String>): MutableList<String> {
        return runCatching {
            json.decodeFromString<List<String>>(raw).toMutableList()
        }.getOrElse { fallback.toMutableList() }
    }

    private fun saveIdList(list: List<String>): String = json.encodeToString(list)

    fun enabledCount(): Int {
        val prefs = AppPrefs.getInstance().internal
        return loadIdList(prefs.enabledDictPacksJson.getValue(), defaultPackIds).size
    }

    fun refreshUiState(ctx: Context, statusMsg: String? = null) {
        val appCtx = ctx.applicationContext
        val prefs = AppPrefs.getInstance().internal
        val enabled = loadIdList(prefs.enabledDictPacksJson.getValue(), defaultPackIds).toSet()
        val manifest = loadCachedManifest(appCtx)
        val cur = _state.value
        val views = manifest.packs.map { p ->
            DictPackView(
                id = p.id,
                name = p.name,
                description = p.description,
                enabled = p.id in enabled,
                installed = packFile(appCtx, p.id).isFile,
                downloading = cur.downloadingId == p.id,
                wordCount = p.wordCount,
                size = p.size,
                version = p.version
            )
        }
        _state.value = cur.copy(
            packs = views,
            statusMessage = statusMsg ?: cur.statusMessage
        )
    }

    fun checkInBackgroundIfDue(ctx: Context, force: Boolean = false) {
        val appCtx = ctx.applicationContext
        bgScope.launch {
            ensureBundledSeedPacks(appCtx, triggerReload = true)
            val prefs = AppPrefs.getInstance().internal
            if (!force && !prefs.dictAutoUpdate.getValue()) return@launch
            val enabled = synchronized(prefsLock) {
                loadIdList(prefs.enabledDictPacksJson.getValue(), defaultPackIds)
            }
            val anyMissing = enabled.any { !packFile(appCtx, it).isFile }
            val lastMs = prefs.lastDictCheckMs.getValue().toLongOrNull() ?: 0L
            val due = force || anyMissing || (System.currentTimeMillis() - lastMs >= CHECK_INTERVAL_MS)
            if (!due) return@launch
            syncNow(appCtx, force = force)
        }
    }

    suspend fun syncNow(ctx: Context, force: Boolean = false): Result<String> = withContext(Dispatchers.IO) {
        val appCtx = ctx.applicationContext
        if (!syncingFlag.compareAndSet(false, true)) {
            return@withContext Result.success("分类词库正在检查更新中")
        }
        _state.value = _state.value.copy(syncing = true)
        try {
            val prefs = AppPrefs.getInstance().internal
            val mirror = AppPrefs.getInstance().echoVoice.modelMirrorPrefix.getValue().trim()
            val rawUrl = prefs.dictManifestUrl.getValue().trim().ifEmpty { DEFAULT_MANIFEST_URL }
            val url = EchoOfflineModelCatalog.resolveDownloadUrl(rawUrl, mirror)

            val manifestBytes = httpGetBytes(url)
            val manifest = json.decodeFromString<DictManifest>(manifestBytes.toString(Charsets.UTF_8))
            writeAtomic(manifestFile(appCtx), manifestBytes)

            val enabledSnapshot = synchronized(prefsLock) {
                val enabled = loadIdList(prefs.enabledDictPacksJson.getValue(), defaultPackIds)
                val known = loadIdList(prefs.knownDictPacksJson.getValue(), defaultPackIds)
                var prefChanged = false
                for (p in manifest.packs) {
                    if (p.id !in known) {
                        known.add(p.id)
                        prefChanged = true
                        if (p.defaultEnabled && p.id !in enabled) {
                            enabled.add(p.id)
                        }
                    }
                }
                if (prefChanged) {
                    prefs.knownDictPacksJson.setValue(saveIdList(known))
                    prefs.enabledDictPacksJson.setValue(saveIdList(enabled))
                }
                enabled.toList()
            }
            prefs.lastDictCheckMs.setValue(System.currentTimeMillis().toString())

            var updated = 0
            for (p in manifest.packs) {
                if (p.id !in enabledSnapshot) continue
                val local = packFile(appCtx, p.id)
                if (!force && fileMatchesSha256(local, p.sha256)) continue
                _state.value = _state.value.copy(downloadingId = p.id)
                refreshUiState(appCtx)
                val bytes = downloadPack(p, mirror)
                writeAtomic(local, bytes)
                updated++
            }

            rebuildExtraDictsAndReload(appCtx)
            val msg = if (updated > 0) {
                "已更新 $updated 个分类词库"
            } else {
                "分类词库已是最新（共 ${manifest.packs.size} 个分类）"
            }
            _state.value = _state.value.copy(downloadingId = null, syncing = false)
            refreshUiState(appCtx, msg)
            Result.success(msg)
        } catch (e: Exception) {
            Timber.w(e, "Dict pack sync failed")
            val msg = "更新失败：${e.message ?: "网络异常"}"
            _state.value = _state.value.copy(downloadingId = null, syncing = false)
            refreshUiState(appCtx, msg)
            Result.failure(e)
        } finally {
            syncingFlag.set(false)
        }
    }

    suspend fun togglePack(ctx: Context, packId: String, enable: Boolean): Result<String> =
        withContext(Dispatchers.IO) {
            val appCtx = ctx.applicationContext
            val prefs = AppPrefs.getInstance().internal

            try {
                if (enable && !packFile(appCtx, packId).isFile) {
                    val manifest = loadCachedManifest(appCtx)
                    val meta = manifest.packs.firstOrNull { it.id == packId }
                        ?: throw IllegalStateException("未找到分类词库：$packId")
                    val mirror = AppPrefs.getInstance().echoVoice.modelMirrorPrefix.getValue().trim()
                    _state.value = _state.value.copy(downloadingId = packId)
                    refreshUiState(appCtx)
                    val bytes = downloadPack(meta, mirror)
                    writeAtomic(packFile(appCtx, packId), bytes)
                    _state.value = _state.value.copy(downloadingId = null)
                }
                synchronized(prefsLock) {
                    val enabled = loadIdList(prefs.enabledDictPacksJson.getValue(), defaultPackIds)
                    val known = loadIdList(prefs.knownDictPacksJson.getValue(), defaultPackIds)
                    if (packId !in known) {
                        known.add(packId)
                        prefs.knownDictPacksJson.setValue(saveIdList(known))
                    }
                    if (enable) {
                        if (packId !in enabled) enabled.add(packId)
                    } else {
                        enabled.removeAll { it == packId }
                    }
                    prefs.enabledDictPacksJson.setValue(saveIdList(enabled))
                }
                rebuildExtraDictsAndReload(appCtx)
                val msg = if (enable) "已启用分类词库" else "已关闭分类词库"
                refreshUiState(appCtx, msg)
                Result.success(msg)
            } catch (e: Exception) {
                _state.value = _state.value.copy(downloadingId = null)
                val msg = "切换失败：${e.message ?: "网络异常"}"
                refreshUiState(appCtx, msg)
                Result.failure(e)
            }
        }

    private fun writeMergedExtraDicts(ctx: Context, enabledIds: List<String>, targetExtra: File) {
        val sb = StringBuilder("# EchoIME active categorized dictionaries (auto-generated)\n")
        for (id in enabledIds) {
            val f = packFile(ctx, id)
            if (f.isFile) {
                sb.append(f.readText(Charsets.UTF_8))
                if (!sb.endsWith('\n')) sb.append('\n')
            }
        }
        writeAtomic(targetExtra, sb.toString().toByteArray(Charsets.UTF_8))
    }

    private suspend fun rebuildExtraDictsAndReload(
        ctx: Context,
        extDataDir: File = RimeBootstrap.resolveExtDataDir(ctx.applicationContext)
    ) {
        rebuildMutex.withLock {
            val latestEnabled = synchronized(prefsLock) {
                loadIdList(
                    AppPrefs.getInstance().internal.enabledDictPacksJson.getValue(),
                    defaultPackIds
                )
            }
            writeMergedExtraDicts(ctx, latestEnabled, extraDictsFile(ctx, extDataDir))
            RimeSyncController.triggerDeploy()
        }
    }

    private fun downloadPack(meta: DictPackMeta, mirrorPrefix: String): ByteArray {
        val rawUrl = meta.url.trim()
        require(rawUrl.isNotEmpty()) { "分类 ${meta.name} 缺少下载地址" }
        val url = EchoOfflineModelCatalog.resolveDownloadUrl(rawUrl, mirrorPrefix)
        val bytes = httpGetBytes(url)
        if (meta.sha256.isNotBlank()) {
            val actual = sha256Hex(bytes)
            if (!actual.equals(meta.sha256.trim(), ignoreCase = true)) {
                throw IllegalStateException("${meta.name} 校验失败（SHA-256 不匹配）")
            }
        }
        return bytes
    }

    private fun httpGetBytes(url: String): ByteArray {
        val req = Request.Builder()
            .url(url)
            .header("User-Agent", "EchoIME-Android/dict-packs")
            .build()
        httpClient.newCall(req).execute().use { resp ->
            if (!resp.isSuccessful) {
                throw IllegalStateException("HTTP ${resp.code}")
            }
            return resp.body?.bytes() ?: throw IllegalStateException("空响应体")
        }
    }

    private fun writeAtomic(target: File, bytes: ByteArray) {
        target.parentFile?.mkdirs()
        val tmp = File(target.parentFile, "${target.name}.tmp")
        tmp.writeBytes(bytes)
        if (!tmp.renameTo(target)) {
            target.writeBytes(bytes)
            tmp.delete()
        }
    }

    private fun sha256Hex(bytes: ByteArray): String {
        val digest = MessageDigest.getInstance("SHA-256").digest(bytes)
        return digest.joinToString("") { "%02x".format(it) }
    }

    private fun fileMatchesSha256(file: File, expected: String): Boolean {
        if (!file.isFile) return false
        if (expected.isBlank()) return true
        return runCatching {
            sha256Hex(file.readBytes()).equals(expected.trim(), ignoreCase = true)
        }.getOrDefault(false)
    }
}
