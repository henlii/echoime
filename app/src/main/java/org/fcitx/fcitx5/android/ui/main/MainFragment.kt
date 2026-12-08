/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.ui.main

import android.content.Intent
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.net.Uri
import android.os.Bundle
import android.view.Menu
import android.view.MenuInflater
import android.view.MenuItem
import android.view.View
import androidx.annotation.ColorInt
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.core.content.ContextCompat
import androidx.core.graphics.ColorUtils
import androidx.core.graphics.drawable.DrawableCompat
import androidx.core.view.MenuProvider
import androidx.lifecycle.Lifecycle
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.echoime.ui.EchoHelpCatalog
import org.fcitx.fcitx5.android.echoime.ui.addHelpCategory
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.ui.setup.SetupActivity
import org.fcitx.fcitx5.android.utils.Const
import org.fcitx.fcitx5.android.utils.item
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import org.fcitx.fcitx5.android.utils.startActivity
import splitties.dimensions.dp

class MainFragment : PaddingPreferenceFragment() {

    override fun onViewCreated(
        view: View, savedInstanceState: Bundle?
    ) {
        super.onViewCreated(view, savedInstanceState)
        // AboutMenuProvider is tied to viewLifecycleOwner, so the about menu items
        // are automatically shown when this Fragment is visible and removed when it's not
        requireActivity().addMenuProvider(
            AboutMenuProvider(), viewLifecycleOwner, Lifecycle.State.STARTED
        )
    }

    private inner class AboutMenuProvider : MenuProvider {
        override fun onCreateMenu(menu: Menu, menuInflater: MenuInflater) {
            menu.item(R.string.setup_keyboard) {
                requireContext().startActivity<SetupActivity>()
            }
            menu.item(R.string.faq) {
                startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(Const.faqUrl)))
            }
            menu.item(R.string.developer) {
                navigateWithAnim(SettingsRoute.Developer)
            }
            menu.item(R.string.about) {
                navigateWithAnim(SettingsRoute.About)
            }
        }

        override fun onMenuItemSelected(menuItem: MenuItem): Boolean = false
    }

    private fun PreferenceCategory.addDestinationPreference(
        @StringRes title: Int,
        @DrawableRes icon: Int,
        route: SettingsRoute,
        @ColorInt badgeColor: Int
    ) {
        val ctx = context
        val bg = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = ctx.dp(9f)
            setColor(ColorUtils.setAlphaComponent(badgeColor, 0x22))
        }
        val fg = ContextCompat.getDrawable(ctx, icon)?.mutate()?.apply {
            DrawableCompat.setTint(this, badgeColor)
        }
        val badgeDrawable = if (fg != null) {
            LayerDrawable(arrayOf(bg, fg)).apply {
                val inset = ctx.dp(6)
                setLayerInset(1, inset, inset, inset, inset)
            }
        } else {
            null
        }
        addPreference(Preference(ctx).apply {
            isSingleLineTitle = false
            setTitle(title)
            if (badgeDrawable != null) {
                setIcon(badgeDrawable)
            } else {
                isIconSpaceReserved = false
            }
            setOnPreferenceClickListener {
                navigateWithAnim(route)
                true
            }
        })
    }

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        preferenceScreen = preferenceManager.createPreferenceScreen(requireContext()).apply {
            addHelpCategory("Fcitx", EchoHelpCatalog.HOME_FCITX) {
                addDestinationPreference(
                    R.string.global_options,
                    R.drawable.ic_baseline_tune_24,
                    SettingsRoute.GlobalConfig,
                    0xFF2D7FF9.toInt()
                )
                addDestinationPreference(
                    R.string.input_methods,
                    R.drawable.ic_baseline_language_24,
                    SettingsRoute.InputMethodList,
                    0xFF07C160.toInt()
                )
                addDestinationPreference(
                    R.string.addons,
                    R.drawable.ic_baseline_extension_24,
                    SettingsRoute.AddonList,
                    0xFF7B61FF.toInt()
                )
            }
            addHelpCategory("Android", EchoHelpCatalog.HOME_ANDROID) {
                addDestinationPreference(
                    R.string.theme,
                    R.drawable.ic_baseline_palette_24,
                    SettingsRoute.Theme,
                    0xFFFF6B6B.toInt()
                )
                addDestinationPreference(
                    R.string.virtual_keyboard,
                    R.drawable.ic_baseline_keyboard_24,
                    SettingsRoute.VirtualKeyboard,
                    0xFF2D7FF9.toInt()
                )
                addDestinationPreference(
                    R.string.candidates_window,
                    R.drawable.ic_baseline_list_alt_24,
                    SettingsRoute.CandidatesWindow,
                    0xFF00A3BF.toInt()
                )
                addDestinationPreference(
                    R.string.clipboard,
                    R.drawable.ic_clipboard,
                    SettingsRoute.Clipboard,
                    0xFFFF9F1C.toInt()
                )
                addDestinationPreference(
                    R.string.echo_sync,
                    R.drawable.ic_baseline_sync_24,
                    SettingsRoute.EchoSync,
                    0xFF07C160.toInt()
                )
                addDestinationPreference(
                    R.string.echo_transfer,
                    R.drawable.ic_baseline_send_24,
                    SettingsRoute.EchoTransfer,
                    0xFF14B8A6.toInt()
                )
                addDestinationPreference(
                    R.string.echo_voice_ai,
                    R.drawable.ic_baseline_keyboard_voice_24,
                    SettingsRoute.EchoVoice,
                    0xFF8B5CF6.toInt()
                )
                addDestinationPreference(
                    R.string.echo_online_models,
                    R.drawable.ic_baseline_auto_awesome_24,
                    SettingsRoute.EchoOnlineModels,
                    0xFF6366F1.toInt()
                )
                addDestinationPreference(
                    R.string.echo_offline_models,
                    R.drawable.ic_baseline_download_24,
                    SettingsRoute.EchoOfflineModels,
                    0xFF0EA5E9.toInt()
                )
                addDestinationPreference(
                    R.string.emoji_and_symbols,
                    R.drawable.ic_baseline_emoji_symbols_24,
                    SettingsRoute.Symbol,
                    0xFFEC4899.toInt()
                )
                addDestinationPreference(
                    R.string.plugins,
                    R.drawable.ic_baseline_android_24,
                    SettingsRoute.Plugin,
                    0xFF22C55E.toInt()
                )
                addDestinationPreference(
                    R.string.advanced,
                    R.drawable.ic_baseline_more_horiz_24,
                    SettingsRoute.Advanced,
                    0xFF64748B.toInt()
                )
            }
        }
    }
}