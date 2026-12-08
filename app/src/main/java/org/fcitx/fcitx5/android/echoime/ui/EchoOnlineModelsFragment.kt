/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import android.text.InputType
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.annotation.StringRes
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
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
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointKind
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointPreset
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlinePresetStore
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.utils.addPreference
import org.fcitx.fcitx5.android.utils.toast
import splitties.dimensions.dp

/**
 * EchoIME 在线模型管理页：
 * 集中管理在线语音识别（ASR）与在线大模型（LLM）的自定义预设端点、内置公开模板与当前生效参数。
 */
class EchoOnlineModelsFragment : PaddingPreferenceFragment() {

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice

    private var asrPresetSwitchPref: Preference? = null
    private var asrPresetManagePref: Preference? = null
    private var asrPrimaryUrlPref: EditTextPreference? = null
    private var asrBackupUrlPref: EditTextPreference? = null
    private var asrApiKeyPref: EditTextPreference? = null
    private var asrModelPref: EditTextPreference? = null
    private var asrLanguagePref: EditTextPreference? = null
    private var asrPromptPref: EditTextPreference? = null
    private var asrTimeoutPref: EditTextPreference? = null
    private var asrStatusPref: Preference? = null

    private var llmPresetSwitchPref: Preference? = null
    private var llmPresetManagePref: Preference? = null
    private var llmPrimaryUrlPref: EditTextPreference? = null
    private var llmBackupUrlPref: EditTextPreference? = null
    private var llmApiKeyPref: EditTextPreference? = null
    private var llmModelPref: EditTextPreference? = null
    private var llmTimeoutPref: EditTextPreference? = null
    private var llmStatusPref: Preference? = null

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addHelpCategory(R.string.echo_voice_asr_category, EchoHelpCatalog.ONLINE_MODELS) {
                asrPresetSwitchPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_online_preset_switch_asr)
                    setOnPreferenceClickListener {
                        showPresetPicker(EchoOnlineEndpointKind.ASR)
                        true
                    }
                }.also { addPreference(it) }

                asrPresetManagePref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_online_preset_manage_asr)
                    setOnPreferenceClickListener {
                        showPresetManager(EchoOnlineEndpointKind.ASR)
                        true
                    }
                }.also { addPreference(it) }

                asrPrimaryUrlPref = addTextPref(
                    title = R.string.echo_voice_asr_primary_url,
                    pref = voicePrefs.asrPrimaryUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
                    clearActivePresetOnEdit = EchoOnlineEndpointKind.ASR
                )
                asrBackupUrlPref = addTextPref(
                    title = R.string.echo_voice_asr_backup_url,
                    pref = voicePrefs.asrBackupUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                asrApiKeyPref = addPasswordPref(
                    title = R.string.echo_voice_api_key,
                    pref = voicePrefs.asrApiKey
                )
                asrModelPref = addTextPref(
                    title = R.string.echo_voice_asr_model,
                    pref = voicePrefs.asrModel,
                    inputType = InputType.TYPE_CLASS_TEXT,
                    clearActivePresetOnEdit = EchoOnlineEndpointKind.ASR
                )
                asrLanguagePref = addTextPref(
                    title = R.string.echo_voice_asr_language,
                    pref = voicePrefs.asrLanguage,
                    inputType = InputType.TYPE_CLASS_TEXT
                )
                asrPromptPref = addTextPref(
                    title = R.string.echo_voice_asr_prompt,
                    pref = voicePrefs.asrPrompt,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                    singleLine = false
                )
                asrTimeoutPref = addBoundedIntPref(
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

            addHelpCategory(R.string.echo_online_llm_category, EchoHelpCatalog.VOICE_LLM) {
                llmPresetSwitchPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_online_preset_switch_llm)
                    setOnPreferenceClickListener {
                        showPresetPicker(EchoOnlineEndpointKind.LLM)
                        true
                    }
                }.also { addPreference(it) }

                llmPresetManagePref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_online_preset_manage_llm)
                    setOnPreferenceClickListener {
                        showPresetManager(EchoOnlineEndpointKind.LLM)
                        true
                    }
                }.also { addPreference(it) }

                llmPrimaryUrlPref = addTextPref(
                    title = R.string.echo_voice_llm_primary_url,
                    pref = voicePrefs.llmPrimaryUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
                    clearActivePresetOnEdit = EchoOnlineEndpointKind.LLM
                )
                llmBackupUrlPref = addTextPref(
                    title = R.string.echo_voice_llm_backup_url,
                    pref = voicePrefs.llmBackupUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                llmApiKeyPref = addPasswordPref(
                    title = R.string.echo_voice_api_key,
                    pref = voicePrefs.llmApiKey
                )
                llmModelPref = addTextPref(
                    title = R.string.echo_voice_llm_model,
                    pref = voicePrefs.llmModel,
                    inputType = InputType.TYPE_CLASS_TEXT,
                    clearActivePresetOnEdit = EchoOnlineEndpointKind.LLM
                )
                llmTimeoutPref = addBoundedIntPref(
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
        }
        syncFieldsFromPrefs()
    }

    override fun onResume() {
        super.onResume()
        syncFieldsFromPrefs()
    }

    private fun syncFieldsFromPrefs() {
        if (!isAdded) return
        val ctx = requireContext()
        val customs = EchoOnlinePresetStore.loadCustom(voicePrefs)
        val customAsrCount = customs.count { it.kind == EchoOnlineEndpointKind.ASR }
        val customLlmCount = customs.count { it.kind == EchoOnlineEndpointKind.LLM }

        asrPresetSwitchPref?.summary = EchoOnlinePresetStore.describeActiveEndpoint(voicePrefs, EchoOnlineEndpointKind.ASR)
        asrPresetManagePref?.summary = getString(R.string.echo_online_preset_manage_summary, customAsrCount)

        llmPresetSwitchPref?.summary = EchoOnlinePresetStore.describeActiveEndpoint(voicePrefs, EchoOnlineEndpointKind.LLM)
        llmPresetManagePref?.summary = getString(R.string.echo_online_preset_manage_summary, customLlmCount)

        syncTextPref(asrPrimaryUrlPref, voicePrefs.asrPrimaryUrl.getValue(), ctx)
        syncTextPref(asrBackupUrlPref, voicePrefs.asrBackupUrl.getValue(), ctx)
        syncPasswordPref(asrApiKeyPref, voicePrefs.asrApiKey.getValue(), ctx)
        syncTextPref(asrModelPref, voicePrefs.asrModel.getValue(), ctx)
        syncTextPref(asrLanguagePref, voicePrefs.asrLanguage.getValue(), ctx)
        syncTextPref(asrPromptPref, voicePrefs.asrPrompt.getValue(), ctx)
        syncIntPref(asrTimeoutPref, voicePrefs.asrTimeoutSec.getValue().coerceIn(5, 120), "s")
        asrStatusPref?.summary = voicePrefs.asrLastStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }

        syncTextPref(llmPrimaryUrlPref, voicePrefs.llmPrimaryUrl.getValue(), ctx)
        syncTextPref(llmBackupUrlPref, voicePrefs.llmBackupUrl.getValue(), ctx)
        syncPasswordPref(llmApiKeyPref, voicePrefs.llmApiKey.getValue(), ctx)
        syncTextPref(llmModelPref, voicePrefs.llmModel.getValue(), ctx)
        syncIntPref(llmTimeoutPref, voicePrefs.llmTimeoutSec.getValue().coerceIn(5, 120), "s")
        llmStatusPref?.summary = voicePrefs.llmLastStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }
    }

    private fun syncTextPref(pref: EditTextPreference?, value: String, ctx: android.content.Context) {
        if (pref == null) return
        pref.text = value
        pref.summary = value.ifBlank { ctx.getString(R.string.echo_sync_not_configured) }
    }

    private fun syncPasswordPref(pref: EditTextPreference?, value: String, ctx: android.content.Context) {
        if (pref == null) return
        pref.text = value
        pref.summary = if (value.isEmpty()) {
            ctx.getString(R.string.echo_sync_not_configured)
        } else {
            ctx.getString(R.string.echo_sync_password_set)
        }
    }

    private fun syncIntPref(pref: EditTextPreference?, value: Int, unit: String) {
        if (pref == null) return
        pref.text = value.toString()
        pref.summary = "$value $unit"
    }

    private fun showPresetPicker(kind: EchoOnlineEndpointKind) {
        val ctx = context ?: return
        val customs = EchoOnlinePresetStore.loadCustom(voicePrefs)
        val all = EchoOnlinePresetStore.allPresetsFor(kind, customs)
        val activeId = when (kind) {
            EchoOnlineEndpointKind.ASR -> voicePrefs.activeAsrPresetId.getValue()
            EchoOnlineEndpointKind.LLM -> voicePrefs.activeLlmPresetId.getValue()
        }
        val labels = all.map { preset ->
            val tag = if (preset.builtIn) "模板" else "自定义"
            val modelSuffix = if (preset.model.isNotBlank()) " · ${preset.model}" else ""
            "[$tag] ${preset.name}$modelSuffix"
        }.toTypedArray()
        val checked = all.indexOfFirst { it.id == activeId }

        AlertDialog.Builder(ctx)
            .setTitle(
                if (kind == EchoOnlineEndpointKind.ASR) R.string.echo_online_preset_switch_asr
                else R.string.echo_online_preset_switch_llm
            )
            .setSingleChoiceItems(labels, checked) { dialog, which ->
                dialog.dismiss()
                val chosen = all[which]
                val needKey = when (kind) {
                    EchoOnlineEndpointKind.ASR -> EchoOnlinePresetStore.applyAsrPreset(voicePrefs, chosen)
                    EchoOnlineEndpointKind.LLM -> EchoOnlinePresetStore.applyLlmPreset(voicePrefs, chosen)
                }
                syncFieldsFromPrefs()
                if (needKey) {
                    ctx.toast(getString(R.string.echo_online_preset_applied_need_key, chosen.name))
                } else {
                    ctx.toast(getString(R.string.echo_online_preset_applied, chosen.name))
                }
            }
            .setNeutralButton(R.string.echo_online_preset_save_current) { _, _ ->
                showSaveCurrentPresetDialog(kind)
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showPresetManager(kind: EchoOnlineEndpointKind) {
        val ctx = context ?: return
        val customs = EchoOnlinePresetStore.loadCustom(voicePrefs).filter { it.kind == kind }
        val items = mutableListOf(
            getString(R.string.echo_online_preset_save_current),
            getString(R.string.echo_online_preset_create_new)
        )
        customs.forEach { preset ->
            val host = EchoOnlineEndpointCatalog.extractHost(preset.primaryUrl).ifEmpty { preset.primaryUrl }
            items.add("${preset.name}（$host）")
        }

        AlertDialog.Builder(ctx)
            .setTitle(
                if (kind == EchoOnlineEndpointKind.ASR) R.string.echo_online_preset_manage_asr
                else R.string.echo_online_preset_manage_llm
            )
            .setItems(items.toTypedArray()) { _, which ->
                when (which) {
                    0 -> showSaveCurrentPresetDialog(kind)
                    1 -> showEditCustomPresetDialog(kind, existing = null)
                    else -> {
                        val target = customs[which - 2]
                        showCustomPresetActions(target)
                    }
                }
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showSaveCurrentPresetDialog(kind: EchoOnlineEndpointKind) {
        val ctx = context ?: return
        val currentUrl = when (kind) {
            EchoOnlineEndpointKind.ASR -> voicePrefs.asrPrimaryUrl.getValue().trim()
            EchoOnlineEndpointKind.LLM -> voicePrefs.llmPrimaryUrl.getValue().trim()
        }
        if (!EchoOnlineEndpointCatalog.isValidHttpUrl(currentUrl)) {
            ctx.toast(R.string.echo_online_preset_invalid_url)
            return
        }
        val input = EditText(ctx).apply {
            isSingleLine = true
            hint = getString(R.string.echo_online_preset_name_hint)
            val suggested = EchoOnlineEndpointCatalog.extractHost(currentUrl)
            setText(suggested)
            setSelection(text.length)
        }
        val container = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            val pad = ctx.dp(20)
            setPadding(pad, ctx.dp(12), pad, 0)
            addView(input)
        }
        AlertDialog.Builder(ctx)
            .setTitle(R.string.echo_online_preset_save_current)
            .setView(container)
            .setPositiveButton(android.R.string.ok) { _, _ ->
                val name = input.text?.toString().orEmpty().trim()
                if (name.isEmpty()) {
                    ctx.toast(R.string.echo_online_preset_name_required)
                    return@setPositiveButton
                }
                val existingSameName = EchoOnlinePresetStore.loadCustom(voicePrefs)
                    .firstOrNull { it.kind == kind && it.name == name }
                val snapshot = EchoOnlinePresetStore.snapshotCurrentAsPreset(
                    voicePrefs = voicePrefs,
                    kind = kind,
                    name = name,
                    existingId = existingSameName?.id
                )
                val saved = EchoOnlinePresetStore.saveCustom(voicePrefs, snapshot)
                when (kind) {
                    EchoOnlineEndpointKind.ASR -> voicePrefs.activeAsrPresetId.setValue(saved.id)
                    EchoOnlineEndpointKind.LLM -> voicePrefs.activeLlmPresetId.setValue(saved.id)
                }
                syncFieldsFromPrefs()
                ctx.toast(getString(R.string.echo_online_preset_saved, saved.name))
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

    private fun showCustomPresetActions(preset: EchoOnlineEndpointPreset) {
        val ctx = context ?: return
        val actions = arrayOf(
            getString(R.string.echo_online_preset_action_apply),
            getString(R.string.echo_online_preset_action_edit),
            getString(R.string.echo_online_preset_action_delete)
        )
        AlertDialog.Builder(ctx)
            .setTitle(preset.name)
            .setItems(actions) { _, which ->
                when (which) {
                    0 -> {
                        when (preset.kind) {
                            EchoOnlineEndpointKind.ASR -> EchoOnlinePresetStore.applyAsrPreset(voicePrefs, preset)
                            EchoOnlineEndpointKind.LLM -> EchoOnlinePresetStore.applyLlmPreset(voicePrefs, preset)
                        }
                        syncFieldsFromPrefs()
                        ctx.toast(getString(R.string.echo_online_preset_applied, preset.name))
                    }
                    1 -> showEditCustomPresetDialog(preset.kind, existing = preset)
                    2 -> {
                        AlertDialog.Builder(ctx)
                            .setTitle(R.string.echo_online_preset_action_delete)
                            .setMessage(getString(R.string.echo_online_preset_delete_confirm, preset.name))
                            .setPositiveButton(android.R.string.ok) { _, _ ->
                                EchoOnlinePresetStore.removeCustom(voicePrefs, preset.id)
                                syncFieldsFromPrefs()
                                ctx.toast(R.string.echo_online_preset_deleted)
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                    }
                }
            }
            .show()
    }

    private fun showEditCustomPresetDialog(
        kind: EchoOnlineEndpointKind,
        existing: EchoOnlineEndpointPreset?
    ) {
        val ctx = context ?: return
        val pad = ctx.dp(18)
        val layout = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(pad, ctx.dp(8), pad, ctx.dp(4))
        }

        fun addField(label: String, initial: String, inputType: Int, hint: String = ""): EditText {
            layout.addView(TextView(ctx).apply {
                text = label
                textSize = 12f
                setPadding(0, ctx.dp(6), 0, ctx.dp(2))
            })
            return EditText(ctx).apply {
                setText(initial)
                this.hint = hint
                this.inputType = inputType
                isSingleLine = true
            }.also { layout.addView(it) }
        }

        val nameInput = addField(
            getString(R.string.echo_online_preset_field_name),
            existing?.name.orEmpty(),
            InputType.TYPE_CLASS_TEXT,
            getString(R.string.echo_online_preset_name_hint)
        )
        val primaryInput = addField(
            getString(
                if (kind == EchoOnlineEndpointKind.ASR) R.string.echo_voice_asr_primary_url
                else R.string.echo_voice_llm_primary_url
            ),
            existing?.primaryUrl.orEmpty(),
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI,
            "https://api.example.com/v1"
        )
        val backupInput = addField(
            getString(
                if (kind == EchoOnlineEndpointKind.ASR) R.string.echo_voice_asr_backup_url
                else R.string.echo_voice_llm_backup_url
            ),
            existing?.backupUrl.orEmpty(),
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
        )
        val keyInput = addField(
            getString(R.string.echo_voice_api_key),
            existing?.apiKey.orEmpty(),
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        )
        val modelInput = addField(
            getString(
                if (kind == EchoOnlineEndpointKind.ASR) R.string.echo_voice_asr_model
                else R.string.echo_voice_llm_model
            ),
            existing?.model.orEmpty(),
            InputType.TYPE_CLASS_TEXT
        )
        val langInput = if (kind == EchoOnlineEndpointKind.ASR) {
            addField(
                getString(R.string.echo_voice_asr_language),
                existing?.language ?: "zh",
                InputType.TYPE_CLASS_TEXT
            )
        } else {
            null
        }
        val timeoutInput = addField(
            getString(R.string.echo_voice_timeout),
            (existing?.timeoutSec ?: if (kind == EchoOnlineEndpointKind.ASR) 25 else 20).toString(),
            InputType.TYPE_CLASS_NUMBER
        )

        val scroll = ScrollView(ctx).apply { addView(layout) }
        AlertDialog.Builder(ctx)
            .setTitle(
                if (existing == null) R.string.echo_online_preset_create_new
                else R.string.echo_online_preset_action_edit
            )
            .setView(scroll)
            .setPositiveButton(android.R.string.ok) { _, _ ->
                val name = nameInput.text?.toString().orEmpty().trim()
                val primary = primaryInput.text?.toString().orEmpty().trim()
                val backup = backupInput.text?.toString().orEmpty().trim()
                if (name.isEmpty()) {
                    ctx.toast(R.string.echo_online_preset_name_required)
                    return@setPositiveButton
                }
                if (!EchoOnlineEndpointCatalog.isValidHttpUrl(primary)) {
                    ctx.toast(R.string.echo_online_preset_invalid_url)
                    return@setPositiveButton
                }
                if (backup.isNotEmpty() && !EchoOnlineEndpointCatalog.isValidHttpUrl(backup)) {
                    ctx.toast(R.string.echo_online_preset_invalid_url)
                    return@setPositiveButton
                }
                val timeout = timeoutInput.text?.toString()?.trim()?.toIntOrNull()?.coerceIn(5, 120)
                    ?: if (kind == EchoOnlineEndpointKind.ASR) 25 else 20
                val draft = EchoOnlineEndpointPreset(
                    id = existing?.id.orEmpty(),
                    kind = kind,
                    name = name,
                    primaryUrl = primary,
                    backupUrl = backup,
                    apiKey = keyInput.text?.toString().orEmpty().trim(),
                    model = modelInput.text?.toString().orEmpty().trim(),
                    language = langInput?.text?.toString().orEmpty().trim(),
                    prompt = existing?.prompt.orEmpty(),
                    timeoutSec = timeout,
                    builtIn = false
                )
                val saved = EchoOnlinePresetStore.saveCustom(voicePrefs, draft)
                val isCurrentlyActive = when (kind) {
                    EchoOnlineEndpointKind.ASR -> voicePrefs.activeAsrPresetId.getValue() == saved.id
                    EchoOnlineEndpointKind.LLM -> voicePrefs.activeLlmPresetId.getValue() == saved.id
                }
                if (isCurrentlyActive) {
                    when (kind) {
                        EchoOnlineEndpointKind.ASR -> EchoOnlinePresetStore.applyAsrPreset(voicePrefs, saved)
                        EchoOnlineEndpointKind.LLM -> EchoOnlinePresetStore.applyLlmPreset(voicePrefs, saved)
                    }
                }
                syncFieldsFromPrefs()
                ctx.toast(getString(R.string.echo_online_preset_saved, saved.name))
            }
            .setNegativeButton(android.R.string.cancel, null)
            .show()
    }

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
            if (isAdded) syncFieldsFromPrefs()
            appCtx.toast(text)
        }
    }

    private fun PreferenceCategory.addTextPref(
        @StringRes title: Int,
        pref: ManagedPreference.PString,
        inputType: Int,
        singleLine: Boolean = true,
        clearActivePresetOnEdit: EchoOnlineEndpointKind? = null
    ): EditTextPreference {
        return EditTextPreference(context).apply {
            key = pref.key
            setTitle(title)
            setDialogTitle(title)
            isIconSpaceReserved = false
            isSingleLineTitle = false
            setOnBindEditTextListener { editText ->
                editText.inputType = inputType
                editText.isSingleLine = singleLine
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val trimmed = (newValue as? String).orEmpty().trim()
                pref.setValue(trimmed)
                if (clearActivePresetOnEdit == EchoOnlineEndpointKind.ASR) {
                    voicePrefs.activeAsrPresetId.setValue("")
                } else if (clearActivePresetOnEdit == EchoOnlineEndpointKind.LLM) {
                    voicePrefs.activeLlmPresetId.setValue("")
                }
                (preference as EditTextPreference).text = trimmed
                preference.summary = trimmed.ifBlank { context.getString(R.string.echo_sync_not_configured) }
                syncFieldsFromPrefs()
                false
            }
        }.also { addPreference(it) }
    }

    private fun PreferenceCategory.addPasswordPref(
        @StringRes title: Int,
        pref: ManagedPreference.PString
    ): EditTextPreference {
        return EditTextPreference(context).apply {
            key = pref.key
            setTitle(title)
            setDialogTitle(title)
            isIconSpaceReserved = false
            isSingleLineTitle = false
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
        }.also { addPreference(it) }
    }

    private fun PreferenceCategory.addBoundedIntPref(
        @StringRes title: Int,
        pref: ManagedPreference.PInt,
        min: Int,
        max: Int,
        unit: String
    ): EditTextPreference {
        return EditTextPreference(context).apply {
            key = "${pref.key}_input"
            isPersistent = false
            setTitle(title)
            setDialogTitle(title)
            isIconSpaceReserved = false
            isSingleLineTitle = false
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
        }.also { addPreference(it) }
    }
}
