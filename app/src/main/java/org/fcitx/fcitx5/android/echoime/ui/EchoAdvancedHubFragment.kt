/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.os.Bundle
import androidx.annotation.StringRes
import androidx.preference.Preference
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.navigateWithAnim

/**
 * 引擎与高级设置二级收纳页：
 * 收纳低频 Fcitx5 底层配置与开发者选项，避免占据主设置页第一画面。
 */
class EchoAdvancedHubFragment : PaddingPreferenceFragment() {

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            addEntry(R.string.input_methods, R.string.echo_home_sum_im, SettingsRoute.InputMethodList)
            addEntry(R.string.global_options, R.string.echo_home_sum_global, SettingsRoute.GlobalConfig)
            addEntry(R.string.addons, R.string.echo_home_sum_addons, SettingsRoute.AddonList)
            addEntry(R.string.plugins, R.string.echo_home_sum_plugins, SettingsRoute.Plugin)
            addEntry(R.string.advanced, R.string.echo_home_sum_advanced, SettingsRoute.Advanced)
            addEntry(R.string.developer, null, SettingsRoute.Developer)
        }
    }

    private fun androidx.preference.PreferenceScreen.addEntry(
        @StringRes titleRes: Int,
        @StringRes summaryRes: Int?,
        route: SettingsRoute
    ) {
        addPreference(
            Preference(context).apply {
                isIconSpaceReserved = false
                isSingleLineTitle = false
                setTitle(titleRes)
                if (summaryRes != null) {
                    setSummary(summaryRes)
                }
                widgetLayoutResource = R.layout.echo_preference_chevron
                setOnPreferenceClickListener {
                    navigateWithAnim(route)
                    true
                }
            }
        )
    }
}
