/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.asRequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.util.Locale
import java.util.UUID

class SyncClipboardClient(
    private val config: EndpointConfig,
    private val httpClient: OkHttpClient = EchoHttpClients.shared,
    private val failover: EndpointFailover = EndpointFailover(config),
    private val maxAttachmentBytes: Long = DEFAULT_MAX_ATTACHMENT_BYTES,
    private val transferHttpClient: OkHttpClient = httpClient
) {

    sealed interface PullResult {
        data class NotModified(val etag: String?, val endpoint: String, val usedBackup: Boolean) : PullResult
        data class Empty(val endpoint: String, val usedBackup: Boolean) : PullResult
        data class Updated(
            val payload: SyncClipboardPayload,
            val resolvedText: String?,
            val attachmentBytes: ByteArray?,
            val effectiveHash: String,
            val etag: String?,
            val endpoint: String,
            val usedBackup: Boolean,
            val attachmentFile: File? = null,
            val attachmentSkippedByHash: Boolean = false,
            val attachmentSkippedOversize: Boolean = false,
            val skippedOversizeBytes: Long = 0L,
            val resolvedHtml: String = ""
        ) : PullResult
    }

    data class PushResult(
        val hash: String,
        val endpoint: String,
        val usedBackup: Boolean,
        val etag: String? = null
    )

    data class ConnectionTestResult(
        val endpoint: String,
        val usedBackup: Boolean,
        val httpCode: Int,
        val hasExistingClipboard: Boolean
    )

    fun pull(
        lastEtag: String? = null,
        downloadAttachment: Boolean = true,
        attachmentOutputDir: File? = null,
        skipAttachmentHashes: Set<String> = emptySet(),
        maxDownloadBytes: Long = maxAttachmentBytes,
        skipOversizeAttachment: Boolean = false
    ): Result<PullResult> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildJsonUrl(baseUrl)
                    val req = Request.Builder()
                        .url(url)
                        .get()
                        .applyAuth()
                        .apply {
                            if (!lastEtag.isNullOrBlank()) {
                                header("If-None-Match", lastEtag)
                            }
                        }
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        304 -> PullResult.NotModified(
                            etag = response.header("ETag") ?: lastEtag,
                            endpoint = endpointUrl,
                            usedBackup = usedBackup
                        )
                        404 -> PullResult.Empty(endpoint = endpointUrl, usedBackup = usedBackup)
                        200 -> {
                            val maxJsonBytes = maxOf(maxDownloadBytes * 2L, 2L * 1024 * 1024)
                            val rawBodyResult = readBodyBoundedUtf8(
                                body = response.body,
                                maxBytes = maxJsonBytes,
                                skipOnOversize = skipOversizeAttachment
                            )
                            val etag = response.header("ETag")
                            if (rawBodyResult.oversizeBytes != null) {
                                PullResult.Updated(
                                    payload = SyncClipboardPayload(
                                        type = SyncClipboardPayload.TYPE_TEXT,
                                        size = rawBodyResult.oversizeBytes
                                    ),
                                    resolvedText = null,
                                    attachmentBytes = null,
                                    effectiveHash = SyncClipboardHash.hashText("oversize-json|${etag.orEmpty()}|${rawBodyResult.oversizeBytes}"),
                                    etag = etag,
                                    endpoint = endpointUrl,
                                    usedBackup = usedBackup,
                                    attachmentSkippedOversize = true,
                                    skippedOversizeBytes = rawBodyResult.oversizeBytes
                                )
                            } else {
                                val rawBody = rawBodyResult.text.removePrefix("\uFEFF").trim()
                                if (rawBody.isEmpty()) {
                                    PullResult.Empty(endpoint = endpointUrl, usedBackup = usedBackup)
                                } else {
                                    val payload = SyncClipboardJson.decodeFromString<SyncClipboardPayload>(rawBody)
                                    resolvePayload(
                                        payload = payload,
                                        etag = etag,
                                        endpointUrl = endpointUrl,
                                        usedBackup = usedBackup,
                                        downloadAttachment = downloadAttachment,
                                        attachmentOutputDir = attachmentOutputDir,
                                        skipAttachmentHashes = skipAttachmentHashes,
                                        maxDownloadBytes = maxDownloadBytes,
                                        skipOversizeAttachment = skipOversizeAttachment
                                    )
                                }
                            }
                        }
                        401, 403 -> throw NonRetryableSyncException("认证失败（HTTP ${response.code}），请检查用户名与密码")
                        in 400..499 -> throw NonRetryableSyncException("拉取失败（HTTP ${response.code}）")
                        else -> throw IOException("拉取失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun pushText(text: String, html: String = ""): Result<PushResult> {
        return runCatching {
            val maxBytes = maxAttachmentBytes.coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
            val (cleanText, cleanHtml) = SyncClipboardHash.prepareRichText(text, html, maxBytes)
            val bytes = cleanText.toByteArray(Charsets.UTF_8)
            // 协议层 hash 严格保持纯文本 SHA-256，兼容官方 SyncClipboard 客户端校验；内部去重使用富文本哈希
            val protocolHash = SyncClipboardHash.hashText(cleanText)
            val effectiveHash = SyncClipboardHash.hashRichText(cleanText, cleanHtml)
            val payload = SyncClipboardPayload(
                type = SyncClipboardPayload.TYPE_TEXT,
                text = cleanText,
                hash = protocolHash,
                hasData = false,
                dataName = "",
                size = bytes.size.toLong(),
                html = cleanHtml
            )
            val jsonBytes = SyncClipboardJson.encodeToString(payload).toByteArray(Charsets.UTF_8)
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val req = Request.Builder()
                        .url(buildJsonUrl(baseUrl))
                        .put(jsonBytes.toRequestBody(MEDIA_TYPE_JSON))
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, _, _ ->
                    checkWriteStatus(response.code, "推送剪贴板文本")
                    response.header("ETag")
                }
            )
            PushResult(
                hash = effectiveHash,
                endpoint = attempt.endpointUrl,
                usedBackup = attempt.usedBackup,
                etag = attempt.value
            )
        }
    }

    fun pushFile(fileName: String, bytes: ByteArray, isImage: Boolean): Result<PushResult> {
        return runCatching {
            if (bytes.size.toLong() > maxAttachmentBytes) {
                throw NonRetryableSyncException("文件体积超过 SyncClipboard 上限（上限 $maxAttachmentBytes 字节）")
            }
            val safeName = sanitizeDataName(fileName)
            val hash = SyncClipboardHash.hashFile(safeName, bytes)
            val fileAttempt = failover.execute(
                requestBlock = { baseUrl ->
                    val req = Request.Builder()
                        .url(buildFileUrl(baseUrl, safeName))
                        .put(bytes.toRequestBody(MEDIA_TYPE_OCTET_STREAM))
                        .applyAuth()
                        .build()
                    transferHttpClient.newCall(req).execute()
                },
                handleResponse = { response, _, _ ->
                    checkWriteStatus(response.code, "上传附件")
                }
            )

            val payload = SyncClipboardPayload(
                type = if (isImage) SyncClipboardPayload.TYPE_IMAGE else SyncClipboardPayload.TYPE_FILE,
                text = safeName,
                hash = hash,
                hasData = true,
                dataName = safeName,
                size = bytes.size.toLong()
            )
            val jsonBytes = SyncClipboardJson.encodeToString(payload).toByteArray(Charsets.UTF_8)
            val metaReq = Request.Builder()
                .url(buildJsonUrl(fileAttempt.endpointUrl))
                .put(jsonBytes.toRequestBody(MEDIA_TYPE_JSON))
                .applyAuth()
                .build()
            val etag = httpClient.newCall(metaReq).execute().use { res ->
                checkWriteStatus(res.code, "更新附件元数据")
                res.header("ETag")
            }

            PushResult(
                hash = hash,
                endpoint = fileAttempt.endpointUrl,
                usedBackup = fileAttempt.usedBackup,
                etag = etag
            )
        }
    }

    fun pushFile(fileName: String, localFile: File, isImage: Boolean): Result<PushResult> {
        return runCatching {
            require(localFile.isFile) { "本地文件不存在：${localFile.absolutePath}" }
            val fileLength = localFile.length()
            if (fileLength > maxAttachmentBytes) {
                throw NonRetryableSyncException("文件体积超过 SyncClipboard 上限（上限 $maxAttachmentBytes 字节）")
            }
            val safeName = sanitizeDataName(fileName)
            val hash = SyncClipboardHash.hashFile(safeName, localFile)
            val fileAttempt = failover.execute(
                requestBlock = { baseUrl ->
                    val req = Request.Builder()
                        .url(buildFileUrl(baseUrl, safeName))
                        .put(localFile.asRequestBody(MEDIA_TYPE_OCTET_STREAM))
                        .applyAuth()
                        .build()
                    transferHttpClient.newCall(req).execute()
                },
                handleResponse = { response, _, _ ->
                    checkWriteStatus(response.code, "上传附件")
                }
            )

            val payload = SyncClipboardPayload(
                type = if (isImage) SyncClipboardPayload.TYPE_IMAGE else SyncClipboardPayload.TYPE_FILE,
                text = safeName,
                hash = hash,
                hasData = true,
                dataName = safeName,
                size = fileLength
            )
            val jsonBytes = SyncClipboardJson.encodeToString(payload).toByteArray(Charsets.UTF_8)
            val metaReq = Request.Builder()
                .url(buildJsonUrl(fileAttempt.endpointUrl))
                .put(jsonBytes.toRequestBody(MEDIA_TYPE_JSON))
                .applyAuth()
                .build()
            val etag = httpClient.newCall(metaReq).execute().use { res ->
                checkWriteStatus(res.code, "更新附件元数据")
                res.header("ETag")
            }

            PushResult(
                hash = hash,
                endpoint = fileAttempt.endpointUrl,
                usedBackup = fileAttempt.usedBackup,
                etag = etag
            )
        }
    }

    fun testConnection(): Result<ConnectionTestResult> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val req = Request.Builder()
                        .url(buildJsonUrl(baseUrl))
                        .get()
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        200, 304 -> ConnectionTestResult(
                            endpoint = endpointUrl,
                            usedBackup = usedBackup,
                            httpCode = response.code,
                            hasExistingClipboard = true
                        )
                        404 -> ConnectionTestResult(
                            endpoint = endpointUrl,
                            usedBackup = usedBackup,
                            httpCode = 404,
                            hasExistingClipboard = false
                        )
                        401, 403 -> throw NonRetryableSyncException("认证失败（HTTP ${response.code}），请检查用户名与密码")
                        in 400..499 -> throw NonRetryableSyncException("连接失败（HTTP ${response.code}）")
                        else -> throw IOException("连接失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    private class AttachmentOversizeSignal(val observedBytes: Long) : IOException()

    private data class BoundedTextResult(
        val text: String,
        val oversizeBytes: Long? = null
    )

    private fun readBodyBoundedUtf8(
        body: okhttp3.ResponseBody?,
        maxBytes: Long,
        skipOnOversize: Boolean
    ): BoundedTextResult {
        if (body == null) return BoundedTextResult("")
        val contentLength = body.contentLength()
        if (contentLength > maxBytes) {
            if (skipOnOversize) return BoundedTextResult("", contentLength)
            throw NonRetryableSyncException("远端剪贴板响应体积超过上限（$contentLength 字节）")
        }
        val initialCap = if (contentLength in 1..65536) contentLength.toInt() else 4096
        val out = ByteArrayOutputStream(initialCap)
        val buffer = ByteArray(16 * 1024)
        var total = 0L
        body.byteStream().use { input ->
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                total += read
                if (total > maxBytes) {
                    if (skipOnOversize) return BoundedTextResult("", total)
                    throw NonRetryableSyncException("远端剪贴板响应体积超过上限（上限 $maxBytes 字节）")
                }
                out.write(buffer, 0, read)
            }
        }
        return BoundedTextResult(out.toString(Charsets.UTF_8.name()))
    }

    private fun resolvePayload(
        payload: SyncClipboardPayload,
        etag: String?,
        endpointUrl: String,
        usedBackup: Boolean,
        downloadAttachment: Boolean,
        attachmentOutputDir: File?,
        skipAttachmentHashes: Set<String>,
        maxDownloadBytes: Long,
        skipOversizeAttachment: Boolean
    ): PullResult.Updated {
        // 兼容旧版 SyncClipboard v2 载荷（仅含 Type/File 而省略 hasData）
        val hasRemoteFile = payload.dataName.isNotBlank() && (payload.hasData || !payload.isTextType())
        var attachmentBytes: ByteArray? = null
        var attachmentFile: File? = null
        var computedFileHash: String? = null
        var attachmentSkippedByHash = false
        var attachmentSkippedOversize = false
        var skippedOversizeBytes = 0L
        var resolvedText: String? = if (payload.isTextType()) payload.text else null
        var resolvedHtml: String = if (payload.isTextType()) payload.html else ""
        var textWasTruncated = false

        // 超长纯文本按上限截断保留前段、丢弃尾部，不再整条跳过
        if (payload.isTextType() && !hasRemoteFile && resolvedText != null) {
            val capBytes = maxDownloadBytes.coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
            val (cleanText, cleanHtml) = SyncClipboardHash.prepareRichText(resolvedText, resolvedHtml, capBytes)
            textWasTruncated = cleanText.length < resolvedText.length || cleanHtml.length < resolvedHtml.length
            resolvedText = cleanText
            resolvedHtml = cleanHtml
        }

        val normalizedPayloadHash = payload.hash.trim().uppercase(Locale.ROOT)
        val fallbackMetaHash = SyncClipboardHash.hashText("${payload.type}|${payload.text}|${payload.dataName}|${payload.size}")
        val skipLookupHash = normalizedPayloadHash.ifEmpty { fallbackMetaHash }
        val shouldSkipByHash = !payload.isTextType() && skipLookupHash in skipAttachmentHashes

        if (hasRemoteFile && !attachmentSkippedOversize && (payload.isTextType() || downloadAttachment)) {
            if (shouldSkipByHash) {
                attachmentSkippedByHash = true
            } else {
                val safeName = sanitizeDataName(payload.dataName)
                if (payload.size > maxDownloadBytes) {
                    if (skipOversizeAttachment) {
                        resolvedText = null
                        attachmentSkippedOversize = true
                        skippedOversizeBytes = payload.size
                    } else {
                        throw NonRetryableSyncException("远端附件体积超过上限（${payload.size} 字节）")
                    }
                } else {
                    try {
                        if (!payload.isTextType() && attachmentOutputDir != null) {
                            val (file, fileHash) = downloadFileToDir(
                                baseUrl = endpointUrl,
                                safeName = safeName,
                                outputDir = attachmentOutputDir,
                                payload = payload,
                                maxDownloadBytes = maxDownloadBytes,
                                skipOversizeAttachment = skipOversizeAttachment
                            )
                            attachmentFile = file
                            computedFileHash = fileHash
                        } else {
                            val downloaded = downloadFileFromEndpoint(
                                baseUrl = endpointUrl,
                                safeName = safeName,
                                maxDownloadBytes = maxDownloadBytes,
                                skipOversizeAttachment = skipOversizeAttachment
                            )
                            verifyAttachmentHash(payload, safeName, downloaded)
                            if (payload.isTextType()) {
                                resolvedText = downloaded.toString(Charsets.UTF_8)
                            } else {
                                attachmentBytes = downloaded
                            }
                        }
                    } catch (oversize: AttachmentOversizeSignal) {
                        resolvedText = null
                        attachmentSkippedOversize = true
                        skippedOversizeBytes = oversize.observedBytes
                    }
                }
            }
        }

        val effectiveHash = when {
            resolvedText != null -> SyncClipboardHash.hashRichText(resolvedText, resolvedHtml)
            normalizedPayloadHash.isNotEmpty() -> normalizedPayloadHash
            computedFileHash != null -> computedFileHash
            attachmentBytes != null && payload.dataName.isNotBlank() ->
                SyncClipboardHash.hashFile(sanitizeDataName(payload.dataName), attachmentBytes)
            else -> fallbackMetaHash
        }

        return PullResult.Updated(
            payload = payload,
            resolvedText = resolvedText,
            attachmentBytes = attachmentBytes,
            effectiveHash = effectiveHash,
            etag = etag,
            endpoint = endpointUrl,
            usedBackup = usedBackup,
            attachmentFile = attachmentFile,
            attachmentSkippedByHash = attachmentSkippedByHash,
            attachmentSkippedOversize = attachmentSkippedOversize,
            skippedOversizeBytes = skippedOversizeBytes,
            resolvedHtml = resolvedHtml
        )
    }

    private fun downloadFileToDir(
        baseUrl: String,
        safeName: String,
        outputDir: File,
        payload: SyncClipboardPayload,
        maxDownloadBytes: Long,
        skipOversizeAttachment: Boolean
    ): Pair<File, String> {
        if (!outputDir.exists() && !outputDir.mkdirs()) {
            throw IOException("无法创建附件缓存目录：${outputDir.absolutePath}")
        }
        val req = Request.Builder()
            .url(buildFileUrl(baseUrl, safeName))
            .get()
            .applyAuth()
            .build()
        transferHttpClient.newCall(req).execute().use { res ->
            when {
                res.code == 401 || res.code == 403 ->
                    throw NonRetryableSyncException("下载附件 $safeName 认证失败（HTTP ${res.code}）")
                res.code in 400..499 ->
                    throw NonRetryableSyncException("下载附件 $safeName 失败（HTTP ${res.code}）")
                !res.isSuccessful ->
                    throw IOException("下载附件 $safeName 失败（HTTP ${res.code}）")
            }
            val body = res.body ?: throw IOException("附件响应体为空：$safeName")
            val contentLength = body.contentLength()
            if (contentLength > maxDownloadBytes) {
                if (skipOversizeAttachment) {
                    throw AttachmentOversizeSignal(contentLength)
                }
                throw NonRetryableSyncException("远端附件体积超过上限（$contentLength 字节）")
            }
            val localFileName = EchoFileTransferEngine.sanitizeTransferFileName(safeName)
                .let { if (it.startsWith(TEMP_FILE_PREFIX)) "file_$it" else it }
            val outFile = File(outputDir, localFileName)
            val tmpFile = File(outputDir, "${TEMP_FILE_PREFIX}${UUID.randomUUID()}")
            val digest = MessageDigest.getInstance("SHA-256")
            val buffer = ByteArray(16 * 1024)
            var total = 0L
            try {
                body.byteStream().use { input ->
                    tmpFile.outputStream().buffered().use { output ->
                        while (true) {
                            val read = input.read(buffer)
                            if (read <= 0) break
                            total += read
                            if (total > maxDownloadBytes) {
                                if (skipOversizeAttachment) {
                                    throw AttachmentOversizeSignal(total)
                                }
                                throw NonRetryableSyncException("远端附件体积超过上限（上限 $maxDownloadBytes 字节）")
                            }
                            digest.update(buffer, 0, read)
                            output.write(buffer, 0, read)
                        }
                    }
                }
                val contentHash = SyncClipboardHash.toHexUpper(digest.digest())
                val fileHash = SyncClipboardHash.hashFileFromContentHash(safeName, contentHash)
                val expected = payload.hash.trim()
                if (expected.isNotEmpty() && !expected.equals(fileHash, ignoreCase = true)) {
                    throw NonRetryableSyncException("附件 $safeName SHA-256 校验不匹配")
                }
                if (!tmpFile.renameTo(outFile)) {
                    tmpFile.copyTo(outFile, overwrite = true)
                    tmpFile.delete()
                }
                return outFile to fileHash
            } catch (e: Exception) {
                tmpFile.delete()
                throw e
            }
        }
    }

    private fun downloadFileFromEndpoint(
        baseUrl: String,
        safeName: String,
        maxDownloadBytes: Long,
        skipOversizeAttachment: Boolean
    ): ByteArray {
        val req = Request.Builder()
            .url(buildFileUrl(baseUrl, safeName))
            .get()
            .applyAuth()
            .build()
        transferHttpClient.newCall(req).execute().use { res ->
            when {
                res.code == 401 || res.code == 403 ->
                    throw NonRetryableSyncException("下载附件 $safeName 认证失败（HTTP ${res.code}）")
                res.code in 400..499 ->
                    throw NonRetryableSyncException("下载附件 $safeName 失败（HTTP ${res.code}）")
                !res.isSuccessful ->
                    throw IOException("下载附件 $safeName 失败（HTTP ${res.code}）")
            }
            val body = res.body ?: throw IOException("附件响应体为空：$safeName")
            val contentLength = body.contentLength()
            if (contentLength > maxDownloadBytes) {
                if (skipOversizeAttachment) {
                    throw AttachmentOversizeSignal(contentLength)
                }
                throw NonRetryableSyncException("远端附件体积超过上限（$contentLength 字节）")
            }
            // 流式读取并实时限流，防止 chunked 响应无 Content-Length 时 OOM
            val initialCap = if (contentLength in 1..65536) contentLength.toInt() else 8192
            val out = ByteArrayOutputStream(initialCap)
            val buffer = ByteArray(16 * 1024)
            var total = 0L
            body.byteStream().use { input ->
                while (true) {
                    val read = input.read(buffer)
                    if (read <= 0) break
                    total += read
                    if (total > maxDownloadBytes) {
                        if (skipOversizeAttachment) {
                            throw AttachmentOversizeSignal(total)
                        }
                        throw NonRetryableSyncException("远端附件体积超过上限（上限 $maxDownloadBytes 字节）")
                    }
                    out.write(buffer, 0, read)
                }
            }
            return out.toByteArray()
        }
    }

    private fun verifyAttachmentHash(payload: SyncClipboardPayload, safeName: String, bytes: ByteArray) {
        val expected = payload.hash.trim()
        if (expected.isEmpty()) return
        val fileHash = SyncClipboardHash.hashFile(safeName, bytes)
        val rawHash = SyncClipboardHash.sha256HexUpper(bytes)
        val matched = expected.equals(fileHash, ignoreCase = true) ||
            (payload.isTextType() && expected.equals(rawHash, ignoreCase = true))
        if (!matched) {
            throw NonRetryableSyncException("附件 $safeName SHA-256 校验不匹配")
        }
    }

    private fun checkWriteStatus(code: Int, action: String) {
        when (code) {
            in 200..299 -> return
            401, 403 -> throw NonRetryableSyncException("${action}认证失败（HTTP $code）")
            in 400..499 -> throw NonRetryableSyncException("${action}失败（HTTP $code）")
            else -> throw IOException("${action}失败（HTTP $code）")
        }
    }

    private fun Request.Builder.applyAuth(): Request.Builder {
        config.basicAuthHeader()?.let { header("Authorization", it) }
        return this
    }

    companion object {
        private val MEDIA_TYPE_JSON = "application/json; charset=utf-8".toMediaType()
        private val MEDIA_TYPE_OCTET_STREAM = "application/octet-stream".toMediaType()
        private const val JSON_SUFFIX = "/syncclipboard.json"
        const val TEMP_FILE_PREFIX = ".echoime_tmp_"
        const val AUTO_SYNC_MAX_ATTACHMENT_BYTES = 10L * 1024 * 1024
        const val MANUAL_MAX_ATTACHMENT_BYTES = 100L * 1024 * 1024
        const val DEFAULT_MAX_ATTACHMENT_BYTES = AUTO_SYNC_MAX_ATTACHMENT_BYTES

        internal fun normalizeBaseUrl(rawUrl: String): String {
            var trimmed = rawUrl.trim()
            if (trimmed.isEmpty()) {
                throw IllegalArgumentException("服务器地址不能为空")
            }
            if (!trimmed.startsWith("http://", ignoreCase = true) &&
                !trimmed.startsWith("https://", ignoreCase = true)
            ) {
                throw IllegalArgumentException("服务器地址必须以 http:// 或 https:// 开头")
            }
            if (trimmed.lowercase(Locale.ROOT).endsWith(JSON_SUFFIX)) {
                trimmed = trimmed.dropLast(JSON_SUFFIX.length)
            }
            return if (trimmed.endsWith("/")) trimmed else "$trimmed/"
        }

        internal fun buildJsonUrl(baseUrl: String): HttpUrl {
            val normalized = normalizeBaseUrl(baseUrl)
            val parsed = normalized.toHttpUrlOrNull()
                ?: throw IllegalArgumentException("无效的服务器地址：$baseUrl")
            return parsed.newBuilder()
                .addPathSegment("SyncClipboard.json")
                .build()
        }

        internal fun buildFileUrl(baseUrl: String, safeName: String): HttpUrl {
            val normalized = normalizeBaseUrl(baseUrl)
            val parsed = normalized.toHttpUrlOrNull()
                ?: throw IllegalArgumentException("无效的服务器地址：$baseUrl")
            return parsed.newBuilder()
                .addPathSegment("file")
                .addPathSegment(safeName)
                .build()
        }

        internal fun sanitizeDataName(rawName: String): String {
            val trimmed = rawName.trim()
            if (trimmed.isEmpty() || trimmed == "." || trimmed == ".." ||
                trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\u0000')
            ) {
                throw NonRetryableSyncException("非法附件文件名：$rawName")
            }
            return trimmed
        }
    }
}
