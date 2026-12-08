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
