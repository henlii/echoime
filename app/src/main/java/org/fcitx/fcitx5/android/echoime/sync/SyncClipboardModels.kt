/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import kotlinx.serialization.ExperimentalSerializationApi
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNames

@OptIn(ExperimentalSerializationApi::class)
@Serializable
data class SyncClipboardPayload(
    @SerialName("type")
    @JsonNames("Type")
    val type: String = TYPE_TEXT,
    @SerialName("text")
    @JsonNames("Clipboard")
    val text: String = "",
    @SerialName("hash")
    val hash: String = "",
    @SerialName("hasData")
    val hasData: Boolean = false,
    @SerialName("dataName")
    @JsonNames("File")
    val dataName: String = "",
    @SerialName("size")
    val size: Long = 0L,
    @SerialName("html")
    val html: String = ""
) {
    fun isTextType(): Boolean = type.equals(TYPE_TEXT, ignoreCase = true)

    companion object {
        const val TYPE_TEXT = "Text"
        const val TYPE_IMAGE = "Image"
        const val TYPE_FILE = "File"
    }
}

@OptIn(ExperimentalSerializationApi::class)
val SyncClipboardJson: Json = Json {
    ignoreUnknownKeys = true
    encodeDefaults = true
    explicitNulls = false
    coerceInputValues = true
}
