/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import android.text.InputType
import androidx.annotation.StringRes
import androidx.lifecycle.lifecycleScope
import androidx.preference.EditTextPreference
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.echoime.rime.RimeBootstrap
import org.fcitx.fcitx5.android.echoime.rime.RimeSyncController
import org.fcitx.fcitx5.android.echoime.sync.EchoSyncEndpoints
import org.fcitx.fcitx5.android.echoime.sync.RimeSyncWorker
import org.fcitx.fcitx5.android.echoime.sync.RimeWebDavSyncEngine
import org.fcitx.fcitx5.android.echoime.sync.SyncClipboardCoordinator
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.modified.MySwitchPreference
import org.fcitx.fcitx5.android.utils.addCategory
import org.fcitx.fcitx5.android.utils.addPreference
import org.fcitx.fcitx5.android.utils.toast

/**
 * EchoIME 云同步设置页：
 * 仅调用 echoime/sync/、echoime/rime/ 公开入口与 AppPrefs，不直接执行网络请求或磁盘操作。
 */
class EchoSyncSettingsFragment : PaddingPreferenceFragment() {

    private val echoPrefs get() = AppPrefs.getInstance().echoSync

    private var serverTestPref: Preference? = null
    private var scPullPref: Preference? = null
    private var rimeSyncPref: Preference? = null

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        EchoSyncEndpoints.ensureMigrated(echoPrefs)
        rebuildPreferences()
    }

    private fun rebuildPreferences() {
        val ctx = requireContext()
        val useSeparate = echoPrefs.useSeparateEndpoints.getValue()
        val scOn = echoPrefs.scEnabled.getValue()
        val rimeOn = echoPrefs.rimeSyncEnabled.getValue()
        serverTestPref = null
        scPullPref = null
        rimeSyncPref = null

        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addHelpCategory(R.string.echo_sync_server_category, EchoHelpCatalog.SYNC_CLIPBOARD) {
                addTextPref(
                    title = R.string.echo_sync_server_primary_url,
                    pref = echoPrefs.serverPrimaryUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                ) {
                    RimeSyncWorker.syncScheduleFromPrefs(ctx)
                }
                addTextPref(
                    title = R.string.echo_sync_server_username,
                    pref = echoPrefs.serverUsername,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                )
                addPasswordPref(
                    title = R.string.echo_sync_server_password,
                    pref = echoPrefs.serverPassword
                )
                serverTestPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    isSingleLineTitle = false
                    setTitle(R.string.echo_sync_server_test)
                    summary = echoPrefs.serverLastStatus.getValue()
                        .ifBlank { getString(R.string.echo_sync_status_none) }
                    setOnPreferenceClickListener {
                        runAsyncAction(serverTestPref) {
                            EchoSyncEndpoints.testUnifiedConnection(echoPrefs)
                        }
                        true
                    }
                }.also { addPreference(it) }
            }

            addHelpCategory(R.string.echo_sc_category, EchoHelpCatalog.SYNC_CLIPBOARD) {
                addSwitchPref(
                    title = R.string.echo_sc_enabled,
                    summary = R.string.echo_sc_enabled_summary,
                    pref = echoPrefs.scEnabled
                ) {
                    rebuildPreferences()
                }
                if (scOn) {
                    addSwitchPref(
                        title = R.string.echo_sc_auto_push,
                        summary = R.string.echo_sc_auto_push_summary,
                        pref = echoPrefs.scAutoPush
                    )
                    addBoundedIntPref(
                        title = R.string.echo_sc_poll_interval,
                        pref = echoPrefs.scPollIntervalSec,
                        min = 2,
                        max = 300,
                        unit = "s"
                    )
                    addSwitchPref(
                        title = R.string.echo_sc_download_files,
                        summary = R.string.echo_sc_download_files_summary,
                        pref = echoPrefs.scDownloadFiles
                    )
                    scPullPref = Preference(ctx).apply {
                        isIconSpaceReserved = false
                        isSingleLineTitle = false
                        setTitle(R.string.echo_sc_pull_now)
                        summary = echoPrefs.scLastStatus.getValue()
                            .ifBlank { getString(R.string.echo_sync_status_none) }
                        setOnPreferenceClickListener {
                            runAsyncAction(scPullPref) {
                                SyncClipboardCoordinator.pullNow()
                            }
                            true
                        }
                    }.also { addPreference(it) }
                }
            }

            addHelpCategory(R.string.echo_rime_category, EchoHelpCatalog.SYNC_RIME_WEBDAV) {
                addSwitchPref(
                    title = R.string.echo_rime_enabled,
                    summary = R.string.echo_rime_enabled_summary,
                    pref = echoPrefs.rimeSyncEnabled
                ) {
                    RimeSyncWorker.syncScheduleFromPrefs(ctx)
                    rebuildPreferences()
                }
                if (rimeOn) {
                    addBoundedIntPref(
                        title = R.string.echo_rime_sync_interval,
                        pref = echoPrefs.rimeSyncIntervalMin,
                        min = 15,
                        max = 1440,
                        unit = "min"
                    ) {
                        RimeSyncWorker.syncScheduleFromPrefs(ctx)
                    }
                    rimeSyncPref = Preference(ctx).apply {
                        isIconSpaceReserved = false
                        isSingleLineTitle = false
                        setTitle(R.string.echo_rime_sync_now)
                        summary = echoPrefs.rimeLastSyncStatus.getValue()
                            .ifBlank { getString(R.string.echo_sync_status_none) }
                        setOnPreferenceClickListener {
                            runAsyncAction(rimeSyncPref) {
                                RimeWebDavSyncEngine.syncNow().map { it.toDisplayText() }
                            }
                            true
                        }
                    }.also { addPreference(it) }
                }
            }

            addCategory(R.string.echo_sync_advanced_category) {
                addTextPref(
                    title = R.string.echo_sync_server_backup_url,
                    pref = echoPrefs.serverBackupUrl,
                    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                )
                addDeviceIdPref()
                addSwitchPref(
                    title = R.string.echo_sync_use_separate,
                    summary = R.string.echo_sync_use_separate_summary,
                    pref = echoPrefs.useSeparateEndpoints
                ) {
                    RimeSyncWorker.syncScheduleFromPrefs(ctx)
                    rebuildPreferences()
                }
                if (useSeparate) {
                    addTextPref(
                        title = R.string.echo_sc_primary_url,
                        pref = echoPrefs.scPrimaryUrl,
                        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                    )
                    addTextPref(
                        title = R.string.echo_sc_backup_url,
                        pref = echoPrefs.scBackupUrl,
                        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                    )
                    addTextPref(
                        title = R.string.echo_sc_username,
                        pref = echoPrefs.scUsername,
                        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                    )
                    addPasswordPref(
                        title = R.string.echo_sc_password,
                        pref = echoPrefs.scPassword
                    )
                    addPreference(R.string.echo_sc_test_connection) {
                        runAsyncAction(scPullPref) {
                            SyncClipboardCoordinator.testConnection()
                        }
                    }
                    addTextPref(
                        title = R.string.echo_rime_primary_url,
                        pref = echoPrefs.rimePrimaryUrl,
                        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                    ) {
                        RimeSyncWorker.syncScheduleFromPrefs(ctx)
                    }
                    addTextPref(
                        title = R.string.echo_rime_backup_url,
                        pref = echoPrefs.rimeBackupUrl,
                        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
                    )
                    addTextPref(
                        title = R.string.echo_rime_username,
                        pref = echoPrefs.rimeUsername,
                        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                    )
                    addPasswordPref(
                        title = R.string.echo_rime_password,
                        pref = echoPrefs.rimePassword
                    )
                    addPreference(R.string.echo_rime_test_connection) {
                        runAsyncAction(rimeSyncPref) {
                            RimeWebDavSyncEngine.testConnection()
                        }
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshStatuses()
    }

    private fun refreshStatuses() {
        if (!isAdded) return
        serverTestPref?.summary = echoPrefs.serverLastStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }
        scPullPref?.summary = echoPrefs.scLastStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }
        rimeSyncPref?.summary = echoPrefs.rimeLastSyncStatus.getValue()
            .ifBlank { getString(R.string.echo_sync_status_none) }
    }

    private fun runAsyncAction(
        statusPref: Preference?,
        action: suspend () -> Result<String>
    ) {
        val appCtx = context?.applicationContext ?: return
        statusPref?.summary = getString(R.string.echo_sync_in_progress)
        viewLifecycleOwner.lifecycleScope.launch {
            val result = action()
            if (isAdded) {
                refreshStatuses()
            }
            result.onSuccess { msg ->
                appCtx.toast(msg)
            }.onFailure { err ->
                appCtx.toast(err.message ?: err.javaClass.simpleName)
            }
        }
    }

    private fun PreferenceCategory.addSwitchPref(
        @StringRes title: Int,
        @StringRes summary: Int,
        pref: ManagedPreference.PBool,
        onChanged: (() -> Unit)? = null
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
                onChanged?.invoke()
                true
            }
        })
    }

    private fun PreferenceCategory.addTextPref(
        @StringRes title: Int,
        pref: ManagedPreference.PString,
        inputType: Int,
        onChanged: (() -> Unit)? = null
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
                editText.setSingleLine(true)
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val trimmed = (newValue as? String).orEmpty().trim()
                pref.setValue(trimmed)
                (preference as EditTextPreference).text = trimmed
                preference.summary = trimmed.ifBlank { context.getString(R.string.echo_sync_not_configured) }
                onChanged?.invoke()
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
            summary = formatPasswordSummary(pref.getValue())
            setOnBindEditTextListener { editText ->
                editText.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                editText.setSingleLine(true)
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val value = (newValue as? String).orEmpty()
                pref.setValue(value)
                (preference as EditTextPreference).text = value
                preference.summary = formatPasswordSummary(value)
                false
            }
        })
    }

    private fun PreferenceCategory.addDeviceIdPref() {
        val currentId = RimeBootstrap.readInstallationId()
            ?: echoPrefs.rimeDeviceId.getValue().ifBlank { RimeBootstrap.generateDefaultInstallationId() }
        if (echoPrefs.rimeDeviceId.getValue() != currentId) {
            echoPrefs.rimeDeviceId.setValue(currentId)
        }
        addPreference(EditTextPreference(context).apply {
            key = echoPrefs.rimeDeviceId.key
            setTitle(R.string.echo_rime_device_id)
            setDialogTitle(R.string.echo_rime_device_id)
            isIconSpaceReserved = false
            isSingleLineTitle = false
            text = currentId
            summary = currentId
            setOnBindEditTextListener { editText ->
                editText.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                editText.setSingleLine(true)
            }
            setOnPreferenceChangeListener { preference, newValue ->
                val candidate = (newValue as? String).orEmpty().trim()
                RimeBootstrap.updateInstallationId(candidate)
                    .onSuccess { updated ->
                        echoPrefs.rimeDeviceId.setValue(updated)
                        (preference as EditTextPreference).text = updated
                        preference.summary = updated
                        context.toast("设备 ID 已更新：$updated")
                    }
                    .onFailure { err ->
                        context.toast(err.message ?: "设备 ID 格式无效")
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
        unit: String,
        onChanged: (() -> Unit)? = null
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
                editText.setSingleLine(true)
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
                onChanged?.invoke()
                false
            }
        })
    }

    private fun formatPasswordSummary(value: String): String {
        return if (value.isEmpty()) {
            getString(R.string.echo_sync_not_configured)
        } else {
            getString(R.string.echo_sync_password_set)
        }
    }
}
