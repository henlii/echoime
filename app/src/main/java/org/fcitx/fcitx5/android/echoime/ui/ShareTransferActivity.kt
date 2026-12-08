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
import org.fcitx.fcitx5.android.echoime.sync.SendPreparation
import org.fcitx.fcitx5.android.echoime.sync.TransferTarget
import splitties.dimensions.dp

/**
 * 系统「分享到 EchoIME 传文件」轻量弹窗入口：
 * - 接收外部应用的 ACTION_SEND / ACTION_SEND_MULTIPLE，严格校验 content:// 且拦截自身私有 Provider；
 * - 单文件不大于 10 MB 且已配 SyncClipboard 时快捷推送至剪贴板同步；
 * - 大于 10 MB、多文件或未知大小时，不自动静默同步，弹窗列出同步网络内所有在线/已知设备节点由用户手动选择后再传。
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
            runCatching { incoming.getStringExtra(Intent.EXTRA_TEXT) }
                .getOrNull()
                ?.takeIf { it.isNotEmpty() }
        } else {
            null
        }

        if (uris.isEmpty() && sharedText == null) {
            Toast.makeText(applicationContext, R.string.echo_transfer_nothing_to_send, Toast.LENGTH_SHORT).show()
            finish()
            return
        }

        if (uris.isEmpty() && sharedText != null) {
            sendSharedText(sharedText)
            return
        }

        val appCtx = applicationContext
        lifecycleScope.launch {
            val prep = withContext(Dispatchers.IO) {
                EchoFileTransferEngine.inspectSendMode(appCtx, uris)
            }
            if (isFinishing || isDestroyed) return@launch
            when (prep) {
                SendPreparation.AutoSyncClipboard -> {
                    executeUploadToTarget(uris, TransferTarget.SyncClipboard)
                }
                is SendPreparation.RequireNodePicker -> {
                    loadAndShowNodePicker(uris, prep)
                }
            }
        }
    }

    private fun sendSharedText(text: String) {
        val appCtx = applicationContext
        showProgress(getString(R.string.echo_transfer_uploading_text))
        lifecycleScope.launch {
            val result = EchoFileTransferEngine.sendPlainText(text)
            result.onSuccess { res ->
                val route = if (res.usedBackup) "备用" else "主"
                val msg = getString(R.string.echo_transfer_text_success, text.length, route)
                Toast.makeText(appCtx, msg, Toast.LENGTH_SHORT).show()
            }.onFailure { err ->
                val msg = getString(
                    R.string.echo_transfer_failed,
                    err.message ?: err.javaClass.simpleName
                )
                Toast.makeText(appCtx, msg, Toast.LENGTH_LONG).show()
            }
            if (!isFinishing) finish()
        }
    }

    private fun loadAndShowNodePicker(uris: List<Uri>, prep: SendPreparation.RequireNodePicker) {
        if (!EchoFileTransferEngine.isWebDavConfigured()) {
            val canScOnly = uris.size == 1 && prep.hasUnknownSize && EchoFileTransferEngine.isSyncClipboardConfigured()
            if (canScOnly) {
                executeUploadToTarget(uris, TransferTarget.SyncClipboard)
                return
            }
            Toast.makeText(
                applicationContext,
                R.string.echo_transfer_need_webdav_for_large_or_multi,
                Toast.LENGTH_LONG
            ).show()
            finish()
            return
        }

        showProgress(getString(R.string.echo_transfer_discovering_nodes))
        lifecycleScope.launch {
            val nodesResult = EchoFileTransferEngine.discoverNodes(forceAnnounce = false)
            if (isFinishing || isDestroyed) return@launch
            val targets = mutableListOf<Pair<TransferTarget, String>>()
            nodesResult.onSuccess { nodes ->
                for (node in nodes) {
                    targets.add(TransferTarget.DeviceNode(node) to node.formatSubtitle())
                }
            }.onFailure { err ->
                Toast.makeText(
                    applicationContext,
                    getString(R.string.echo_transfer_failed, err.message ?: err.javaClass.simpleName),
                    Toast.LENGTH_SHORT
                ).show()
            }
            targets.add(
                TransferTarget.SharedFolder to getString(R.string.echo_transfer_shared_target_subtitle)
            )
            if (uris.size == 1 && prep.hasUnknownSize && EchoFileTransferEngine.isSyncClipboardConfigured()) {
                targets.add(
                    TransferTarget.SyncClipboard to getString(R.string.echo_transfer_sc_target_subtitle)
                )
            }

            val sizeNote = if (!prep.hasUnknownSize && prep.knownTotalBytes >= 0L) {
                EchoFileTransferEngine.formatFileSize(prep.knownTotalBytes)
            } else {
                getString(R.string.echo_transfer_size_unknown)
            }
            pickerTitle.text = getString(R.string.echo_transfer_pick_node_title, prep.fileCount, sizeNote)

            val adapter = object : ArrayAdapter<Pair<TransferTarget, String>>(
                this@ShareTransferActivity,
                android.R.layout.simple_list_item_2,
                android.R.id.text1,
                targets
            ) {
                override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
                    val v = super.getView(position, convertView, parent)
                    val (target, subtitle) = targets[position]
                    v.findViewById<TextView>(android.R.id.text1).text = target.displayLabel()
                    v.findViewById<TextView>(android.R.id.text2).text = subtitle
                    return v
                }
            }
            nodeListView.adapter = adapter
            nodeListView.setOnItemClickListener { _, _, position, _ ->
                if (transferStarted) return@setOnItemClickListener
                val chosen = targets.getOrNull(position)?.first ?: return@setOnItemClickListener
                executeUploadToTarget(uris, chosen)
            }
            progressContainer.visibility = View.GONE
            pickerContainer.visibility = View.VISIBLE
            setFinishOnTouchOutside(true)
        }
    }

    private fun executeUploadToTarget(uris: List<Uri>, target: TransferTarget) {
        transferStarted = true
        setFinishOnTouchOutside(false)
        showProgress(getString(R.string.echo_transfer_uploading_to, uris.size, target.displayLabel()))
        val appCtx = applicationContext
        lifecycleScope.launch {
            val result = EchoFileTransferEngine.sendUrisToTarget(appCtx, uris, target)
            result.onSuccess { res ->
                val route = if (res.usedBackup) "备用" else "主"
                val sizeText = EchoFileTransferEngine.formatFileSize(res.totalBytes)
                val msg = getString(
                    R.string.echo_transfer_upload_success,
                    res.uploadedNames.size,
                    sizeText,
                    res.targetLabel,
                    route
                )
                Toast.makeText(appCtx, msg, Toast.LENGTH_LONG).show()
            }.onFailure { err ->
                val msg = getString(
                    R.string.echo_transfer_failed,
                    err.message ?: err.javaClass.simpleName
                )
                Toast.makeText(appCtx, msg, Toast.LENGTH_LONG).show()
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
        if (result.isEmpty() && clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let { result.add(it) }
            }
        }
        return result.toList()
    }
}
