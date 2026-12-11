/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.ui.main

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.EditText
import android.widget.Toast
import androidx.appcompat.app.AlertDialog
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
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

    private var updateActionPref: Preference? = null

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addCategory(R.string.version) {
                isIconSpaceReserved = false
                addPreference(R.string.current_version, Const.versionName)

                updateActionPref = Preference(ctx).apply {
                    isIconSpaceReserved = false
                    setOnPreferenceClickListener {
                        val appCtx = this@AboutFragment.context ?: return@setOnPreferenceClickListener true
                        val cached = EchoUpdateManager.availableUpdate.value
                        if (cached != null) {
                            EchoUpdateDialog.show(appCtx, viewLifecycleOwner.lifecycleScope, cached)
                            return@setOnPreferenceClickListener true
                        }
                        Toast.makeText(appCtx, "正在检查更新…", Toast.LENGTH_SHORT).show()
                        viewLifecycleOwner.lifecycleScope.launch {
                            EchoUpdateManager.checkNow(force = true).onSuccess { upd ->
                                val c = this@AboutFragment.context ?: return@onSuccess
                                refreshUpdatePref()
                                if (upd != null) {
                                    EchoUpdateDialog.show(c, viewLifecycleOwner.lifecycleScope, upd)
                                } else {
                                    Toast.makeText(c, R.string.echo_update_latest, Toast.LENGTH_SHORT).show()
                                }
                            }.onFailure { err ->
                                val c = this@AboutFragment.context ?: return@onFailure
                                Toast.makeText(
                                    c,
                                    "检查更新失败：${err.message ?: "网络异常"}",
                                    Toast.LENGTH_LONG
                                ).show()
                            }
                        }
                        true
                    }
                }.also { addPreference(it) }

                addPreference(
                    SwitchPreferenceCompat(ctx).apply {
                        setTitle(R.string.echo_update_auto)
                        setSummary(R.string.echo_update_auto_summary)
                        isIconSpaceReserved = false
                        isChecked = AppPrefs.getInstance().internal.autoUpdate.getValue()
                        setOnPreferenceChangeListener { _, newVal ->
                            AppPrefs.getInstance().internal.autoUpdate.setValue(newVal as Boolean)
                            true
                        }
                    }
                )
            }

            addCategory(R.string.about) {
                isIconSpaceReserved = false
                addPreference(
                    R.string.open_source_licenses,
                    R.string.licenses_of_third_party_libraries
                ) {
                    navigateWithAnim(SettingsRoute.License)
                }
                addPreference(R.string.source_code, R.string.github_repo) {
                    startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(Const.githubRepo)))
                }
                addPreference(R.string.privacy_policy) {
                    startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(Const.privacyPolicyUrl)))
                }
                addPreference(
                    Preference(ctx).apply {
                        setTitle(R.string.echo_update_custom_url)
                        summary = AppPrefs.getInstance().internal.updateManifestUrl.getValue()
                            .ifBlank { "默认（GitHub Releases）" }
                        isIconSpaceReserved = false
                        setOnPreferenceClickListener {
                            val c = this@AboutFragment.context ?: return@setOnPreferenceClickListener true
                            val input = EditText(c).apply {
                                setText(AppPrefs.getInstance().internal.updateManifestUrl.getValue())
                                hint = EchoUpdateManager.DEFAULT_MANIFEST_URL
                            }
                            AlertDialog.Builder(c)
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
                )
                addPreference(
                    R.string.build_git_hash,
                    "${BuildConfig.BUILD_GIT_HASH} · ${formatDateTime(BuildConfig.BUILD_TIME)}"
                ) {
                    val commit = BuildConfig.BUILD_GIT_HASH.substringBefore('-')
                    val uri = Uri.parse("${Const.githubRepo}/commit/${commit}")
                    startActivity(Intent(Intent.ACTION_VIEW, uri))
                }
            }
        }
        refreshUpdatePref()
    }

    override fun onResume() {
        super.onResume()
        refreshUpdatePref()
    }

    private fun refreshUpdatePref() {
        val upd = EchoUpdateManager.availableUpdate.value
        updateActionPref?.apply {
            if (upd != null) {
                title = "升级到 v${upd.versionName}"
                summary = "发现新版本，点击查看详情并安装"
            } else {
                setTitle(R.string.echo_update_check)
                summary = getString(R.string.echo_update_latest)
            }
        }
    }
}
