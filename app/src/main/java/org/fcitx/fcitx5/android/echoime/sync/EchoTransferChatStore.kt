/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.content.Context
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import timber.log.Timber
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList

@Serializable
data class TransferChatMessage(
    val id: String,
    val peerNodeId: String,
    val senderNodeId: String,
    val senderName: String,
    val direction: String, // "out" | "in" | "system"
    val kind: String,      // "text" | "image" | "file" | "system"
    val text: String = "",
    val fileName: String = "",
    val fileSize: Long = 0L,
    val mimeType: String = "",
    val localPath: String = "",
    val remotePath: String = "",
    val transport: String = "direct", // "direct" | "webdav"
    val status: String = "sent",      // "sending" | "sent" | "received" | "failed"
    val timestampMs: Long = System.currentTimeMillis()
)

@Serializable
data class PeerConnectionState(
    val connected: Boolean = false,
    val transport: String = "offline", // "direct" | "webdav" | "offline"
    val activeEndpoint: String = "",
    val lastConnectedMs: Long = 0L
)

@Serializable
private data class PersistedTransferChat(
    val sessions: MutableMap<String, MutableList<TransferChatMessage>> = mutableMapOf(),
    val unread: MutableMap<String, Int> = mutableMapOf(),
    val consumedWebDavIds: MutableSet<String> = mutableSetOf()
)

/**
 * 独立本地文件传输聊天留档（与剪贴板同步完全隔离）。
 */
object EchoTransferChatStore {

    private const val FILE_NAME = "echoime_transfer_chat.json"
    private const val MAX_MESSAGES_PER_PEER = 200

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val lock = Any()
    private var loadedFile: File? = null
    private var data: PersistedTransferChat = PersistedTransferChat()
    private val peerStates = mutableMapOf<String, PeerConnectionState>()
    private val listeners = CopyOnWriteArrayList<() -> Unit>()

    @Volatile
    var activeChatPeerId: String? = null

    fun addListener(listener: () -> Unit) {
        listeners.addIfAbsent(listener)
    }

    fun removeListener(listener: () -> Unit) {
        listeners.remove(listener)
    }

    private fun notifyListeners() {
        for (l in listeners) {
            runCatching { l() }
        }
    }

    fun init(context: Context) {
        initFile(File(context.applicationContext.filesDir, FILE_NAME))
    }

    internal fun initFile(file: File) {
        synchronized(lock) {
            if (loadedFile == file) return
            loadedFile = file
            data = if (file.isFile) {
                runCatching {
                    json.decodeFromString<PersistedTransferChat>(file.readText(Charsets.UTF_8))
                }.getOrElse {
                    Timber.w(it, "Failed to parse transfer chat store")
                    PersistedTransferChat()
                }
            } else {
                PersistedTransferChat()
            }
        }
    }

    private fun saveLocked() {
        val file = loadedFile ?: return
        runCatching {
            file.parentFile?.let { if (!it.exists()) it.mkdirs() }
            val tmp = File(file.parentFile, "${file.name}.tmp")
            tmp.writeText(json.encodeToString(data), Charsets.UTF_8)
            if (!tmp.renameTo(file)) {
                tmp.copyTo(file, overwrite = true)
                tmp.delete()
            }
        }.onFailure {
            Timber.w(it, "Failed to save transfer chat store")
        }
    }

    fun appendMessage(msg: TransferChatMessage, markUnread: Boolean = false): Boolean {
        val inserted = synchronized(lock) {
            val list = data.sessions.getOrPut(msg.peerNodeId) { mutableListOf() }
            if (list.any { it.id == msg.id }) return false
            list.add(msg)
            if (list.size > MAX_MESSAGES_PER_PEER) {
                val drop = list.size - MAX_MESSAGES_PER_PEER
                repeat(drop) { list.removeAt(0) }
            }
            if (markUnread && activeChatPeerId != msg.peerNodeId) {
                data.unread[msg.peerNodeId] = (data.unread[msg.peerNodeId] ?: 0) + 1
            }
            saveLocked()
            true
        }
        if (inserted) notifyListeners()
        return inserted
    }

    fun updateMessageStatus(peerNodeId: String, msgId: String, status: String, transport: String? = null) {
        val changed = synchronized(lock) {
            val list = data.sessions[peerNodeId] ?: return@synchronized false
            val idx = list.indexOfFirst { it.id == msgId }
            if (idx < 0) return@synchronized false
            val old = list[idx]
            list[idx] = old.copy(status = status, transport = transport ?: old.transport)
            saveLocked()
            true
        }
        if (changed) notifyListeners()
    }

    fun messagesFor(peerNodeId: String): List<TransferChatMessage> = synchronized(lock) {
        data.sessions[peerNodeId]?.toList().orEmpty()
    }

    fun lastMessageFor(peerNodeId: String): TransferChatMessage? = synchronized(lock) {
        data.sessions[peerNodeId]?.lastOrNull()
    }

    fun unreadCount(peerNodeId: String): Int = synchronized(lock) {
        data.unread[peerNodeId] ?: 0
    }

    fun markRead(peerNodeId: String) {
        val changed = synchronized(lock) {
            if (data.unread.remove(peerNodeId) != null) {
                saveLocked()
                true
            } else {
                false
            }
        }
        if (changed) notifyListeners()
    }

    fun deleteMessage(peerNodeId: String, msgId: String): Boolean {
        val removed = synchronized(lock) {
            val list = data.sessions[peerNodeId] ?: return@synchronized false
            val ok = list.removeAll { it.id == msgId }
            if (ok) saveLocked()
            ok
        }
        if (removed) notifyListeners()
        return removed
    }

    fun clearSession(peerNodeId: String) {
        synchronized(lock) {
            data.sessions.remove(peerNodeId)
            data.unread.remove(peerNodeId)
            saveLocked()
        }
        notifyListeners()
    }

    fun isWebDavConsumed(msgId: String): Boolean = synchronized(lock) {
        data.consumedWebDavIds.contains(msgId)
    }

    fun markWebDavConsumed(msgId: String) {
        synchronized(lock) {
            if (data.consumedWebDavIds.add(msgId)) {
                if (data.consumedWebDavIds.size > 2000) {
                    val keep = data.consumedWebDavIds.toList().takeLast(1000).toMutableSet()
                    data.consumedWebDavIds.clear()
                    data.consumedWebDavIds.addAll(keep)
                }
                saveLocked()
            }
        }
    }

    fun setPeerState(peerNodeId: String, state: PeerConnectionState) {
        synchronized(lock) {
            peerStates[peerNodeId] = state
        }
        notifyListeners()
    }

    fun getPeerState(peerNodeId: String): PeerConnectionState = synchronized(lock) {
        peerStates[peerNodeId] ?: PeerConnectionState()
    }

    fun allKnownPeerIds(): Set<String> = synchronized(lock) {
        peerStates.keys.toSet()
    }
}
