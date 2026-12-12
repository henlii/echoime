/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.ui.main

import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.os.Bundle
import android.view.View
import androidx.annotation.ColorInt
import androidx.annotation.DrawableRes
import androidx.annotation.StringRes
import androidx.core.content.ContextCompat
import androidx.core.graphics.ColorUtils
import androidx.core.graphics.drawable.DrawableCompat
import androidx.lifecycle.lifecycleScope
import androidx.preference.Preference
import androidx.preference.PreferenceCategory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.BuildConfig
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
import org.fcitx.fcitx5.android.echoime.ai.EchoOfflineModelManager
import org.fcitx.fcitx5.android.echoime.rime.EchoDictPackManager
import org.fcitx.fcitx5.android.echoime.rime.RimeGrammarManager
import org.fcitx.fcitx5.android.echoime.ui.EchoHomeHeroPreference
import org.fcitx.fcitx5.android.echoime.ui.EchoUpdateDialog
import org.fcitx.fcitx5.android.echoime.update.EchoUpdateManager
import org.fcitx.fcitx5.android.ui.common.PaddingPreferenceFragment
import org.fcitx.fcitx5.android.ui.main.settings.SettingsRoute
import org.fcitx.fcitx5.android.utils.InputMethodUtil
import org.fcitx.fcitx5.android.utils.addCategory
import org.fcitx.fcitx5.android.utils.navigateWithAnim
import splitties.dimensions.dp

class MainFragment : PaddingPreferenceFragment() {

    private var heroPref: EchoHomeHeroPreference? = null
    private var updatePref: Preference? = null
    private var onboardingPref: Preference? = null
    private var inputDictPref: Preference? = null
    private var themePref: Preference? = null
    private var voiceAiPref: Preference? = null
    private var onlineModelsPref: Preference? = null
    private var offlineModelsPref: Preference? = null
    private var syncPref: Preference? = null
    private var aboutPref: Preference? = null

    override fun onViewCreated(view: View, savedInstanceState: Bundle?) {
        super.onViewCreated(view, savedInstanceState)
        viewLifecycleOwner.lifecycleScope.launch {
            EchoUpdateManager.availableUpdate.collectLatest {
                refreshUpdateState()
            }
        }
    }

    override fun onResume() {
        super.onResume()
        refreshDynamicSummaries()
    }

    private fun makeBadgeDrawable(@DrawableRes icon: Int, @ColorInt badgeColor: Int): LayerDrawable? {
        val ctx = requireContext()
        val bg = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = ctx.dp(10f)
            setColor(ColorUtils.setAlphaComponent(badgeColor, 0x1F))
        }
        val fg = ContextCompat.getDrawable(ctx, icon)?.mutate()?.apply {
            DrawableCompat.setTint(this, badgeColor)
        } ?: return null
        return LayerDrawable(arrayOf(bg, fg)).apply {
            val inset = ctx.dp(7)
            setLayerInset(1, inset, inset, inset, inset)
        }
    }

    private fun PreferenceCategory.addDestinationPreference(
        @StringRes title: Int,
        @DrawableRes icon: Int,
        route: SettingsRoute,
        @ColorInt badgeColor: Int,
        @StringRes summaryRes: Int? = null
    ): Preference {
        val ctx = context
        val badgeDrawable = makeBadgeDrawable(icon, badgeColor)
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

            updatePref = Preference(ctx).apply {
                isSingleLineTitle = false
                isVisible = false
                widgetLayoutResource = R.layout.echo_preference_chevron
                makeBadgeDrawable(R.drawable.ic_baseline_download_24, 0xFF2563EB.toInt())?.let {
                    setIcon(it)
                }
                setOnPreferenceClickListener {
                    val upd = EchoUpdateManager.availableUpdate.value
                    if (upd != null) {
                        EchoUpdateDialog.show(requireContext(), viewLifecycleOwner.lifecycleScope, upd)
                    } else {
                        navigateWithAnim(SettingsRoute.About)
                    }
                    true
                }
            }.also { addPreference(it) }

            addCategory(R.string.echo_home_cat_appearance) {
                isIconSpaceReserved = false
                onboardingPref = addDestinationPreference(
                    R.string.echo_onboarding,
                    R.drawable.ic_baseline_auto_awesome_24,
                    SettingsRoute.EchoOnboarding,
                    0xFF2563EB.toInt()
                )
                inputDictPref = addDestinationPreference(
                    R.string.echo_input_dict,
                    R.drawable.ic_baseline_spellcheck_24,
                    SettingsRoute.EchoInputDict,
                    0xFF0D9488.toInt()
                )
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
                    0xFF2563EB.toInt()
                )
                addDestinationPreference(
                    R.string.candidates_window,
                    R.drawable.ic_baseline_list_alt_24,
                    SettingsRoute.CandidatesWindow,
                    0xFF0EA5E9.toInt()
                )
                addDestinationPreference(
                    R.string.emoji_and_symbols,
                    R.drawable.ic_baseline_emoji_symbols_24,
                    SettingsRoute.Symbol,
                    0xFFF59E0B.toInt()
                )
            }

            addCategory(R.string.echo_home_cat_voice_ai) {
                isIconSpaceReserved = false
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

            addCategory(R.string.echo_home_cat_sync) {
                isIconSpaceReserved = false
                addDestinationPreference(
                    R.string.clipboard,
                    R.drawable.ic_clipboard,
                    SettingsRoute.Clipboard,
                    0xFFF97316.toInt()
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
                    0xFF14B8A6.toInt()
                )
            }

            addCategory(R.string.echo_home_cat_system) {
                isIconSpaceReserved = false
                addDestinationPreference(
                    R.string.echo_home_cat_engine,
                    R.drawable.ic_baseline_tune_24,
                    SettingsRoute.EchoAdvancedHub,
                    0xFF64748B.toInt()
                )
                aboutPref = addDestinationPreference(
                    R.string.about,
                    R.drawable.ic_baseline_more_horiz_24,
                    SettingsRoute.About,
                    0xFF3B82F6.toInt()
                )
            }
        }
        refreshDynamicSummaries()
    }

    private fun refreshUpdateState() {
        val upd = EchoUpdateManager.availableUpdate.value
        updatePref?.apply {
            isVisible = upd != null
            if (upd != null) {
                title = "发现新版本 v${upd.versionName}"
                summary = "点击查看详情并升级"
            }
        }
        aboutPref?.summary = if (upd != null) {
            "发现新版本 v${upd.versionName}"
        } else {
            "v${BuildConfig.VERSION_NAME}"
        }
    }

    private fun refreshDynamicSummaries() {
        val imeReady = InputMethodUtil.isEnabled() && InputMethodUtil.isSelected()
        heroPref?.isVisible = !imeReady
        heroPref?.refresh()
        refreshUpdateState()

        val onboardingDone = AppPrefs.getInstance().internal.onboardingCompleted.getValue()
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
        val modeLabel = if (voicePrefs.asrEngineMode.getValue() == "offline") "离线语音" else "在线语音"
        val polishLabel = if (voicePrefs.llmPostProcessEnabled.getValue()) "AI 润色已开" else "AI 润色未开"
        voiceAiPref?.summary = "$modeLabel · $polishLabel"

        val modelCount = EchoConfiguredModelStore.loadAll(voicePrefs).size
        onlineModelsPref?.summary = "已配置 $modelCount 个模型"

        val syncPrefs = AppPrefs.getInstance().echoSync
        val scState = if (syncPrefs.scEnabled.getValue()) "剪贴板已开" else "剪贴板未开"
        val rimeState = if (syncPrefs.rimeSyncEnabled.getValue()) "词库已开" else "词库未开"
        syncPref?.summary = "$scState · $rimeState"

        val ctx = context ?: return
        if (view == null) return
        val correctionOn = voicePrefs.spellingCorrectionEnabled.getValue()
        val dictCount = EchoDictPackManager.enabledCount()
        viewLifecycleOwner.lifecycleScope.launch {
            val (installedCount, schemaShort) = withContext(Dispatchers.IO) {
                val installed = EchoOfflineModelManager.installedAsrModels(ctx).size
                val activeId = RimeGrammarManager.readActiveSchema()
                val fullLabel = RimeGrammarManager.SUPPORTED_SCHEMAS
                    .firstOrNull { it.id == activeId }?.label ?: "全拼"
                val shortLabel = fullLabel.substringBefore('（').substringBefore('(').trim().ifEmpty { "全拼" }
                installed to shortLabel
            }
            if (isAdded) {
                inputDictPref?.summary =
                    "$schemaShort · ${if (correctionOn) "纠错已开" else "纠错已关"} · $dictCount 个分类词库"
                offlineModelsPref?.summary = if (installedCount > 0) {
                    "已下载 $installedCount 个离线语音模型"
                } else {
                    "未下载离线语音模型"
                }
            }
        }
    }
}
