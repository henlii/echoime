/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import kotlinx.serialization.Serializable

/**
 * 接入同一同步网络（WebDAV）的设备节点描述：
 * 既包含主动上报至 echoime-transfer/_nodes/<nodeId>.json 的 EchoIME/伴侣节点，
 * 也包含从既有 Rime 同步根目录自动发现的他机设备节点。
 */
@Serializable
data class SyncNetworkNode(
    val nodeId: String,
    val displayName: String,
    val platform: String = "unknown",
    val app: String = "EchoIME",
    val lastSeenMs: Long = 0L,
    val discoveredFromRime: Boolean = false,
    val directEndpoints: List<String> = emptyList(),
    val directToken: String = "",
    val protocolVersion: Int = 1
) {
    fun formatSubtitle(nowMs: Long = System.currentTimeMillis()): String {
        val source = when {
            discoveredFromRime -> "同步网络设备"
            platform.equals("android", ignoreCase = true) -> "Android · $app"
            platform.equals("windows", ignoreCase = true) -> "Windows · $app"
            platform.equals("linux", ignoreCase = true) -> "Linux · $app"
            platform.equals("macos", ignoreCase = true) -> "macOS · $app"
            else -> app
        }
        val activity = formatActivity(lastSeenMs, nowMs)
        return if (displayName == nodeId) {
            "$source · $activity"
        } else {
            "$nodeId · $source · $activity"
        }
    }

    companion object {
        private const val ONLINE_WINDOW_MS = 10 * 60 * 1000L

        internal fun formatActivity(lastSeenMs: Long, nowMs: Long): String {
            if (lastSeenMs <= 0L) return "已知节点"
            val diff = (nowMs - lastSeenMs).coerceAtLeast(0L)
            return when {
                diff <= ONLINE_WINDOW_MS -> "近期在线"
                diff < 60 * 60 * 1000L -> "${diff / (60 * 1000L)} 分钟前活跃"
                diff < 24 * 60 * 60 * 1000L -> "${diff / (60 * 60 * 1000L)} 小时前活跃"
                else -> "${diff / (24 * 60 * 60 * 1000L)} 天前活跃"
            }
        }
    }
}

sealed interface TransferTarget {
    data object SyncClipboard : TransferTarget
    data class DeviceNode(val node: SyncNetworkNode) : TransferTarget
    data object SharedFolder : TransferTarget

    fun displayLabel(): String = when (this) {
        is SyncClipboard -> "SyncClipboard（剪贴板直达）"
        is DeviceNode -> node.displayName
        is SharedFolder -> "公共中转目录（所有设备）"
    }
}

enum class TransferBucket {
    INBOX,
    SHARED
}

data class RemoteTransferFile(
    val entry: WebDavEntry,
    val bucket: TransferBucket,
    val relativeDir: String
) {
    val remotePath: String get() = "$relativeDir/${entry.name}"
}

sealed interface SendPreparation {
    data object AutoSyncClipboard : SendPreparation
    data class RequireNodePicker(
        val fileCount: Int,
        val knownTotalBytes: Long,
        val hasUnknownSize: Boolean
    ) : SendPreparation
}
