/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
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
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointKind
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlinePresetStore
import org.fcitx.fcitx5.android.echoime.ui.EchoHelpCatalog
import org.fcitx.fcitx5.android.echoime.ui.EchoHomeHeroPreference
import org.fcitx.fcitx5.android.echoime.ui.addHelpCategory
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.ui.setup.SetupActivity
import org.fcitx.fcitx5.android.utils.Const
import org.fcitx.fcitx5.android.utils.InputMethodUtil
import org.fcitx.fcitx5.android.utils.item
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import org.fcitx.fcitx5.android.utils.startActivity
import splitties.dimensions.dp

class MainFragment : PaddingPreferenceFragment() {

    private var heroPref: EchoHomeHeroPreference? = null
    private var onboardingPref: Preference? = null
    private var themePref: Preference? = null
    private var voiceAiPref: Preference? = null
    private var onlineModelsPref: Preference? = null
    private var offlineModelsPref: Preference? = null
    private var syncPref: Preference? = null

    override fun onViewCreated(
        view: View, savedInstanceState: Bundle?
    ) {
        super.onViewCreated(view, savedInstanceState)
        requireActivity().addMenuProvider(
            AboutMenuProvider(), viewLifecycleOwner, Lifecycle.State.STARTED
        )
    }

    override fun onResume() {
        super.onResume()
        refreshDynamicSummaries()
    }

    private inner class AboutMenuProvider : MenuProvider {
        override fun onCreateMenu(menu: Menu, menuInflater: MenuInflater) {
            menu.item(R.string.setup_keyboard) {
                navigateWithAnim(SettingsRoute.EchoOnboarding)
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
        @ColorInt badgeColor: Int,
        @StringRes summaryRes: Int? = null
    ): Preference {
        val ctx = context
        val bg = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = ctx.dp(10f)
            setColor(ColorUtils.setAlphaComponent(badgeColor, 0x1F))
        }
        val fg = ContextCompat.getDrawable(ctx, icon)?.mutate()?.apply {
            DrawableCompat.setTint(this, badgeColor)
        }
        val badgeDrawable = if (fg != null) {
            LayerDrawable(arrayOf(bg, fg)).apply {
                val inset = ctx.dp(7)
                setLayerInset(1, inset, inset, inset, inset)
            }
        } else {
            null
        }
        return Preference(ctx).apply {
            isSingleLineTitle = false
            setTitle(title)
            if (summaryRes != null) {
                setSummary(summaryRes)
            }
            widgetLayoutResource = R.layout.echo_preference_chevron
            if (badgeDrawable != null) {
                setIcon(badgeDrawable)
            } else {
                isIconSpaceReserved = false
            }
            setOnPreferenceClickListener {
                navigateWithAnim(route)
                true
            }
        }.also { addPreference(it) }
    }

    override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
        val ctx = requireContext()
        preferenceScreen = preferenceManager.createPreferenceScreen(ctx).apply {
            heroPref = EchoHomeHeroPreference(ctx).apply {
                onSetupClick = { navigateWithAnim(SettingsRoute.EchoOnboarding) }
            }.also { addPreference(it) }

            addHelpCategory(R.string.echo_onboarding_cat, EchoHelpCatalog.HOME_ANDROID) {
                onboardingPref = addDestinationPreference(
                    R.string.echo_onboarding,
                    R.drawable.ic_baseline_auto_awesome_24,
                    SettingsRoute.EchoOnboarding,
                    0xFF2563EB.toInt()
                )
            }

            addHelpCategory(R.string.echo_home_cat_appearance, EchoHelpCatalog.HOME_ANDROID) {
                themePref = addDestinationPreference(
                    R.string.theme,
                    R.drawable.ic_baseline_palette_24,
                    SettingsRoute.Theme,
                    0xFFEC4899.toInt()
                )
                addDestinationPreference(
                    R.string.virtual_keyboard,
                    R.drawable.ic_baseline_keyboard_24,
                    SettingsRoute.VirtualKeyboard,
                    0xFF2563EB.toInt(),
                    R.string.echo_home_sum_keyboard
                )
                addDestinationPreference(
                    R.string.candidates_window,
                    R.drawable.ic_baseline_list_alt_24,
                    SettingsRoute.CandidatesWindow,
                    0xFF0EA5E9.toInt(),
                    R.string.echo_home_sum_candidates
                )
                addDestinationPreference(
                    R.string.emoji_and_symbols,
                    R.drawable.ic_baseline_emoji_symbols_24,
                    SettingsRoute.Symbol,
                    0xFFF59E0B.toInt(),
                    R.string.echo_home_sum_symbol
                )
            }

            addHelpCategory(R.string.echo_home_cat_voice_ai, EchoHelpCatalog.VOICE_ASR) {
                voiceAiPref = addDestinationPreference(
                    R.string.echo_voice_ai,
                    R.drawable.ic_baseline_keyboard_voice_24,
                    SettingsRoute.EchoVoice,
                    0xFF8B5CF6.toInt()
                )
                onlineModelsPref = addDestinationPreference(
                    R.string.echo_online_models,
                    R.drawable.ic_baseline_auto_awesome_24,
                    SettingsRoute.EchoOnlineModels,
                    0xFF6366F1.toInt()
                )
                offlineModelsPref = addDestinationPreference(
                    R.string.echo_offline_models,
                    R.drawable.ic_baseline_download_24,
                    SettingsRoute.EchoOfflineModels,
                    0xFF0284C7.toInt()
                )
            }

            addHelpCategory(R.string.echo_home_cat_sync, EchoHelpCatalog.SYNC_CLIPBOARD) {
                addDestinationPreference(
                    R.string.clipboard,
                    R.drawable.ic_clipboard,
                    SettingsRoute.Clipboard,
                    0xFFF97316.toInt(),
                    R.string.echo_home_sum_clipboard
                )
                syncPref = addDestinationPreference(
                    R.string.echo_sync,
                    R.drawable.ic_baseline_sync_24,
                    SettingsRoute.EchoSync,
                    0xFF10B981.toInt()
                )
                addDestinationPreference(
                    R.string.echo_transfer,
                    R.drawable.ic_baseline_send_24,
                    SettingsRoute.EchoTransfer,
                    0xFF14B8A6.toInt(),
                    R.string.echo_home_sum_transfer
                )
            }

            addHelpCategory(R.string.echo_home_cat_engine, EchoHelpCatalog.HOME_FCITX) {
                addDestinationPreference(
                    R.string.input_methods,
                    R.drawable.ic_baseline_language_24,
                    SettingsRoute.InputMethodList,
                    0xFF10B981.toInt(),
                    R.string.echo_home_sum_im
                )
                addDestinationPreference(
                    R.string.global_options,
                    R.drawable.ic_baseline_tune_24,
                    SettingsRoute.GlobalConfig,
                    0xFF3B82F6.toInt(),
                    R.string.echo_home_sum_global
                )
                addDestinationPreference(
                    R.string.addons,
                    R.drawable.ic_baseline_extension_24,
                    SettingsRoute.AddonList,
                    0xFF7C3AED.toInt(),
                    R.string.echo_home_sum_addons
                )
                addDestinationPreference(
                    R.string.plugins,
                    R.drawable.ic_baseline_android_24,
                    SettingsRoute.Plugin,
                    0xFF22C55E.toInt(),
                    R.string.echo_home_sum_plugins
                )
                addDestinationPreference(
                    R.string.advanced,
                    R.drawable.ic_baseline_more_horiz_24,
                    SettingsRoute.Advanced,
                    0xFF64748B.toInt(),
                    R.string.echo_home_sum_advanced
                )
            }
        }
        refreshDynamicSummaries()
    }

    private fun refreshDynamicSummaries() {
        heroPref?.refresh()

        val onboardingDone = AppPrefs.getInstance().internal.onboardingCompleted.getValue()
        val imeReady = InputMethodUtil.isEnabled() && InputMethodUtil.isSelected()
        onboardingPref?.summary = getString(
            if (onboardingDone && imeReady) {
                R.string.echo_onboarding_sum_done
            } else {
                R.string.echo_onboarding_sum_pending
            }
        )

        val themePrefs = ThemeManager.prefs
        themePref?.summary = if (themePrefs.followSystemDayNightTheme.getValue()) {
            "${themePrefs.lightModeTheme.getValue().name} / ${themePrefs.darkModeTheme.getValue().name}"
        } else {
            themePrefs.normalModeTheme.getValue().name
        }

        val voicePrefs = AppPrefs.getInstance().echoVoice
        val modeLabel = if (voicePrefs.asrEngineMode.getValue() == "offline") "离线端侧语音" else "在线 API 语音"
        val polishLabel = if (voicePrefs.llmPostProcessEnabled.getValue()) "AI 润色已开" else "AI 润色未开"
        voiceAiPref?.summary = "$modeLabel · $polishLabel"

        val asrDesc = EchoOnlinePresetStore.describeActiveEndpoint(voicePrefs, EchoOnlineEndpointKind.ASR)
        val llmDesc = EchoOnlinePresetStore.describeActiveEndpoint(voicePrefs, EchoOnlineEndpointKind.LLM)
        onlineModelsPref?.summary = "语音：$asrDesc · 大模型：$llmDesc"

        val grammarId = voicePrefs.offlineRimeGrammarId.getValue()
        val offlineAsrId = voicePrefs.offlineAsrModelId.getValue()
        offlineModelsPref?.summary = buildString {
            append(if (grammarId.isNotBlank()) "万象语法已启用" else "万象语法未启用")
            append(" · ")
            append(if (offlineAsrId.isNotBlank()) "已选离线语音" else "未选离线语音")
        }

        val syncPrefs = AppPrefs.getInstance().echoSync
        val scState = if (syncPrefs.scEnabled.getValue()) "剪贴板同步已开" else "剪贴板未开"
        val rimeState = if (syncPrefs.rimeSyncEnabled.getValue()) "词库同步已开" else "词库未开"
        syncPref?.summary = "$scState · $rimeState"
    }
}
