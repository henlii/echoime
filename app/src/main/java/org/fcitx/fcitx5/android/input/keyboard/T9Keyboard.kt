/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.view.View
import androidx.annotation.Keep
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.InputMethodEntry
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.data.theme.Theme
import splitties.views.dsl.core.add
import splitties.views.dsl.core.lParams
import splitties.views.dsl.core.matchParent
import splitties.views.imageResource

/**
 * 微信风九宫格（T9）拼音键盘。
 * - 左侧 3 行高（18.5% 宽）：空闲态显示常用标点滚动栏（， 。 ？ ！…），组词态自动切换为 WowType 候选音节筛选栏；
 * - 中间 3 列（21%×3）：@# / ABC..WXYZ（右上角柔和灰标 1..9，上滑直出数字）；
 * - 右侧 1 列（18.5%）：退格、重输、表情、换行；
 * - 底行（100%）：符号（18.5% 灰）| 123（14.5% 白）| 空格+麦+0（34% 白）| 中/英（14.5% 白）| 换行（18.5%）。
 */
@SuppressLint("ViewConstructor")
class T9Keyboard(
    context: Context,
    theme: Theme
) : BaseKeyboard(context, theme, Layout, leftSidebarWidthPercent = 0.185f) {

    companion object {
        const val Name = "T9"

        private val IdleChinesePuncts = listOf(
            "，", "。", "？", "！", "…", "、", "：", "；", "（", "）", "“", "”", "~", "—", "@", "#"
        )

        private val IdleEnglishPuncts = listOf(
            ",", ".", "?", "!", "'", "\"", ":", ";", "(", ")", "-", "_", "@", "#"
        )

        // 右侧 81.5% 区域内 4 列权重，折合整屏宽度为 21% | 21% | 21% | 18.5%
        private const val COL_T9 = 0.25767f
        private const val COL_RIGHT = 0.22699f

        val Layout: List<List<KeyDef>> = listOf(
            listOf(
                T9SeparatorKey(COL_T9),
                T9DigitKey("ABC", '2', COL_T9),
                T9DigitKey("DEF", '3', COL_T9),
                BackspaceKey(COL_RIGHT, KeyDef.Appearance.Variant.Alternative),
            ),
            listOf(
                T9DigitKey("GHI", '4', COL_T9),
                T9DigitKey("JKL", '5', COL_T9),
                T9DigitKey("MNO", '6', COL_T9),
                T9ResetKey(COL_RIGHT),
            ),
            listOf(
                T9DigitKey("PQRS", '7', COL_T9),
                T9DigitKey("TUV", '8', COL_T9),
                T9DigitKey("WXYZ", '9', COL_T9),
                EmojiSymbolKey(COL_RIGHT, KeyDef.Appearance.Variant.Alternative),
            ),
            listOf(
                SymbolSwitchKey("符号", 0.185f, KeyDef.Appearance.Variant.Alternative, textSize = 16.5f),
                LayoutSwitchKey("123", NumberKeyboard.Name, 0.145f, KeyDef.Appearance.Variant.Normal, textSize = 17f),
                SpaceKey(topRightHint = "0"),
                LanguageKey(0.145f, KeyDef.Appearance.Variant.Normal),
                TextReturnKey(0.185f),
            )
        )
    }

    val sepKey: AltTextKeyView by lazy { findViewById(R.id.button_t9_sep) }
    val lang: ImageKeyView by lazy { findViewById(R.id.button_lang) }
    val space: TextKeyView by lazy { findViewById(R.id.button_space) }
    val `return`: TextKeyView by lazy { findViewById(R.id.button_return) }

    private val sidebarView = VerticalSymbolSidebarView(context, theme)
    private val showLangSwitchKey = AppPrefs.getInstance().keyboard.showLangSwitchKey
    private val useBuiltInVoice = AppPrefs.getInstance().echoVoice.useBuiltInVoice

    private var isChineseMode: Boolean = true
    private var isComposing: Boolean = false

    @Keep
    private val showLangSwitchKeyListener = ManagedPreference.OnChangeListener<Boolean> { _, v ->
        lang.visibility = if (v) View.VISIBLE else View.GONE
    }

    @Keep
    private val useBuiltInVoiceListener = ManagedPreference.OnChangeListener<Boolean> { _, _ ->
        updateSpaceAppearance()
    }

    init {
        leftSidebarHost?.apply {
            add(sidebarView, lParams(matchParent, matchParent))
        }
        lang.visibility = if (showLangSwitchKey.getValue()) View.VISIBLE else View.GONE
        showLangSwitchKey.registerOnChangeListener(showLangSwitchKeyListener)
        updateSpaceAppearance()
        useBuiltInVoice.registerOnChangeListener(useBuiltInVoiceListener)
        refreshIdleSidebar()
    }

    private fun updateSpaceAppearance() {
        space.mainText.text = if (isChineseMode) "空格" else "Space"
        space.showCenterIcon(useBuiltInVoice.getValue())
    }

    private fun refreshIdleSidebar() {
        val items = if (isChineseMode) IdleChinesePuncts else IdleEnglishPuncts
        sidebarView.setItems(items, isSyllableMode = false) { punct ->
            onAction(KeyAction.CommitAction(punct))
        }
    }

    fun updateComposingState(composing: Boolean, syllables: List<String>) {
        isComposing = composing
        sepKey.mainText.text = if (composing) "分词" else "@#"
        if (composing && syllables.isNotEmpty()) {
            sidebarView.setItems(syllables, isSyllableMode = true) { syl ->
                onAction(KeyAction.T9PickSyllableAction(syl))
            }
        } else {
            refreshIdleSidebar()
        }
    }

    override fun onAction(action: KeyAction, source: KeyActionListener.Source) {
        // 空闲态点击 @# 键直接上屏 @，组词态透传 ' 作为分词隔音符
        val transformed = if (
            source == KeyActionListener.Source.Keyboard &&
            action is KeyAction.FcitxKeyAction &&
            action.act == "'" &&
            !isComposing
        ) {
            KeyAction.CommitAction("@")
        } else {
            action
        }
        super.onAction(transformed, source)
    }

    override fun onAttach() {
        if (!isComposing) {
            refreshIdleSidebar()
        }
    }

    override fun onReturnDrawableUpdate(returnDrawable: Int) {
        applyWeChatReturnKeyStyle(`return`, returnDrawable, theme, context)
    }

    override fun onInputMethodUpdate(ime: InputMethodEntry) {
        val isLatinSubMode = ime.subMode.label.equals("Latin", ignoreCase = true) ||
            ime.subMode.name.equals("Latin", ignoreCase = true)
        isChineseMode = (ime.languageCode.startsWith("zh") || ime.uniqueName == "wowtype" || ime.uniqueName == "rime") && !isLatinSubMode
        updateSpaceAppearance()
        lang.img.imageResource = if (isChineseMode) {
            R.drawable.ic_echo_lang_zh_24
        } else {
            R.drawable.ic_echo_lang_en_24
        }
        lang.img.imageTintList = ColorStateList.valueOf(theme.keyTextColor)
        if (!isComposing) {
            refreshIdleSidebar()
        }
    }
}
