/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.os.Build
import android.view.KeyEvent
import android.view.View
import android.widget.PopupMenu
import android.widget.Toast
import androidx.annotation.ColorInt
import androidx.annotation.DrawableRes
import androidx.core.graphics.ColorUtils
import androidx.core.text.buildSpannedString
import androidx.core.text.color
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.Action
import org.fcitx.fcitx5.android.core.SubtypeManager
import org.fcitx.fcitx5.android.daemon.FcitxConnection
import org.fcitx.fcitx5.android.daemon.launchOnReady
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.voice.EchoVoiceController
import org.fcitx.fcitx5.android.input.FcitxInputMethodService
import org.fcitx.fcitx5.android.input.clipboard.ClipboardWindow
import org.fcitx.fcitx5.android.input.editing.TextEditingWindow
import org.fcitx.fcitx5.android.input.editorinfo.EditorInfoWindow
import org.fcitx.fcitx5.android.input.keyboard.KeyboardLayoutMode
import org.fcitx.fcitx5.android.input.picker.PickerWindow
import org.fcitx.fcitx5.android.input.status.StatusAreaEntry
import org.fcitx.fcitx5.android.input.wm.InputWindowManager
import org.fcitx.fcitx5.android.utils.AppUtil
import org.fcitx.fcitx5.android.utils.DeviceUtil
import org.fcitx.fcitx5.android.utils.alpha
import splitties.dimensions.dp
import splitties.resources.styledColor

/**
 * 统一管理功能区（StatusAreaWindow）与顶部快捷功能条的功能条目、持久化配置与执行逻辑。
 * 功能条中可配置的条目与功能区中的全部功能严格同源。
 */
object EchoToolbarCatalog {

    const val ID_AI_ASSISTANT = "ai_assistant"
    const val ID_KEYBOARD_LAYOUT = "keyboard_layout"
    const val ID_EMOJI = "emoji"
    const val ID_CLIPBOARD = "clipboard"
    const val ID_TEXT_EDITING = "text_editing"
    const val ID_UNDO = "undo"
    const val ID_VOICE = "voice"
    const val ID_FILE_TRANSFER = "file_transfer"
    const val ID_THEME = "theme"
    const val ID_INPUT_METHOD = "input_method"
    const val ID_RELOAD_CONFIG = "reload_config"
    const val ID_KEYBOARD_SETTINGS = "keyboard_settings"
    const val ID_SETTINGS = "settings"
    const val ID_EDITOR_INFO = "editor_info"

    private const val LEGACY_DEFAULT_PINNED_IDS = "ai_assistant,emoji,clipboard,text_editing,undo"
    const val DEFAULT_PINNED_IDS = "ai_assistant,keyboard_layout,clipboard,text_editing,undo"

    data class ToolbarItem(
        val id: String,
        val label: String,
        @DrawableRes
        val icon: Int,
        val active: Boolean = false,
        val fcitxAction: Action? = null
    )

    fun parsePinnedIds(raw: String): List<String> {
        if (raw.isBlank()) return emptyList()
        val effective = if (raw.trim() == LEGACY_DEFAULT_PINNED_IDS) DEFAULT_PINNED_IDS else raw
        val seen = LinkedHashSet<String>()
        effective.split(',').forEach { token ->
            val id = token.trim()
            if (id.isNotEmpty()) seen.add(id)
        }
        return seen.toList()
    }

    fun serializePinnedIds(ids: List<String>): String =
        ids.map { it.trim() }.filter { it.isNotEmpty() }.distinct().joinToString(",")

    fun togglePinnedId(current: List<String>, id: String): List<String> {
        val trimmed = id.trim()
        if (trimmed.isEmpty()) return current
        return if (trimmed in current) {
            current.filterNot { it == trimmed }
        } else {
            current + trimmed
        }
    }

    fun movePinnedId(current: List<String>, from: Int, to: Int): List<String> {
        if (from !in current.indices || to !in current.indices || from == to) return current
        val mutable = current.toMutableList()
        val item = mutable.removeAt(from)
        mutable.add(to, item)
        return mutable
    }

    fun buildAllItems(
        context: Context,
        actions: Array<Action>,
        includeEditorInfo: Boolean = false
    ): List<ToolbarItem> {
        val list = ArrayList<ToolbarItem>(13 + actions.size)
        list.add(ToolbarItem(ID_AI_ASSISTANT, context.getString(R.string.echo_func_ai), R.drawable.ic_baseline_auto_awesome_24))
        list.add(ToolbarItem(ID_KEYBOARD_LAYOUT, context.getString(R.string.echo_func_layout), R.drawable.ic_baseline_keyboard_24))
        list.add(ToolbarItem(ID_EMOJI, context.getString(R.string.echo_func_emoji), R.drawable.ic_baseline_tag_faces_24))
        list.add(ToolbarItem(ID_CLIPBOARD, context.getString(R.string.echo_func_clipboard), R.drawable.ic_clipboard))
        list.add(ToolbarItem(ID_TEXT_EDITING, context.getString(R.string.echo_func_editing), R.drawable.ic_cursor_move))
        list.add(ToolbarItem(ID_UNDO, context.getString(R.string.echo_func_undo), R.drawable.ic_baseline_undo_24))
        list.add(ToolbarItem(ID_VOICE, context.getString(R.string.echo_func_voice), R.drawable.ic_echo_mic_24))
        list.add(ToolbarItem(ID_FILE_TRANSFER, context.getString(R.string.echo_func_transfer), R.drawable.ic_baseline_send_24))
        list.add(ToolbarItem(ID_THEME, context.getString(R.string.theme), R.drawable.ic_baseline_palette_24))
        list.add(ToolbarItem(ID_INPUT_METHOD, context.getString(R.string.input_method_options), R.drawable.ic_baseline_language_24))
        list.add(ToolbarItem(ID_RELOAD_CONFIG, context.getString(R.string.reload_config), R.drawable.ic_baseline_sync_24))
        list.add(ToolbarItem(ID_KEYBOARD_SETTINGS, context.getString(R.string.virtual_keyboard), R.drawable.ic_baseline_keyboard_24))
        list.add(ToolbarItem(ID_SETTINGS, context.getString(R.string.echo_func_settings), R.drawable.ic_baseline_settings_24))
        if (includeEditorInfo) {
            list.add(ToolbarItem(ID_EDITOR_INFO, context.getString(R.string.editor_info_inspector), R.drawable.ic_baseline_info_24))
        }
        actions.forEach { action ->
            val entry = StatusAreaEntry.fromAction(action)
            list.add(
                ToolbarItem(
                    id = "fcitx:${action.name}",
                    label = entry.label,
                    icon = entry.icon,
                    active = entry.active,
                    fcitxAction = action
                )
            )
        }
        return list
    }

    fun resolvePinnedItems(allItems: List<ToolbarItem>, pinnedIds: List<String>): List<ToolbarItem> {
        val byId = allItems.associateBy { it.id }
        return pinnedIds.mapNotNull { byId[it] }
    }

    @ColorInt
    fun blendColor(@ColorInt base: Int, @ColorInt tint: Int, ratio: Float): Int =
        ColorUtils.blendARGB(base, tint, ratio.coerceIn(0f, 1f))

    fun createCapsuleBackground(
        context: Context,
        @ColorInt fillColor: Int,
        @ColorInt strokeColor: Int,
        @ColorInt rippleColor: Int,
        cornerRadiusDp: Float = 999f
    ): Drawable {
        val radiusPx = context.dp(cornerRadiusDp)
        val content = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = radiusPx
            setColor(fillColor)
            setStroke(maxOf(1, context.dp(1)), strokeColor)
        }
        val mask = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = radiusPx
            setColor(Color.WHITE)
        }
        return RippleDrawable(ColorStateList.valueOf(rippleColor), content, mask)
    }

    fun executeItem(
        item: ToolbarItem,
        anchor: View,
        context: Context,
        service: FcitxInputMethodService,
        fcitx: FcitxConnection,
        windowManager: InputWindowManager,
        voiceController: EchoVoiceController,
        onPopupCreated: (PopupMenu) -> Unit = {}
    ) {
        val action = item.fcitxAction
        if (action != null) {
            val subActions = action.menu
            if (subActions.isNullOrEmpty()) {
                fcitx.launchOnReady { it.activateAction(action.id) }
                return
            }
            val popup = PopupMenu(context, anchor)
            val menu = popup.menu
            val hasDivider =
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && !DeviceUtil.isHMOS && !DeviceUtil.isHonorMagicOS) {
                    menu.setGroupDividerEnabled(true)
                    true
                } else {
                    false
                }
            var groupId = 0
            subActions.forEach { sub ->
                if (sub.isSeparator) {
                    if (hasDivider) {
                        groupId++
                    } else {
                        val dividerString = buildSpannedString {
                            color(context.styledColor(android.R.attr.colorForeground).alpha(0.4f)) {
                                append("──────────")
                            }
                        }
                        menu.add(groupId, 0, 0, dividerString).apply { isEnabled = false }
                    }
                } else {
                    menu.add(groupId, 0, 0, sub.shortText).apply {
                        setOnMenuItemClickListener {
                            fcitx.launchOnReady { it.activateAction(sub.id) }
                            true
                        }
                    }
                }
            }
            onPopupCreated(popup)
            popup.show()
            return
        }

        when (item.id) {
            ID_AI_ASSISTANT -> windowManager.attachWindow(EchoAiAssistantWindow())
            ID_KEYBOARD_LAYOUT -> {
                val pref = AppPrefs.getInstance().keyboard.chineseKeyboardLayout
                val next = if (pref.getValue() == KeyboardLayoutMode.T9) {
                    KeyboardLayoutMode.Qwerty
                } else {
                    KeyboardLayoutMode.T9
                }
                pref.setValue(next)
                val msg = if (next == KeyboardLayoutMode.T9) {
                    context.getString(R.string.echo_keyboard_layout_switched_t9)
                } else {
                    context.getString(R.string.echo_keyboard_layout_switched_qwerty)
                }
                Toast.makeText(service, msg, Toast.LENGTH_SHORT).show()
            }
            ID_EMOJI -> windowManager.attachWindow(PickerWindow.Key.Emoji)
            ID_CLIPBOARD -> windowManager.attachWindow(ClipboardWindow())
            ID_TEXT_EDITING -> windowManager.attachWindow(TextEditingWindow())
            ID_UNDO -> service.sendCombinationKeyEvents(KeyEvent.KEYCODE_Z, ctrl = true)
            ID_VOICE -> voiceController.onVoiceTapToggle()
            ID_FILE_TRANSFER -> AppUtil.launchMainToEchoTransfer(context)
            ID_THEME -> AppUtil.launchMainToThemeList(context)
            ID_INPUT_METHOD -> fcitx.runImmediately { inputMethodEntryCached }.let {
                AppUtil.launchMainToInputMethodConfig(context, it.uniqueName, it.displayName)
            }
            ID_RELOAD_CONFIG -> fcitx.launchOnReady { f ->
                f.reloadConfig()
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                    SubtypeManager.syncWith(f.enabledIme())
                }
                service.lifecycleScope.launch {
                    Toast.makeText(service, R.string.done, Toast.LENGTH_SHORT).show()
                }
            }
            ID_KEYBOARD_SETTINGS -> AppUtil.launchMainToKeyboard(context)
            ID_SETTINGS -> AppUtil.launchMain(context)
            ID_EDITOR_INFO -> windowManager.attachWindow(EditorInfoWindow())
        }
    }

    fun executeLongClick(
        item: ToolbarItem,
        service: FcitxInputMethodService
    ): Boolean {
        if (item.id == ID_UNDO) {
            service.sendCombinationKeyEvents(KeyEvent.KEYCODE_Z, ctrl = true, shift = true)
            return true
        }
        return false
    }
}
