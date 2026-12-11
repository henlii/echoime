/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import android.text.InputType
import android.view.View
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.EditTextPreference
import androidx.preference.Preference
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelCategory
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelSpec
import org.fcitx.fcitx5.android.echoime.rime.RimeGrammarManager
import org.fcitx.fcitx5.android.echoime.voice.EchoOfflineAsrClient
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.utils.toast
import java.util.Locale

/**
 * EchoIME 离线模型管理页：
 * 管理精选端侧语音识别（ASR）模型与 Rime 万象拼音语法模型（Octagram），
 * 支持进度下载、取消、启用切换与删除释放空间；所有文件存于应用私有目录，卸载 App 自动清除。
 */
class EchoOfflineModelsFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice

    private var storageOverviewPref: Preference? = null
    private val modelPrefs = LinkedHashMap<String, Preference>()
    private var cachedSnapshot: UiSnapshot? = null
    private var lastActiveIds: Set<String> = emptySet()

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        modelPrefs.clear()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addHelpCategory(R.string.echo_offline_models_storage_category, EchoHelpCatalog.OFFLINE_MODELS) {
                storageOverviewPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_offline_models_storage_title)
                    isSelectable = false
                }.also { addPreference(it) }

                addPreference(EditTextPreference(ctx).apply {
                    key = voicePrefs.modelMirrorPrefix.key
                    setTitle(R.string.echo_offline_models_mirror_title)
                    setDialogTitle(R.string.echo_offline_models_mirror_title)
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    text = voicePrefs.modelMirrorPrefix.getValue()
                    summary = voicePrefs.modelMirrorPrefix.getValue()
                        .ifBlank { ctx.getString(R.string.echo_offline_models_mirror_summary_default) }
                    setOnBindEditTextListener { editText ->
                        editText.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                        editText.isSingleLine = true
                        editText.hint = "https://mirror.example.com/"
                    }
                    setOnPreferenceChangeListener { preference, newValue ->
                        val trimmed = (newValue as? String).orEmpty().trim()
                        if (trimmed.isNotEmpty() &&
                            !trimmed.startsWith("http://", ignoreCase = true) &&
                            !trimmed.startsWith("https://", ignoreCase = true)
                        ) {
                            ctx.toast(R.string.echo_offline_models_mirror_invalid)
                            return@setOnPreferenceChangeListener false
                        }
                        voicePrefs.modelMirrorPrefix.setValue(trimmed)
                        (preference as EditTextPreference).text = trimmed
                        preference.summary = trimmed.ifBlank {
                            ctx.getString(R.string.echo_offline_models_mirror_summary_default)
                        }
                        false
                    }
                })
            }

            addHelpCategory(R.string.echo_offline_models_asr_category, EchoHelpCatalog.OFFLINE_MODELS) {
                for (spec in EchoOfflineModelCatalog.ASR_MODELS) {
                    val pref = Preference(ctx).apply {
                        isIconSpaceReserved = false
                        isSingleLineTitle = false
                        title = spec.displayName
                        setOnPreferenceClickListener {
                            onModelClicked(spec)
                            true
                        }
                    }
                    modelPrefs[spec.id] = pref
                    addPreference(pref)
                }
            }

            if (EchoOfflineModelCatalog.RIME_GRAMMAR_MODELS.isNotEmpty()) {
                addHelpCategory(R.string.echo_offline_models_rime_category, EchoHelpCatalog.OFFLINE_MODELS) {
                    for (spec in EchoOfflineModelCatalog.RIME_GRAMMAR_MODELS) {
                        val pref = Preference(ctx).apply {
                            isIconSpaceReserved = false
                            isSingleLineTitle = false
                            title = spec.displayName
                            setOnPreferenceClickListener {
                                onModelClicked(spec)
                                true
                            }
                        }
                        modelPrefs[spec.id] = pref
                        addPreference(pref)
                    }
                }
            }
        }
    }

    override fun onViewCreated(view: View, savedInstanceState: Bundle?) {
        super.onViewCreated(view, savedInstanceState)
        viewLifecycleOwner.lifecycleScope.launch {
            EchoOfflineModelManager.transferStates.collectLatest { states ->
                val activeNow = states.keys
                val shouldRescan = cachedSnapshot == null || activeNow != lastActiveIds
                lastActiveIds = activeNow
                refreshAll(states, forceDiskScan = shouldRescan)
            }
        }
    }

    override fun onResume() {
        super.onResume()
        if (view != null) {
            viewLifecycleOwner.lifecycleScope.launch {
                refreshAll(EchoOfflineModelManager.transferStates.value, forceDiskScan = true)
            }
        }
    }

    private suspend fun refreshAll(
        states: Map<String, EchoOfflineModelManager.ModelTransferState>,
        forceDiskScan: Boolean = true
    ) {
        val ctx = context ?: return
        if (view == null) return
        val snapshot = if (forceDiskScan || cachedSnapshot == null) {
            withContext(Dispatchers.IO) {
                val installedMap = HashMap<String, Long>()
                var asrCount = 0
                var grammarCount = 0
                var totalBytes = 0L
                for (spec in EchoOfflineModelCatalog.MODELS) {
                    val size = EchoOfflineModelManager.installedSizeBytes(ctx, spec)
                    if (size > 0L) {
                        installedMap[spec.id] = size
                        totalBytes += size
                        if (spec.category == EchoOfflineModelCategory.ASR) asrCount++ else grammarCount++
                    }
                }
                UiSnapshot(installedMap, asrCount, grammarCount, totalBytes)
            }.also { cachedSnapshot = it }
        } else {
            cachedSnapshot!!
        }
        if (!isAdded) return

            storageOverviewPref?.summary = getString(
                R.string.echo_offline_models_storage_summary,
                snapshot.asrCount,
                snapshot.grammarCount,
                formatMb(snapshot.totalBytes)
            )

            val activeAsrId = voicePrefs.offlineAsrModelId.getValue()
            val isOfflineAsrMode = voicePrefs.asrEngineMode.getValue() == "offline"
            val activeGrammarId = voicePrefs.offlineRimeGrammarId.getValue()

            for (spec in EchoOfflineModelCatalog.MODELS) {
                val pref = modelPrefs[spec.id] ?: continue
                val transfer = states[spec.id] ?: EchoOfflineModelManager.ModelTransferState.Idle
                val installedSize = snapshot.installedSizes[spec.id] ?: 0L
                val statusLine = when (transfer) {
                    is EchoOfflineModelManager.ModelTransferState.Downloading -> {
                        val pct = if (transfer.totalBytes > 0L) {
                            ((transfer.downloadedBytes * 100L) / transfer.totalBytes).coerceIn(0L, 100L)
                        } else {
                            0L
                        }
                        "下载中 $pct%（${formatMb(transfer.downloadedBytes)} / ${formatMb(transfer.totalBytes)}）· 点击可取消"
                    }
                    EchoOfflineModelManager.ModelTransferState.Extracting -> "正在解压并校验模型文件…"
                    EchoOfflineModelManager.ModelTransferState.Deploying -> "正在写入配置并重新部署 Rime…"
                    is EchoOfflineModelManager.ModelTransferState.Failed -> "上次安装失败：${transfer.message}（点击重试）"
                    EchoOfflineModelManager.ModelTransferState.Idle -> {
                        if (installedSize > 0L) {
                            val activeTag = when (spec.category) {
                                EchoOfflineModelCategory.ASR -> {
                                    if (spec.id == activeAsrId && isOfflineAsrMode) "已启用 · 离线模式"
                                    else if (spec.id == activeAsrId) "已安装 · 当前默认离线模型"
                                    else "已安装"
                                }
                                EchoOfflineModelCategory.RIME_GRAMMAR -> {
                                    if (spec.id == activeGrammarId) "已启用"
                                    else "已安装 · 未启用"
                                }
                            }
                            "[$activeTag · ${formatMb(installedSize)}] ${spec.shortBadge}"
                        } else {
                            "[未安装 · 约 ${spec.approxSizeMb} MB] ${spec.shortBadge}"
                        }
                    }
                }
                pref.summary = "$statusLine\n${spec.description}"
            }
    }

    private fun onModelClicked(spec: EchoOfflineModelSpec) {
        val ctx = context ?: return
        val state = EchoOfflineModelManager.transferStates.value[spec.id]
            ?: EchoOfflineModelManager.ModelTransferState.Idle
        if (state is EchoOfflineModelManager.ModelTransferState.Downloading ||
            state is EchoOfflineModelManager.ModelTransferState.Extracting ||
            state is EchoOfflineModelManager.ModelTransferState.Deploying
        ) {
            AlertDialog.Builder(ctx)
                .setTitle(spec.displayName)
                .setMessage(R.string.echo_offline_models_cancel_confirm)
                .setPositiveButton(android.R.string.ok) { _, _ ->
                    EchoOfflineModelManager.cancelInstall(spec.id)
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
            return
        }

        val installed = (cachedSnapshot?.installedSizes?.get(spec.id) ?: 0L) > 0L
        if (!installed) {
            AlertDialog.Builder(ctx)
                .setTitle(spec.displayName)
                .setMessage(
                    getString(
                        R.string.echo_offline_models_install_confirm,
                        spec.approxSizeMb
                    )
                )
                .setPositiveButton(R.string.echo_offline_models_action_install) { _, _ ->
                    EchoOfflineModelManager.startInstall(ctx.applicationContext, spec)
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
            return
        }

        when (spec.category) {
            EchoOfflineModelCategory.ASR -> showInstalledAsrActions(spec)
            EchoOfflineModelCategory.RIME_GRAMMAR -> showInstalledGrammarActions(spec)
        }
    }

    private fun showInstalledAsrActions(spec: EchoOfflineModelSpec) {
        val ctx = context ?: return
        val items = arrayOf(
            getString(R.string.echo_offline_models_action_use_asr),
            getString(R.string.echo_offline_models_action_delete)
        )
        AlertDialog.Builder(ctx)
            .setTitle(spec.displayName)
            .setItems(items) { _, which ->
                when (which) {
                    0 -> {
                        val appCtx = ctx.applicationContext
                        val prevId = voicePrefs.offlineAsrModelId.getValue()
                        voicePrefs.offlineAsrModelId.setValue(spec.id)
                        voicePrefs.asrEngineMode.setValue("offline")
                        if (prevId != spec.id) {
                            EchoOfflineAsrClient.unloadModel(appCtx)
                        }
                        appCtx.toast(getString(R.string.echo_offline_models_asr_activated, spec.displayName))
                        viewLifecycleOwner.lifecycleScope.launch {
                            refreshAll(EchoOfflineModelManager.transferStates.value, forceDiskScan = false)
                        }
                    }
                    1 -> confirmDelete(spec)
                }
            }
            .show()
    }

    private fun showInstalledGrammarActions(spec: EchoOfflineModelSpec) {
        val ctx = context ?: return
        val isActive = voicePrefs.offlineRimeGrammarId.getValue() == spec.id
        val toggleLabel = if (isActive) {
            getString(R.string.echo_offline_models_action_disable_grammar)
        } else {
            getString(R.string.echo_offline_models_action_enable_grammar)
        }
        val items = arrayOf(
            toggleLabel,
            getString(R.string.echo_offline_models_action_delete)
        )
        AlertDialog.Builder(ctx)
            .setTitle(spec.displayName)
            .setItems(items) { _, which ->
                when (which) {
                    0 -> {
                        val appCtx = ctx.applicationContext
                        viewLifecycleOwner.lifecycleScope.launch {
                            val res = if (isActive) {
                                RimeGrammarManager.disableAndDeploy().onSuccess {
                                    voicePrefs.offlineRimeGrammarId.setValue("")
                                }
                            } else {
                                val lang = spec.grammarLanguage ?: return@launch
                                RimeGrammarManager.enableAndDeploy(lang).onSuccess {
                                    voicePrefs.offlineRimeGrammarId.setValue(spec.id)
                                }
                            }
                            if (res.isSuccess) {
                                appCtx.toast(
                                    if (isActive) R.string.echo_offline_models_grammar_disabled
                                    else R.string.echo_offline_models_grammar_enabled
                                )
                            } else {
                                appCtx.toast("操作失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                            }
                            if (isAdded) refreshAll(EchoOfflineModelManager.transferStates.value, forceDiskScan = true)
                        }
                    }
                    1 -> confirmDelete(spec)
                }
            }
            .show()
    }

    private fun confirmDelete(spec: EchoOfflineModelSpec) {
        val ctx = context ?: return
        val appCtx = ctx.applicationContext
        AlertDialog.Builder(ctx)
            .setTitle(R.string.echo_offline_models_action_delete)
            .setMessage(getString(R.string.echo_offline_models_delete_confirm, spec.displayName))
            .setPositiveButton(android.R.string.ok) { _, _ ->
                viewLifecycleOwner.lifecycleScope.launch {
                    val res = EchoOfflineModelManager.deleteModel(appCtx, spec)
                    if (res.isSuccess) {
                        appCtx.toast(R.string.echo_offline_models_deleted_toast)
                    } else {
                        appCtx.toast("删除失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                    }
                    if (isAdded) refreshAll(EchoOfflineModelManager.transferStates.value, forceDiskScan = true)
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private data class UiSnapshot(
        val installedSizes: Map<String, Long>,
        val asrCount: Int,
        val grammarCount: Int,
        val totalBytes: Long
    )

    companion object {
        fun formatMb(bytes: Long): String {
            val mb = bytes / (1024.0 * 1024.0)
            return if (mb >= 100.0) {
                String.format(Locale.ROOT, "%.0f MB", mb)
            } else {
                String.format(Locale.ROOT, "%.1f MB", mb)
            }
        }
    }
}
