/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.view.View
import android.widget.EditText
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.Keep
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.echoime.sync.EchoFileTransferEngine
import org.fcitx.fcitx5.android.echoime.sync.RemoteTransferFile
import org.fcitx.fcitx5.android.echoime.sync.SendPreparation
import org.fcitx.fcitx5.android.echoime.sync.SyncClipboardCoordinator
import org.fcitx.fcitx5.android.echoime.sync.SyncNetworkNode
import org.fcitx.fcitx5.android.echoime.sync.TransferBucket
import org.fcitx.fcitx5.android.echoime.sync.TransferTarget
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.addCategory
import org.fcitx.fcitx5.android.utils.addPreference
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import org.fcitx.fcitx5.android.utils.toast
import splitties.dimensions.dp
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * EchoIME 文件传输页面：
 * - 剪贴板同步（SyncClipboard）：仅 10 MB 以内自动同步，超过 10 MB 静默跳过并在本页提供按需手动下载；
 * - 同步网络节点传输（WebDAV）：自动发现同步网络内的设备节点，发送大文件或多文件时弹窗选择目标节点；
 * - 接收端：实时展示发给本机收件箱（inbox/<selfId>/）与公共中转（shared/）文件，本地不建历史库。
 */
class EchoTransferFragment : PaddingPreferenceFragment() {

    private var selfNodePref: Preference? = null
    private var sendStatusPref: Preference? = null
    private var pendingLargeScPref: Preference? = null
    private var latestScPref: Preference? = null
    private var nodesCategory: PreferenceCategory? = null
    private var inboxCategory: PreferenceCategory? = null

    private val dynamicNodePrefs = mutableListOf<Preference>()
    private val dynamicInboxPrefs = mutableListOf<Preference>()
    private var discoveredNodesCache: List<SyncNetworkNode> = emptyList()
    private var pendingDirectNodeId: String? = null
    private var pendingDirectNodeName: String? = null
    private var activeDialog: AlertDialog? = null
    private var nextBusyToken: Long = 1L
    private var activeBusyToken: Long = 0L

    private fun tryAcquireBusy(): Long? {
        if (activeBusyToken != 0L) return null
        val token = nextBusyToken++
        activeBusyToken = token
        return token
    }

    private fun releaseBusy(token: Long) {
        if (activeBusyToken == token) {
            activeBusyToken = 0L
        }
    }

    private val pickSmartLauncher =
        registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            if (uris.isNullOrEmpty()) return@registerForActivityResult
            handleSmartPickedUris(uris)
        }

    private val pickManualNodeLauncher =
        registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            if (uris.isNullOrEmpty()) return@registerForActivityResult
            handleManualPickedUris(uris)
        }

    private val pickForDirectNodeLauncher =
        registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
            val nodeId = pendingDirectNodeId
            val nodeName = pendingDirectNodeName
            pendingDirectNodeId = null
            pendingDirectNodeName = null
            if (uris.isNullOrEmpty() || nodeId.isNullOrBlank()) return@registerForActivityResult
            val target = if (nodeId == SHARED_NODE_SENTINEL) {
                TransferTarget.SharedFolder
            } else {
                val matched = discoveredNodesCache.firstOrNull { it.nodeId == nodeId }
                    ?: SyncNetworkNode(nodeId = nodeId, displayName = nodeName ?: nodeId)
                TransferTarget.DeviceNode(matched)
            }
            sendUrisToTarget(uris, target)
        }

    @Keep
    private val attachmentListener = SyncClipboardCoordinator.OnAttachmentUpdateListener {
        if (isAdded) {
            updateLatestScPreferences()
        }
    }

    @Keep
    private val pendingLargeListener = SyncClipboardCoordinator.OnPendingLargeUpdateListener {
        if (isAdded) {
            updateLatestScPreferences()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState != null) {
            pendingDirectNodeId = savedInstanceState.getString(KEY_DIRECT_NODE_ID)
            pendingDirectNodeName = savedInstanceState.getString(KEY_DIRECT_NODE_NAME)
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putString(KEY_DIRECT_NODE_ID, pendingDirectNodeId)
        outState.putString(KEY_DIRECT_NODE_NAME, pendingDirectNodeName)
    }

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addHelpCategory(R.string.echo_transfer_self_node_category, EchoHelpCatalog.TRANSFER_SELF_AND_SEND) {
                selfNodePref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_transfer_self_node_title)
                    setOnPreferenceClickListener {
                        showRenameSelfNodeDialog()
                        true
                    }
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_transfer_send_category, EchoHelpCatalog.TRANSFER_SELF_AND_SEND) {
                addPreference(
                    R.string.echo_transfer_pick_auto,
                    R.string.echo_transfer_pick_auto_summary
                ) {
                    pickSmartLauncher.launch(arrayOf("*/*"))
                }
                addPreference(
                    R.string.echo_transfer_pick_images,
                    R.string.echo_transfer_pick_images_summary
                ) {
                    pickSmartLauncher.launch(arrayOf("image/*"))
                }
                addPreference(
                    R.string.echo_transfer_pick_node_manual,
                    R.string.echo_transfer_pick_node_manual_summary
                ) {
                    pickManualNodeLauncher.launch(arrayOf("*/*"))
                }
                sendStatusPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_transfer_last_status)
                    summary = getString(R.string.echo_transfer_status_idle)
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_transfer_sc_category, EchoHelpCatalog.TRANSFER_SC) {
                addPreference(
                    R.string.echo_transfer_sc_refresh,
                    R.string.echo_transfer_sc_refresh_summary
                ) {
                    refreshLatestScAttachment(allowOversizeManual = false)
                }
                pendingLargeScPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    isVisible = false
                    setOnPreferenceClickListener {
                        refreshLatestScAttachment(allowOversizeManual = true)
                        true
                    }
                }.also { addPreference(it) }
                latestScPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setOnPreferenceClickListener {
                        val latest = SyncClipboardCoordinator.getLatestAttachment()
                        if (latest != null && latest.localFile.isFile) {
                            showLocalFileActionDialog(
                                file = latest.localFile,
                                fileName = latest.fileName,
                                mimeType = latest.mimeType,
                                isImage = latest.isImage,
                                canClearCache = true
                            )
                        } else if (!EchoFileTransferEngine.isSyncClipboardConfigured()) {
                            navigateWithAnim(SettingsRoute.EchoSync)
                        } else {
                            refreshLatestScAttachment(allowOversizeManual = false)
                        }
                        true
                    }
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_transfer_nodes_category, EchoHelpCatalog.TRANSFER_NODES_AND_INBOX) {
                nodesCategory = this
                addPreference(
                    R.string.echo_transfer_nodes_refresh,
                    R.string.echo_transfer_nodes_refresh_summary
                ) {
                    refreshSyncNetworkNodes(forceAnnounce = true, silentError = false)
                }
            }

            addHelpCategory(R.string.echo_transfer_inbox_category, EchoHelpCatalog.TRANSFER_NODES_AND_INBOX) {
                inboxCategory = this
                addPreference(
                    R.string.echo_transfer_inbox_refresh,
                    R.string.echo_transfer_inbox_refresh_summary
                ) {
                    refreshIncomingFiles(silentError = false)
                }
            }
        }
        updateSelfNodePreference()
        updateLatestScPreferences()
        renderWebDavPlaceholdersIfNeeded()
    }

    override fun onViewCreated(view: View, savedInstanceState: Bundle?) {
        super.onViewCreated(view, savedInstanceState)
        SyncClipboardCoordinator.addAttachmentListener(attachmentListener)
        SyncClipboardCoordinator.addPendingLargeListener(pendingLargeListener)
        updateSelfNodePreference()
        updateLatestScPreferences()
        if (EchoFileTransferEngine.isWebDavConfigured()) {
            refreshSyncNetworkNodes(forceAnnounce = false, silentError = true)
            refreshIncomingFiles(silentError = true)
        }
    }

    override fun onDestroyView() {
        activeDialog?.dismiss()
        activeDialog = null
        activeBusyToken = 0L
        selfNodePref = null
        sendStatusPref = null
        pendingLargeScPref = null
        latestScPref = null
        nodesCategory = null
        inboxCategory = null
        dynamicNodePrefs.clear()
        dynamicInboxPrefs.clear()
        SyncClipboardCoordinator.removeAttachmentListener(attachmentListener)
        SyncClipboardCoordinator.removePendingLargeListener(pendingLargeListener)
        super.onDestroyView()
    }

    private fun updateSelfNodePreference() {
        val pref = selfNodePref ?: return
        val name = EchoFileTransferEngine.getSelfDisplayName()
        val id = EchoFileTransferEngine.resolveSelfNodeId()
        pref.summary = getString(R.string.echo_transfer_self_node_summary, name, id)
    }

    private fun showRenameSelfNodeDialog() {
        val ctx = requireContext()
        val input = EditText(ctx).apply {
            setText(EchoFileTransferEngine.getSelfDisplayName())
            hint = getString(R.string.echo_transfer_self_node_hint)
            setSingleLine(true)
            setPadding(dp(20), dp(12), dp(20), dp(12))
        }
        AlertDialog.Builder(ctx)
            .setTitle(R.string.echo_transfer_self_node_title)
            .setView(input)
            .setPositiveButton(android.R.string.ok) { _, _ ->
                EchoFileTransferEngine.setSelfDisplayName(input.text?.toString().orEmpty())
                updateSelfNodePreference()
                if (EchoFileTransferEngine.isWebDavConfigured()) {
                    viewLifecycleOwner.lifecycleScope.launch {
                        EchoFileTransferEngine.announceSelfNode(force = true)
                    }
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun handleSmartPickedUris(uris: List<Uri>) {
        val appCtx = requireContext().applicationContext
        viewLifecycleOwner.lifecycleScope.launch {
            val prep = withContext(Dispatchers.IO) {
                EchoFileTransferEngine.inspectSendMode(appCtx, uris)
            }
            if (!isAdded) return@launch
            when (prep) {
                SendPreparation.AutoSyncClipboard -> {
                    sendUrisToTarget(uris, TransferTarget.SyncClipboard)
                }
                is SendPreparation.RequireNodePicker -> {
                    showTargetNodePickerDialog(
                        uris = uris,
                        includeSyncClipboardOption = false
                    )
                }
            }
        }
    }

    private fun handleManualPickedUris(uris: List<Uri>) {
        val appCtx = requireContext().applicationContext
        viewLifecycleOwner.lifecycleScope.launch {
            val prep = withContext(Dispatchers.IO) {
                EchoFileTransferEngine.inspectSendMode(appCtx, uris)
            }
            if (!isAdded) return@launch
            val allowSc = uris.size == 1 && (
                prep is SendPreparation.AutoSyncClipboard ||
                    (prep is SendPreparation.RequireNodePicker && prep.hasUnknownSize)
                )
            showTargetNodePickerDialog(uris = uris, includeSyncClipboardOption = allowSc)
        }
    }

    private fun showTargetNodePickerDialog(
        uris: List<Uri>,
        includeSyncClipboardOption: Boolean
    ) {
        if (!EchoFileTransferEngine.isWebDavConfigured() && !includeSyncClipboardOption) {
            requireContext().toast(R.string.echo_transfer_need_webdav_for_large_or_multi)
            navigateWithAnim(SettingsRoute.EchoSync)
            return
        }
        val token = tryAcquireBusy()
        if (token == null) {
            context?.toast(R.string.echo_transfer_busy)
            return
        }
        sendStatusPref?.summary = getString(R.string.echo_transfer_discovering_nodes)
        viewLifecycleOwner.lifecycleScope.launch {
            val nodesResult = try {
                if (EchoFileTransferEngine.isWebDavConfigured()) {
                    EchoFileTransferEngine.discoverNodes(forceAnnounce = false)
                } else {
                    Result.success(emptyList())
                }
            } finally {
                releaseBusy(token)
            }
            if (!isAdded) return@launch
            val nodes = nodesResult.onFailure { err ->
                requireContext().toast(
                    getString(R.string.echo_transfer_failed, err.message ?: err.javaClass.simpleName)
                )
            }.getOrElse { discoveredNodesCache }
            discoveredNodesCache = nodes
            renderDiscoveredNodesList(nodes)

            val targets = mutableListOf<TransferTarget>()
            val labels = mutableListOf<String>()
            if (includeSyncClipboardOption && EchoFileTransferEngine.isSyncClipboardConfigured()) {
                targets.add(TransferTarget.SyncClipboard)
                labels.add(
                    "${TransferTarget.SyncClipboard.displayLabel()}\n${getString(R.string.echo_transfer_sc_target_subtitle)}"
                )
            }
            if (EchoFileTransferEngine.isWebDavConfigured()) {
                for (node in nodes) {
                    targets.add(TransferTarget.DeviceNode(node))
                    labels.add("${node.displayName}\n${node.formatSubtitle()}")
                }
                targets.add(TransferTarget.SharedFolder)
                labels.add(
                    "${TransferTarget.SharedFolder.displayLabel()}\n${getString(R.string.echo_transfer_shared_target_subtitle)}"
                )
            }
            if (targets.isEmpty()) {
                sendStatusPref?.summary = getString(R.string.echo_transfer_status_idle)
                requireContext().toast(R.string.echo_transfer_need_webdav_config)
                navigateWithAnim(SettingsRoute.EchoSync)
                return@launch
            }

            activeDialog?.dismiss()
            activeDialog = AlertDialog.Builder(requireContext())
                .setTitle(getString(R.string.echo_transfer_choose_target_dialog_title, uris.size))
                .setItems(labels.toTypedArray()) { _, which ->
                    val chosen = targets.getOrNull(which) ?: return@setItems
                    sendUrisToTarget(uris, chosen)
                }
                .setNegativeButton(android.R.string.cancel) { _, _ ->
                    sendStatusPref?.summary = getString(R.string.echo_transfer_status_idle)
                }
                .setOnCancelListener {
                    sendStatusPref?.summary = getString(R.string.echo_transfer_status_idle)
                }
                .show()
        }
    }

    private fun sendUrisToTarget(uris: List<Uri>, target: TransferTarget) {
        val token = tryAcquireBusy()
        if (token == null) {
            context?.toast(R.string.echo_transfer_busy)
            return
        }
        val appCtx = requireContext().applicationContext
        sendStatusPref?.summary = getString(R.string.echo_transfer_uploading_to, uris.size, target.displayLabel())
        viewLifecycleOwner.lifecycleScope.launch {
            val result = try {
                EchoFileTransferEngine.sendUrisToTarget(appCtx, uris, target)
            } finally {
                releaseBusy(token)
            }
            if (!isAdded) return@launch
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
                sendStatusPref?.summary = stampMessage(msg)
                requireContext().toast(msg)
                if (target is TransferTarget.SharedFolder) {
                    refreshIncomingFiles(silentError = true)
                }
            }.onFailure { err ->
                val msg = getString(
                    R.string.echo_transfer_failed,
                    err.message ?: err.javaClass.simpleName
                )
                sendStatusPref?.summary = stampMessage(msg)
                requireContext().toast(msg)
            }
        }
    }

    private fun refreshLatestScAttachment(allowOversizeManual: Boolean) {
        if (!EchoFileTransferEngine.isSyncClipboardConfigured()) {
            requireContext().toast(R.string.echo_transfer_need_sc_config)
            navigateWithAnim(SettingsRoute.EchoSync)
            return
        }
        val token = tryAcquireBusy()
        if (token == null) {
            context?.toast(R.string.echo_transfer_busy)
            return
        }
        sendStatusPref?.summary = getString(
            if (allowOversizeManual) R.string.echo_transfer_pulling_large else R.string.echo_sync_in_progress
        )
        viewLifecycleOwner.lifecycleScope.launch {
            val result = try {
                SyncClipboardCoordinator.pullLatestAttachment(allowOversizeManual = allowOversizeManual)
            } finally {
                releaseBusy(token)
            }
            if (!isAdded) return@launch
            result.onSuccess { (msg, _) ->
                sendStatusPref?.summary = stampMessage(msg)
                updateLatestScPreferences()
                requireContext().toast(msg)
            }.onFailure { err ->
                val msg = getString(
                    R.string.echo_transfer_failed,
                    err.message ?: err.javaClass.simpleName
                )
                sendStatusPref?.summary = stampMessage(msg)
                requireContext().toast(msg)
            }
        }
    }

    private fun updateLatestScPreferences() {
        val pendingPref = pendingLargeScPref
        val pending = SyncClipboardCoordinator.getPendingLargeAttachment()
        if (pendingPref != null) {
            if (pending != null) {
                pendingPref.isVisible = true
                val sizeText = EchoFileTransferEngine.formatFileSize(pending.sizeBytes)
                pendingPref.title = getString(R.string.echo_transfer_sc_pending_large_title, pending.fileName)
                pendingPref.summary = getString(R.string.echo_transfer_sc_pending_large_summary, sizeText)
            } else {
                pendingPref.isVisible = false
            }
        }

        val pref = latestScPref ?: return
        val latest = SyncClipboardCoordinator.getLatestAttachment()
        if (latest != null && latest.localFile.isFile) {
            val typeTag = getString(
                if (latest.isImage) R.string.echo_bar_image_prefix else R.string.echo_bar_file_prefix
            )
            pref.title = "$typeTag ${latest.fileName}"
            val sizeText = EchoFileTransferEngine.formatFileSize(latest.size)
            val timeText = SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(Date(latest.updatedAtMs))
            pref.summary = getString(R.string.echo_transfer_sc_item_summary, sizeText, timeText)
        } else if (!EchoFileTransferEngine.isSyncClipboardConfigured()) {
            pref.setTitle(R.string.echo_transfer_sc_not_configured)
            pref.setSummary(R.string.echo_transfer_go_sync_settings)
        } else {
            pref.setTitle(R.string.echo_transfer_sc_empty)
            pref.setSummary(R.string.echo_transfer_sc_empty_summary)
        }
    }

    private fun renderWebDavPlaceholdersIfNeeded() {
        if (EchoFileTransferEngine.isWebDavConfigured()) return
        nodesCategory?.let { cat ->
            clearDynamicPrefs(cat, dynamicNodePrefs)
            val hint = Preference(requireContext()).apply {
                isIconSpaceReserved = false
                isSingleLineTitle = false
                setTitle(R.string.echo_transfer_webdav_not_configured)
                setSummary(R.string.echo_transfer_go_sync_settings)
                setOnPreferenceClickListener {
                    navigateWithAnim(SettingsRoute.EchoSync)
                    true
                }
            }
            cat.addPreference(hint)
            dynamicNodePrefs.add(hint)
        }
        inboxCategory?.let { cat ->
            clearDynamicPrefs(cat, dynamicInboxPrefs)
            val hint = Preference(requireContext()).apply {
                isIconSpaceReserved = false
                isSingleLineTitle = false
                setTitle(R.string.echo_transfer_webdav_not_configured)
                setSummary(R.string.echo_transfer_go_sync_settings)
                setOnPreferenceClickListener {
                    navigateWithAnim(SettingsRoute.EchoSync)
                    true
                }
            }
            cat.addPreference(hint)
            dynamicInboxPrefs.add(hint)
        }
    }

    private fun refreshSyncNetworkNodes(forceAnnounce: Boolean, silentError: Boolean) {
        if (!EchoFileTransferEngine.isWebDavConfigured()) {
            renderWebDavPlaceholdersIfNeeded()
            if (!silentError) {
                requireContext().toast(R.string.echo_transfer_need_webdav_config)
                navigateWithAnim(SettingsRoute.EchoSync)
            }
            return
        }
        viewLifecycleOwner.lifecycleScope.launch {
            val result = EchoFileTransferEngine.discoverNodes(forceAnnounce = forceAnnounce)
            if (!isAdded) return@launch
            result.onSuccess { nodes ->
                discoveredNodesCache = nodes
                renderDiscoveredNodesList(nodes)
            }.onFailure { err ->
                if (!silentError) {
                    val msg = getString(
                        R.string.echo_transfer_failed,
                        err.message ?: err.javaClass.simpleName
                    )
                    sendStatusPref?.summary = stampMessage(msg)
                    requireContext().toast(msg)
                }
            }
        }
    }

    private fun renderDiscoveredNodesList(nodes: List<SyncNetworkNode>) {
        val cat = nodesCategory ?: return
        clearDynamicPrefs(cat, dynamicNodePrefs)
        val ctx = requireContext()

        if (nodes.isEmpty()) {
            val emptyPref = Preference(ctx).apply {
                isIconSpaceReserved = false
                isSingleLineTitle = false
                setTitle(R.string.echo_transfer_nodes_empty)
                setSummary(R.string.echo_transfer_nodes_empty_summary)
            }
            cat.addPreference(emptyPref)
            dynamicNodePrefs.add(emptyPref)
        } else {
            for (node in nodes) {
                val nodePref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = node.displayName
                    summary = getString(R.string.echo_transfer_node_item_summary, node.formatSubtitle())
                    setOnPreferenceClickListener {
                        pendingDirectNodeId = node.nodeId
                        pendingDirectNodeName = node.displayName
                        pickForDirectNodeLauncher.launch(arrayOf("*/*"))
                        true
                    }
                }
                cat.addPreference(nodePref)
                dynamicNodePrefs.add(nodePref)
            }
        }

        val sharedPref = Preference(ctx).apply {
            isIconSpaceReserved = false
            isSingleLineTitle = false
            title = TransferTarget.SharedFolder.displayLabel()
            setSummary(R.string.echo_transfer_shared_node_click_hint)
            setOnPreferenceClickListener {
                pendingDirectNodeId = SHARED_NODE_SENTINEL
                pendingDirectNodeName = TransferTarget.SharedFolder.displayLabel()
                pickForDirectNodeLauncher.launch(arrayOf("*/*"))
                true
            }
        }
        cat.addPreference(sharedPref)
        dynamicNodePrefs.add(sharedPref)
    }

    private fun refreshIncomingFiles(silentError: Boolean) {
        val cat = inboxCategory ?: return
        if (!EchoFileTransferEngine.isWebDavConfigured()) {
            renderWebDavPlaceholdersIfNeeded()
            if (!silentError) {
                requireContext().toast(R.string.echo_transfer_need_webdav_config)
                navigateWithAnim(SettingsRoute.EchoSync)
            }
            return
        }
        viewLifecycleOwner.lifecycleScope.launch {
            val result = EchoFileTransferEngine.listIncomingWebDavFiles()
            if (!isAdded) return@launch
            result.onSuccess { files ->
                clearDynamicPrefs(cat, dynamicInboxPrefs)
                val ctx = requireContext()
                if (files.isEmpty()) {
                    val emptyPref = Preference(ctx).apply {
                        isIconSpaceReserved = false
                        isSingleLineTitle = false
                        setTitle(R.string.echo_transfer_inbox_empty)
                        setSummary(R.string.echo_transfer_inbox_empty_summary)
                    }
                    cat.addPreference(emptyPref)
                    dynamicInboxPrefs.add(emptyPref)
                } else {
                    for (remoteFile in files) {
                        val tag = getString(
                            when (remoteFile.bucket) {
                                TransferBucket.INBOX -> R.string.echo_transfer_bucket_inbox
                                TransferBucket.SHARED -> R.string.echo_transfer_bucket_shared
                            }
                        )
                        val itemPref = Preference(ctx).apply {
                            isIconSpaceReserved = false
                            isSingleLineTitle = false
                            title = "$tag ${remoteFile.entry.name}"
                            val sizeText = EchoFileTransferEngine.formatFileSize(remoteFile.entry.contentLength)
                            summary = if (!remoteFile.entry.lastModified.isNullOrBlank()) {
                                "$sizeText · ${remoteFile.entry.lastModified}"
                            } else {
                                sizeText
                            }
                            setOnPreferenceClickListener {
                                showRemoteFileActionDialog(remoteFile)
                                true
                            }
                        }
                        cat.addPreference(itemPref)
                        dynamicInboxPrefs.add(itemPref)
                    }
                }
            }.onFailure { err ->
                if (!silentError) {
                    val msg = getString(
                        R.string.echo_transfer_failed,
                        err.message ?: err.javaClass.simpleName
                    )
                    sendStatusPref?.summary = stampMessage(msg)
                    requireContext().toast(msg)
                }
            }
        }
    }

    private fun clearDynamicPrefs(category: PreferenceCategory, list: MutableList<Preference>) {
        list.forEach { category.removePreference(it) }
        list.clear()
    }

    private fun showLocalFileActionDialog(
        file: File,
        fileName: String,
        mimeType: String,
        isImage: Boolean,
        canClearCache: Boolean
    ) {
        val actions = mutableListOf(
            getString(R.string.echo_transfer_action_save),
            getString(R.string.echo_transfer_action_open),
            getString(R.string.echo_transfer_action_share)
        )
        if (canClearCache) {
            actions.add(getString(R.string.echo_transfer_action_clear_cache))
        }
        AlertDialog.Builder(requireContext())
            .setTitle(fileName)
            .setItems(actions.toTypedArray()) { _, which ->
                if (which in 0..2 && !file.isFile) {
                    updateLatestScPreferences()
                    requireContext().toast(R.string.echo_transfer_sc_empty)
                    return@setItems
                }
                when (which) {
                    0 -> saveLocalFile(file, fileName, mimeType, isImage)
                    1 -> openLocalFile(file, mimeType)
                    2 -> shareLocalFile(file, fileName, mimeType)
                    3 -> {
                        SyncClipboardCoordinator.clearLatestAttachment()
                        updateLatestScPreferences()
                        requireContext().toast(R.string.echo_transfer_cache_cleared)
                    }
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showRemoteFileActionDialog(remoteFile: RemoteTransferFile) {
        val actions = arrayOf(
            getString(R.string.echo_transfer_action_download_save),
            getString(R.string.echo_transfer_action_download_open),
            getString(R.string.echo_transfer_action_download_share),
            getString(R.string.echo_transfer_action_delete_remote)
        )
        AlertDialog.Builder(requireContext())
            .setTitle(remoteFile.entry.name)
            .setItems(actions) { _, which ->
                when (which) {
                    0 -> downloadRemoteThen(remoteFile) { file, mime, isImage ->
                        saveLocalFile(file, remoteFile.entry.name, mime, isImage)
                    }
                    1 -> downloadRemoteThen(remoteFile) { file, mime, _ ->
                        openLocalFile(file, mime)
                    }
                    2 -> downloadRemoteThen(remoteFile) { file, mime, _ ->
                        shareLocalFile(file, remoteFile.entry.name, mime)
                    }
                    3 -> confirmDeleteRemoteFile(remoteFile)
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun downloadRemoteThen(
        remoteFile: RemoteTransferFile,
        onDownloaded: (File, String, Boolean) -> Unit
    ) {
        val token = tryAcquireBusy()
        if (token == null) {
            context?.toast(R.string.echo_transfer_busy)
            return
        }
        val appCtx = requireContext().applicationContext
        sendStatusPref?.summary = getString(R.string.echo_transfer_downloading, remoteFile.entry.name)
        viewLifecycleOwner.lifecycleScope.launch {
            val result = try {
                EchoFileTransferEngine.downloadTransferFile(appCtx, remoteFile)
            } finally {
                releaseBusy(token)
            }
            if (!isAdded) return@launch
            result.onSuccess { localFile ->
                val (mime, isImage) = EchoFileTransferEngine.resolveEffectiveMimeAndIsImage(
                    file = localFile,
                    fileName = remoteFile.entry.name,
                    declaredImage = false
                )
                sendStatusPref?.summary = stampMessage(
                    getString(
                        R.string.echo_transfer_downloaded,
                        remoteFile.entry.name,
                        EchoFileTransferEngine.formatFileSize(localFile.length())
                    )
                )
                onDownloaded(localFile, mime, isImage)
            }.onFailure { err ->
                val msg = getString(
                    R.string.echo_transfer_failed,
                    err.message ?: err.javaClass.simpleName
                )
                sendStatusPref?.summary = stampMessage(msg)
                requireContext().toast(msg)
            }
        }
    }

    private fun confirmDeleteRemoteFile(remoteFile: RemoteTransferFile) {
        AlertDialog.Builder(requireContext())
            .setTitle(R.string.echo_transfer_delete_confirm_title)
            .setMessage(getString(R.string.echo_transfer_delete_confirm_msg, remoteFile.entry.name))
            .setPositiveButton(android.R.string.ok) { _, _ ->
                viewLifecycleOwner.lifecycleScope.launch {
                    val result = EchoFileTransferEngine.deleteTransferFile(remoteFile)
                    if (!isAdded) return@launch
                    result.onSuccess {
                        requireContext().toast(getString(R.string.echo_transfer_deleted, remoteFile.entry.name))
                        refreshIncomingFiles(silentError = true)
                    }.onFailure { err ->
                        requireContext().toast(
                            getString(
                                R.string.echo_transfer_failed,
                                err.message ?: err.javaClass.simpleName
                            )
                        )
                    }
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun saveLocalFile(file: File, fileName: String, mimeType: String, isImage: Boolean) {
        val token = tryAcquireBusy()
        if (token == null) {
            context?.toast(R.string.echo_transfer_busy)
            return
        }
        val appCtx = requireContext().applicationContext
        viewLifecycleOwner.lifecycleScope.launch {
            val result = try {
                EchoFileTransferEngine.saveFileToPublicStorage(
                    context = appCtx,
                    localFile = file,
                    fileName = fileName,
                    mimeType = mimeType,
                    isImage = isImage
                )
            } finally {
                releaseBusy(token)
            }
            if (!isAdded) return@launch
            result.onSuccess {
                val dest = getString(
                    if (isImage && mimeType.startsWith("image/", ignoreCase = true)) {
                        R.string.echo_transfer_saved_gallery
                    } else {
                        R.string.echo_transfer_saved_downloads
                    }
                )
                val msg = getString(R.string.echo_transfer_saved_ok, dest, fileName)
                sendStatusPref?.summary = stampMessage(msg)
                requireContext().toast(msg)
            }.onFailure { err ->
                requireContext().toast(
                    getString(
                        R.string.echo_transfer_failed,
                        err.message ?: err.javaClass.simpleName
                    )
                )
            }
        }
    }

    private fun openLocalFile(file: File, mimeType: String) {
        val ctx = requireContext()
        runCatching {
            val uri = EchoFileTransferEngine.getShareableUri(ctx, file)
            val intent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(uri, mimeType)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            startActivity(Intent.createChooser(intent, file.name))
        }.onFailure {
            ctx.toast(R.string.echo_transfer_no_viewer_app)
        }
    }

    private fun shareLocalFile(file: File, fileName: String, mimeType: String) {
        val ctx = requireContext()
        runCatching {
            val uri = EchoFileTransferEngine.getShareableUri(ctx, file)
            val intent = Intent(Intent.ACTION_SEND).apply {
                type = mimeType
                putExtra(Intent.EXTRA_STREAM, uri)
                putExtra(Intent.EXTRA_TITLE, fileName)
                clipData = ClipData.newRawUri(fileName, uri)
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            val chooser = Intent.createChooser(intent, fileName).apply {
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            startActivity(chooser)
        }.onFailure { err ->
            ctx.toast(
                getString(
                    R.string.echo_transfer_failed,
                    err.message ?: err.javaClass.simpleName
                )
            )
        }
    }

    private fun stampMessage(message: String): String {
        val ts = SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(Date())
        return "[$ts] $message"
    }

    companion object {
        private const val KEY_DIRECT_NODE_ID = "echo_direct_node_id"
        private const val KEY_DIRECT_NODE_NAME = "echo_direct_node_name"
        private const val SHARED_NODE_SENTINEL = "__echoime_shared__"
    }
}
