/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.asRequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import org.xml.sax.Attributes
import org.xml.sax.helpers.DefaultHandler
import org.xmlpull.v1.XmlPullParser
import org.xmlpull.v1.XmlPullParserFactory
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.io.StringReader
import java.net.URI
import java.net.URLDecoder
import java.util.Locale
import javax.xml.parsers.SAXParserFactory

data class WebDavEntry(
    val name: String,
    val href: String,
    val isDirectory: Boolean,
    val contentLength: Long = -1L,
    val etag: String? = null,
    val lastModified: String? = null
)

class WebDavClient(
    private val config: EndpointConfig,
    private val httpClient: OkHttpClient = EchoHttpClients.shared,
    private val failover: EndpointFailover = EndpointFailover(config)
) {

    data class EndpointMeta(
        val endpoint: String,
        val usedBackup: Boolean,
        val httpCode: Int
    )

    data class PropfindResult(
        val entries: List<WebDavEntry>,
        val endpoint: String,
        val usedBackup: Boolean,
        val httpCode: Int
    )

    fun testConnection(): Result<EndpointMeta> {
        return propfind(relativeDir = "", depth = "0").mapCatching { res ->
            if (res.httpCode != 200 && res.httpCode != 207) {
                throw NonRetryableSyncException("远端 WebDAV 目录不存在或不可访问（HTTP ${res.httpCode}）")
            }
            EndpointMeta(res.endpoint, res.usedBackup, res.httpCode)
        }
    }

    fun mkcol(relativeDir: String): Result<EndpointMeta> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativeDir, trailingSlash = true)
                    val req = Request.Builder()
                        .url(url)
                        .method("MKCOL", null)
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        200, 201, 204, 301, 302, 308, 405 ->
                            EndpointMeta(endpointUrl, usedBackup, response.code)
                        401, 403 -> throw NonRetryableSyncException("WebDAV 认证失败（HTTP ${response.code}），请检查用户名与密码")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV MKCOL $relativeDir 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV MKCOL $relativeDir 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun putFile(relativePath: String, localFile: File): Result<EndpointMeta> {
        return runCatching {
            require(localFile.isFile) { "本地文件不存在：${localFile.absolutePath}" }
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativePath, trailingSlash = false)
                    val req = Request.Builder()
                        .url(url)
                        .put(localFile.asRequestBody(MEDIA_TYPE_OCTET_STREAM))
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        in 200..299 -> EndpointMeta(endpointUrl, usedBackup, response.code)
                        401, 403 -> throw NonRetryableSyncException("WebDAV 上传认证失败（HTTP ${response.code}）")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV PUT $relativePath 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV PUT $relativePath 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun putBytes(
        relativePath: String,
        bytes: ByteArray,
        mediaType: MediaType = MEDIA_TYPE_JSON
    ): Result<EndpointMeta> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativePath, trailingSlash = false)
                    val req = Request.Builder()
                        .url(url)
                        .put(bytes.toRequestBody(mediaType))
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        in 200..299 -> EndpointMeta(endpointUrl, usedBackup, response.code)
                        401, 403 -> throw NonRetryableSyncException("WebDAV 上传认证失败（HTTP ${response.code}）")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV PUT $relativePath 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV PUT $relativePath 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun getBytes(relativePath: String, maxBytes: Long = 64L * 1024): Result<ByteArray> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativePath, trailingSlash = false)
                    val req = Request.Builder()
                        .url(url)
                        .get()
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, _, _ ->
                    when (response.code) {
                        200 -> {
                            val body = response.body ?: throw IOException("WebDAV GET 响应体为空：$relativePath")
                            val contentLength = body.contentLength()
                            if (contentLength > maxBytes) {
                                throw NonRetryableSyncException("远端元数据超过上限：$relativePath")
                            }
                            val out = ByteArrayOutputStream()
                            val buf = ByteArray(4096)
                            var total = 0L
                            body.byteStream().use { input ->
                                while (true) {
                                    val read = input.read(buf)
                                    if (read <= 0) break
                                    total += read
                                    if (total > maxBytes) {
                                        throw NonRetryableSyncException("远端元数据超过上限：$relativePath")
                                    }
                                    out.write(buf, 0, read)
                                }
                            }
                            out.toByteArray()
                        }
                        401, 403 -> throw NonRetryableSyncException("WebDAV 下载认证失败（HTTP ${response.code}）")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV GET $relativePath 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV GET $relativePath 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun propfind(relativeDir: String = "", depth: String = "1"): Result<PropfindResult> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativeDir, trailingSlash = true)
                    val req = Request.Builder()
                        .url(url)
                        .method("PROPFIND", PROPFIND_BODY.toRequestBody(MEDIA_TYPE_XML))
                        .header("Depth", depth)
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        200, 207 -> {
                            val body = readBodyBoundedUtf8(response.body, MAX_PROPFIND_XML_BYTES)
                            val requestedPath = buildUrl(endpointUrl, relativeDir, trailingSlash = true).encodedPath
                            val entries = if (depth == "0" || body.isBlank()) {
                                emptyList()
                            } else {
                                parsePropfindXml(body, requestedPath)
                            }
                            PropfindResult(
                                entries = entries,
                                endpoint = endpointUrl,
                                usedBackup = usedBackup,
                                httpCode = response.code
                            )
                        }
                        404 -> PropfindResult(
                            entries = emptyList(),
                            endpoint = endpointUrl,
                            usedBackup = usedBackup,
                            httpCode = 404
                        )
                        401, 403 -> throw NonRetryableSyncException("WebDAV 认证失败（HTTP ${response.code}），请检查用户名与密码")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV PROPFIND $relativeDir 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV PROPFIND $relativeDir 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun getFile(
        relativePath: String,
        targetFile: File,
        maxBytes: Long = Long.MAX_VALUE
    ): Result<EndpointMeta> {
        return runCatching {
            targetFile.parentFile?.let { parent ->
                if (!parent.exists() && !parent.mkdirs()) {
                    throw IOException("无法创建目标目录：${parent.absolutePath}")
                }
            }
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativePath, trailingSlash = false)
                    val req = Request.Builder()
                        .url(url)
                        .get()
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        200 -> {
                            val body = response.body ?: throw IOException("WebDAV GET 响应体为空：$relativePath")
                            val contentLength = body.contentLength()
                            if (contentLength > maxBytes) {
                                throw NonRetryableSyncException("远端文件超过下载上限：$relativePath")
                            }
                            val tmpFile = File(targetFile.parentFile, "${targetFile.name}.tmp")
                            try {
                                body.byteStream().buffered().use { input ->
                                    tmpFile.outputStream().buffered().use { output ->
                                        val buf = ByteArray(16 * 1024)
                                        var total = 0L
                                        while (true) {
                                            val n = input.read(buf)
                                            if (n <= 0) break
                                            total += n
                                            if (total > maxBytes) {
                                                throw NonRetryableSyncException("远端文件超过下载上限：$relativePath")
                                            }
                                            output.write(buf, 0, n)
                                        }
                                    }
                                }
                                if (!tmpFile.renameTo(targetFile)) {
                                    tmpFile.copyTo(targetFile, overwrite = true)
                                    tmpFile.delete()
                                }
                            } catch (e: Exception) {
                                tmpFile.delete()
                                throw e
                            }
                            EndpointMeta(endpointUrl, usedBackup, response.code)
                        }
                        401, 403 -> throw NonRetryableSyncException("WebDAV 下载认证失败（HTTP ${response.code}）")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV GET $relativePath 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV GET $relativePath 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    fun delete(relativePath: String): Result<EndpointMeta> {
        return runCatching {
            val attempt = failover.execute(
                requestBlock = { baseUrl ->
                    val url = buildUrl(baseUrl, relativePath, trailingSlash = false)
                    val req = Request.Builder()
                        .url(url)
                        .delete()
                        .applyAuth()
                        .build()
                    httpClient.newCall(req).execute()
                },
                handleResponse = { response, endpointUrl, usedBackup ->
                    when (response.code) {
                        200, 202, 204, 404 -> EndpointMeta(endpointUrl, usedBackup, response.code)
                        401, 403 -> throw NonRetryableSyncException("WebDAV 删除认证失败（HTTP ${response.code}）")
                        in 400..499 -> throw NonRetryableSyncException("WebDAV DELETE $relativePath 失败（HTTP ${response.code}）")
                        else -> throw IOException("WebDAV DELETE $relativePath 失败（HTTP ${response.code}）")
                    }
                }
            )
            attempt.value
        }
    }

    private fun readBodyBoundedUtf8(body: okhttp3.ResponseBody?, maxBytes: Int): String {
        if (body == null) return ""
        val contentLength = body.contentLength()
        if (contentLength > maxBytes) {
            throw IOException("WebDAV 响应体超过上限（${maxBytes / (1024 * 1024)} MB）")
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
                    throw IOException("WebDAV 响应体超过上限（${maxBytes / (1024 * 1024)} MB）")
                }
                out.write(buf, 0, n)
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }

    private fun Request.Builder.applyAuth(): Request.Builder {
        config.basicAuthHeader()?.let { header("Authorization", it) }
        return this
    }

    companion object {
        private const val MAX_PROPFIND_XML_BYTES = 2 * 1024 * 1024
        private val MEDIA_TYPE_XML = "application/xml; charset=utf-8".toMediaType()
        private val MEDIA_TYPE_JSON = "application/json; charset=utf-8".toMediaType()
        private val MEDIA_TYPE_OCTET_STREAM = "application/octet-stream".toMediaType()

        private const val PROPFIND_BODY =
            """<?xml version="1.0" encoding="utf-8"?>""" +
                """<d:propfind xmlns:d="DAV:">""" +
                """<d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/><d:getlastmodified/></d:prop>""" +
                """</d:propfind>"""

        internal fun buildUrl(baseUrl: String, relativePath: String, trailingSlash: Boolean): HttpUrl {
            val trimmed = baseUrl.trim()
            if (trimmed.isEmpty()) throw IllegalArgumentException("WebDAV 地址不能为空")
            if (!trimmed.startsWith("http://", ignoreCase = true) &&
                !trimmed.startsWith("https://", ignoreCase = true)
            ) {
                throw IllegalArgumentException("WebDAV 地址必须以 http:// 或 https:// 开头")
            }
            val parsed = (if (trimmed.endsWith("/")) trimmed else "$trimmed/").toHttpUrlOrNull()
                ?: throw IllegalArgumentException("无效的 WebDAV 地址：$baseUrl")
            val builder = parsed.newBuilder()
            val segments = relativePath.split('/').filter { it.isNotEmpty() }
            for (seg in segments) {
                if (seg == "." || seg == ".." || seg.contains('\\') || seg.contains('\u0000')) {
                    throw IllegalArgumentException("非法 WebDAV 路径段：$seg")
                }
                builder.addPathSegment(seg)
            }
            if (trailingSlash && segments.isNotEmpty()) {
                builder.addPathSegment("")
            }
            return builder.build()
        }

        internal fun parsePropfindXml(xml: String, requestedEncodedPath: String): List<WebDavEntry> {
            val cleaned = xml.removePrefix("\uFEFF").trim()
            if (cleaned.isEmpty()) return emptyList()
            val rawResponses = parseWithPullParserOrSax(cleaned)
            val normalizedRequestPath = normalizePathForComparison(requestedEncodedPath)

            val result = mutableListOf<WebDavEntry>()
            for (item in rawResponses) {
                val rawHref = item.href?.trim().orEmpty()
                if (rawHref.isEmpty()) continue
                val hrefPath = extractPathFromHref(rawHref)
                val normalizedHrefPath = normalizePathForComparison(hrefPath)
                if (normalizedHrefPath == normalizedRequestPath) {
                    continue
                }
                // 仅接收当前目录的直接子项，防止不规范服务端忽略 Depth:1 返回深层嵌套项
                if (!isDirectChildPath(normalizedHrefPath, normalizedRequestPath)) {
                    continue
                }
                val isDir = item.isCollection || hrefPath.endsWith("/")
                val decodedName = extractEntryName(normalizedHrefPath) ?: continue
                result.add(
                    WebDavEntry(
                        name = decodedName,
                        href = rawHref,
                        isDirectory = isDir,
                        contentLength = item.contentLength,
                        etag = item.etag,
                        lastModified = item.lastModified
                    )
                )
            }
            return result
        }

        private data class RawResponse(
            var href: String? = null,
            var isCollection: Boolean = false,
            var contentLength: Long = -1L,
            var etag: String? = null,
            var lastModified: String? = null
        )

        private data class PropStatDraft(
            var statusOk: Boolean = true,
            var isCollection: Boolean = false,
            var contentLength: Long = -1L,
            var etag: String? = null,
            var lastModified: String? = null
        )

        private fun parseWithPullParserOrSax(xml: String): List<RawResponse> {
            val pullParser = runCatching {
                XmlPullParserFactory.newInstance().apply {
                    isNamespaceAware = true
                }.newPullParser().apply {
                    runCatching { setFeature(XmlPullParser.FEATURE_PROCESS_DOCDECL, false) }
                    runCatching { setFeature(XmlPullParser.FEATURE_VALIDATION, false) }
                }
            }.getOrNull()
            return if (pullParser != null) {
                parseWithXmlPullParser(pullParser, xml)
            } else {
                parseWithSax(xml)
            }
        }

        private fun parseWithXmlPullParser(parser: XmlPullParser, xml: String): List<RawResponse> {
            parser.setInput(StringReader(xml))
            val list = mutableListOf<RawResponse>()
            var current: RawResponse? = null
            var propstat: PropStatDraft? = null
            var inResourceType = false
            var currentTag: String? = null
            val textBuf = StringBuilder()

            var eventType = parser.eventType
            while (eventType != XmlPullParser.END_DOCUMENT) {
                when (eventType) {
                    XmlPullParser.START_TAG -> {
                        val name = stripNamespace(parser.name)
                        textBuf.setLength(0)
                        currentTag = name
                        when (name) {
                            "response" -> current = RawResponse()
                            "propstat" -> propstat = PropStatDraft()
                            "resourcetype" -> inResourceType = true
                            "collection" -> if (inResourceType) {
                                propstat?.isCollection = true
                            }
                        }
                    }
                    XmlPullParser.TEXT -> {
                        if (currentTag != null) {
                            textBuf.append(parser.text.orEmpty())
                        }
                    }
                    XmlPullParser.END_TAG -> {
                        val name = stripNamespace(parser.name)
                        val text = textBuf.toString().trim()
                        when (name) {
                            "href" -> if (current != null && current.href == null && text.isNotEmpty()) {
                                current.href = text
                            }
                            "status" -> propstat?.statusOk = isHttp2xxStatusLine(text)
                            "getcontentlength" -> text.toLongOrNull()?.let { propstat?.contentLength = it }
                            "getetag" -> if (text.isNotEmpty()) propstat?.etag = text
                            "getlastmodified" -> if (text.isNotEmpty()) propstat?.lastModified = text
                            "resourcetype" -> inResourceType = false
                            "propstat" -> {
                                val c = current
                                val ps = propstat
                                if (c != null && ps != null && ps.statusOk) {
                                    if (ps.isCollection) c.isCollection = true
                                    if (ps.contentLength >= 0L) c.contentLength = ps.contentLength
                                    if (ps.etag != null) c.etag = ps.etag
                                    if (ps.lastModified != null) c.lastModified = ps.lastModified
                                }
                                propstat = null
                            }
                            "response" -> {
                                current?.let { list.add(it) }
                                current = null
                            }
                        }
                        currentTag = null
                        textBuf.setLength(0)
                    }
                }
                eventType = parser.next()
            }
            return list
        }

        private fun parseWithSax(xml: String): List<RawResponse> {
            val factory = SAXParserFactory.newInstance().apply {
                isNamespaceAware = true
                runCatching { isXIncludeAware = false }
                runCatching { setFeature("http://apache.org/xml/features/disallow-doctype-decl", true) }
                runCatching { setFeature("http://apache.org/xml/features/nonvalidating/load-external-dtd", false) }
                runCatching { setFeature("http://xml.org/sax/features/external-general-entities", false) }
                runCatching { setFeature("http://xml.org/sax/features/external-parameter-entities", false) }
            }
            val list = mutableListOf<RawResponse>()
            val handler = object : DefaultHandler() {
                private var current: RawResponse? = null
                private var propstat: PropStatDraft? = null
                private var inResourceType = false
                private val textBuf = StringBuilder()

                override fun startElement(uri: String?, localName: String?, qName: String?, attributes: Attributes?) {
                    val name = stripNamespace(localName?.takeIf { it.isNotEmpty() } ?: qName.orEmpty())
                    textBuf.setLength(0)
                    when (name) {
                        "response" -> current = RawResponse()
                        "propstat" -> propstat = PropStatDraft()
                        "resourcetype" -> inResourceType = true
                        "collection" -> if (inResourceType) propstat?.isCollection = true
                    }
                }

                override fun characters(ch: CharArray?, start: Int, length: Int) {
                    if (ch != null) textBuf.append(ch, start, length)
                }

                override fun endElement(uri: String?, localName: String?, qName: String?) {
                    val name = stripNamespace(localName?.takeIf { it.isNotEmpty() } ?: qName.orEmpty())
                    val text = textBuf.toString().trim()
                    when (name) {
                        "href" -> if (current != null && current?.href == null && text.isNotEmpty()) {
                            current?.href = text
                        }
                        "status" -> propstat?.statusOk = isHttp2xxStatusLine(text)
                        "getcontentlength" -> text.toLongOrNull()?.let { propstat?.contentLength = it }
                        "getetag" -> if (text.isNotEmpty()) propstat?.etag = text
                        "getlastmodified" -> if (text.isNotEmpty()) propstat?.lastModified = text
                        "resourcetype" -> inResourceType = false
                        "propstat" -> {
                            val c = current
                            val ps = propstat
                            if (c != null && ps != null && ps.statusOk) {
                                if (ps.isCollection) c.isCollection = true
                                if (ps.contentLength >= 0L) c.contentLength = ps.contentLength
                                if (ps.etag != null) c.etag = ps.etag
                                if (ps.lastModified != null) c.lastModified = ps.lastModified
                            }
                            propstat = null
                        }
                        "response" -> {
                            current?.let { list.add(it) }
                            current = null
                        }
                    }
                    textBuf.setLength(0)
                }
            }
            factory.newSAXParser().parse(ByteArrayInputStream(xml.toByteArray(Charsets.UTF_8)), handler)
            return list
        }

        private fun stripNamespace(rawName: String): String {
            val idx = rawName.indexOf(':')
            val local = if (idx >= 0) rawName.substring(idx + 1) else rawName
            return local.lowercase(Locale.ROOT)
        }

        private fun isHttp2xxStatusLine(statusLine: String): Boolean {
            if (statusLine.isEmpty()) return true
            val parts = statusLine.split(' ').filter { it.isNotEmpty() }
            val code = parts.getOrNull(1)?.toIntOrNull() ?: return true
            return code in 200..299
        }

        private fun extractPathFromHref(href: String): String {
            return if (href.startsWith("http://", ignoreCase = true) ||
                href.startsWith("https://", ignoreCase = true)
            ) {
                href.toHttpUrlOrNull()?.encodedPath
                    ?: runCatching { URI(href).rawPath }.getOrNull().orEmpty()
            } else {
                href.substringBefore('?').substringBefore('#')
            }
        }

        private fun normalizePathForComparison(rawEncodedPath: String): String {
            val decoded = decodePathSegments(rawEncodedPath)
            val trimmed = decoded.trimEnd('/')
            return if (trimmed.isEmpty()) "/" else trimmed
        }

        private fun isDirectChildPath(childPath: String, parentPath: String): Boolean {
            val expectedPrefix = if (parentPath == "/") "/" else "$parentPath/"
            if (!childPath.startsWith(expectedPrefix)) return false
            val remainder = childPath.removePrefix(expectedPrefix)
            return remainder.isNotEmpty() && !remainder.contains('/')
        }

        private fun decodePathSegments(rawPath: String): String {
            if (rawPath.isEmpty()) return "/"
            val normalized = if (rawPath.startsWith("/")) rawPath else "/$rawPath"
            return normalized.split('/').joinToString("/") { seg ->
                if (seg.isEmpty()) "" else runCatching {
                    URLDecoder.decode(seg.replace("+", "%2B"), "UTF-8")
                }.getOrDefault(seg)
            }
        }

        private fun extractEntryName(normalizedPath: String): String? {
            val trimmed = normalizedPath.trim('/')
            if (trimmed.isEmpty()) return null
            val last = trimmed.substringAfterLast('/')
            if (last.isEmpty() || last == "." || last == ".." ||
                last.contains('/') || last.contains('\\') || last.contains('\u0000')
            ) {
                return null
            }
            return last
        }
    }
}
