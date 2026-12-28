/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.ClipData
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
import org.fcitx.fcitx5.android.data.clipboard.ClipboardManager
import org.fcitx.fcitx5.android.echoime.sync.EchoFileTransferEngine
import org.fcitx.fcitx5.android.echoime.sync.EchoSyncEndpoints
import org.fcitx.fcitx5.android.echoime.sync.EchoTransferChatStore
import org.fcitx.fcitx5.android.echoime.sync.EchoTransferHubClient
import org.fcitx.fcitx5.android.echoime.sync.SyncClipboardCoordinator
import org.fcitx.fcitx5.android.echoime.sync.SyncClipboardHash
import org.fcitx.fcitx5.android.echoime.sync.SyncNetworkNode
import org.fcitx.fcitx5.android.echoime.sync.TransferTarget
import org.fcitx.fcitx5.android.utils.clipboardManager
import splitties.dimensions.dp

/**
 * 系统「通过 EchoIME 分享」轻量弹窗入口：
 * - 接收外部应用的 ACTION_SEND / ACTION_SEND_MULTIPLE，严格校验 content:// 且拦截自身私有 Provider；
 * - 文本与单图/单文件支持一键「同步到剪贴板」或「发送到指定设备」；多文件直接选择目标设备发送。
 */
class ShareTransferActivity : ComponentActivity() {

    private sealed interface ShareTargetItem {
        data class Clipboard(val title: String, val subtitle: String) : ShareTargetItem
        data class Device(val node: SyncNetworkNode) : ShareTargetItem
        data class StatusHint(val title: String, val subtitle: String) : ShareTargetItem
    }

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
                    dp(280)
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
        val rawUris = runCatching { extractSharedUris(incoming) }
            .getOrDefault(emptyList())
        val uris = rawUris.filter { EchoFileTransferEngine.isSafeExternalShareUri(this, it) }
        // 若分享携带了被安全策略拦截的 URI（如 file:// 或自身私有 FileProvider），立即拒绝，禁止回退读取文本
        if (rawUris.isNotEmpty() && uris.isEmpty()) {
            Toast.makeText(applicationContext, R.string.echo_transfer_nothing_to_send, Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        val sharedText = if (action == Intent.ACTION_SEND && rawUris.isEmpty()) {
            val fromExtra = runCatching {
                incoming.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
            }.getOrNull()?.takeIf { it.isNotEmpty() }
            fromExtra ?: runCatching {
                incoming.clipData
                    ?.takeIf { it.itemCount > 0 }
                    ?.getItemAt(0)
                    ?.takeIf { it.uri == null }
                    ?.text
                    ?.toString()
            }.getOrNull()?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

        if (uris.isEmpty() && sharedText == null) {
            Toast.makeText(applicationContext, R.string.echo_transfer_nothing_to_send, Toast.LENGTH_SHORT).show()
            finish()
            return
        }

        loadAndShowSharePicker(uris, sharedText)
    }

    private fun buildClipboardOption(uris: List<Uri>, sharedText: String?): ShareTargetItem.Clipboard? {
        val scConfigured = EchoSyncEndpoints.resolveClipboardConfig().isConfigured()
        return when {
            sharedText != null -> ShareTargetItem.Clipboard(
                title = if (scConfigured) "同步到剪贴板" else "复制到本机剪贴板",
                subtitle = if (scConfigured) {
                    "写入本机剪贴板并同步到其他设备"
                } else {
                    "仅写入本机剪贴板（未配置云同步服务端）"
                }
            )
            uris.size == 1 && scConfigured -> ShareTargetItem.Clipboard(
                title = "同步到剪贴板",
                subtitle = "推送到云端剪贴板，其他设备可直接粘贴（≤ 10 MB）"
            )
            else -> null
        }
    }

    private fun loadAndShowSharePicker(uris: List<Uri>, sharedText: String?) {
        val clipboardOption = buildClipboardOption(uris, sharedText)
        val hubConfigured = EchoFileTransferEngine.isTransferHubConfigured()

        if (clipboardOption == null && !hubConfigured) {
            Toast.makeText(
                applicationContext,
                "请先在 EchoIME 云同步设置中配置同步服务端",
                Toast.LENGTH_LONG
            ).show()
            finish()
            return
        }

        pickerTitle.text = when {
            uris.size > 1 -> "发送到设备（${uris.size} 个文件）"
            uris.size == 1 && clipboardOption == null -> "发送到设备（1 个文件）"
            uris.size == 1 -> "选择分享方式（1 个文件）"
            else -> "选择分享方式（文本）"
        }

        val items = mutableListOf<ShareTargetItem>()
        if (clipboardOption != null) {
            items.add(clipboardOption)
        }
        if (hubConfigured) {
            items.add(
                ShareTargetItem.StatusHint(
                    title = getString(R.string.echo_transfer_discovering_nodes),
                    subtitle = "正在查找可发送的在线设备…"
                )
            )
        }

        val adapter = object : ArrayAdapter<ShareTargetItem>(
            this@ShareTransferActivity,
            android.R.layout.simple_list_item_2,
            android.R.id.text1,
            items
        ) {
            override fun areAllItemsEnabled(): Boolean = false

            override fun isEnabled(position: Int): Boolean {
                return getItem(position) !is ShareTargetItem.StatusHint
            }

            override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                val v = super.getView(position, convertView, parent)
                val item = items[position]
                v.setPadding(dp(8), dp(10), dp(8), dp(10))
                val titleView = v.findViewById<TextView>(android.R.id.text1)
                val subView = v.findViewById<TextView>(android.R.id.text2)
                when (item) {
                    is ShareTargetItem.Clipboard -> {
                        titleView.text = item.title
                        titleView.textSize = 15f
                        titleView.setTypeface(null, Typeface.BOLD)
                        titleView.setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_brand))
                        subView.text = item.subtitle
                        subView.textSize = 12.5f
                        subView.setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_secondary))
                    }
                    is ShareTargetItem.Device -> {
                        val node = item.node
                        val onlineTag = if (EchoFileTransferEngine.isNodeOnline(node)) "在线" else "离线"
                        val title = node.displayName.ifBlank { node.nodeId }
                        titleView.text = "$title · $onlineTag"
                        titleView.textSize = 15f
                        titleView.setTypeface(null, Typeface.BOLD)
                        titleView.setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_primary))
                        subView.text = node.formatSubtitle()
                        subView.textSize = 12.5f
                        subView.setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_secondary))
                    }
                    is ShareTargetItem.StatusHint -> {
                        titleView.text = item.title
                        titleView.textSize = 14f
                        titleView.setTypeface(null, Typeface.NORMAL)
                        titleView.setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_secondary))
                        subView.text = item.subtitle
                        subView.textSize = 12f
                        subView.setTextColor(ContextCompat.getColor(this@ShareTransferActivity, R.color.echo_text_secondary))
                    }
                }
                return v
            }
        }
        nodeListView.adapter = adapter
        nodeListView.setOnItemClickListener { _, _, position, _ ->
            if (transferStarted) return@setOnItemClickListener
            when (val chosen = items.getOrNull(position) ?: return@setOnItemClickListener) {
                is ShareTargetItem.Clipboard -> {
                    if (uris.size == 1) {
                        executeShareFileToClipboard(uris)
                    } else if (sharedText != null) {
                        executeShareTextToClipboard(sharedText)
                    }
                }
                is ShareTargetItem.Device -> {
                    if (uris.isNotEmpty()) {
                        executeSendFilesToPeer(uris, chosen.node)
                    } else if (sharedText != null) {
                        executeSendTextToPeer(sharedText, chosen.node)
                    }
                }
                is ShareTargetItem.StatusHint -> {}
            }
        }

        if (clipboardOption != null) {
            progressContainer.visibility = View.GONE
            pickerContainer.visibility = View.VISIBLE
            setFinishOnTouchOutside(true)
        } else {
            showProgress(getString(R.string.echo_transfer_discovering_nodes))
        }

        if (!hubConfigured) return

        lifecycleScope.launch {
            val nodesResult = EchoFileTransferEngine.discoverNodes(forceAnnounce = false)
            if (isFinishing || isDestroyed) return@launch
            val nodes = nodesResult.getOrElse { err ->
                if (clipboardOption == null) {
                    Toast.makeText(
                        applicationContext,
                        getString(R.string.echo_transfer_failed, err.message ?: err.javaClass.simpleName),
                        Toast.LENGTH_LONG
                    ).show()
                    finish()
                } else {
                    items.removeAll { it is ShareTargetItem.StatusHint || it is ShareTargetItem.Device }
                    items.add(
                        ShareTargetItem.StatusHint(
                            title = "未发现其他设备",
                            subtitle = err.message ?: "请检查云同步连接，仍可直接点击上方「${clipboardOption.title}」"
                        )
                    )
                    adapter.notifyDataSetChanged()
                }
                return@launch
            }
            if (nodes.isEmpty()) {
                if (clipboardOption == null) {
                    Toast.makeText(
                        applicationContext,
                        "当前没有其他在线设备，请确认对端已运行 EchoIME 并连接同一同步服务端",
                        Toast.LENGTH_LONG
                    ).show()
                    finish()
                } else {
                    items.removeAll { it is ShareTargetItem.StatusHint || it is ShareTargetItem.Device }
                    items.add(
                        ShareTargetItem.StatusHint(
                            title = "暂无其他在线设备",
                            subtitle = "可直接点击上方「${clipboardOption.title}」"
                        )
                    )
                    adapter.notifyDataSetChanged()
                }
                return@launch
            }

            items.removeAll { it is ShareTargetItem.StatusHint || it is ShareTargetItem.Device }
            nodes.forEach { items.add(ShareTargetItem.Device(it)) }
            adapter.notifyDataSetChanged()
            if (!transferStarted) {
                progressContainer.visibility = View.GONE
                pickerContainer.visibility = View.VISIBLE
                setFinishOnTouchOutside(true)
            }
        }
    }

    private fun executeShareTextToClipboard(text: String) {
        transferStarted = true
        setFinishOnTouchOutside(false)
        val scConfigured = EchoSyncEndpoints.resolveClipboardConfig().isConfigured()
        showProgress(if (scConfigured) "正在同步到剪贴板…" else "正在写入本机剪贴板…")
        val appCtx = applicationContext
        lifecycleScope.launch {
            val pushResult = if (scConfigured) {
                EchoFileTransferEngine.sendPlainText(text)
            } else {
                null
            }
            // 写入本机剪贴板前登记短窗口防重推，避免失败或超 1 MB 截断后触发后台重复推送/覆盖远端全文
            SyncClipboardCoordinator.suppressLocalAutoPushOnce(text)
            var writtenText = text
            val localOk = withContext(Dispatchers.Main) {
                val fullTry = runCatching {
                    appCtx.clipboardManager.setPrimaryClip(ClipData.newPlainText("EchoIME Share", text))
                }
                if (fullTry.isSuccess) return@withContext true
                val clipped = SyncClipboardHash.truncateUtf16Chars(
                    text,
                    SyncClipboardCoordinator.ANDROID_CLIPBOARD_SAFE_UTF16_CHARS
                )
                if (clipped.length < text.length) {
                    SyncClipboardCoordinator.suppressLocalAutoPushOnce(clipped)
                    val clippedTry = runCatching {
                        appCtx.clipboardManager.setPrimaryClip(ClipData.newPlainText("EchoIME Share", clipped))
                    }
                    if (clippedTry.isSuccess) {
                        writtenText = clipped
                        return@withContext true
                    }
                }
                false
            }
            if (localOk) {
                ClipboardManager.recordSyncedText(writtenText)
            }
            when {
                pushResult == null -> {
                    Toast.makeText(
                        appCtx,
                        if (localOk) "已复制到本机剪贴板" else "写入本机剪贴板失败",
                        Toast.LENGTH_SHORT
                    ).show()
                    if (!isFinishing) finish()
                }
                pushResult.isSuccess -> {
                    Toast.makeText(
                        appCtx,
                        if (localOk) "已同步到剪贴板" else "已同步到云端剪贴板（本机写入失败）",
                        Toast.LENGTH_SHORT
                    ).show()
                    if (!isFinishing) finish()
                }
                else -> {
                    val err = pushResult.exceptionOrNull()
                    val reason = err?.message ?: err?.javaClass?.simpleName ?: "未知错误"
                    val msg = if (localOk) {
                        "已写入本机剪贴板，云端同步失败：$reason"
                    } else {
                        "同步到剪贴板失败：$reason"
                    }
                    Toast.makeText(appCtx, msg, Toast.LENGTH_LONG).show()
                    if (!isFinishing) finish()
                }
            }
        }
    }

    private fun executeShareFileToClipboard(uris: List<Uri>) {
        transferStarted = true
        setFinishOnTouchOutside(false)
        showProgress("正在同步到剪贴板…")
        val appCtx = applicationContext
        lifecycleScope.launch {
            val result = EchoFileTransferEngine.sendUrisToTarget(
                context = this@ShareTransferActivity,
                uris = uris,
                target = TransferTarget.SyncClipboard
            )
            result.onSuccess { res ->
                val name = res.uploadedNames.firstOrNull().orEmpty()
                Toast.makeText(
                    appCtx,
                    if (name.isNotEmpty()) "已同步到剪贴板：$name" else "已同步到剪贴板",
                    Toast.LENGTH_SHORT
                ).show()
                if (!isFinishing) finish()
            }.onFailure { err ->
                Toast.makeText(
                    appCtx,
                    err.message ?: err.javaClass.simpleName,
                    Toast.LENGTH_LONG
                ).show()
                if (!isFinishing && !isDestroyed) {
                    transferStarted = false
                    progressContainer.visibility = View.GONE
                    pickerContainer.visibility = View.VISIBLE
                    setFinishOnTouchOutside(true)
                }
            }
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
