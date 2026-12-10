/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Intent
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.net.Uri
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.echoime.sync.EchoFileTransferEngine
import org.fcitx.fcitx5.android.echoime.sync.EchoTransferChatStore
import org.fcitx.fcitx5.android.echoime.sync.EchoTransferHubClient
import org.fcitx.fcitx5.android.echoime.sync.SyncNetworkNode
import splitties.dimensions.dp

/**
 * 系统「分享到 EchoIME 传文件」轻量弹窗入口：
 * - 接收外部应用的 ACTION_SEND / ACTION_SEND_MULTIPLE，严格校验 content:// 且拦截自身私有 Provider；
 * - 弹窗列出同步网络内的目标设备，选择设备后优先局域网直连，不可达时自动回退 WebDAV 会话中转。
 */
class ShareTransferActivity : ComponentActivity() {

    private lateinit var progressContainer: LinearLayout
    private lateinit var statusText: TextView
    private lateinit var pickerContainer: LinearLayout
    private lateinit var pickerTitle: TextView
    private lateinit var nodeListView: ListView
    private var transferStarted: Boolean = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        EchoTransferChatStore.init(applicationContext)
        EchoTransferHubClient.ensureStarted(applicationContext)
        setFinishOnTouchOutside(false)
        setTitle(R.string.echo_share_transfer_label)

        window?.setBackgroundDrawableResource(R.drawable.bg_echo_dialog)
        val root = FrameLayout(this)
        val padding = dp(20)

        progressContainer = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(padding, padding, padding, padding)
            addView(ProgressBar(this@ShareTransferActivity))
            statusText = TextView(this@ShareTransferActivity).apply {
                text = getString(R.string.echo_transfer_preparing)
                textSize = 15f
                setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_primary))
                setPadding(dp(16), 0, 0, 0)
            }
            addView(statusText)
        }

        pickerContainer = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            setPadding(dp(18), dp(18), dp(18), dp(12))

            pickerTitle = TextView(this@ShareTransferActivity).apply {
                textSize = 17f
                setTypeface(null, Typeface.BOLD)
                setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_primary))
                setPadding(dp(4), 0, dp(4), dp(10))
            }
            addView(
                pickerTitle,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                )
            )

            nodeListView = ListView(this@ShareTransferActivity).apply {
                divider = ColorDrawable(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_divider))
                dividerHeight = dp(1)
            }
            addView(
                nodeListView,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    dp(260)
                )
            )

            val cancelBtn = Button(this@ShareTransferActivity).apply {
                setText(android.R.string.cancel)
                isAllCaps = false
                setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_brand))
                setTypeface(null, Typeface.BOLD)
                background = null
                setOnClickListener { finish() }
            }
            addView(
                cancelBtn,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply {
                    gravity = Gravity.END
                    topMargin = dp(8)
                }
            )
        }

        root.addView(
            progressContainer,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        )
        root.addView(
            pickerContainer,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT
            )
        )
        setContentView(root)
        window?.setLayout(
            (resources.displayMetrics.widthPixels * 0.90).toInt(),
            ViewGroup.LayoutParams.WRAP_CONTENT
        )

        if (savedInstanceState != null) {
            finish()
            return
        }
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (transferStarted) {
                    Toast.makeText(
                        applicationContext,
                        R.string.echo_transfer_busy,
                        Toast.LENGTH_SHORT
                    ).show()
                } else {
                    finish()
                }
            }
        })
        handleIncomingShare(intent)
    }

    private fun handleIncomingShare(incoming: Intent?) {
        val action = incoming?.action
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) {
            finish()
            return
        }
        val uris = runCatching { extractSharedUris(incoming) }
            .getOrDefault(emptyList())
            .filter { EchoFileTransferEngine.isSafeExternalShareUri(this, it) }
        val sharedText = if (action == Intent.ACTION_SEND && uris.isEmpty()) {
            val fromExtra = runCatching {
                incoming.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
            }.getOrNull()?.takeIf { it.isNotEmpty() }
            fromExtra ?: runCatching {
                incoming.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString()
            }.getOrNull()?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

        if (uris.isEmpty() && sharedText == null) {
            Toast.makeText(applicationContext, R.string.echo_transfer_nothing_to_send, Toast.LENGTH_SHORT).show()
            finish()
            return
        }

        loadAndShowDevicePicker(uris, sharedText)
    }

    private fun loadAndShowDevicePicker(uris: List<Uri>, sharedText: String?) {
        if (!EchoFileTransferEngine.isTransferHubConfigured()) {
            Toast.makeText(
                applicationContext,
                "请先在 EchoIME 云同步设置中配置同步服务端",
                Toast.LENGTH_LONG
            ).show()
            finish()
            return
        }

        showProgress(getString(R.string.echo_transfer_discovering_nodes))
        lifecycleScope.launch {
            val nodesResult = EchoFileTransferEngine.discoverNodes(forceAnnounce = false)
            if (isFinishing || isDestroyed) return@launch
            val nodes = nodesResult.getOrElse { err ->
                Toast.makeText(
                    applicationContext,
                    getString(R.string.echo_transfer_failed, err.message ?: err.javaClass.simpleName),
                    Toast.LENGTH_LONG
                ).show()
                finish()
                return@launch
            }
            if (nodes.isEmpty()) {
                Toast.makeText(
                    applicationContext,
                    "当前没有其他在线设备，请确认对端已运行 EchoIME 并连接同一同步服务端",
                    Toast.LENGTH_LONG
                ).show()
                finish()
                return@launch
            }

            pickerTitle.text = if (uris.isNotEmpty()) {
                "选择目标设备（${uris.size} 个文件）"
            } else {
                "选择目标设备（发送文本）"
            }

            val adapter = object : ArrayAdapter<SyncNetworkNode>(
                this@ShareTransferActivity,
                android.R.layout.simple_list_item_2,
                android.R.id.text1,
                nodes
            ) {
                override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                    val v = super.getView(position, convertView, parent)
                    val node = nodes[position]
                    val onlineTag = if (EchoFileTransferEngine.isNodeOnline(node)) "在线" else "离线"
                    val title = node.displayName.ifBlank { node.nodeId }
                    v.setPadding(dp(8), dp(10), dp(8), dp(10))
                    v.findViewById<TextView>(android.R.id.text1).apply {
                        text = "$title · $onlineTag"
                        textSize = 15f
                        setTypeface(null, Typeface.BOLD)
                        setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_primary))
                    }
                    v.findViewById<TextView>(android.R.id.text2).apply {
                        text = node.formatSubtitle()
                        textSize = 12.5f
                        setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_secondary))
                    }
                    return v
                }
            }
            nodeListView.adapter = adapter
            nodeListView.setOnItemClickListener { _, _, position, _ ->
                if (transferStarted) return@setOnItemClickListener
                val chosen = nodes.getOrNull(position) ?: return@setOnItemClickListener
                if (uris.isNotEmpty()) {
                    executeSendFilesToPeer(uris, chosen)
                } else if (sharedText != null) {
                    executeSendTextToPeer(sharedText, chosen)
                }
            }
            progressContainer.visibility = View.GONE
            pickerContainer.visibility = View.VISIBLE
            setFinishOnTouchOutside(true)
        }
    }

    private fun executeSendTextToPeer(text: String, peer: SyncNetworkNode) {
        transferStarted = true
        setFinishOnTouchOutside(false)
        val peerTitle = peer.displayName.ifBlank { peer.nodeId }
        showProgress("正在与 $peerTitle 建立连接…")
        val appCtx = applicationContext
        lifecycleScope.launch {
            val conn = EchoFileTransferEngine.connectToPeer(appCtx, peer)
            if (!conn.connected) {
                Toast.makeText(
                    appCtx,
                    "$peerTitle 当前未在线，无法建立连接",
                    Toast.LENGTH_LONG
                ).show()
                if (!isFinishing && !isDestroyed) {
                    transferStarted = false
                    progressContainer.visibility = View.GONE
                    pickerContainer.visibility = View.VISIBLE
                    setFinishOnTouchOutside(true)
                }
                return@launch
            }
            showProgress("正在发送到 $peerTitle…")
            val result = EchoFileTransferEngine.sendTextToPeer(appCtx, peer, text)
            result.onSuccess { channel ->
                val via = if (channel == "direct") "局域网直连" else "实时中转"
                Toast.makeText(
                    appCtx,
                    "已发送文本到 $peerTitle（$via）",
                    Toast.LENGTH_SHORT
                ).show()
            }.onFailure { err ->
                Toast.makeText(
                    appCtx,
                    getString(R.string.echo_transfer_failed, err.message ?: err.javaClass.simpleName),
                    Toast.LENGTH_LONG
                ).show()
            }
            if (!isFinishing) finish()
        }
    }

    private fun executeSendFilesToPeer(uris: List<Uri>, peer: SyncNetworkNode) {
        transferStarted = true
        setFinishOnTouchOutside(false)
        val peerTitle = peer.displayName.ifBlank { peer.nodeId }
        showProgress("正在与 $peerTitle 建立连接…")
        val appCtx = applicationContext
        lifecycleScope.launch {
            val conn = EchoFileTransferEngine.connectToPeer(appCtx, peer)
            if (!conn.connected) {
                Toast.makeText(
                    appCtx,
                    "$peerTitle 当前未在线，无法建立连接",
                    Toast.LENGTH_LONG
                ).show()
                if (!isFinishing && !isDestroyed) {
                    transferStarted = false
                    progressContainer.visibility = View.GONE
                    pickerContainer.visibility = View.VISIBLE
                    setFinishOnTouchOutside(true)
                }
                return@launch
            }
            showProgress(getString(R.string.echo_transfer_uploading_to, uris.size, peerTitle))
            val result = EchoFileTransferEngine.sendUrisToPeerChat(this@ShareTransferActivity, peer, uris)
            result.onSuccess { sentCount ->
                Toast.makeText(
                    appCtx,
                    "已发送 $sentCount 个文件到 $peerTitle",
                    Toast.LENGTH_LONG
                ).show()
            }.onFailure { err ->
                Toast.makeText(
                    appCtx,
                    getString(R.string.echo_transfer_failed, err.message ?: err.javaClass.simpleName),
                    Toast.LENGTH_LONG
                ).show()
            }
            if (!isFinishing) finish()
        }
    }

    private fun showProgress(message: String) {
        pickerContainer.visibility = View.GONE
        progressContainer.visibility = View.VISIBLE
        statusText.text = message
    }

    private fun extractSharedUris(incoming: Intent?): List<Uri> {
        if (incoming == null) return emptyList()
        val result = linkedSetOf<Uri>()
        when (incoming.action) {
            Intent.ACTION_SEND -> {
                IntentCompat.getParcelableExtra(incoming, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.let { result.add(it) }
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                IntentCompat.getParcelableArrayListExtra(incoming, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.forEach { result.add(it) }
            }
        }
        val clip = incoming.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { result.add(it) }
            }
        }
        return result.toList()
    }
}
