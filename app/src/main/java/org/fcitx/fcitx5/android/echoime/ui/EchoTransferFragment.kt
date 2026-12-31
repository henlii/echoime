/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Bundle
import android.text.TextUtils
import android.util.LruCache
import android.view.Gravity
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.fragment.app.Fragment
import androidx.fragment.app.activityViewModels
import androidx.lifecycle.lifecycleScope
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.echoime.sync.EchoFileTransferEngine
import org.fcitx.fcitx5.android.echoime.sync.EchoTransferChatStore
import org.fcitx.fcitx5.android.echoime.sync.EchoTransferHubClient
import org.fcitx.fcitx5.android.echoime.sync.PeerConnectionState
import org.fcitx.fcitx5.android.echoime.sync.SyncNetworkNode
import org.fcitx.fcitx5.android.echoime.sync.TransferChatMessage
import org.fcitx.fcitx5.android.ui.main.MainViewModel
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import org.fcitx.fcitx5.android.utils.toast
import splitties.dimensions.dp
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * EchoIME 微信风格直连文件传输助手（Android 端）：
 * - 设备列表视图：展示同步网络内的在线/已知设备、直连状态与未读角标，点击目标设备立即建立直连；
 * - 1 对 1 微信聊天视图：右侧微信绿气泡、左侧白气泡、图片内联缩略图、文件卡片与底部文字/图片/文件发送栏；
 * - 彻底移除旧「收件箱」表单，与剪贴板同步完全独立。
 */
class EchoTransferFragment : Fragment() {

    private val mainViewModel: MainViewModel by activityViewModels()

    private var discoveredNodes: List<SyncNetworkNode> = emptyList()
    private var selectedPeer: SyncNetworkNode? = null

    private lateinit var rootContainer: LinearLayout
    private lateinit var deviceListPane: LinearLayout
    private lateinit var chatPane: LinearLayout

    private lateinit var selfNameView: TextView
    private lateinit var deviceListView: RecyclerView
    private lateinit var emptyDevicesView: TextView

    private lateinit var chatPeerTitle: TextView
    private lateinit var chatStatusBadge: TextView
    private lateinit var chatRecyclerView: RecyclerView
    private lateinit var connectBanner: LinearLayout
    private lateinit var imgSendBtn: TextView
    private lateinit var fileSendBtn: TextView
    private lateinit var textSendBtn: TextView
    private lateinit var chatInputEdit: EditText

    private val thumbCache = object : LruCache<String, Bitmap>(8 * 1024) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            (value.byteCount / 1024).coerceAtLeast(1)
    }

    private val timeFmt = SimpleDateFormat("HH:mm", Locale.getDefault())
    private val deviceAdapter = DeviceListAdapter()
    private val chatAdapter = ChatMessageAdapter()

    private val storeListener: () -> Unit = {
        if (isAdded && view != null) {
            activity?.runOnUiThread {
                if (isAdded && view != null) {
                    refreshUiFromStore()
                }
            }
        }
    }

    private val nodesListener: () -> Unit = {
        if (isAdded && view != null) {
            activity?.runOnUiThread {
                if (isAdded && view != null) {
                    discoveredNodes = EchoFileTransferEngine.getCachedOnlineNodes()
                    selectedPeer?.let { cur ->
                        discoveredNodes.firstOrNull { it.nodeId.equals(cur.nodeId, ignoreCase = true) }?.let { updated ->
                            selectedPeer = updated
                        }
                    }
                    refreshUiFromStore()
                }
            }
        }
    }

    private val pickImagesLauncher =
        registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            if (uris.isNullOrEmpty()) return@registerForActivityResult
            sendUrisToActivePeer(uris)
        }

    private val pickFilesLauncher =
        registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            if (uris.isNullOrEmpty()) return@registerForActivityResult
            sendUrisToActivePeer(uris)
        }

    override fun onCreateView(
        inflater: LayoutInflater,
        container: ViewGroup?,
        savedInstanceState: Bundle?
    ): View {
        val ctx = requireContext()
        val isDark = (resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK) ==
            android.content.res.Configuration.UI_MODE_NIGHT_YES
        val bgColor = if (isDark) Color.parseColor("#181A1F") else Color.parseColor("#F5F5F5")
        val cardColor = if (isDark) Color.parseColor("#22252D") else Color.WHITE
        val textPrimary = if (isDark) Color.parseColor("#F3F4F6") else Color.parseColor("#111827")
        val textSecondary = if (isDark) Color.parseColor("#9CA3AF") else Color.parseColor("#6B7280")
        val dividerColor = if (isDark) Color.parseColor("#2E3340") else Color.parseColor("#E5E7EB")

        rootContainer = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(bgColor)
            layoutParams = ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        // ==================== 1. 设备列表视图 ====================
        deviceListPane = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        val devHeader = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(cardColor)
            setPadding(dp(16), dp(12), dp(12), dp(12))
            selfNameView = TextView(ctx).apply {
                textSize = 14f
                setTextColor(textPrimary)
                setTypeface(null, Typeface.BOLD)
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
                setOnClickListener { showRenameDialog() }
            }
            addView(selfNameView)

            val refreshBtn = TextView(ctx).apply {
                text = "刷新设备"
                textSize = 13f
                setTextColor(Color.parseColor("#07C160"))
                setTypeface(null, Typeface.BOLD)
                setPadding(dp(12), dp(6), dp(12), dp(6))
                setOnClickListener { refreshNodesAndPoll(forceAnnounce = true) }
            }
            addView(refreshBtn)
        }
        deviceListPane.addView(devHeader)
        deviceListPane.addView(View(ctx).apply {
            setBackgroundColor(dividerColor)
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 1)
        })

        emptyDevicesView = TextView(ctx).apply {
            text = "暂未发现其他在线设备\n在电脑或其他手机运行 EchoIME 并连接同一同步服务端即可自动上线"
            textSize = 13.5f
            gravity = Gravity.CENTER
            setTextColor(textSecondary)
            setPadding(dp(24), dp(48), dp(24), dp(24))
            setOnClickListener {
                if (!EchoFileTransferEngine.isTransferHubConfigured()) {
                    navigateWithAnim(SettingsRoute.EchoSync)
                } else {
                    refreshNodesAndPoll(forceAnnounce = true)
                }
            }
        }
        deviceListPane.addView(emptyDevicesView)

        deviceListView = RecyclerView(ctx).apply {
            layoutManager = LinearLayoutManager(ctx)
            adapter = deviceAdapter
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        }
        deviceListPane.addView(deviceListView)
        rootContainer.addView(deviceListPane)

        // ==================== 2. 1 对 1 微信聊天视图 ====================
        chatPane = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            visibility = View.GONE
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            )
        }

        val chatHeader = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(cardColor)
            setPadding(dp(8), dp(10), dp(10), dp(10))

            val backBtn = TextView(ctx).apply {
                text = "← 设备"
                textSize = 13.5f
                setTextColor(Color.parseColor("#2563EB"))
                setPadding(dp(8), dp(6), dp(10), dp(6))
                setOnClickListener { showDeviceListView() }
            }
            addView(backBtn)

            val titleCol = LinearLayout(ctx).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
                chatPeerTitle = TextView(ctx).apply {
                    textSize = 15f
                    setTypeface(null, Typeface.BOLD)
                    setTextColor(textPrimary)
                    maxLines = 1
                    ellipsize = TextUtils.TruncateAt.END
                }
                addView(chatPeerTitle)
                chatStatusBadge = TextView(ctx).apply {
                    textSize = 11.5f
                    setTextColor(textSecondary)
                }
                addView(chatStatusBadge)
            }
            addView(titleCol)

            val reconnectBtn = TextView(ctx).apply {
                text = "重连"
                textSize = 12.5f
                setTextColor(Color.parseColor("#07C160"))
                setPadding(dp(10), dp(6), dp(10), dp(6))
                setOnClickListener {
                    selectedPeer?.let { peer -> connectPeer(peer) }
                }
            }
            addView(reconnectBtn)

            val clearBtn = TextView(ctx).apply {
                text = "清空"
                textSize = 12.5f
                setTextColor(textSecondary)
                setPadding(dp(8), dp(6), dp(8), dp(6))
                setOnClickListener {
                    val peer = selectedPeer ?: return@setOnClickListener
                    AlertDialog.Builder(ctx)
                        .setTitle("清空当前会话")
                        .setMessage("仅清除本机留档记录，不删除已保存到相册/下载的文件。")
                        .setPositiveButton(android.R.string.ok) { _, _ ->
                            EchoTransferChatStore.clearSession(peer.nodeId)
                        }
                        .setNegativeButton(android.R.string.cancel, null)
                        .show()
                }
            }
            addView(clearBtn)
        }
        chatPane.addView(chatHeader)
        chatPane.addView(View(ctx).apply {
            setBackgroundColor(dividerColor)
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 1)
        })

        chatRecyclerView = RecyclerView(ctx).apply {
            layoutManager = LinearLayoutManager(ctx).apply { stackFromEnd = true }
            adapter = chatAdapter
            setPadding(dp(12), dp(10), dp(12), dp(10))
            clipToPadding = false
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                0,
                1f
            )
        }
        chatPane.addView(chatRecyclerView)

        connectBanner = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(if (isDark) Color.parseColor("#3B2F13") else Color.parseColor("#FFFBEB"))
            setPadding(dp(12), dp(8), dp(12), dp(8))
            visibility = View.GONE
            addView(TextView(ctx).apply {
                text = "请先与对方建立连接后再发送（优先直连，无法直连走中转保底）"
                textSize = 12f
                setTextColor(if (isDark) Color.parseColor("#FDE68A") else Color.parseColor("#92400E"))
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            })
            addView(TextView(ctx).apply {
                text = "建立连接"
                textSize = 12f
                setTypeface(null, Typeface.BOLD)
                setTextColor(Color.WHITE)
                background = roundedBg(Color.parseColor("#07C160"), dp(6))
                setPadding(dp(10), dp(6), dp(10), dp(6))
                setOnClickListener { selectedPeer?.let { connectPeer(it) } }
            })
        }
        chatPane.addView(connectBanner)

        chatPane.addView(View(ctx).apply {
            setBackgroundColor(dividerColor)
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 1)
        })

        val bottomBar = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(cardColor)
            setPadding(dp(8), dp(8), dp(8), dp(8))

            imgSendBtn = TextView(ctx).apply {
                text = "图"
                textSize = 13f
                gravity = Gravity.CENTER
                setTextColor(textPrimary)
                background = roundedBg(if (isDark) Color.parseColor("#2E3340") else Color.parseColor("#F3F4F6"), dp(8))
                setPadding(dp(10), dp(8), dp(10), dp(8))
                setOnClickListener { pickImagesLauncher.launch(arrayOf("image/*")) }
            }
            addView(imgSendBtn)

            fileSendBtn = TextView(ctx).apply {
                text = "文件"
                textSize = 13f
                gravity = Gravity.CENTER
                setTextColor(textPrimary)
                background = roundedBg(if (isDark) Color.parseColor("#2E3340") else Color.parseColor("#F3F4F6"), dp(8))
                setPadding(dp(10), dp(8), dp(10), dp(8))
                layoutParams = LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { marginStart = dp(6) }
                setOnClickListener { pickFilesLauncher.launch(arrayOf("*/*")) }
            }
            addView(fileSendBtn)

            chatInputEdit = EditText(ctx).apply {
                hint = "输入文字消息…"
                textSize = 14f
                setTextColor(textPrimary)
                setHintTextColor(textSecondary)
                maxLines = 4
                imeOptions = EditorInfo.IME_ACTION_SEND
                background = roundedBg(bgColor, dp(8))
                setPadding(dp(10), dp(8), dp(10), dp(8))
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
                    marginStart = dp(6)
                    marginEnd = dp(6)
                }
                setOnEditorActionListener { _, actionId, _ ->
                    if (actionId == EditorInfo.IME_ACTION_SEND) {
                        sendCurrentText()
                        true
                    } else {
                        false
                    }
                }
            }
            addView(chatInputEdit)

            textSendBtn = TextView(ctx).apply {
                text = "发送"
                textSize = 13.5f
                setTypeface(null, Typeface.BOLD)
                setTextColor(Color.WHITE)
                background = roundedBg(Color.parseColor("#07C160"), dp(8))
                setPadding(dp(14), dp(8), dp(14), dp(8))
                setOnClickListener { sendCurrentText() }
            }
            addView(textSendBtn)
        }
        chatPane.addView(bottomBar)
        rootContainer.addView(chatPane)

        ViewCompat.setOnApplyWindowInsetsListener(rootContainer) { v, insets ->
            val sysBars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            v.setPadding(sysBars.left, 0, sysBars.right, sysBars.bottom)
            insets
        }

        return rootContainer
    }

    override fun onViewCreated(view: View, savedInstanceState: Bundle?) {
        super.onViewCreated(view, savedInstanceState)
        val ctx = requireContext()
        EchoTransferHubClient.ensureStarted(ctx)
        EchoTransferChatStore.addListener(storeListener)
        EchoFileTransferEngine.addNodesListener(nodesListener)
        discoveredNodes = EchoFileTransferEngine.getCachedOnlineNodes()
        updateSelfHeader()
        mainViewModel.pendingTransferPeerId.observe(viewLifecycleOwner) { peerId ->
            if (!peerId.isNullOrBlank()) {
                mainViewModel.consumePendingTransferPeerId()
                openPeerById(peerId)
            }
        }
        refreshNodesAndPoll(forceAnnounce = true)
    }

    private fun openPeerById(targetPeerId: String) {
        val pid = targetPeerId.trim()
        if (pid.isEmpty()) return
        discoveredNodes = EchoFileTransferEngine.getCachedOnlineNodes()
        val matched = discoveredNodes.firstOrNull { it.nodeId.equals(pid, ignoreCase = true) }
        val node = matched ?: run {
            val peerName = EchoTransferChatStore.messagesFor(pid)
                .lastOrNull { it.direction == "in" && it.senderName.isNotBlank() }
                ?.senderName
            SyncNetworkNode(nodeId = pid, displayName = peerName ?: pid)
        }
        openChatWithPeer(node)
    }

    override fun onPause() {
        super.onPause()
        EchoTransferChatStore.activeChatPeerId = null
    }

    override fun onResume() {
        super.onResume()
        discoveredNodes = EchoFileTransferEngine.getCachedOnlineNodes()
        EchoTransferChatStore.activeChatPeerId = selectedPeer?.nodeId
        refreshUiFromStore()
    }

    override fun onDestroyView() {
        thumbCache.evictAll()
        EchoTransferChatStore.activeChatPeerId = null
        EchoTransferChatStore.removeListener(storeListener)
        EchoFileTransferEngine.removeNodesListener(nodesListener)
        super.onDestroyView()
    }

    private fun updateSelfHeader() {
        selfNameView.text = "本机：${EchoFileTransferEngine.getSelfDisplayName()}（点击改名）"
    }

    private fun showRenameDialog() {
        val ctx = requireContext()
        val edit = EditText(ctx).apply {
            setText(EchoFileTransferEngine.getSelfDisplayName())
            setSingleLine(true)
        }
        AlertDialog.Builder(ctx)
            .setTitle("修改本机显示名称")
            .setView(edit)
            .setPositiveButton(android.R.string.ok) { _, _ ->
                EchoFileTransferEngine.setSelfDisplayName(edit.text?.toString().orEmpty())
                updateSelfHeader()
                refreshNodesAndPoll(forceAnnounce = true)
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun refreshNodesAndPoll(forceAnnounce: Boolean) {
        val ctx = context ?: return
        viewLifecycleOwner.lifecycleScope.launch {
            if (EchoFileTransferEngine.isTransferHubConfigured()) {
                val res = EchoFileTransferEngine.discoverNodes(forceAnnounce = forceAnnounce)
                res.onSuccess { list ->
                    discoveredNodes = list
                    selectedPeer?.let { cur ->
                        discoveredNodes.firstOrNull { it.nodeId.equals(cur.nodeId, ignoreCase = true) }?.let { updated ->
                            selectedPeer = updated
                        }
                    }
                    refreshUiFromStore()
                }.onFailure { err ->
                    if (forceAnnounce) ctx.toast("刷新在线设备失败：${err.message ?: "网络异常"}")
                }
            } else {
                discoveredNodes = emptyList()
                refreshUiFromStore()
            }
        }
    }

    private fun openChatWithPeer(peer: SyncNetworkNode) {
        selectedPeer = peer
        EchoTransferChatStore.activeChatPeerId = peer.nodeId
        EchoTransferChatStore.markRead(peer.nodeId)
        deviceListPane.visibility = View.GONE
        chatPane.visibility = View.VISIBLE
        refreshUiFromStore()
        if (!EchoFileTransferEngine.isPeerConnected(peer.nodeId)) {
            connectPeer(peer)
        }
    }

    private fun showDeviceListView() {
        selectedPeer = null
        EchoTransferChatStore.activeChatPeerId = null
        chatPane.visibility = View.GONE
        deviceListPane.visibility = View.VISIBLE
        refreshUiFromStore()
    }

    private fun connectPeer(peer: SyncNetworkNode) {
        val ctx = context ?: return
        chatStatusBadge.text = "正在建立连接…"
        viewLifecycleOwner.lifecycleScope.launch {
            val st = EchoFileTransferEngine.connectToPeer(ctx, peer)
            if (selectedPeer?.nodeId == peer.nodeId) {
                updateStatusBadge(st)
                updateComposerLock(peer.nodeId)
                if (!st.connected) {
                    ctx.toast("${peer.displayName} 当前未在线，无法建立连接")
                }
            }
        }
    }

    private fun updateComposerLock(peerNodeId: String) {
        val connected = EchoFileTransferEngine.isPeerConnected(peerNodeId)
        connectBanner.visibility = if (connected) View.GONE else View.VISIBLE
        imgSendBtn.isEnabled = connected
        fileSendBtn.isEnabled = connected
        chatInputEdit.isEnabled = connected
        textSendBtn.isEnabled = connected
        val alpha = if (connected) 1.0f else 0.4f
        imgSendBtn.alpha = alpha
        fileSendBtn.alpha = alpha
        textSendBtn.alpha = alpha
        chatInputEdit.hint = if (connected) "输入文字消息（单文件最大 256 MB）…" else "请先建立连接后再发送"
    }

    private fun updateStatusBadge(st: PeerConnectionState) {
        when {
            st.connected && st.transport == "direct" -> {
                chatStatusBadge.text = "● 已直连（局域网/尾网）"
                chatStatusBadge.setTextColor(Color.parseColor("#07C160"))
            }
            st.connected && (st.transport == "relay" || st.transport == "webdav") -> {
                chatStatusBadge.text = "● 已连接（服务端实时中转）"
                chatStatusBadge.setTextColor(Color.parseColor("#D97706"))
            }
            else -> {
                chatStatusBadge.text = "● 未连接（请先建立连接）"
                chatStatusBadge.setTextColor(Color.parseColor("#6B7280"))
            }
        }
    }

    private fun sendCurrentText() {
        val ctx = context ?: return
        val peer = selectedPeer ?: return
        val text = chatInputEdit.text?.toString()?.trim().orEmpty()
        if (text.isEmpty()) return
        chatInputEdit.setText("")
        viewLifecycleOwner.lifecycleScope.launch {
            val res = EchoFileTransferEngine.sendTextToPeer(ctx, peer, text)
            res.onFailure { ctx.toast("发送失败：${it.message ?: "未知错误"}") }
        }
    }

    private fun sendUrisToActivePeer(uris: List<Uri>) {
        val ctx = context ?: return
        val peer = selectedPeer ?: return
        ctx.toast("正在发送 ${uris.size} 个文件…")
        viewLifecycleOwner.lifecycleScope.launch {
            val res = EchoFileTransferEngine.sendUrisToPeerChat(ctx, peer, uris)
            res.onSuccess { ok ->
                ctx.toast("已发送 $ok 个文件")
            }.onFailure { err ->
                ctx.toast("发送失败：${err.message ?: "未知错误"}")
            }
        }
    }

    private fun refreshUiFromStore() {
        emptyDevicesView.visibility = if (discoveredNodes.isEmpty()) View.VISIBLE else View.GONE
        deviceAdapter.submit(discoveredNodes)

        val peer = selectedPeer ?: return
        chatPeerTitle.text = peer.displayName
        updateStatusBadge(EchoTransferChatStore.getPeerState(peer.nodeId))
        updateComposerLock(peer.nodeId)
        val msgs = EchoTransferChatStore.messagesFor(peer.nodeId)
        chatAdapter.submit(msgs)
        if (msgs.isNotEmpty()) {
            chatRecyclerView.scrollToPosition(msgs.size - 1)
        }
    }

    private fun roundedBg(color: Int, radiusPx: Int): GradientDrawable =
        GradientDrawable().apply {
            setColor(color)
            cornerRadius = radiusPx.toFloat()
        }

    private inner class DeviceListAdapter : RecyclerView.Adapter<DeviceListAdapter.VH>() {
        private var items: List<SyncNetworkNode> = emptyList()

        fun submit(list: List<SyncNetworkNode>) {
            items = list
            notifyDataSetChanged()
        }

        inner class VH(val root: LinearLayout, val title: TextView, val sub: TextView, val badge: TextView) :
            RecyclerView.ViewHolder(root)

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): VH {
            val ctx = parent.context
            val isDark = (resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK) ==
                android.content.res.Configuration.UI_MODE_NIGHT_YES
            val row = LinearLayout(ctx).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setBackgroundColor(if (isDark) Color.parseColor("#22252D") else Color.WHITE)
                setPadding(dp(16), dp(14), dp(16), dp(14))
                layoutParams = RecyclerView.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply { bottomMargin = 1 }
            }
            val col = LinearLayout(ctx).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            }
            val title = TextView(ctx).apply {
                textSize = 15.5f
                setTypeface(null, Typeface.BOLD)
                setTextColor(if (isDark) Color.parseColor("#F3F4F6") else Color.parseColor("#111827"))
            }
            val sub = TextView(ctx).apply {
                textSize = 12.5f
                setTextColor(if (isDark) Color.parseColor("#9CA3AF") else Color.parseColor("#6B7280"))
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
            }
            col.addView(title)
            col.addView(sub)
            row.addView(col)

            val badge = TextView(ctx).apply {
                textSize = 11f
                setTextColor(Color.WHITE)
                background = roundedBg(Color.parseColor("#EF4444"), dp(10))
                setPadding(dp(7), dp(2), dp(7), dp(2))
                visibility = View.GONE
            }
            row.addView(badge)
            return VH(row, title, sub, badge)
        }

        override fun getItemCount(): Int = items.size

        override fun onBindViewHolder(holder: VH, position: Int) {
            val node = items[position]
            val st = EchoTransferChatStore.getPeerState(node.nodeId)
            val prefix = if (st.connected) "● " else ""
            holder.title.text = "$prefix${node.displayName}"
            val last = EchoTransferChatStore.lastMessageFor(node.nodeId)
            holder.sub.text = when {
                last == null -> "${node.formatSubtitle()} · 点击建立直连"
                last.kind == "text" || last.kind == "system" -> last.text
                last.kind == "image" -> "[图片] ${last.fileName}"
                else -> "[文件] ${last.fileName}"
            }
            val unread = EchoTransferChatStore.unreadCount(node.nodeId)
            if (unread > 0) {
                holder.badge.visibility = View.VISIBLE
                holder.badge.text = unread.toString()
            } else {
                holder.badge.visibility = View.GONE
            }
            holder.root.setOnClickListener { openChatWithPeer(node) }
        }
    }

    private inner class ChatMessageAdapter : RecyclerView.Adapter<ChatMessageAdapter.VH>() {
        private var items: List<TransferChatMessage> = emptyList()

        fun submit(list: List<TransferChatMessage>) {
            items = list
            notifyDataSetChanged()
        }

        inner class VH(val box: LinearLayout) : RecyclerView.ViewHolder(box)

        override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): VH {
            val box = LinearLayout(parent.context).apply {
                orientation = LinearLayout.VERTICAL
                layoutParams = RecyclerView.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT
                ).apply {
                    topMargin = dp(4)
                    bottomMargin = dp(4)
                }
            }
            return VH(box)
        }

        override fun getItemCount(): Int = items.size

        override fun onBindViewHolder(holder: VH, position: Int) {
            val msg = items[position]
            val ctx = holder.box.context
            val isDark = (resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK) ==
                android.content.res.Configuration.UI_MODE_NIGHT_YES
            holder.box.removeAllViews()

            val timeStr = timeFmt.format(Date(msg.timestampMs))
            if (msg.direction == "system" || msg.kind == "system") {
                holder.box.gravity = Gravity.CENTER_HORIZONTAL
                val pill = TextView(ctx).apply {
                    text = "${msg.text} · $timeStr"
                    textSize = 11.5f
                    setTextColor(if (isDark) Color.parseColor("#9CA3AF") else Color.parseColor("#6B7280"))
                    background = roundedBg(if (isDark) Color.parseColor("#2A2E38") else Color.parseColor("#E5E7EB"), dp(12))
                    setPadding(dp(10), dp(4), dp(10), dp(4))
                }
                holder.box.addView(pill)
                return
            }

            val isOut = msg.direction == "out"
            holder.box.gravity = if (isOut) Gravity.END else Gravity.START

            val metaTv = TextView(ctx).apply {
                val ch = if (msg.transport == "direct") "直连" else "中转"
                val stTxt = when (msg.status) {
                    "sending" -> " · 发送中…"
                    "failed" -> " · 发送失败"
                    else -> ""
                }
                text = "${if (isOut) "本机" else msg.senderName} · $timeStr · $ch$stTxt"
                textSize = 10.5f
                setTextColor(Color.parseColor("#9CA3AF"))
                setPadding(dp(4), 0, dp(4), dp(2))
            }
            holder.box.addView(metaTv)

            val bubbleBg = if (isOut) {
                if (isDark) Color.parseColor("#2B6B3A") else Color.parseColor("#95EC69")
            } else {
                if (isDark) Color.parseColor("#262A34") else Color.WHITE
            }
            val textColor = if (isDark) Color.parseColor("#F3F4F6") else Color.parseColor("#111827")

            when (msg.kind) {
                "text" -> {
                    val tv = TextView(ctx).apply {
                        text = msg.text
                        textSize = 14.5f
                        setTextColor(textColor)
                        background = roundedBg(bubbleBg, dp(10))
                        setPadding(dp(12), dp(9), dp(12), dp(9))
                        maxWidth = dp(280)
                        setOnClickListener {
                            val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                            cm?.setPrimaryClip(ClipData.newPlainText("echoime", msg.text))
                            ctx.toast("已复制文本")
                        }
                        setOnLongClickListener {
                            confirmDeleteMessage(msg)
                            true
                        }
                    }
                    holder.box.addView(tv)
                }
                "image" -> {
                    val card = LinearLayout(ctx).apply {
                        orientation = LinearLayout.VERTICAL
                        background = roundedBg(if (isDark) Color.parseColor("#262A34") else Color.WHITE, dp(10))
                        setPadding(dp(6), dp(6), dp(6), dp(6))
                    }
                    val reqPath = msg.localPath
                    holder.box.tag = reqPath
                    val imgView = ImageView(ctx).apply {
                        tag = reqPath
                        adjustViewBounds = true
                        maxWidth = dp(220)
                        maxHeight = dp(220)
                        visibility = View.GONE
                    }
                    card.addView(imgView)
                    if (reqPath.isNotBlank()) {
                        val cached = thumbCache.get(reqPath)
                        if (cached != null) {
                            imgView.setImageBitmap(cached)
                            imgView.visibility = View.VISIBLE
                        } else if (view != null) {
                            val reqW = ctx.dp(220)
                            val reqH = ctx.dp(220)
                            viewLifecycleOwner.lifecycleScope.launch {
                                val bmp = withContext(Dispatchers.IO) {
                                    val file = File(reqPath)
                                    if (file.isFile) decodeSampledBitmap(file, reqW, reqH) else null
                                }
                                if (bmp != null) {
                                    thumbCache.put(reqPath, bmp)
                                    if (isAdded && view != null &&
                                        holder.box.tag == reqPath &&
                                        imgView.tag == reqPath
                                    ) {
                                        imgView.setImageBitmap(bmp)
                                        imgView.visibility = View.VISIBLE
                                    }
                                }
                            }
                        }
                    }
                    card.addView(TextView(ctx).apply {
                        text = "${msg.fileName} (${formatBytes(msg.fileSize)})"
                        textSize = 11.5f
                        setTextColor(Color.parseColor("#6B7280"))
                        setPadding(dp(4), dp(4), dp(4), 0)
                        maxWidth = dp(220)
                    })
                    card.setOnClickListener { showFileActionDialog(msg, isImage = true) }
                    holder.box.addView(card)
                }
                else -> {
                    val card = LinearLayout(ctx).apply {
                        orientation = LinearLayout.VERTICAL
                        background = roundedBg(if (isDark) Color.parseColor("#262A34") else Color.WHITE, dp(10))
                        setPadding(dp(12), dp(10), dp(12), dp(10))
                        layoutParams = LinearLayout.LayoutParams(dp(240), ViewGroup.LayoutParams.WRAP_CONTENT)
                    }
                    card.addView(TextView(ctx).apply {
                        text = msg.fileName.ifEmpty { "未命名文件" }
                        textSize = 14f
                        setTypeface(null, Typeface.BOLD)
                        setTextColor(textColor)
                        maxLines = 2
                        ellipsize = TextUtils.TruncateAt.END
                    })
                    card.addView(TextView(ctx).apply {
                        text = "${formatBytes(msg.fileSize)} · 点击打开或保存"
                        textSize = 11.5f
                        setTextColor(Color.parseColor("#6B7280"))
                        setPadding(0, dp(4), 0, 0)
                    })
                    card.setOnClickListener { showFileActionDialog(msg, isImage = false) }
                    holder.box.addView(card)
                }
            }
        }
    }

    private fun confirmDeleteMessage(msg: TransferChatMessage) {
        val ctx = context ?: return
        AlertDialog.Builder(ctx)
            .setTitle("删除该条消息？")
            .setPositiveButton(android.R.string.ok) { _, _ ->
                EchoTransferChatStore.deleteMessage(msg.peerNodeId, msg.id)
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showFileActionDialog(msg: TransferChatMessage, isImage: Boolean) {
        val ctx = context ?: return
        val file = File(msg.localPath)
        val actions = if (isImage) {
            arrayOf("用其他应用打开", "转发 / 分享给其他应用", "保存到系统相册", "删除该条记录")
        } else {
            arrayOf("用其他应用打开", "转发 / 分享给其他应用", "保存到系统下载目录", "删除该条记录")
        }
        AlertDialog.Builder(ctx)
            .setTitle(msg.fileName)
            .setItems(actions) { _, which ->
                when (which) {
                    0 -> {
                        if (!file.isFile) {
                            ctx.toast("本地缓存文件不存在")
                        } else {
                            runCatching {
                                val uri = EchoFileTransferEngine.getShareableUri(ctx, file)
                                val mime = msg.mimeType.ifBlank { "*/*" }
                                val intent = Intent(Intent.ACTION_VIEW).apply {
                                    setDataAndType(uri, mime)
                                    clipData = ClipData.newRawUri(msg.fileName, uri)
                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                }
                                startActivity(Intent.createChooser(intent, "打开文件"))
                            }.onFailure { ctx.toast("无法打开该文件") }
                        }
                    }
                    1 -> {
                        if (!file.isFile) {
                            ctx.toast("本地缓存文件不存在")
                        } else {
                            runCatching {
                                val uri = EchoFileTransferEngine.getShareableUri(ctx, file)
                                val mime = msg.mimeType.ifBlank { "*/*" }
                                val intent = Intent(Intent.ACTION_SEND).apply {
                                    type = mime
                                    putExtra(Intent.EXTRA_STREAM, uri)
                                    clipData = ClipData.newRawUri(msg.fileName, uri)
                                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                }
                                startActivity(Intent.createChooser(intent, "分享文件"))
                            }.onFailure { ctx.toast("无法分享该文件") }
                        }
                    }
                    2 -> {
                        if (!file.isFile) {
                            ctx.toast("本地缓存文件不存在")
                        } else {
                            viewLifecycleOwner.lifecycleScope.launch {
                                val res = EchoFileTransferEngine.saveFileToPublicStorage(
                                    context = ctx,
                                    localFile = file,
                                    fileName = msg.fileName,
                                    mimeType = msg.mimeType,
                                    isImage = isImage
                                )
                                if (res.isSuccess) ctx.toast("保存成功") else ctx.toast("保存失败：${res.exceptionOrNull()?.message}")
                            }
                        }
                    }
                    3 -> EchoTransferChatStore.deleteMessage(msg.peerNodeId, msg.id)
                }
            }
            .show()
    }

    private fun decodeSampledBitmap(file: File, reqW: Int, reqH: Int): android.graphics.Bitmap? {
        return runCatching {
            val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.absolutePath, opts)
            var sample = 1
            while (opts.outWidth / sample > reqW * 2 || opts.outHeight / sample > reqH * 2) {
                sample *= 2
            }
            val dec = BitmapFactory.Options().apply { inSampleSize = sample }
            BitmapFactory.decodeFile(file.absolutePath, dec)
        }.getOrNull()
    }

    private fun formatBytes(bytes: Long): String = when {
        bytes < 1024L -> "$bytes B"
        bytes < 1024L * 1024L -> String.format(Locale.US, "%.1f KB", bytes / 1024.0)
        else -> String.format(Locale.US, "%.2f MB", bytes / (1024.0 * 1024.0))
    }
}
