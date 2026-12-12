/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.annotation.SuppressLint
import android.content.Context
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.FcitxKeyMapping
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.input.popup.PopupAction
import splitties.views.dsl.core.add
import splitties.views.dsl.core.lParams
import splitties.views.dsl.core.matchParent

@SuppressLint("ViewConstructor")
class NumberKeyboard(
    context: Context,
    theme: Theme,
) : BaseKeyboard(context, theme, Layout, leftSidebarWidthPercent = 0.185f) {

    companion object {
        const val Name = "Number"

        private val SidebarSymbols = listOf(
            "@", "%", "-", "+", "/", "*", "=", ":", "(", ")", "#", "￥", "$", ",", "_", "~"
        )

        // 右侧 81.5% 区域内 4 列权重，折合整屏宽度为 21% | 21% | 21% | 18.5%
        private const val COL_NUM = 0.25767f
        private const val COL_RIGHT = 0.22699f

        val Layout: List<List<KeyDef>> = listOf(
            listOf(
                NumPadKey("1", FcitxKeyMapping.FcitxKey_KP_1, 26f, COL_NUM),
                NumPadKey("2", FcitxKeyMapping.FcitxKey_KP_2, 26f, COL_NUM),
                NumPadKey("3", FcitxKeyMapping.FcitxKey_KP_3, 26f, COL_NUM),
                BackspaceKey(COL_RIGHT, KeyDef.Appearance.Variant.Alternative),
            ),
            listOf(
                NumPadKey("4", FcitxKeyMapping.FcitxKey_KP_4, 26f, COL_NUM),
                NumPadKey("5", FcitxKeyMapping.FcitxKey_KP_5, 26f, COL_NUM),
                NumPadKey("6", FcitxKeyMapping.FcitxKey_KP_6, 26f, COL_NUM),
                NumberSpaceKey(COL_RIGHT, KeyDef.Appearance.Variant.Alternative),
            ),
            listOf(
                NumPadKey("7", FcitxKeyMapping.FcitxKey_KP_7, 26f, COL_NUM),
                NumPadKey("8", FcitxKeyMapping.FcitxKey_KP_8, 26f, COL_NUM),
                NumPadKey("9", FcitxKeyMapping.FcitxKey_KP_9, 26f, COL_NUM),
                EmojiSymbolKey(COL_RIGHT, KeyDef.Appearance.Variant.Alternative),
            ),
            listOf(
                ImageLayoutSwitchKey(
                    R.drawable.ic_baseline_arrow_back_24,
                    KeyboardWindow.PrimaryLayout,
                    0.185f,
                    KeyDef.Appearance.Variant.Accent
                ),
                SymbolSwitchKey("符号", 0.210f, KeyDef.Appearance.Variant.Normal, textSize = 17f),
                NumPadKey("0", FcitxKeyMapping.FcitxKey_KP_0, 26f, 0.210f),
                NumPadKey(".", FcitxKeyMapping.FcitxKey_KP_Decimal, 26f, 0.210f),
                TextReturnKey(0.185f),
            )
        )
    }

    val backspace: ImageKeyView by lazy { findViewById(R.id.button_backspace) }
    val space: TextKeyView by lazy { findViewById(R.id.button_mini_space) }
    val `return`: TextKeyView by lazy { findViewById(R.id.button_return) }

    private val sidebarView = VerticalSymbolSidebarView(context, theme)

    init {
        leftSidebarHost?.apply {
            add(sidebarView, lParams(matchParent, matchParent))
        }
        sidebarView.setItems(SidebarSymbols, isSyllableMode = false) { sym ->
            onAction(KeyAction.CommitAction(sym))
        }
    }

    override fun onReturnDrawableUpdate(returnDrawable: Int) {
        applyWeChatReturnKeyStyle(`return`, returnDrawable, theme, context)
    }

    @SuppressLint("MissingSuperCall")
    override fun onPopupAction(action: PopupAction) {
        // leave empty on purpose to disable popup in NumberKeyboard
    }
}
