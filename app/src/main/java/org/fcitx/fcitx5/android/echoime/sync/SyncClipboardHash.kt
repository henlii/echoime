/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import java.io.File
import java.security.MessageDigest
import java.util.Locale

object SyncClipboardHash {

    fun toHexUpper(digest: ByteArray): String {
        val sb = StringBuilder(digest.size * 2)
        for (b in digest) {
            sb.append("%02X".format(Locale.ROOT, b))
        }
        return sb.toString()
    }

    fun sha256HexUpper(bytes: ByteArray): String {
        return toHexUpper(MessageDigest.getInstance("SHA-256").digest(bytes))
    }

    fun sha256HexUpper(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(16 * 1024)
        file.inputStream().buffered().use { input ->
            while (true) {
                val read = input.read(buffer)
                if (read <= 0) break
                digest.update(buffer, 0, read)
            }
        }
        return toHexUpper(digest.digest())
    }

    fun hashText(text: String): String {
        return sha256HexUpper(text.toByteArray(Charsets.UTF_8))
    }

    fun hashRichText(text: String, html: String): String {
        if (html.isEmpty()) return hashText(text)
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update(text.toByteArray(Charsets.UTF_8))
        digest.update(byteArrayOf(0, 'h'.code.toByte(), 't'.code.toByte(), 'm'.code.toByte(), 'l'.code.toByte(), 0))
        digest.update(html.toByteArray(Charsets.UTF_8))
        return toHexUpper(digest.digest())
    }

    fun utf8ByteLength(text: String): Long {
        var bytes = 0L
        var i = 0
        val len = text.length
        while (i < len) {
            val cp = Character.codePointAt(text, i)
            bytes += when {
                cp <= 0x7F -> 1L
                cp <= 0x7FF -> 2L
                cp <= 0xFFFF -> 3L
                else -> 4L
            }
            i += Character.charCount(cp)
        }
        return bytes
    }

    /** 按 UTF-8 字节上限安全截断文本，丢弃超出上限的尾部，绝不切碎多字节字符或代理对。 */
    fun truncateUtf8Bytes(text: String, maxBytes: Int): String {
        if (maxBytes <= 0 || text.isEmpty()) return ""
        if (text.length.toLong() * 3L <= maxBytes.toLong()) return text
        var bytes = 0
        var i = 0
        val len = text.length
        while (i < len) {
            val cp = Character.codePointAt(text, i)
            val cpBytes = when {
                cp <= 0x7F -> 1
                cp <= 0x7FF -> 2
                cp <= 0xFFFF -> 3
                else -> 4
            }
            if (bytes + cpBytes > maxBytes) {
                return text.substring(0, i)
            }
            bytes += cpBytes
            i += Character.charCount(cp)
        }
        return text
    }

    /** 按 UTF-16 字符上限安全截断文本，避免在高低代理对中间切开。 */
    fun truncateUtf16Chars(text: String, maxChars: Int): String {
        if (maxChars <= 0 || text.isEmpty()) return ""
        if (text.length <= maxChars) return text
        var end = maxChars
        if (end > 0 && Character.isHighSurrogate(text[end - 1])) {
            end -= 1
        }
        return text.substring(0, end)
    }

    /** 准备待同步的文本/富文本：超长纯文本保留前段丢弃后段；仅在未截断且两者总字节不超上限时保留 HTML。 */
    fun prepareRichText(text: String, html: String, maxBytes: Int): Pair<String, String> {
        val cleanText = truncateUtf8Bytes(text, maxBytes)
        val wasTruncated = cleanText.length < text.length
        val cleanHtml = if (
            !wasTruncated &&
            html.isNotEmpty() &&
            utf8ByteLength(cleanText) + utf8ByteLength(html) <= maxBytes.toLong()
        ) {
            html
        } else {
            ""
        }
        return cleanText to cleanHtml
    }

    fun hashFile(fileName: String, fileBytes: ByteArray): String {
        val contentHash = sha256HexUpper(fileBytes)
        return hashFileFromContentHash(fileName, contentHash)
    }

    fun hashFile(fileName: String, file: File): String {
        val contentHash = sha256HexUpper(file)
        return hashFileFromContentHash(fileName, contentHash)
    }

    fun hashFileFromContentHash(fileName: String, contentSha256HexUpper: String): String {
        return sha256HexUpper("$fileName|$contentSha256HexUpper".toByteArray(Charsets.UTF_8))
    }
}
