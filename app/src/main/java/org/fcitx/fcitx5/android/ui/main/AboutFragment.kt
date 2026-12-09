/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.ui.main

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.EditText
import android.widget.Toast
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.SwitchPreferenceCompat
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.BuildConfig
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.ui.EchoUpdateDialog
import org.fcitx.fcitx5.android.echoime.update.EchoUpdateManager
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.Const
import org.fcitx.fcitx5.android.utils.addCategory
import org.fcitx.fcitx5.android.utils.addPreference
import org.fcitx.fcitx5.android.utils.formatDateTime
import org.fcitx.fcitx5.android.utils.navigateWithAnim

class AboutFragment : PaddingPreferenceFragment() {

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        preferenceScreen = preferenceManager.createPreferenceScreen(requireContext()).apply {
            addPreference(R.string.privacy_policy) {
                startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(Const.privacyPolicyUrl)))
            }
            addPreference(
                R.string.open_source_licenses,
                R.string.licenses_of_third_party_libraries
            ) {
                navigateWithAnim(SettingsRoute.License)
            }
            addPreference(R.string.source_code, R.string.github_repo) {
                startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(Const.githubRepo)))
            }
            addPreference(R.string.license, Const.licenseSpdxId) {
                startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(Const.licenseUrl)))
            }
            addCategory(R.string.version) {
                isIconSpaceReserved = false
                addPreference(R.string.current_version, Const.versionName)
                val checkPref = androidx.preference.Preference(requireContext()).apply {
                    setTitle(R.string.echo_update_check)
                    summary = EchoUpdateManager.availableUpdate.value?.let { "发现新版本 v${it.versionName}" }
                        ?: getString(R.string.echo_update_latest)
                    isIconSpaceReserved = false
                    setOnPreferenceClickListener {
                        val appCtx = this@AboutFragment.context ?: return@setOnPreferenceClickListener true
                        Toast.makeText(appCtx, "正在检查更新…", Toast.LENGTH_SHORT).show()
                        viewLifecycleOwner.lifecycleScope.launch {
                            EchoUpdateManager.checkNow(force = true).onSuccess { upd ->
                                val ctx = this@AboutFragment.context ?: return@onSuccess
                                if (upd != null) {
                                    summary = "发现新版本 v${upd.versionName}"
                                    EchoUpdateDialog.show(ctx, viewLifecycleOwner.lifecycleScope, upd)
                                } else {
                                    summary = ctx.getString(R.string.echo_update_latest)
                                    Toast.makeText(ctx, R.string.echo_update_latest, Toast.LENGTH_SHORT).show()
                                }
                            }.onFailure { err ->
                                val ctx = this@AboutFragment.context ?: return@onFailure
                                Toast.makeText(
                                    ctx,
                                    "检查更新失败：${err.message ?: "网络异常"}",
                                    Toast.LENGTH_LONG
                                ).show()
                            }
                        }
                        true
                    }
                }
                addPreference(checkPref)
                addPreference(
                    SwitchPreferenceCompat(requireContext()).apply {
                        setTitle(R.string.echo_update_auto)
                        setSummary(R.string.echo_update_auto_summary)
                        isIconSpaceReserved = false
                        isChecked = AppPrefs.getInstance().internal.autoCheckUpdates.getValue()
                        setOnPreferenceChangeListener { _, newVal ->
                            AppPrefs.getInstance().internal.autoCheckUpdates.setValue(newVal as Boolean)
                            true
                        }
                    }
                )
                val customUrlPref = androidx.preference.Preference(requireContext()).apply {
                    setTitle(R.string.echo_update_custom_url)
                    summary = AppPrefs.getInstance().internal.updateManifestUrl.getValue()
                        .ifBlank { "默认（GitHub Releases）" }
                    isIconSpaceReserved = false
                    setOnPreferenceClickListener {
                        val ctx = this@AboutFragment.context ?: return@setOnPreferenceClickListener true
                        val input = EditText(ctx).apply {
                            setText(AppPrefs.getInstance().internal.updateManifestUrl.getValue())
                            hint = EchoUpdateManager.DEFAULT_MANIFEST_URL
                        }
                        AlertDialog.Builder(ctx)
                            .setTitle(R.string.echo_update_custom_url)
                            .setView(input)
                            .setPositiveButton(R.string.save) { _, _ ->
                                val saved = input.text.toString().trim()
                                AppPrefs.getInstance().internal.updateManifestUrl.setValue(saved)
                                summary = saved.ifBlank { "默认（GitHub Releases）" }
                            }
                            .setNegativeButton(android.R.string.cancel, null)
                            .show()
                        true
                    }
                }
                addPreference(customUrlPref)
                addPreference(R.string.build_git_hash, BuildConfig.BUILD_GIT_HASH) {
                    val commit = BuildConfig.BUILD_GIT_HASH.substringBefore('-')
                    val uri = Uri.parse("${Const.githubRepo}/commit/${commit}")
                    startActivity(Intent(Intent.ACTION_VIEW, uri))
                }
                addPreference(R.string.build_time, formatDateTime(BuildConfig.BUILD_TIME))
            }
        }
    }
}
