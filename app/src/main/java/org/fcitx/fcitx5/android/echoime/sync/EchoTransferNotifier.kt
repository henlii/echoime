/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.sync

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.ui.main.MainActivity
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import java.util.concurrent.atomic.AtomicInteger

/**
 * 直连建立与接收文件/消息的 Android 系统通知提醒。
 */
object EchoTransferNotifier {

    private const val CHANNEL_ID = "echoime_transfer_alerts"
    private const val CHANNEL_NAME = "文件传输提醒"
    private val seq = AtomicInteger(4200)

    private fun ensureChannel(context: Context): NotificationManager? {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
            ?: return null
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ch = NotificationChannel(
                CHANNEL_ID,
                CHANNEL_NAME,
                NotificationManager.IMPORTANCE_HIGH
            ).apply {
                description = "设备建立直连或收到新文件/消息时提醒"
            }
            nm.createNotificationChannel(ch)
        }
        return nm
    }

    fun notifyConnected(
        context: Context,
        peerName: String,
        transport: String = "direct",
        peerNodeId: String? = null
    ) {
        if (!peerNodeId.isNullOrBlank() && EchoTransferChatStore.activeChatPeerId == peerNodeId) return
        val body = if (transport == "relay" || transport == "webdav") {
            "$peerName 已通过实时中转与本机建立连接，可开始互传"
        } else {
            "$peerName 已与本机建立直连，可开始互传"
        }
        post(
            context = context,
            title = "EchoIME 文件传输已连接",
            body = body,
            peerNodeId = peerNodeId
        )
    }

    fun notifyMessage(context: Context, msg: TransferChatMessage) {
        if (EchoTransferChatStore.activeChatPeerId == msg.peerNodeId) return
        val body = when (msg.kind) {
            "text" -> msg.text.take(80)
            "image" -> "图片：${msg.fileName}"
            else -> "文件：${msg.fileName}"
        }
        post(
            context = context,
            title = "收到来自 ${msg.senderName} 的传输",
            body = body,
            peerNodeId = msg.peerNodeId
        )
    }

    internal fun buildTransferLaunchIntent(context: Context, peerNodeId: String? = null): Intent {
        return Intent(context, MainActivity::class.java).apply {
            action = Intent.ACTION_RUN
            putExtra(MainActivity.EXTRA_SETTINGS_ROUTE, SettingsRoute.EchoTransfer)
            if (!peerNodeId.isNullOrBlank()) {
                putExtra(MainActivity.EXTRA_TRANSFER_PEER_ID, peerNodeId)
            }
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or
                Intent.FLAG_ACTIVITY_SINGLE_TOP or
                Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
    }

    private fun post(context: Context, title: String, body: String, peerNodeId: String? = null) {
        runCatching {
            val nm = ensureChannel(context) ?: return
            val notifId = seq.incrementAndGet()
            val intent = buildTransferLaunchIntent(context, peerNodeId)
            val pi = PendingIntent.getActivity(
                context,
                notifId,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
            val notif = NotificationCompat.Builder(context, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_baseline_keyboard_24)
                .setContentTitle(title)
                .setContentText(body)
                .setPriority(NotificationCompat.PRIORITY_HIGH)
                .setAutoCancel(true)
                .setContentIntent(pi)
                .build()
            nm.notify(notifId, notif)
        }
    }
}
