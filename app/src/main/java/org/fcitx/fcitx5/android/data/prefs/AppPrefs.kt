/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.data.prefs

import android.content.SharedPreferences
import android.os.Build
import androidx.annotation.Keep
import androidx.annotation.RequiresApi
import androidx.core.content.edit
import androidx.preference.PreferenceManager
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.InputFeedbacks.InputFeedbackMode
import org.fcitx.fcitx5.android.input.candidates.expanded.ExpandedCandidateStyle
import org.fcitx.fcitx5.android.input.candidates.floating.FloatingCandidatesMode
import org.fcitx.fcitx5.android.input.candidates.floating.FloatingCandidatesOrientation
import org.fcitx.fcitx5.android.input.candidates.horizontal.HorizontalCandidateMode
import org.fcitx.fcitx5.android.input.keyboard.KeyboardHeightPercentBase
import org.fcitx.fcitx5.android.input.keyboard.KeyboardLayoutMode
import org.fcitx.fcitx5.android.input.keyboard.LangSwitchBehavior
import org.fcitx.fcitx5.android.input.keyboard.SpaceLongPressBehavior
import org.fcitx.fcitx5.android.input.keyboard.SwipeSymbolDirection
import org.fcitx.fcitx5.android.input.picker.PickerWindow
import org.fcitx.fcitx5.android.input.popup.EmojiModifier
import org.fcitx.fcitx5.android.utils.DeviceUtil
import org.fcitx.fcitx5.android.utils.appContext
import org.fcitx.fcitx5.android.utils.vibrator

class AppPrefs(private val sharedPreferences: SharedPreferences) {

    inner class Internal : ManagedPreferenceInternal(sharedPreferences) {
        val firstRun = bool("first_run", true)
        val lastSymbolLayout = string("last_symbol_layout", PickerWindow.Key.Symbol.name)
        val lastPickerType = string("last_picker_type", PickerWindow.Key.Emoji.name)
        val verboseLog = bool("verbose_log", false)
        val pid = int("pid", 0)
        val editorInfoInspector = bool("editor_info_inspector", false)
        val needNotifications = bool("need_notifications", true)
        val toolbarPinnedIds = string(
            "echo_toolbar_pinned_ids",
            "ai_assistant,emoji,clipboard,text_editing,undo"
        )
        val dismissedClipboardSuggestionKey = string(
            "echo_dismissed_clipboard_suggestion_key",
            ""
        )
        val dismissedClipboardAttachmentKey = string(
            "echo_dismissed_clipboard_attachment_key",
            ""
        )
        val lastSyncedClipboardHash = string(
            "echo_last_synced_clipboard_hash",
            ""
        )
        val lastSyncedAttachmentHash = string(
            "echo_last_synced_attachment_hash",
            ""
        )
        val lastSyncedAttachmentMeta = string(
            "echo_last_synced_attachment_meta",
            ""
        )
        val lastDismissedClipboardTextHash = string(
            "echo_last_dismissed_clipboard_text_hash",
            ""
        )
        val lastDismissedAttachmentHash = string(
            "echo_last_dismissed_attachment_hash",
            ""
        )
        val onboardingCompleted = bool(
            "echo_onboarding_completed",
            false
        )
        val autoCheckUpdates = bool(
            "echo_auto_check_updates",
            true
        )
        val autoUpdate = bool(
            "echo_auto_update",
            true
        )
        val updateManifestUrl = string(
            "echo_update_manifest_url",
            ""
        )
        val skippedUpdateVersionCode = int(
            "echo_skipped_update_version_code",
            0
        )
        val lastUpdateCheckMs = string(
            "echo_last_update_check_ms",
            "0"
        )
        val cachedUpdateJson = string(
            "echo_cached_update_json",
            ""
        )
        val dictAutoUpdate = bool(
            "echo_dict_auto_update",
            true
        )
        val dictManifestUrl = string(
            "echo_dict_manifest_url",
            ""
        )
        val enabledDictPacksJson = string(
            "echo_dict_enabled_packs",
            "[\"daily_chat\",\"hotwords\"]"
        )
        val knownDictPacksJson = string(
            "echo_dict_known_packs",
            "[\"daily_chat\",\"hotwords\"]"
        )
        val lastDictCheckMs = string(
            "echo_dict_last_dict_check_ms",
            "0"
        )
    }

    inner class Advanced : ManagedPreferenceCategory(R.string.advanced, sharedPreferences) {
        val ignoreSystemCursor = switch(R.string.ignore_sys_cursor, "ignore_system_cursor", false)
        val hideKeyConfig = switch(R.string.hide_key_config, "hide_key_config", true)
        val disableAnimation = switch(R.string.disable_animation, "disable_animation", false)
        val vivoKeypressWorkaround = switch(
            R.string.vivo_keypress_workaround,
            "vivo_keypress_workaround",
            // there's some feedback that this workaround is no longer necessary on Origin OS 4, which based on Android 14
            Build.VERSION.SDK_INT < Build.VERSION_CODES.UPSIDE_DOWN_CAKE && DeviceUtil.isVivoOriginOS
        )
        val ignoreSystemWindowInsets = switch(
            R.string.ignore_system_window_insets, "ignore_system_window_insets", false
        )
        val keyboardHeightPercentBase = enumList(
            R.string.keyboard_height_percent_base,
            "keyboard_height_percent_base",
            KeyboardHeightPercentBase.DisplayMetrics
        )
    }

    inner class Keyboard : ManagedPreferenceCategory(R.string.virtual_keyboard, sharedPreferences) {
        val hapticOnKeyPress =
            enumList(
                R.string.button_haptic_feedback,
                "haptic_on_keypress",
                InputFeedbackMode.FollowingSystem
            )
        val hapticOnKeyUp = switch(
            R.string.button_up_haptic_feedback,
            "haptic_on_keyup",
            false
        ) { hapticOnKeyPress.getValue() != InputFeedbackMode.Disabled }
        val hapticOnRepeat = switch(R.string.haptic_on_repeat, "haptic_on_repeat", false)

        val buttonPressVibrationMilliseconds: ManagedPreference.PInt
        val buttonLongPressVibrationMilliseconds: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.button_vibration_milliseconds,
                R.string.button_press,
                "button_vibration_press_milliseconds",
                0,
                R.string.button_long_press,
                "button_vibration_long_press_milliseconds",
                0,
                0,
                100,
                "ms",
                defaultLabel = R.string.system_default
            ) { hapticOnKeyPress.getValue() != InputFeedbackMode.Disabled }
            buttonPressVibrationMilliseconds = primary
            buttonLongPressVibrationMilliseconds = secondary
        }

        val buttonPressVibrationAmplitude: ManagedPreference.PInt
        val buttonLongPressVibrationAmplitude: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.button_vibration_amplitude,
                R.string.button_press,
                "button_vibration_press_amplitude",
                0,
                R.string.button_long_press,
                "button_vibration_long_press_amplitude",
                0,
                0,
                255,
                defaultLabel = R.string.system_default
            ) {
                (hapticOnKeyPress.getValue() != InputFeedbackMode.Disabled)
                        // hide this if using default duration
                        && (buttonPressVibrationMilliseconds.getValue() != 0 || buttonLongPressVibrationMilliseconds.getValue() != 0)
                        && (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && appContext.vibrator.hasAmplitudeControl())
            }
            buttonPressVibrationAmplitude = primary
            buttonLongPressVibrationAmplitude = secondary
        }

        val soundOnKeyPress = enumList(
            R.string.button_sound,
            "sound_on_keypress",
            InputFeedbackMode.FollowingSystem
        )
        val soundOnKeyPressVolume = int(
            R.string.button_sound_volume,
            "button_sound_volume",
            0,
            0,
            100,
            "%",
            defaultLabel = R.string.system_default
        ) {
            soundOnKeyPress.getValue() != InputFeedbackMode.Disabled
        }
        val focusChangeResetKeyboard = switch(
            R.string.reset_keyboard_on_focus_change,
            "reset_keyboard_on_focus_change",
            true,
            summary = R.string.echo_kbd_sum_reset_on_focus
        )
        val expandToolbarByDefault = switch(
            R.string.expand_toolbar_by_default,
            "expand_toolbar_by_default",
            true,
            summary = R.string.echo_kbd_sum_expand_toolbar
        )
        val toolbarShowLabels = switch(
            R.string.echo_toolbar_show_labels,
            "echo_toolbar_show_labels",
            false,
            summary = R.string.echo_kbd_sum_toolbar_labels
        )
        val inlineSuggestions = switch(
            R.string.inline_suggestions,
            "inline_suggestions",
            true,
            summary = R.string.echo_kbd_sum_inline_suggestions
        )
        val popupOnKeyPress = switch(
            R.string.popup_on_key_press,
            "popup_on_key_press",
            true,
            summary = R.string.echo_kbd_sum_popup
        )
        val keepLettersUppercase = switch(
            R.string.keep_keyboard_letters_uppercase,
            "keep_keyboard_letters_uppercase",
            true,
            summary = R.string.echo_kbd_sum_keep_uppercase
        )

        val showVoiceInputButton = switch(
            R.string.echo_adv_system_voice_title,
            "show_voice_input_button",
            false,
            summary = R.string.echo_adv_system_voice_summary
        )
        val preferredVoiceInput = voiceInputPreference(
            R.string.preferred_voice_input, "preferred_voice_input", ""
        ) { showVoiceInputButton.getValue() }

        val expandKeypressArea = switch(
            R.string.expand_keypress_area,
            "expand_keypress_area",
            true,
            summary = R.string.echo_kbd_sum_expand_area
        )
        val swipeSymbolDirection = enumList(
            R.string.swipe_symbol_behavior,
            "swipe_symbol_behavior",
            SwipeSymbolDirection.Up
        )
        val longPressDelay = int(
            R.string.keyboard_long_press_delay,
            "keyboard_long_press_delay",
            300,
            100,
            700,
            "ms",
            10
        )
        val spaceKeyLongPressBehavior = enumList(
            R.string.space_long_press_behavior,
            "space_long_press_behavior",
            SpaceLongPressBehavior.VoiceInput
        )
        val spaceSwipeMoveCursor = switch(
            R.string.space_swipe_move_cursor,
            "space_swipe_move_cursor",
            true,
            summary = R.string.echo_kbd_sum_space_swipe
        )
        val keyboardSwipeMoveCursor = switch(
            R.string.keyboard_swipe_move_cursor,
            "keyboard_swipe_move_cursor",
            true,
            summary = R.string.echo_kbd_sum_kbd_swipe
        )
        val showLangSwitchKey = switch(
            R.string.show_lang_switch_key,
            "show_lang_switch_key",
            true,
            summary = R.string.echo_kbd_sum_lang_key
        )
        val chineseKeyboardLayout = enumList(
            R.string.echo_keyboard_layout,
            "echo_chinese_keyboard_layout",
            KeyboardLayoutMode.Qwerty
        )
        val langSwitchKeyBehavior = enumList(
            R.string.lang_switch_key_behavior,
            "lang_switch_key_behavior",
            LangSwitchBehavior.Enumerate
        ) { showLangSwitchKey.getValue() }

        val keyboardHeightPercent: ManagedPreference.PInt
        val keyboardHeightPercentLandscape: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.keyboard_height,
                R.string.portrait,
                "keyboard_height_percent",
                28,
                R.string.landscape,
                "keyboard_height_percent_landscape",
                45,
                10,
                90,
                "%"
            )
            keyboardHeightPercent = primary
            keyboardHeightPercentLandscape = secondary
        }

        val keyboardSidePadding: ManagedPreference.PInt
        val keyboardSidePaddingLandscape: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.keyboard_side_padding,
                R.string.portrait,
                "keyboard_side_padding",
                0,
                R.string.landscape,
                "keyboard_side_padding_landscape",
                0,
                0,
                300,
                "dp"
            )
            keyboardSidePadding = primary
            keyboardSidePaddingLandscape = secondary
        }

        val keyboardBottomPadding: ManagedPreference.PInt
        val keyboardBottomPaddingLandscape: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.keyboard_bottom_padding,
                R.string.portrait,
                "keyboard_bottom_padding",
                0,
                R.string.landscape,
                "keyboard_bottom_padding_landscape",
                0,
                0,
                100,
                "dp"
            )
            keyboardBottomPadding = primary
            keyboardBottomPaddingLandscape = secondary
        }

        val horizontalCandidateStyle = enumList(
            R.string.horizontal_candidate_style,
            "horizontal_candidate_style",
            HorizontalCandidateMode.AutoFillWidth
        )
        val expandedCandidateStyle = enumList(
            R.string.expanded_candidate_style,
            "expanded_candidate_style",
            ExpandedCandidateStyle.Grid
        )

        val expandedCandidateGridSpanCount: ManagedPreference.PInt
        val expandedCandidateGridSpanCountLandscape: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.expanded_candidate_grid_span_count,
                R.string.portrait,
                "expanded_candidate_grid_span_count_portrait",
                6,
                R.string.landscape,
                "expanded_candidate_grid_span_count_landscape",
                8,
                4,
                12,
            )
            expandedCandidateGridSpanCount = primary
            expandedCandidateGridSpanCountLandscape = secondary
        }

        override fun createUi(screen: androidx.preference.PreferenceScreen) {
            val ctx = screen.context
            val byKey = managedPreferencesUi.associateBy { it.key }
            fun addGroup(@androidx.annotation.StringRes titleRes: Int, keys: List<String>) {
                val cat = androidx.preference.PreferenceCategory(ctx).apply {
                    isIconSpaceReserved = false
                    setTitle(titleRes)
                }
                screen.addPreference(cat)
                keys.forEach { k ->
                    val ui = byKey[k] ?: return@forEach
                    cat.addPreference(ui.createUi(ctx).apply {
                        isEnabled = ui.isEnabled()
                    })
                }
            }
            // 按 4 个清晰分组展示；中文键盘布局已归入「输入与词库」，候选栏样式归入「候选窗口」，
            // 系统第三方语音入口归入「高级设置」，此处不再重复或混排。
            addGroup(
                R.string.echo_kbd_cat_appearance,
                listOf(
                    "keyboard_height_percent",
                    "keyboard_side_padding",
                    "keyboard_bottom_padding",
                    "keep_keyboard_letters_uppercase",
                    "popup_on_key_press"
                )
            )
            addGroup(
                R.string.echo_kbd_cat_toolbar,
                listOf(
                    "expand_toolbar_by_default",
                    "echo_toolbar_show_labels",
                    "inline_suggestions",
                    "reset_keyboard_on_focus_change"
                )
            )
            addGroup(
                R.string.echo_kbd_cat_gestures,
                listOf(
                    "swipe_symbol_behavior",
                    "keyboard_long_press_delay",
                    "space_long_press_behavior",
                    "space_swipe_move_cursor",
                    "keyboard_swipe_move_cursor",
                    "expand_keypress_area",
                    "show_lang_switch_key",
                    "lang_switch_key_behavior"
                )
            )
            addGroup(
                R.string.echo_kbd_cat_feedback,
                listOf(
                    "haptic_on_keypress",
                    "button_vibration_press_milliseconds",
                    "button_vibration_press_amplitude",
                    "haptic_on_keyup",
                    "haptic_on_repeat",
                    "sound_on_keypress",
                    "button_sound_volume"
                )
            )
        }

    }

    inner class Candidates :
        ManagedPreferenceCategory(R.string.candidates_window, sharedPreferences) {
        val mode = enumList(
            R.string.show_candidates_window,
            "show_candidates_window",
            FloatingCandidatesMode.InputDevice
        )

        val orientation = enumList(
            R.string.candidates_orientation,
            "candidates_window_orientation",
            FloatingCandidatesOrientation.Automatic
        )

        val windowMinWidth = int(
            R.string.candidates_window_min_width,
            "candidates_window_min_width",
            0,
            0,
            640,
            "dp",
            10
        )

        val windowPadding =
            int(R.string.candidates_window_padding, "candidates_window_padding", 4, 0, 32, "dp")

        val fontSize =
            int(R.string.candidates_font_size, "candidates_window_font_size", 20, 4, 64, "sp")

        val windowRadius =
            int(R.string.candidates_window_radius, "candidates_window_radius", 0, 0, 48, "dp")

        val itemPaddingVertical: ManagedPreference.PInt
        val itemPaddingHorizontal: ManagedPreference.PInt

        init {
            val (primary, secondary) = twinInt(
                R.string.candidates_padding,
                R.string.vertical,
                "candidates_item_padding_vertical",
                2,
                R.string.horizontal,
                "candidates_item_padding_horizontal",
                4,
                0,
                64,
                "dp"
            )
            itemPaddingVertical = primary
            itemPaddingHorizontal = secondary
        }

        override fun createUi(screen: androidx.preference.PreferenceScreen) {
            val ctx = screen.context
            // 1. 虚拟键盘候选栏样式（从虚拟键盘页分离至此，集中管理）
            val virtualCat = androidx.preference.PreferenceCategory(ctx).apply {
                isIconSpaceReserved = false
                setTitle(R.string.echo_cand_cat_virtual)
            }
            screen.addPreference(virtualCat)
            val kbdUiByKey = keyboard.managedPreferencesUi.associateBy { it.key }
            listOf(
                "horizontal_candidate_style",
                "expanded_candidate_style",
                "expanded_candidate_grid_span_count_portrait"
            ).forEach { k ->
                val ui = kbdUiByKey[k] ?: return@forEach
                virtualCat.addPreference(ui.createUi(ctx).apply {
                    isEnabled = ui.isEnabled()
                })
            }

            // 2. 外接物理键盘悬浮候选窗样式
            val floatCat = androidx.preference.PreferenceCategory(ctx).apply {
                isIconSpaceReserved = false
                setTitle(R.string.echo_cand_cat_floating)
            }
            screen.addPreference(floatCat)
            managedPreferencesUi.forEach { ui ->
                floatCat.addPreference(ui.createUi(ctx).apply {
                    isEnabled = ui.isEnabled()
                })
            }
        }
    }

    inner class Clipboard : ManagedPreferenceCategory(R.string.clipboard, sharedPreferences) {
        val clipboardListening = switch(R.string.clipboard_listening, "clipboard_enable", true)
        val clipboardHistoryLimit = int(
            R.string.clipboard_limit,
            "clipboard_limit",
            10,
        ) { clipboardListening.getValue() }
        val clipboardSuggestion = switch(
            R.string.clipboard_suggestion, "clipboard_suggestion", true
        ) { clipboardListening.getValue() }
        val clipboardReturnAfterPaste = switch(
            R.string.clipboard_return_after_paste, "clipboard_return_after_paste", false
        ) { clipboardListening.getValue() }
        val clipboardMaskSensitive = switch(
            R.string.clipboard_mask_sensitive, "clipboard_mask_sensitive", true
        ) { clipboardListening.getValue() }
    }

    inner class Symbols : ManagedPreferenceCategory(R.string.emoji_and_symbols, sharedPreferences) {
        val hideUnsupportedEmojis = switch(
            R.string.hide_unsupported_emojis,
            "hide_unsupported_emojis",
            true
        )

        val defaultEmojiSkinTone = enumList(
            R.string.default_emoji_skin_tone,
            "default_emoji_skin_tone",
            EmojiModifier.SkinTone.Default,
        )
    }

    inner class EchoSync : ManagedPreferenceInternal(sharedPreferences) {
        val serverPrimaryUrl = string("echo_sync_server_primary_url", "")
        val serverBackupUrl = string("echo_sync_server_backup_url", "")
        val serverUsername = string("echo_sync_server_username", "")
        val serverPassword = string("echo_sync_server_password", "")
        val useSeparateEndpoints = bool("echo_sync_use_separate_endpoints", false)
        val serverLastStatus = string("echo_sync_server_last_status", "")

        val scEnabled = bool("echo_sc_enabled", false)
        val scPrimaryUrl = string("echo_sc_primary_url", "")
        val scBackupUrl = string("echo_sc_backup_url", "")
        val scUsername = string("echo_sc_username", "")
        val scPassword = string("echo_sc_password", "")
        val scAutoPush = bool("echo_sc_auto_push", true)
        val scPollIntervalSec = int("echo_sc_poll_interval_sec", 2)
        val scDownloadFiles = bool("echo_sc_download_files", true)
        val scLastStatus = string("echo_sc_last_status", "")

        val rimeSyncEnabled = bool("echo_rime_sync_enabled", false)
        val rimePrimaryUrl = string("echo_rime_primary_url", "")
        val rimeBackupUrl = string("echo_rime_backup_url", "")
        val rimeUsername = string("echo_rime_username", "")
        val rimePassword = string("echo_rime_password", "")
        val rimeDeviceId = string("echo_rime_device_id", "")
        val transferNodeName = string("echo_transfer_node_name", "")
        val rimeSyncIntervalMin = int("echo_rime_sync_interval_min", 60)
        val rimeLastSyncTime = string("echo_rime_last_sync_time", "")
        val rimeLastSyncStatus = string("echo_rime_last_sync_status", "")
    }

    inner class EchoVoice : ManagedPreferenceInternal(sharedPreferences) {
        val useBuiltInVoice = bool("echo_voice_builtin_enabled", true)
        val livePreviewEnabled = bool("echo_voice_live_preview", false)
        val asrEngineMode = string("echo_asr_engine_mode", "online")
        val offlineAsrModelId = string("echo_offline_asr_model_id", "")
        val offlineRimeGrammarId = string("echo_offline_rime_grammar_id", "")
        val modelMirrorPrefix = string("echo_model_mirror_prefix", "")
        val onlineEndpointPresetsJson = string("echo_online_endpoint_presets_json", "")
        val activeAsrPresetId = string("echo_active_asr_preset_id", "")
        val activeLlmPresetId = string("echo_active_llm_preset_id", "")
        val modelProvidersJson = string("echo_model_providers_json", "")
        val activeLlmProviderId = string("echo_active_llm_provider_id", "")
        val activeAsrProviderId = string("echo_active_asr_provider_id", "")
        val configuredModelsJson = string("echo_configured_models_json", "")
        val selectedLlmModelId = string("echo_selected_llm_model_id", "")
        val selectedAsrModelId = string("echo_selected_asr_model_id", "")
        val selectedVoicePolishModelId = string("echo_selected_voice_polish_model_id", "")
        val selectedCloudPredModelId = string("echo_selected_cloud_pred_model_id", "")
        val customAiActionsJson = string("echo_custom_ai_actions_json", "")
        val styleProfileWork = string("echo_ai_style_profile_work", "")
        val styleProfileCasual = string("echo_ai_style_profile_casual", "")

        val asrPrimaryUrl = string("echo_asr_primary_url", "")
        val asrBackupUrl = string("echo_asr_backup_url", "")
        val asrApiKey = string("echo_asr_api_key", "")
        val asrModel = string("echo_asr_model", "whisper-1")
        val asrLanguage = string("echo_asr_language", "")
        val asrPrompt = string("echo_asr_prompt", "")
        val asrTimeoutSec = int("echo_asr_timeout_sec", 25)
        val asrLastStatus = string("echo_asr_last_status", "")

        val llmPostProcessEnabled = bool("echo_llm_post_enabled", false)
        val llmPrimaryUrl = string("echo_llm_primary_url", "")
        val llmBackupUrl = string("echo_llm_backup_url", "")
        val llmApiKey = string("echo_llm_api_key", "")
        val llmModel = string("echo_llm_model", "")
        val llmSystemPrompt = string(
            "echo_llm_system_prompt",
            "你是中英混说语音输入润色助手。修正同音错字、去除嗯、啊、那个等口癖与重复卡顿，补全恰当标点，严格保持原意不变；保留中英混说原貌，不要把英文翻译成中文，将明显被误听成中文谐音的常见英文术语还原为标准英文大小写（如多克→Docker、艾皮艾→API），只输出最终文本，不要解释。"
        )
        val llmTimeoutSec = int("echo_llm_timeout_sec", 20)
        val llmLastStatus = string("echo_llm_last_status", "")
        val spellingCorrectionEnabled = bool("echo_spelling_correction_enabled", true)
        val spellingCorrectionMigratedV2 = bool("echo_spelling_correction_migrated_v2", false)
        val wowtypeCorrectionMigratedV1 = bool("echo_wowtype_correction_migrated_v1", false)
        val wowtypeImeMigratedV1 = bool("echo_wowtype_ime_migrated_v1", false)
        val asrBilingualMigratedV1 = bool("echo_asr_bilingual_migrated_v1", false)
        val autoSpaceCnEn = bool("echo_auto_space_cn_en", false)
        val autoConvertSymbol = bool("echo_auto_convert_symbol", true)
        val autoPairPunct = bool("echo_auto_pair_punct", true)
    }

    inner class EchoPrediction : ManagedPreferenceInternal(sharedPreferences) {
        val localPrediction = bool("echo_local_prediction", true)
        val historyLearningEnabled = bool("echo_pred_history_enabled", true)
        val clipboardAssistEnabled = bool("echo_pred_clipboard_enabled", true)
        val cloudPredictionEnabled = bool("echo_pred_cloud_enabled", false)
        val cloudPredictionModel = string("echo_pred_cloud_model", "")
        val cloudPredictionUseClipboard = bool("echo_pred_cloud_clipboard", false)
        val cloudPredictionDebounceMs = int("echo_pred_cloud_debounce_ms", 350)
    }

    private val providers = mutableListOf<ManagedPreferenceProvider>()

    fun <T : ManagedPreferenceProvider> registerProvider(
        providerF: (SharedPreferences) -> T
    ): T {
        val provider = providerF(sharedPreferences)
        providers.add(provider)
        return provider
    }

    private fun <T : ManagedPreferenceProvider> T.register() = this.apply {
        registerProvider { this }
    }

    val internal = Internal().register()
    val keyboard = Keyboard().register()
    val candidates = Candidates().register()
    val clipboard = Clipboard().register()
    val echoSync = EchoSync().register()
    val echoVoice = EchoVoice().register()
    val echoPrediction = EchoPrediction().register()
    val symbols = Symbols().register()
    val advanced = Advanced().register()

    @Keep
    private val onSharedPreferenceChangeListener =
        SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
            if (key == null) return@OnSharedPreferenceChangeListener
            providers.forEach {
                it.fireChange(key)
            }
        }

    @RequiresApi(Build.VERSION_CODES.N)
    fun syncToDeviceEncryptedStorage() {
        val ctx = appContext.createDeviceProtectedStorageContext()
        val sp = PreferenceManager.getDefaultSharedPreferences(ctx)
        sp.edit {
            listOf(
                internal.verboseLog,
                internal.editorInfoInspector,
                advanced.ignoreSystemCursor,
                advanced.disableAnimation,
                advanced.vivoKeypressWorkaround
            ).forEach {
                it.putValueTo(this@edit)
            }
            listOf(
                keyboard,
                candidates,
                clipboard
            ).forEach { category ->
                category.managedPreferences.forEach {
                    it.value.putValueTo(this@edit)
                }
            }
        }
    }

    companion object {
        private var instance: AppPrefs? = null

        /**
         * MUST call before use
         */
        fun init(sharedPreferences: SharedPreferences) {
            if (instance != null)
                return
            instance = AppPrefs(sharedPreferences)
            sharedPreferences.registerOnSharedPreferenceChangeListener(getInstance().onSharedPreferenceChangeListener)
        }

        fun getInstance() = instance!!
    }
}