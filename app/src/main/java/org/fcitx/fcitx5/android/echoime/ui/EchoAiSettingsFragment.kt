/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Bundle
import android.text.InputType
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
import org.fcitx.fcitx5.android.echoime.ai.EchoAsrClient
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionHistoryStore
import org.fcitx.fcitx5.android.echoime.voice.EchoOfflineAsrClient
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.modified.MySwitchPreference
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.addPreference
import org.fcitx.fcitx5.android.utils.toast

/**
 * EchoIME 语音与 AI 设置页：
 * 全可配置 ASR（OpenAI /audio/transcriptions 兼容）与可选 LLM 语音润色（/chat/completions），
 * 仅调用 echoime/ai/ 与 AppPrefs。
 */
class EchoAiSettingsFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice
    private val predPrefs get() = AppPrefs.getInstance().echoPrediction
    private val keyboardPrefs get() = AppPrefs.getInstance().keyboard

    private var micPermPref: Preference? = null
    private var asrModePref: Preference? = null
    private var offlineAsrModelPref: Preference? = null
    private var offlineModelsEntryPref: Preference? = null
    private var asrStatusPref: Preference? = null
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

                offlineAsrModelPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_offline_model_title)
                    setOnPreferenceClickListener {
                        showOfflineAsrModelPicker()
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

            addHelpCategory(R.string.echo_voice_asr_category, EchoHelpCatalog.VOICE_ASR) {
                addTextPref(
                    title = R.string.echo_voice_asr_primary_url,
                    pref = voicePrefs.asrPrimaryUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                addTextPref(
                    title = R.string.echo_voice_asr_backup_url,
                    pref = voicePrefs.asrBackupUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                addPasswordPref(
                    title = R.string.echo_voice_api_key,
                    pref = voicePrefs.asrApiKey
                )
                addTextPref(
                    title = R.string.echo_voice_asr_model,
                    pref = voicePrefs.asrModel,
                    inputType = InputType.TYPE_CLASS_TEXT
                )
                addTextPref(
                    title = R.string.echo_voice_asr_language,
                    pref = voicePrefs.asrLanguage,
                    inputType = InputType.TYPE_CLASS_TEXT
                )
                addTextPref(
                    title = R.string.echo_voice_asr_prompt,
                    pref = voicePrefs.asrPrompt,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                    singleLine = false
                )
                addBoundedIntPref(
                    title = R.string.echo_voice_timeout,
                    pref = voicePrefs.asrTimeoutSec,
                    min = 5,
                    max = 120,
                    unit = "s"
                )
                addPreference(R.string.echo_voice_test_connection) {
                    runAsyncTest(asrStatusPref, voicePrefs.asrLastStatus) {
                        EchoAsrClient(
                            primaryUrl = voicePrefs.asrPrimaryUrl.getValue(),
                            backupUrl = voicePrefs.asrBackupUrl.getValue(),
                            apiKey = voicePrefs.asrApiKey.getValue(),
                            timeoutSec = voicePrefs.asrTimeoutSec.getValue()
                        ).testConnection()
                    }
                }
                asrStatusPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_status)
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_voice_llm_category, EchoHelpCatalog.VOICE_LLM) {
                addSwitchPref(
                    title = R.string.echo_voice_llm_enabled,
                    summary = R.string.echo_voice_llm_enabled_summary,
                    pref = voicePrefs.llmPostProcessEnabled
                )
                addTextPref(
                    title = R.string.echo_voice_llm_primary_url,
                    pref = voicePrefs.llmPrimaryUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                addTextPref(
                    title = R.string.echo_voice_llm_backup_url,
                    pref = voicePrefs.llmBackupUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                addPasswordPref(
                    title = R.string.echo_voice_api_key,
                    pref = voicePrefs.llmApiKey
                )
                addTextPref(
                    title = R.string.echo_voice_llm_model,
                    pref = voicePrefs.llmModel,
                    inputType = InputType.TYPE_CLASS_TEXT
                )
                addTextPref(
                    title = R.string.echo_voice_llm_prompt,
                    pref = voicePrefs.llmSystemPrompt,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                    singleLine = false
                )
                addBoundedIntPref(
                    title = R.string.echo_voice_timeout,
                    pref = voicePrefs.llmTimeoutSec,
                    min = 5,
                    max = 120,
                    unit = "s"
                )
                addPreference(R.string.echo_voice_test_connection) {
                    runAsyncTest(llmStatusPref, voicePrefs.llmLastStatus) {
                        EchoLlmClient(
                            primaryUrl = voicePrefs.llmPrimaryUrl.getValue(),
                            backupUrl = voicePrefs.llmBackupUrl.getValue(),
                            apiKey = voicePrefs.llmApiKey.getValue(),
                            timeoutSec = voicePrefs.llmTimeoutSec.getValue()
                        ).testConnection()
                    }
                }
                llmStatusPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_voice_status)
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_pred_category, EchoHelpCatalog.SMART_PREDICTION) {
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
                offlineAsrModelPref?.summary = activeAsr?.displayName
                    ?: getString(R.string.echo_voice_offline_model_none)
                offlineModelsEntryPref?.summary = getString(
                    R.string.echo_offline_models_entry_summary,
                    installedAsr,
                    installedGrammar,
                    EchoOfflineModelsFragment.formatMb(totalBytes)
                )
            }
        }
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

    private data class RefreshStats(
        val phrases: Int,
        val transitions: Int,
        val installedAsr: Int,
        val installedGrammar: Int,
        val totalBytes: Long,
        val activeAsr: org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelSpec?
    )

    private fun runAsyncTest(
        statusPref: Preference?,
        statusStore: ManagedPreference.PString,
        block: () -> Result<String>
    ) {
        val appCtx = context?.applicationContext ?: return
        statusPref?.summary = getString(R.string.echo_sync_in_progress)
        viewLifecycleOwner.lifecycleScope.launch {
            val res = withContext(Dispatchers.IO) { block() }
            val text = res.fold(
                onSuccess = { it },
                onFailure = { "测试失败：${it.message ?: it.javaClass.simpleName}" }
            )
            statusStore.setValue(text)
            if (isAdded) refreshStatuses()
            appCtx.toast(text)
        }
    }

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

    private fun PreferenceCategory.addPasswordPref(
        @StringRes title: Int,
        pref: ManagedPreference.PString
    ) {
        addPreference(EditTextPreference(context).apply {
            key = pref.key
            setTitle(title)
            setDialogTitle(title)
            isIconSpaceReserved = false
            isSingleLineTitle = false
            text = pref.getValue()
            summary = if (pref.getValue().isEmpty()) {
                context.getString(R.string.echo_sync_not_configured)
            } else {
                context.getString(R.string.echo_sync_password_set)
            }
            setOnBindEditTextListener { editText ->
                editText.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                editText.isSingleLine = true
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val value = (newValue as? String).orEmpty().trim()
                pref.setValue(value)
                (preference as EditTextPreference).text = value
                preference.summary = if (value.isEmpty()) {
                    context.getString(R.string.echo_sync_not_configured)
                } else {
                    context.getString(R.string.echo_sync_password_set)
                }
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
