/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Bundle
import android.text.InputType
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Spinner
import android.widget.ArrayAdapter
import android.widget.TextView
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.StringRes
import androidx.appcompat.app.AlertDialog
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import androidx.navigation.fragment.findNavController
import androidx.preference.EditTextPreference
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionMode
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionSpec
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionStore
import org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoModelKind
import org.fcitx.fcitx5.android.echoime.ai.EchoModelUsage
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointKind
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlinePresetStore
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionHistoryStore
import org.fcitx.fcitx5.android.echoime.rime.RimeGrammarManager
import org.fcitx.fcitx5.android.echoime.voice.EchoOfflineAsrClient
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.modified.MySwitchPreference
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.toast
import splitties.dimensions.dp

/**
 * EchoIME 语音与 AI 功能总控页：
 * 聚焦语音触发、引擎来源切换、语音润色与智能短句预测开关；
 * 在线端点与预设配置归入「在线模型管理」，端侧模型归入「离线模型管理」。
 */
class EchoAiSettingsFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice
    private val predPrefs get() = AppPrefs.getInstance().echoPrediction
    private val keyboardPrefs get() = AppPrefs.getInstance().keyboard

    private var micPermPref: Preference? = null
    private var asrModePref: Preference? = null
    private var activeAsrTargetPref: Preference? = null
    private var asrStatusPref: Preference? = null
    private var onlineModelsEntryPref: Preference? = null
    private var offlineModelsEntryPref: Preference? = null
    private var customAiActionsPref: Preference? = null
    private var styleProfilePref: Preference? = null
    private var activeLlmModelPref: Preference? = null
    private var voicePolishModelPref: Preference? = null
    private var cloudPredModelPref: Preference? = null
    private var llmStatusPref: Preference? = null
    private var predHistoryClearPref: Preference? = null

    private val requestMicLauncher =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            refreshStatuses()
            val msg = if (granted) R.string.echo_voice_permission_granted_toast else R.string.echo_voice_permission_denied_toast
            context?.toast(msg)
        }

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addHelpCategory(R.string.echo_voice_general_category, EchoHelpCatalog.VOICE_ASR) {
                addSwitchPref(
                    title = R.string.echo_voice_builtin_enabled,
                    summary = R.string.echo_voice_builtin_enabled_summary,
                    pref = voicePrefs.useBuiltInVoice
                )
                addSwitchPref(
                    title = R.string.echo_voice_live_preview,
                    summary = R.string.echo_voice_live_preview_summary,
                    pref = voicePrefs.livePreviewEnabled
                )
                micPermPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_mic_permission)
                    setOnPreferenceClickListener {
                        requestMicLauncher.launch(Manifest.permission.RECORD_AUDIO)
                        true
                    }
                }.also { addPreference(it) }

                asrModePref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_asr_mode_title)
                    setOnPreferenceClickListener {
                        showAsrModePicker()
                        true
                    }
                }.also { addPreference(it) }

                activeAsrTargetPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_active_model_title)
                    setOnPreferenceClickListener {
                        if (voicePrefs.asrEngineMode.getValue() == "offline") {
                            showOfflineAsrModelPicker()
                        } else {
                            showConfiguredModelPicker(
                                title = "选择在线语音模型",
                                kind = EchoModelKind.ASR,
                                usage = EchoModelUsage.ASR,
                                allowFollowDefault = false
                            )
                        }
                        true
                    }
                }.also { addPreference(it) }

                asrStatusPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_status)
                    isSelectable = false
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_models_entry_category, EchoHelpCatalog.ONLINE_MODELS) {
                onlineModelsEntryPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_online_models)
                    setOnPreferenceClickListener {
                        findNavController().navigate(SettingsRoute.EchoOnlineModels)
                        true
                    }
                }.also { addPreference(it) }

                offlineModelsEntryPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_offline_models)
                    setOnPreferenceClickListener {
                        findNavController().navigate(SettingsRoute.EchoOfflineModels)
                        true
                    }
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_voice_llm_category, EchoHelpCatalog.VOICE_LLM) {
                addSwitchPref(
                    title = R.string.echo_voice_llm_enabled,
                    summary = R.string.echo_voice_llm_enabled_summary,
                    pref = voicePrefs.llmPostProcessEnabled
                )
                activeLlmModelPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "AI 助手大模型"
                    setOnPreferenceClickListener {
                        showConfiguredModelPicker(
                            title = "选择 AI 助手大模型",
                            kind = EchoModelKind.LLM,
                            usage = EchoModelUsage.LLM,
                            allowFollowDefault = false
                        )
                        true
                    }
                }.also { addPreference(it) }
                voicePolishModelPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "语音润色模型"
                    setOnPreferenceClickListener {
                        showConfiguredModelPicker(
                            title = "选择语音润色模型",
                            kind = EchoModelKind.LLM,
                            usage = EchoModelUsage.VOICE_POLISH,
                            allowFollowDefault = true
                        )
                        true
                    }
                }.also { addPreference(it) }
                cloudPredModelPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "云端预测模型"
                    setOnPreferenceClickListener {
                        showConfiguredModelPicker(
                            title = "选择云端预测模型",
                            kind = EchoModelKind.LLM,
                            usage = EchoModelUsage.CLOUD_PRED,
                            allowFollowDefault = true
                        )
                        true
                    }
                }.also { addPreference(it) }
                addTextPref(
                    title = R.string.echo_voice_llm_prompt,
                    pref = voicePrefs.llmSystemPrompt,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                    singleLine = false
                )
                llmStatusPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_status)
                    isSelectable = false
                }.also { addPreference(it) }

                customAiActionsPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_ai_custom_actions_title)
                    setOnPreferenceClickListener {
                        showCustomAiActionsManager()
                        true
                    }
                }.also { addPreference(it) }

                styleProfilePref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_ai_style_profile_title)
                    setOnPreferenceClickListener {
                        showStyleProfileDialog()
                        true
                    }
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_pred_category, EchoHelpCatalog.SMART_PREDICTION) {
                Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "拼音方案"
                    val currentId = RimeGrammarManager.readActiveSchema()
                    summary = RimeGrammarManager.SUPPORTED_SCHEMAS.firstOrNull { it.id == currentId }?.label ?: "全拼（雾凇拼音）"
                    setOnPreferenceClickListener { pref ->
                        val options = RimeGrammarManager.SUPPORTED_SCHEMAS
                        val labels = options.map { it.label }.toTypedArray()
                        val cur = RimeGrammarManager.readActiveSchema()
                        val checkedIdx = options.indexOfFirst { it.id == cur }.coerceAtLeast(0)
                        AlertDialog.Builder(ctx)
                            .setTitle("选择拼音方案")
                            .setSingleChoiceItems(labels, checkedIdx) { dialog, which ->
                                val chosen = options[which]
                                dialog.dismiss()
                                pref.summary = chosen.label
                                viewLifecycleOwner.lifecycleScope.launch {
                                    val fuzzy = withContext(Dispatchers.IO) { RimeGrammarManager.readFuzzyFlags() }
                                    val res = withContext(Dispatchers.IO) {
                                        RimeGrammarManager.applySchemaAndFuzzyAndDeploy(chosen.id, fuzzy)
                                    }
                                    if (res.isSuccess) {
                                        ctx.toast("已切换为 ${chosen.label}")
                                    } else {
                                        ctx.toast("切换方案失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                                    }
                                }
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }.also { addPreference(it) }

                Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "模糊音设置"
                    val initCount = RimeGrammarManager.readFuzzyFlags().size
                    summary = if (initCount == 0) "未开启" else "已开启 $initCount 组模糊音"
                    setOnPreferenceClickListener { pref ->
                        val pairs = RimeGrammarManager.FUZZY_PAIRS
                        val labels = pairs.map { it.label }.toTypedArray()
                        val curSet = RimeGrammarManager.readFuzzyFlags().toMutableSet()
                        val checked = BooleanArray(pairs.size) { pairs[it].key in curSet }
                        AlertDialog.Builder(ctx)
                            .setTitle("模糊音设置")
                            .setMultiChoiceItems(labels, checked) { _, which, isChecked ->
                                if (isChecked) curSet.add(pairs[which].key) else curSet.remove(pairs[which].key)
                            }
                            .setPositiveButton(android.R.string.ok) { _, _ ->
                                pref.summary = if (curSet.isEmpty()) "未开启" else "已开启 ${curSet.size} 组模糊音"
                                viewLifecycleOwner.lifecycleScope.launch {
                                    val schema = withContext(Dispatchers.IO) { RimeGrammarManager.readActiveSchema() }
                                    val res = withContext(Dispatchers.IO) {
                                        RimeGrammarManager.applySchemaAndFuzzyAndDeploy(schema, curSet)
                                    }
                                    if (res.isSuccess) {
                                        ctx.toast("模糊音设置已生效")
                                    } else {
                                        ctx.toast("保存模糊音失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                                    }
                                }
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }.also { addPreference(it) }

                MySwitchPreference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    title = "邻键容错纠错（实验性）"
                    summary = "默认关闭。雾凇已自带常见字母错序纠错；开启此项可能让高频邻键词排在精确候选前（写入 Rime 配置并重新部署）"
                    isChecked = voicePrefs.spellingCorrectionEnabled.getValue()
                    setOnPreferenceChangeListener { _, newValue ->
                        val enabled = newValue as? Boolean ?: return@setOnPreferenceChangeListener false
                        voicePrefs.spellingCorrectionEnabled.setValue(enabled)
                        viewLifecycleOwner.lifecycleScope.launch {
                            val res = withContext(Dispatchers.IO) {
                                RimeGrammarManager.setSpellingCorrectionAndDeploy(enabled)
                            }
                            if (res.isSuccess) {
                                ctx.toast(if (enabled) "已开启智能拼写纠错" else "已关闭智能拼写纠错")
                            } else {
                                ctx.toast("更新拼写纠错失败：${res.exceptionOrNull()?.message ?: "未知错误"}")
                            }
                        }
                        true
                    }
                }.also { addPreference(it) }
                addSwitchPref(
                    title = R.string.echo_local_prediction,
                    summary = R.string.echo_local_prediction_summary,
                    pref = keyboardPrefs.localPrediction
                )
                addSwitchPref(
                    title = R.string.echo_pred_history_enabled,
                    summary = R.string.echo_pred_history_enabled_summary,
                    pref = predPrefs.historyLearningEnabled
                )
                predHistoryClearPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_pred_history_clear)
                    setOnPreferenceClickListener {
                        AlertDialog.Builder(ctx)
                            .setTitle(R.string.echo_pred_history_clear)
                            .setMessage(R.string.echo_pred_history_clear_confirm)
                            .setPositiveButton(android.R.string.ok) { _, _ ->
                                viewLifecycleOwner.lifecycleScope.launch {
                                    withContext(Dispatchers.IO) {
                                        EchoPredictionHistoryStore.getInstance(ctx).clearAll()
                                    }
                                    refreshStatuses()
                                    ctx.toast(R.string.echo_pred_history_cleared_toast)
                                }
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }.also { addPreference(it) }
                addSwitchPref(
                    title = R.string.echo_pred_clipboard_enabled,
                    summary = R.string.echo_pred_clipboard_enabled_summary,
                    pref = predPrefs.clipboardAssistEnabled
                )
                addSwitchPref(
                    title = R.string.echo_pred_cloud_enabled,
                    summary = R.string.echo_pred_cloud_enabled_summary,
                    pref = predPrefs.cloudPredictionEnabled
                )
                addTextPref(
                    title = R.string.echo_pred_cloud_model,
                    pref = predPrefs.cloudPredictionModel,
                    inputType = InputType.TYPE_CLASS_TEXT
                )
                addSwitchPref(
                    title = R.string.echo_pred_cloud_clipboard,
                    summary = R.string.echo_pred_cloud_clipboard_summary,
                    pref = predPrefs.cloudPredictionUseClipboard
                )
                addBoundedIntPref(
                    title = R.string.echo_pred_cloud_debounce,
                    pref = predPrefs.cloudPredictionDebounceMs,
                    min = 150,
                    max = 1500,
                    unit = "ms"
                )
            }
        }
        refreshStatuses()
    }

    override fun onResume() {
        super.onResume()
        refreshStatuses()
    }

    private fun refreshStatuses() {
        if (!isAdded) return
        val hasMic = ContextCompat.checkSelfPermission(
            requireContext(),
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
        micPermPref?.setSummary(
            if (hasMic) R.string.echo_voice_mic_granted else R.string.echo_voice_mic_denied
        )
        val isOfflineMode = voicePrefs.asrEngineMode.getValue() == "offline"
        asrModePref?.setSummary(
            if (isOfflineMode) R.string.echo_voice_asr_mode_offline
            else R.string.echo_voice_asr_mode_online
        )
        asrStatusPref?.summary = voicePrefs.asrLastStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }
        llmStatusPref?.summary = voicePrefs.llmLastStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }

        val customAiCount = EchoAiActionStore.loadCustom(voicePrefs).size
        customAiActionsPref?.summary = getString(R.string.echo_ai_custom_actions_summary, customAiCount)

        val hasWork = voicePrefs.styleProfileWork.getValue().isNotBlank()
        val hasCasual = voicePrefs.styleProfileCasual.getValue().isNotBlank()
        styleProfilePref?.summary = when {
            hasWork && hasCasual -> getString(R.string.echo_ai_style_profile_summary_both)
            hasWork -> getString(R.string.echo_ai_style_profile_summary_work)
            hasCasual -> getString(R.string.echo_ai_style_profile_summary_casual)
            else -> getString(R.string.echo_ai_style_profile_summary_auto)
        }

        val asrDesc = EchoConfiguredModelStore.describeSelection(voicePrefs, EchoModelUsage.ASR)
        val llmDesc = EchoConfiguredModelStore.describeSelection(voicePrefs, EchoModelUsage.LLM)
        val allCount = EchoConfiguredModelStore.loadAll(voicePrefs).size
        onlineModelsEntryPref?.summary = "已配置 $allCount 个模型（点此新增或管理）"
        activeLlmModelPref?.summary = llmDesc
        voicePolishModelPref?.summary = EchoConfiguredModelStore.describeSelection(voicePrefs, EchoModelUsage.VOICE_POLISH)
        cloudPredModelPref?.summary = EchoConfiguredModelStore.describeSelection(voicePrefs, EchoModelUsage.CLOUD_PRED)
        if (!isOfflineMode) {
            activeAsrTargetPref?.setTitle(R.string.echo_voice_active_online_asr_title)
            activeAsrTargetPref?.summary = asrDesc
        } else {
            activeAsrTargetPref?.setTitle(R.string.echo_voice_offline_model_title)
        }

        val ctx = context ?: return
        if (view == null) return
        viewLifecycleOwner.lifecycleScope.launch {
            val (phrases, transitions, installedAsr, installedGrammar, totalBytes, activeAsr) = withContext(Dispatchers.IO) {
                val (p, t) = EchoPredictionHistoryStore.getInstance(ctx).stats()
                val asrList = EchoOfflineModelManager.installedAsrModels(ctx)
                val gramList = EchoOfflineModelManager.installedGrammarModels(ctx)
                val total = EchoOfflineModelManager.totalInstalledBytes(ctx)
                val active = EchoOfflineModelManager.resolveActiveAsrModel(ctx)?.first
                RefreshStats(p, t, asrList.size, gramList.size, total, active)
            }
            if (isAdded) {
                predHistoryClearPref?.summary = getString(
                    R.string.echo_pred_history_stats_summary,
                    phrases,
                    transitions
                )
                if (voicePrefs.asrEngineMode.getValue() == "offline") {
                    activeAsrTargetPref?.summary = activeAsr?.displayName
                        ?: getString(R.string.echo_voice_offline_model_none)
                }
                offlineModelsEntryPref?.summary = getString(
                    R.string.echo_offline_models_entry_summary,
                    installedAsr,
                    installedGrammar,
                    EchoOfflineModelsFragment.formatMb(totalBytes)
                )
            }
        }
    }

    private fun showConfiguredModelPicker(
        title: String,
        kind: EchoModelKind,
        usage: EchoModelUsage,
        allowFollowDefault: Boolean
    ) {
        val ctx = requireContext()
        val candidates = EchoConfiguredModelStore.loadAll(voicePrefs).filter { it.kind == kind }
        if (candidates.isEmpty() && !allowFollowDefault) {
            AlertDialog.Builder(ctx)
                .setTitle(title)
                .setMessage("尚未在「在线模型管理」中配置该类型的模型，是否前往添加？")
                .setPositiveButton("去添加") { _, _ ->
                    findNavController().navigate(SettingsRoute.EchoOnlineModels)
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
            return
        }
        val labels = mutableListOf<String>()
        val ids = mutableListOf<String>()
        if (allowFollowDefault) {
            labels.add("跟随 AI 助手大模型")
            ids.add("")
        }
        candidates.forEach { m ->
            labels.add("${m.name} (${m.model})")
            ids.add(m.id)
        }
        val currentId = when (usage) {
            EchoModelUsage.LLM -> voicePrefs.selectedLlmModelId.getValue()
            EchoModelUsage.ASR -> voicePrefs.selectedAsrModelId.getValue()
            EchoModelUsage.VOICE_POLISH -> voicePrefs.selectedVoicePolishModelId.getValue()
            EchoModelUsage.CLOUD_PRED -> voicePrefs.selectedCloudPredModelId.getValue()
        }
        val checkedIdx = ids.indexOf(currentId).coerceAtLeast(0)
        AlertDialog.Builder(ctx)
            .setTitle(title)
            .setSingleChoiceItems(labels.toTypedArray(), checkedIdx) { dialog, which ->
                EchoConfiguredModelStore.selectForUsage(voicePrefs, usage, ids[which])
                refreshStatuses()
                dialog.dismiss()
            }
            .setNeutralButton("管理模型") { _, _ ->
                findNavController().navigate(SettingsRoute.EchoOnlineModels)
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showAsrModePicker() {
        val ctx = context ?: return
        val appCtx = ctx.applicationContext
        val labels = arrayOf(
            getString(R.string.echo_voice_asr_mode_online),
            getString(R.string.echo_voice_asr_mode_offline)
        )
        val currentIdx = if (voicePrefs.asrEngineMode.getValue() == "offline") 1 else 0
        AlertDialog.Builder(ctx)
            .setTitle(R.string.echo_voice_asr_mode_title)
            .setSingleChoiceItems(labels, currentIdx) { dialog, which ->
                dialog.dismiss()
                if (which == 1) {
                    viewLifecycleOwner.lifecycleScope.launch {
                        val installed = withContext(Dispatchers.IO) {
                            EchoOfflineModelManager.installedAsrModels(appCtx)
                        }
                        if (!isAdded) return@launch
                        if (installed.isEmpty()) {
                            appCtx.toast(R.string.echo_voice_need_offline_model)
                            findNavController().navigate(SettingsRoute.EchoOfflineModels)
                            return@launch
                        }
                        if (voicePrefs.offlineAsrModelId.getValue().isBlank()) {
                            voicePrefs.offlineAsrModelId.setValue(installed.first().id)
                        }
                        voicePrefs.asrEngineMode.setValue("offline")
                        refreshStatuses()
                    }
                } else {
                    voicePrefs.asrEngineMode.setValue("online")
                    refreshStatuses()
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showOfflineAsrModelPicker() {
        val ctx = context ?: return
        val appCtx = ctx.applicationContext
        viewLifecycleOwner.lifecycleScope.launch {
            val installed = withContext(Dispatchers.IO) {
                EchoOfflineModelManager.installedAsrModels(appCtx)
            }
            if (!isAdded) return@launch
            if (installed.isEmpty()) {
                findNavController().navigate(SettingsRoute.EchoOfflineModels)
                return@launch
            }
            val names = installed.map { it.displayName }.toTypedArray()
            val activeId = voicePrefs.offlineAsrModelId.getValue()
            val checked = installed.indexOfFirst { it.id == activeId }.coerceAtLeast(0)
            AlertDialog.Builder(ctx)
                .setTitle(R.string.echo_voice_offline_model_title)
                .setSingleChoiceItems(names, checked) { dialog, which ->
                    dialog.dismiss()
                    val chosen = installed[which]
                    if (chosen.id != activeId) {
                        voicePrefs.offlineAsrModelId.setValue(chosen.id)
                        EchoOfflineAsrClient.unloadModel(appCtx)
                    }
                    voicePrefs.asrEngineMode.setValue("offline")
                    refreshStatuses()
                }
                .setNeutralButton(R.string.echo_offline_models) { _, _ ->
                    findNavController().navigate(SettingsRoute.EchoOfflineModels)
                }
                .setNegativeButton(android.R.string.cancel, null)
                .show()
        }
    }

    private fun showCustomAiActionsManager() {
        val ctx = context ?: return
        val customs = EchoAiActionStore.loadCustom(voicePrefs)
        val items = mutableListOf(getString(R.string.echo_ai_custom_actions_add))
        customs.forEach { items.add(it.label) }
        AlertDialog.Builder(ctx)
            .setTitle(R.string.echo_ai_custom_actions_title)
            .setItems(items.toTypedArray()) { _, which ->
                if (which == 0) {
                    showEditCustomAiActionDialog(null)
                } else {
                    val target = customs[which - 1]
                    val actions = arrayOf(
                        getString(R.string.echo_online_preset_action_edit),
                        getString(R.string.echo_online_preset_action_delete)
                    )
                    AlertDialog.Builder(ctx)
                        .setTitle(target.label)
                        .setItems(actions) { _, actIdx ->
                            if (actIdx == 0) {
                                showEditCustomAiActionDialog(target)
                            } else {
                                EchoAiActionStore.removeCustom(voicePrefs, target.id)
                                refreshStatuses()
                                ctx.toast(R.string.echo_ai_custom_actions_deleted)
                            }
                        }
                        .show()
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showEditCustomAiActionDialog(existing: EchoAiActionSpec?) {
        val ctx = context ?: return
        val pad = ctx.dp(18)
        val layout = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, ctx.dp(8), pad, ctx.dp(4))
        }
        layout.addView(TextView(ctx).apply {
            text = getString(R.string.echo_ai_custom_action_name_label)
            textSize = 12f
        })
        val nameInput = EditText(ctx).apply {
            setText(existing?.label.orEmpty())
            hint = getString(R.string.echo_ai_custom_action_name_hint)
            isSingleLine = true
        }.also { layout.addView(it) }

        layout.addView(TextView(ctx).apply {
            text = getString(R.string.echo_ai_custom_action_mode_label)
            textSize = 12f
            setPadding(0, ctx.dp(8), 0, ctx.dp(2))
        })
        val modeLabels = arrayOf(
            getString(R.string.echo_ai_custom_action_mode_transform),
            getString(R.string.echo_ai_custom_action_mode_generate)
        )
        val modeSpinner = Spinner(ctx).apply {
            adapter = ArrayAdapter(ctx, android.R.layout.simple_spinner_dropdown_item, modeLabels)
            setSelection(if (existing?.mode == EchoAiActionMode.GENERATE) 1 else 0)
        }.also { layout.addView(it) }

        layout.addView(TextView(ctx).apply {
            text = getString(R.string.echo_ai_custom_action_prompt_label)
            textSize = 12f
            setPadding(0, ctx.dp(8), 0, ctx.dp(2))
        })
        val promptInput = EditText(ctx).apply {
            setText(existing?.systemPrompt.orEmpty())
            hint = getString(R.string.echo_ai_custom_action_prompt_hint)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
            minLines = 3
        }.also { layout.addView(it) }

        AlertDialog.Builder(ctx)
            .setTitle(
                if (existing == null) R.string.echo_ai_custom_actions_add
                else R.string.echo_online_preset_action_edit
            )
            .setView(ScrollView(ctx).apply { addView(layout) })
            .setPositiveButton(android.R.string.ok) { _, _ ->
                val label = nameInput.text?.toString().orEmpty().trim()
                val prompt = promptInput.text?.toString().orEmpty().trim()
                if (label.isEmpty() || prompt.isEmpty()) {
                    ctx.toast(R.string.echo_ai_custom_action_invalid)
                    return@setPositiveButton
                }
                val mode = if (modeSpinner.selectedItemPosition == 1) {
                    EchoAiActionMode.GENERATE
                } else {
                    EchoAiActionMode.TRANSFORM
                }
                EchoAiActionStore.saveCustom(
                    voicePrefs,
                    EchoAiActionSpec(
                        id = existing?.id.orEmpty(),
                        label = label,
                        mode = mode,
                        systemPrompt = prompt,
                        builtIn = false
                    )
                )
                refreshStatuses()
                ctx.toast(R.string.echo_ai_custom_actions_saved)
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showStyleProfileDialog() {
        val ctx = context ?: return
        val appCtx = ctx.applicationContext
        val pad = ctx.dp(18)
        val layout = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, ctx.dp(8), pad, ctx.dp(4))
        }
        layout.addView(TextView(ctx).apply {
            text = getString(R.string.echo_ai_style_profile_work_label)
            textSize = 12f
        })
        val workInput = EditText(ctx).apply {
            setText(voicePrefs.styleProfileWork.getValue())
            hint = getString(R.string.echo_ai_style_profile_work_hint)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
            minLines = 2
        }.also { layout.addView(it) }

        layout.addView(TextView(ctx).apply {
            text = getString(R.string.echo_ai_style_profile_casual_label)
            textSize = 12f
            setPadding(0, ctx.dp(10), 0, ctx.dp(2))
        })
        val casualInput = EditText(ctx).apply {
            setText(voicePrefs.styleProfileCasual.getValue())
            hint = getString(R.string.echo_ai_style_profile_casual_hint)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE
            minLines = 2
        }.also { layout.addView(it) }

        val dialog = AlertDialog.Builder(ctx)
            .setTitle(R.string.echo_ai_style_profile_title)
            .setView(ScrollView(ctx).apply { addView(layout) })
            .setPositiveButton(android.R.string.ok) { _, _ ->
                voicePrefs.styleProfileWork.setValue(workInput.text?.toString().orEmpty().trim())
                voicePrefs.styleProfileCasual.setValue(casualInput.text?.toString().orEmpty().trim())
                refreshStatuses()
                appCtx.toast(R.string.echo_ai_style_profile_saved)
            }
            .setNeutralButton(R.string.echo_ai_style_profile_summarize_btn, null)
            .setNegativeButton(android.R.string.cancel, null)
            .create()

        var summarizeJob: kotlinx.coroutines.Job? = null
        var summarizeCall: okhttp3.Call? = null
        dialog.setOnDismissListener {
            summarizeCall?.cancel()
            summarizeCall = null
            summarizeJob?.cancel()
            summarizeJob = null
        }
        dialog.setOnShowListener {
            val btn = dialog.getButton(AlertDialog.BUTTON_NEUTRAL)
            btn.setOnClickListener {
                val llmUrl = voicePrefs.llmPrimaryUrl.getValue().trim()
                val llmModel = voicePrefs.llmModel.getValue().trim()
                if (llmUrl.isEmpty() || llmModel.isEmpty()) {
                    appCtx.toast(R.string.echo_ai_panel_need_llm_title)
                    return@setOnClickListener
                }
                btn.isEnabled = false
                btn.setText(R.string.echo_ai_style_profile_summarizing)
                summarizeJob?.cancel()
                summarizeJob = viewLifecycleOwner.lifecycleScope.launch {
                    val samples = withContext(Dispatchers.IO) {
                        EchoPredictionHistoryStore.getInstance(appCtx).queryAllStyleSamples(60)
                    }
                    if (samples.size < 4) {
                        if (dialog.isShowing) {
                            btn.isEnabled = true
                            btn.setText(R.string.echo_ai_style_profile_summarize_btn)
                        }
                        appCtx.toast(R.string.echo_ai_style_profile_not_enough_history)
                        return@launch
                    }
                    val (sysPrompt, userContent) = EchoAiActionCatalog.buildStyleProfileSummaryPrompt(samples)
                    val res = withContext(Dispatchers.IO) {
                        EchoLlmClient(
                            primaryUrl = llmUrl,
                            backupUrl = voicePrefs.llmBackupUrl.getValue().trim(),
                            apiKey = voicePrefs.llmApiKey.getValue(),
                            timeoutSec = voicePrefs.llmTimeoutSec.getValue()
                        ).streamChatCompletion(
                            systemPrompt = sysPrompt,
                            userContent = userContent,
                            model = llmModel,
                            temperature = 0.3,
                            onCallCreated = { summarizeCall = it },
                            onDelta = {}
                        )
                    }
                    summarizeCall = null
                    if (!dialog.isShowing) return@launch
                    btn.isEnabled = true
                    btn.setText(R.string.echo_ai_style_profile_summarize_btn)
                    res.onSuccess { raw ->
                        val (w, c) = EchoAiActionCatalog.parseSummarizedStyleProfiles(raw)
                        if (w.isNotEmpty()) workInput.setText(w)
                        if (c.isNotEmpty()) casualInput.setText(c)
                        appCtx.toast(R.string.echo_ai_style_profile_summarized_toast)
                    }.onFailure { err ->
                        appCtx.toast("总结失败：${err.message ?: err.javaClass.simpleName}")
                    }
                }
            }
        }
        dialog.show()
    }

    private data class RefreshStats(
        val phrases: Int,
        val transitions: Int,
        val installedAsr: Int,
        val installedGrammar: Int,
        val totalBytes: Long,
        val activeAsr: org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelSpec?
    )

    private fun PreferenceCategory.addSwitchPref(
        @StringRes title: Int,
        @StringRes summary: Int,
        pref: ManagedPreference.PBool
    ) {
        addPreference(MySwitchPreference(context).apply {
            key = pref.key
            setTitle(title)
            setSummary(summary)
            setDefaultValue(pref.defaultValue)
            isIconSpaceReserved = false
            isSingleLineTitle = false
            setOnPreferenceChangeListener { _, newValue ->
                pref.setValue((newValue as? Boolean) == true)
                true
            }
        })
    }

    private fun PreferenceCategory.addTextPref(
        @StringRes title: Int,
        pref: ManagedPreference.PString,
        inputType: Int,
        singleLine: Boolean = true
    ) {
        addPreference(EditTextPreference(context).apply {
            key = pref.key
            setTitle(title)
            setDialogTitle(title)
            isIconSpaceReserved = false
            isSingleLineTitle = false
            text = pref.getValue()
            summary = pref.getValue().ifBlank { context.getString(R.string.echo_sync_not_configured) }
            setOnBindEditTextListener { editText ->
                editText.inputType = inputType
                editText.isSingleLine = singleLine
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val trimmed = (newValue as? String).orEmpty().trim()
                pref.setValue(trimmed)
                (preference as EditTextPreference).text = trimmed
                preference.summary = trimmed.ifBlank { context.getString(R.string.echo_sync_not_configured) }
                false
            }
        })
    }

    private fun PreferenceCategory.addBoundedIntPref(
        @StringRes title: Int,
        pref: ManagedPreference.PInt,
        min: Int,
        max: Int,
        unit: String
    ) {
        addPreference(EditTextPreference(context).apply {
            key = "${pref.key}_input"
            isPersistent = false
            setTitle(title)
            setDialogTitle(title)
            isIconSpaceReserved = false
            isSingleLineTitle = false
            val current = pref.getValue().coerceIn(min, max)
            text = current.toString()
            summary = "$current $unit"
            setOnBindEditTextListener { editText ->
                editText.inputType = InputType.TYPE_CLASS_NUMBER
                editText.isSingleLine = true
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val parsed = (newValue as? String)?.trim()?.toIntOrNull()
                if (parsed == null || parsed !in min..max) {
                    context.toast("请输入 $min 至 $max（含）之间的整数")
                    return@setOnPreferenceChangeListener false
                }
                pref.setValue(parsed)
                (preference as EditTextPreference).text = parsed.toString()
                preference.summary = "$parsed $unit"
                false
            }
        })
    }
}
