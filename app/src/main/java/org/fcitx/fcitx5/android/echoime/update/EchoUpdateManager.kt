/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.update

import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.widget.Toast
import androidx.core.content.FileProvider
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import org.fcitx.fcitx5.android.BuildConfig
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

object EchoUpdateManager {

    const val DEFAULT_MANIFEST_URL =
        "https://github.com/henlii/echoime/releases/latest/download/update-manifest.json"
    private const val CHECK_INTERVAL_MS = 10L * 60L * 1000L
    private const val MAX_MANIFEST_BYTES = 2 * 1024 * 1024

    private val json = Json { ignoreUnknownKeys = true }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val client = OkHttpClient.Builder()
        .connectTimeout(12, TimeUnit.SECONDS)
        .readTimeout(120, TimeUnit.SECONDS)
        .followSslRedirects(false)
        .build()

    @Serializable
    data class ApkArtifact(
        val url: String,
        val sha256: String = "",
        val size: Long = 0L
    )

    @Serializable
    data class AndroidManifestSection(
        val versionCode: Int,
        val versionName: String,
        val notes: String = "",
        val apks: Map<String, ApkArtifact> = emptyMap()
    )

    @Serializable
    data class UpdateManifest(
        val publishedAt: String = "",
        val android: AndroidManifestSection? = null
    )

    @Serializable
    data class AvailableUpdate(
        val versionCode: Int,
        val versionName: String,
        val url: String,
        val sha256: String,
        val size: Long,
        val notes: String,
        val publishedAt: String
    )

    sealed class DownloadState {
        data object Idle : DownloadState()
        data class Downloading(
            val versionCode: Int,
            val downloaded: Long,
            val total: Long,
            val stage: String
        ) : DownloadState()
        data class Ready(val versionCode: Int, val apkFile: File) : DownloadState()
        data class Failed(val versionCode: Int, val message: String) : DownloadState()
    }

    private val _availableUpdate = MutableStateFlow<AvailableUpdate?>(null)
    val availableUpdate: StateFlow<AvailableUpdate?> = _availableUpdate.asStateFlow()

    private val _downloadedReadyVersionCode = MutableStateFlow(0)
    val downloadedReadyVersionCode: StateFlow<Int> = _downloadedReadyVersionCode.asStateFlow()

    private val _downloadState = MutableStateFlow<DownloadState>(DownloadState.Idle)
    val downloadState: StateFlow<DownloadState> = _downloadState.asStateFlow()

    @Volatile
    private var activeDownloadJob: Job? = null

    @Volatile
    private var cancellingDownloadJob: Job? = null

    @Volatile
    private var activeDownloadVersionCode: Int = 0

    @Volatile
    private var appContext: Context? = null

    @Volatile
    private var initialized = false
    private val checkInFlight = AtomicBoolean(false)
    private val downloadInFlight = AtomicBoolean(false)

    fun ensureInitialized(context: Context? = null) {
        if (context != null && appContext == null) {
            appContext = context.applicationContext
        }
        if (initialized) return
        synchronized(this) {
            if (initialized) return
            initialized = true
            restoreCachedUpdate()
            (context ?: appContext)?.let { ctx ->
                cleanupObsoleteCache(ctx)
                _availableUpdate.value?.let { upd ->
                    scope.launch { refreshReadyState(ctx, upd) }
                }
            }
        }
    }

    private fun cachedApkFile(context: Context, versionCode: Int): File {
        val dir = File(context.cacheDir, "echoime_updates")
        return File(dir, "echoime-update-$versionCode.apk")
    }

    private fun refreshReadyState(context: Context, upd: AvailableUpdate) {
        val expectedSha = upd.sha256.trim().lowercase()
        val f = cachedApkFile(context, upd.versionCode)
        val ready = expectedSha.length == 64 && f.isFile && runCatching { sha256File(f) == expectedSha }.getOrDefault(false)
        _downloadedReadyVersionCode.value = if (ready) upd.versionCode else 0
        if (ready && _downloadState.value is DownloadState.Idle) {
            _downloadState.value = DownloadState.Ready(upd.versionCode, f)
        }
    }

    private fun isUnmeteredNetwork(context: Context): Boolean = runCatching {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
            ?: return@runCatching false
        val net = cm.activeNetwork ?: return@runCatching false
        val caps = cm.getNetworkCapabilities(net) ?: return@runCatching false
        caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
    }.getOrDefault(false)

    private fun restoreCachedUpdate() {
        val prefs = AppPrefs.getInstance().internal
        val raw = prefs.cachedUpdateJson.getValue()
        if (raw.isBlank()) return
        val cached = runCatching { json.decodeFromString<AvailableUpdate>(raw) }.getOrNull()
        if (cached == null ||
            cached.versionCode <= BuildConfig.VERSION_CODE ||
            cached.versionCode == prefs.skippedUpdateVersionCode.getValue()
        ) {
            prefs.cachedUpdateJson.setValue("")
            _availableUpdate.value = null
        } else {
            _availableUpdate.value = cached
        }
    }

    fun applyMirror(url: String, mirrorPrefix: String): String {
        val trimmed = url.trim()
        val prefix = mirrorPrefix.trim().trimEnd('/')
        if (prefix.isEmpty()) return trimmed
        return if (
            trimmed.startsWith("https://github.com/") ||
            trimmed.startsWith("https://objects.githubusercontent.com/") ||
            trimmed.startsWith("https://raw.githubusercontent.com/")
        ) {
            "$prefix/$trimmed"
        } else {
            trimmed
        }
    }

    fun candidateUrls(url: String, mirrorPrefix: String): List<String> {
        val trimmed = url.trim()
        val mirrored = applyMirror(trimmed, mirrorPrefix)
        return if (mirrored.isNotEmpty() && mirrored != trimmed) {
            listOf(mirrored, trimmed)
        } else {
            listOf(trimmed)
        }
    }

    private fun isValidHttpUrl(url: String): Boolean {
        val parsed = url.trim().toHttpUrlOrNull() ?: return false
        if (parsed.scheme == "https") return true
        if (parsed.scheme != "http") return false
        val host = parsed.host.lowercase(Locale.ROOT)
        if (host == "localhost" || host == "::1" || host.endsWith(".local")) return true
        val parts = host.split('.')
        if (parts.size == 4) {
            val o = IntArray(4)
            for (i in 0 until 4) {
                val v = parts[i].toIntOrNull() ?: return false
                if (v !in 0..255) return false
                o[i] = v
            }
            return o[0] == 10 ||
                o[0] == 127 ||
                (o[0] == 172 && o[1] in 16..31) ||
                (o[0] == 192 && o[1] == 168) ||
                (o[0] == 100 && o[1] in 64..127) ||
                (o[0] == 169 && o[1] == 254)
        }
        if (host.contains(':')) {
            val clean = host.trim('[', ']')
            return clean == "::1" ||
                clean.startsWith("fc") || clean.startsWith("fd") ||
                clean.startsWith("fe8") || clean.startsWith("fe9") ||
                clean.startsWith("fea") || clean.startsWith("feb")
        }
        return false
    }

    private fun readBodyBoundedUtf8(body: okhttp3.ResponseBody?, maxBytes: Int): String {
        if (body == null) return ""
        val contentLength = body.contentLength()
        if (contentLength > maxBytes) {
            throw IOException("更新清单响应超过上限")
        }
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        body.byteStream().use { input ->
            while (true) {
                val n = input.read(buf)
                if (n <= 0) break
                total += n
                if (total > maxBytes) {
                    throw IOException("更新清单响应超过上限")
                }
                out.write(buf, 0, n)
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }

    fun selectBestApk(
        apks: Map<String, ApkArtifact>,
        supportedAbis: List<String>
    ): ApkArtifact? {
        for (abi in supportedAbis) {
            apks[abi]?.let { return it }
        }
        return apks["universal"]
    }

    fun checkInBackgroundIfDue(force: Boolean = false) {
        ensureInitialized()
        val internal = AppPrefs.getInstance().internal
        val last = internal.lastUpdateCheckMs.getValue().toLongOrNull() ?: 0L
        val now = System.currentTimeMillis()
        if (!force && last > 0L && now - last < CHECK_INTERVAL_MS) return

        scope.launch {
            checkNow(force = force)
        }
    }

    suspend fun checkNow(force: Boolean): Result<AvailableUpdate?> = withContext(Dispatchers.IO) {
        ensureInitialized()
        if (!checkInFlight.compareAndSet(false, true)) {
            return@withContext if (force) {
                Result.failure(IllegalStateException("正在检查更新，请稍候"))
            } else {
                Result.success(_availableUpdate.value)
            }
        }
        try {
            val internal = AppPrefs.getInstance().internal
            val mirror = AppPrefs.getInstance().echoVoice.modelMirrorPrefix.getValue()
            val custom = internal.updateManifestUrl.getValue().trim()
            val isCustomUrl = custom.isNotEmpty()
            val baseUrl = custom.ifEmpty { DEFAULT_MANIFEST_URL }
            if (!isValidHttpUrl(baseUrl)) {
                return@withContext Result.failure(IllegalArgumentException("公网更新清单仅允许使用 https://，内网地址方可使用 http://"))
            }
            val urls = candidateUrls(baseUrl, mirror).filter { isValidHttpUrl(it) }
            if (urls.isEmpty()) {
                return@withContext Result.failure(IllegalArgumentException("无有效的更新清单地址"))
            }

            var lastErr: Throwable? = null
            var saw404 = false
            var body: String? = null
            for (manifestUrl in urls) {
                currentCoroutineContext().ensureActive()
                val req = Request.Builder()
                    .url(manifestUrl)
                    .header("User-Agent", "EchoIME-Android/${BuildConfig.VERSION_NAME}")
                    .header("Cache-Control", "no-cache")
                    .build()
                val call = client.newCall(req)
                val cancelHandle = currentCoroutineContext()[Job]?.invokeOnCompletion { cause ->
                    if (cause != null) call.cancel()
                }
                try {
                    val res = call.execute().use { resp ->
                        if (resp.code == 404) {
                            saw404 = true
                        }
                        if (!resp.isSuccessful) {
                            error("更新清单请求失败（HTTP ${resp.code}）")
                        }
                        readBodyBoundedUtf8(resp.body, MAX_MANIFEST_BYTES)
                    }
                    body = res
                    break
                } catch (e: CancellationException) {
                    throw e
                } catch (t: Throwable) {
                    lastErr = t
                } finally {
                    cancelHandle?.dispose()
                }
            }
            val rawBody = body ?: run {
                if (saw404) {
                    if (!isCustomUrl && !force) {
                        return@withContext Result.success(null)
                    }
                    val msg = if (!isCustomUrl) {
                        "尚未发布线上更新版本（GitHub Release 清单暂未上线）"
                    } else {
                        "自定义更新清单地址返回 404，请检查链接"
                    }
                    return@withContext Result.failure(IllegalStateException(msg))
                }
                return@withContext Result.failure(lastErr ?: IllegalStateException("更新清单请求失败"))
            }
            val manifest = json.decodeFromString<UpdateManifest>(rawBody)
            internal.lastUpdateCheckMs.setValue(System.currentTimeMillis().toString())
            val section = manifest.android ?: return@withContext Result.success(null)
            if (section.versionCode <= BuildConfig.VERSION_CODE) {
                internal.cachedUpdateJson.setValue("")
                _availableUpdate.value = null
                return@withContext Result.success(null)
            }
            if (!force && section.versionCode == internal.skippedUpdateVersionCode.getValue()) {
                _availableUpdate.value = null
                return@withContext Result.success(null)
            }
            if (force && section.versionCode == internal.skippedUpdateVersionCode.getValue()) {
                internal.skippedUpdateVersionCode.setValue(0)
            }
            val artifact = selectBestApk(section.apks, Build.SUPPORTED_ABIS.toList())
                ?: return@withContext Result.success(null)
            if (!isValidHttpUrl(artifact.url)) {
                return@withContext Result.failure(IllegalArgumentException("安装包下载地址无效"))
            }
            val upd = AvailableUpdate(
                versionCode = section.versionCode,
                versionName = section.versionName,
                url = artifact.url,
                sha256 = artifact.sha256,
                size = artifact.size,
                notes = section.notes,
                publishedAt = manifest.publishedAt
            )
            internal.cachedUpdateJson.setValue(json.encodeToString(upd))
            _availableUpdate.value = upd
            val ctx = appContext
            if (ctx != null) {
                refreshReadyState(ctx, upd)
                if (!force && internal.autoUpdate.getValue() &&
                    _downloadedReadyVersionCode.value != upd.versionCode &&
                    isUnmeteredNetwork(ctx)
                ) {
                    startDownload(ctx, upd)
                }
            }
            Result.success(upd)
        } catch (e: CancellationException) {
            throw e
        } catch (t: Throwable) {
            Result.failure(t)
        } finally {
            checkInFlight.set(false)
        }
    }

    fun skipVersion(versionCode: Int) {
        if (activeDownloadVersionCode == versionCode) {
            cancelDownload()
        }
        val internal = AppPrefs.getInstance().internal
        internal.skippedUpdateVersionCode.setValue(versionCode)
        internal.cachedUpdateJson.setValue("")
        _availableUpdate.value = null
    }

    fun startDownload(context: Context, update: AvailableUpdate) {
        val appCtx = context.applicationContext
        synchronized(this) {
            if (activeDownloadJob?.isActive == true && activeDownloadVersionCode == update.versionCode) {
                return
            }
            val prevActive = activeDownloadJob
            val prevCancelling = cancellingDownloadJob
            prevActive?.cancel()
            cancellingDownloadJob = null
            activeDownloadVersionCode = update.versionCode
            _downloadState.value = DownloadState.Downloading(
                versionCode = update.versionCode,
                downloaded = 0L,
                total = update.size,
                stage = "正在连接下载…"
            )
            lateinit var launched: Job
            launched = scope.launch(start = CoroutineStart.LAZY) {
                try {
                    prevCancelling?.join()
                    prevActive?.join()
                    currentCoroutineContext().ensureActive()
                    val res = downloadAndVerifyApk(appCtx, update) { downloaded, total, stage ->
                        if (activeDownloadJob === launched) {
                            _downloadState.value = DownloadState.Downloading(
                                versionCode = update.versionCode,
                                downloaded = downloaded,
                                total = total,
                                stage = stage
                            )
                        }
                    }
                    if (activeDownloadJob !== launched) return@launch
                    res.onSuccess { apk ->
                        _downloadedReadyVersionCode.value = update.versionCode
                        _downloadState.value = DownloadState.Ready(update.versionCode, apk)
                    }.onFailure { err ->
                        _downloadState.value = DownloadState.Failed(
                            versionCode = update.versionCode,
                            message = err.message ?: "未知错误"
                        )
                    }
                } catch (e: CancellationException) {
                    if (activeDownloadJob === launched) {
                        _downloadState.value = DownloadState.Idle
                    }
                    throw e
                } finally {
                    synchronized(this@EchoUpdateManager) {
                        if (activeDownloadJob === launched) {
                            activeDownloadJob = null
                            activeDownloadVersionCode = 0
                        }
                    }
                }
            }
            activeDownloadJob = launched
            launched.start()
        }
    }

    fun cancelDownload() {
        synchronized(this) {
            val job = activeDownloadJob
            activeDownloadJob = null
            activeDownloadVersionCode = 0
            if (job != null) {
                cancellingDownloadJob = job
                job.cancel()
            }
            if (_downloadState.value is DownloadState.Downloading) {
                _downloadState.value = DownloadState.Idle
            }
        }
    }

    suspend fun downloadAndVerifyApk(
        context: Context,
        update: AvailableUpdate,
        onProgress: (downloaded: Long, total: Long, stage: String) -> Unit
    ): Result<File> = withContext(Dispatchers.IO) {
        if (!downloadInFlight.compareAndSet(false, true)) {
            return@withContext Result.failure(IllegalStateException("更新正在下载中"))
        }
        val dir = File(context.cacheDir, "echoime_updates").apply { mkdirs() }
        val finalFile = File(dir, "echoime-update-${update.versionCode}.apk")
        val partFile = File(dir, "echoime-update-${update.versionCode}.apk.part")
        try {
            val expectedSha = update.sha256.trim().lowercase()
            require(expectedSha.length == 64 && expectedSha.all { it in '0'..'9' || it in 'a'..'f' }) {
                "更新清单缺少有效的 SHA-256 校验值，已拒绝下载"
            }
            require(isValidHttpUrl(update.url)) {
                "安装包下载地址无效"
            }

            if (finalFile.isFile && sha256File(finalFile) == expectedSha) {
                _downloadedReadyVersionCode.value = update.versionCode
                onProgress(finalFile.length(), finalFile.length(), "校验通过，准备安装")
                return@withContext Result.success(finalFile)
            }

            if (update.size > 0L && dir.usableSpace < update.size + 20L * 1024L * 1024L) {
                error("手机可用存储空间不足，无法下载更新包")
            }

            val mirror = AppPrefs.getInstance().echoVoice.modelMirrorPrefix.getValue()
            val dlUrls = candidateUrls(update.url, mirror).filter { isValidHttpUrl(it) }
            if (dlUrls.isEmpty()) {
                return@withContext Result.failure(IllegalArgumentException("安装包下载地址仅允许使用 https:// 或内网 http://"))
            }
            var lastErr: Throwable? = null
            var ok = false

            for ((idx, dlUrl) in dlUrls.withIndex()) {
                currentCoroutineContext().ensureActive()
                if (idx > 0) {
                    onProgress(0L, update.size, "镜像不可用，正在切换直连下载…")
                }
                val req = Request.Builder()
                    .url(dlUrl)
                    .header("User-Agent", "EchoIME-Android/${BuildConfig.VERSION_NAME}")
                    .build()
                val call = client.newCall(req)
                val cancelHandle = currentCoroutineContext()[Job]?.invokeOnCompletion { cause ->
                    if (cause != null) call.cancel()
                }
                try {
                    call.execute().use { resp ->
                        if (!resp.isSuccessful) {
                            error("下载安装包失败（HTTP ${resp.code}）")
                        }
                        val body = resp.body ?: error("安装包响应为空")
                        val total = body.contentLength().takeIf { it > 0 } ?: update.size
                        val digest = MessageDigest.getInstance("SHA-256")
                        val buf = ByteArray(64 * 1024)
                        var downloaded = 0L
                        var lastEmitMs = 0L

                        FileOutputStream(partFile).use { fos ->
                            body.byteStream().use { ins ->
                                while (true) {
                                    currentCoroutineContext().ensureActive()
                                    val n = ins.read(buf)
                                    if (n <= 0) break
                                    fos.write(buf, 0, n)
                                    digest.update(buf, 0, n)
                                    downloaded += n
                                    val nowMs = System.currentTimeMillis()
                                    if (nowMs - lastEmitMs >= 120L) {
                                        lastEmitMs = nowMs
                                        onProgress(downloaded, maxOf(total, downloaded), "正在下载安装包…")
                                    }
                                }
                            }
                            fos.flush()
                        }
                        onProgress(downloaded, maxOf(total, downloaded), "正在校验 SHA-256…")
                        val actualSha = digest.digest().joinToString("") { "%02x".format(it) }
                        if (actualSha != expectedSha) {
                            partFile.delete()
                            error("APK 完整性校验失败，已丢弃")
                        }
                    }
                    ok = true
                    break
                } catch (e: CancellationException) {
                    partFile.delete()
                    throw e
                } catch (t: Throwable) {
                    partFile.delete()
                    lastErr = t
                } finally {
                    cancelHandle?.dispose()
                }
            }
            if (!ok) {
                return@withContext Result.failure(lastErr ?: IllegalStateException("下载安装包失败"))
            }
            if (finalFile.exists()) finalFile.delete()
            if (!partFile.renameTo(finalFile)) {
                error("保存安装包失败")
            }
            _downloadedReadyVersionCode.value = update.versionCode
            Result.success(finalFile)
        } catch (e: CancellationException) {
            partFile.delete()
            throw e
        } catch (t: Throwable) {
            partFile.delete()
            Result.failure(t)
        } finally {
            downloadInFlight.set(false)
        }
    }

    fun launchApkInstaller(context: Context, apkFile: File): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !context.packageManager.canRequestPackageInstalls()
        ) {
            Toast.makeText(
                context,
                "请先允许「安装未知应用」，授权后返回再点一次即可安装",
                Toast.LENGTH_LONG
            ).show()
            val permIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}")
            ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            runCatching { context.startActivity(permIntent) }.onFailure {
                Toast.makeText(context, "无法打开安装权限设置页", Toast.LENGTH_SHORT).show()
            }
            return false
        }
        return runCatching {
            val uri = FileProvider.getUriForFile(
                context,
                "${BuildConfig.APPLICATION_ID}.echoime.fileprovider",
                apkFile
            )
            val installIntent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(installIntent)
            true
        }.onFailure {
            Toast.makeText(context, "无法调起系统安装器：${it.message ?: "请手动安装"}", Toast.LENGTH_SHORT).show()
        }.getOrDefault(false)
    }

    fun cleanupObsoleteCache(context: Context) {
        val dir = File(context.cacheDir, "echoime_updates")
        val files = dir.listFiles() ?: return
        for (f in files) {
            if (f.name.endsWith(".part")) {
                f.delete()
                continue
            }
            val code = f.name
                .removePrefix("echoime-update-")
                .removeSuffix(".apk")
                .toIntOrNull()
            if (code != null && code <= BuildConfig.VERSION_CODE) {
                f.delete()
            }
        }
    }

    private fun sha256File(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(64 * 1024)
        FileInputStream(file).use { ins ->
            while (true) {
                val n = ins.read(buf)
                if (n <= 0) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }
}
