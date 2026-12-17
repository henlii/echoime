/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.content.Context
import android.graphics.Typeface
import androidx.annotation.DrawableRes
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.FcitxKeyMapping
import org.fcitx.fcitx5.android.core.KeyState
import org.fcitx.fcitx5.android.core.KeyStates
import org.fcitx.fcitx5.android.core.KeySym
import org.fcitx.fcitx5.android.data.InputFeedbacks
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.input.keyboard.KeyDef.Appearance.Border
import org.fcitx.fcitx5.android.input.keyboard.KeyDef.Appearance.Variant
import org.fcitx.fcitx5.android.input.picker.PickerWindow

val NumLockState = KeyStates(KeyState.NumLock, KeyState.Virtual)

class SymbolKey(
    val symbol: String,
    percentWidth: Float = 0.1f,
    variant: Variant = Variant.Normal,
    popup: Array<Popup>? = null
) : KeyDef(
    Appearance.Text(
        displayText = symbol,
        textSize = 23f,
        percentWidth = percentWidth,
        variant = variant
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction(symbol))
    ),
    popup ?: arrayOf(
        Popup.Preview(symbol),
        Popup.Keyboard.Preset(symbol)
    )
)

class AlphabetKey(
    val character: String,
    val punctuation: String,
    variant: Variant = Variant.Normal,
    popup: Array<Popup>? = null,
    literalPunctuation: Boolean = false
) : KeyDef(
    Appearance.AltText(
        displayText = character,
        altText = punctuation,
        textSize = 21.5f,
        variant = variant,
        literalAltText = literalPunctuation
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction(character)),
        Behavior.Swipe(
            if (!literalPunctuation && punctuation.length == 1 && punctuation[0].code < 128) {
                KeyAction.FcitxKeyAction(punctuation)
            } else {
                KeyAction.CommitAction(punctuation, allowPreedit = literalPunctuation)
            }
        ),
        Behavior.SwipeUp(
            KeyAction.FcitxKeyAction(
                act = character.uppercase(),
                states = KeyStates(KeyState.Virtual, KeyState.Shift)
            )
        ),
        Behavior.SwipeDown(
            KeyAction.FcitxKeyAction(
                act = character.uppercase(),
                states = KeyStates(KeyState.Virtual, KeyState.Shift)
            )
        )
    ),
    popup ?: arrayOf(
        Popup.AltPreview(
            content = character,
            alternative = punctuation,
            transformAlternative = !literalPunctuation,
            swipeUpContent = character.uppercase(),
            transformSwipeUp = false,
            swipeDownContent = character.uppercase(),
            transformSwipeDown = false
        ),
        Popup.Keyboard.Preset(character)
    )
)

class AlphabetDigitKey(
    val character: String,
    altText: String,
    val sym: Int,
    popup: Array<Popup>? = null
) : KeyDef(
    Appearance.AltText(
        displayText = character,
        altText = altText,
        textSize = 23f
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction(character)),
        Behavior.Swipe(KeyAction.SymAction(KeySym(sym), NumLockState))
    ),
    popup ?: arrayOf(
        Popup.AltPreview(character, altText),
        Popup.Keyboard.Preset(character)
    )
) {
    constructor(
        char: String,
        digit: Int,
        popup: Array<Popup>? = null
    ) : this(
        char,
        digit.toString(),
        FcitxKeyMapping.FcitxKey_KP_0 + digit,
        popup
    )
}

class CapsKey : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_capslock_none,
        viewId = R.id.button_caps,
        percentWidth = 0.15f,
        variant = Variant.Alternative
    ),
    setOf(
        Behavior.Press(KeyAction.CapsAction(false)),
        Behavior.LongPress(KeyAction.CapsAction(true))
    )
)

class LayoutSwitchKey(
    displayText: String,
    val to: String = "",
    percentWidth: Float = 0.15f,
    variant: Variant = Variant.Alternative,
    textSize: Float = 16.5f
) : KeyDef(
    Appearance.Text(
        displayText,
        textSize = textSize,
        textStyle = Typeface.NORMAL,
        percentWidth = percentWidth,
        variant = variant
    ),
    setOf(
        Behavior.Press(KeyAction.LayoutSwitchAction(to))
    )
)

class BackspaceKey(
    percentWidth: Float = 0.15f,
    variant: Variant = Variant.Alternative
) : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_baseline_backspace_24,
        percentWidth = percentWidth,
        variant = variant,
        viewId = R.id.button_backspace,
        soundEffect = InputFeedbacks.SoundEffect.Delete
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_BackSpace))),
        Behavior.Repeat(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_BackSpace)))
    )
)

class QuickPhraseKey : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_baseline_format_quote_24,
        variant = Variant.Alternative,
        viewId = R.id.button_quickphrase
    ),
    setOf(
        Behavior.Press(KeyAction.QuickPhraseAction),
        Behavior.LongPress(KeyAction.UnicodeAction)
    )
)

class CommaKey(
    percentWidth: Float,
    variant: Variant,
) : KeyDef(
    Appearance.ImageText(
        displayText = ",",
        textSize = 23f,
        percentWidth = percentWidth,
        variant = variant,
        src = R.drawable.ic_baseline_tag_faces_24
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction(","))
    ),
    arrayOf(
        Popup.Preview(","),
        Popup.Menu(
            arrayOf(
                Popup.Menu.Item(
                    "Emoji",
                    R.drawable.ic_baseline_tag_faces_24,
                    KeyAction.PickerSwitchAction()
                ),
                Popup.Menu.Item(
                    "QuickPhrase",
                    R.drawable.ic_baseline_format_quote_24,
                    KeyAction.QuickPhraseAction
                ),
                Popup.Menu.Item(
                    "Unicode",
                    R.drawable.ic_logo_unicode,
                    KeyAction.UnicodeAction
                )
            )
        )
    )
)

class SymbolSwitchKey(
    displayText: String = "符",
    percentWidth: Float = 0.115f,
    variant: Variant = Variant.Alternative,
    textSize: Float = 16.5f
) : KeyDef(
    Appearance.Text(
        displayText = displayText,
        textSize = textSize,
        textStyle = Typeface.NORMAL,
        percentWidth = percentWidth,
        variant = variant
    ),
    setOf(
        Behavior.Press(KeyAction.PickerSwitchAction(PickerWindow.Key.Symbol))
    ),
    arrayOf(
        Popup.Menu(
            arrayOf(
                Popup.Menu.Item(
                    "Emoji",
                    R.drawable.ic_baseline_tag_faces_24,
                    KeyAction.PickerSwitchAction(PickerWindow.Key.Emoji)
                ),
                Popup.Menu.Item(
                    "QuickPhrase",
                    R.drawable.ic_baseline_format_quote_24,
                    KeyAction.QuickPhraseAction
                ),
                Popup.Menu.Item(
                    "Unicode",
                    R.drawable.ic_logo_unicode,
                    KeyAction.UnicodeAction
                )
            )
        )
    )
)

class EmojiSymbolKey(
    percentWidth: Float = 0.105f,
    variant: Variant = Variant.Alternative
) : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_baseline_tag_faces_24,
        percentWidth = percentWidth,
        variant = variant
    ),
    setOf(
        Behavior.Press(KeyAction.PickerSwitchAction(PickerWindow.Key.Emoji))
    ),
    arrayOf(
        Popup.Menu(
            arrayOf(
                Popup.Menu.Item(
                    "符号",
                    R.drawable.ic_baseline_emoji_symbols_24,
                    KeyAction.PickerSwitchAction(PickerWindow.Key.Symbol)
                ),
                Popup.Menu.Item(
                    "Emoji",
                    R.drawable.ic_baseline_tag_faces_24,
                    KeyAction.PickerSwitchAction(PickerWindow.Key.Emoji)
                ),
                Popup.Menu.Item(
                    "QuickPhrase",
                    R.drawable.ic_baseline_format_quote_24,
                    KeyAction.QuickPhraseAction
                ),
                Popup.Menu.Item(
                    "Unicode",
                    R.drawable.ic_logo_unicode,
                    KeyAction.UnicodeAction
                )
            )
        )
    )
)

class PeriodCommaKey(
    percentWidth: Float = 0.10f,
    variant: Variant = Variant.Normal
) : KeyDef(
    Appearance.AltText(
        displayText = ",",
        altText = ".",
        textSize = 21f,
        percentWidth = percentWidth,
        variant = variant,
        altTopCentered = true
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction(",")),
        Behavior.SwipeUp(KeyAction.FcitxKeyAction("."))
    ),
    arrayOf(
        Popup.AltPreview(
            content = ",",
            alternative = ".",
            swipeUpContent = ".",
            transformSwipeUp = true
        ),
        Popup.Keyboard.Preset(".")
    )
)

class LanguageKey(
    percentWidth: Float = 0.12f,
    variant: Variant = Variant.Alternative
) : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_echo_lang_zh_24,
        percentWidth = percentWidth,
        variant = variant,
        viewId = R.id.button_lang
    ),
    setOf(
        Behavior.Press(KeyAction.LangSwitchAction),
        Behavior.LongPress(KeyAction.ShowInputMethodPickerAction)
    )
)

class SpaceKey(
    topRightHint: String = ""
) : KeyDef(
    Appearance.Text(
        displayText = "空格",
        textSize = 14f,
        percentWidth = 0f,
        border = Border.Special,
        viewId = R.id.button_space,
        soundEffect = InputFeedbacks.SoundEffect.SpaceBar,
        centerIconRes = R.drawable.ic_echo_mic_24,
        topRightHint = topRightHint
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_space))),
        Behavior.LongPress(KeyAction.SpaceLongPressAction)
    )
)

class TextReturnKey(percentWidth: Float = 0.216f) : KeyDef(
    Appearance.Text(
        displayText = "换行",
        textSize = 16.5f,
        textStyle = Typeface.NORMAL,
        percentWidth = percentWidth,
        variant = Variant.Alternative,
        border = Border.Special,
        viewId = R.id.button_return,
        soundEffect = InputFeedbacks.SoundEffect.Return
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_Return)))
    )
)

/**
 * 微信风格回车键外观：普通换行/下一项/上一项为灰底常规字，发送/搜索/前往/完成为绿底白字粗体。
 */
fun applyWeChatReturnKeyStyle(
    keyView: TextKeyView,
    returnDrawable: Int,
    theme: Theme,
    context: Context
) {
    val (labelRes, isAccent) = when (returnDrawable) {
        R.drawable.ic_baseline_send_24 -> R.string.echo_return_send to true
        R.drawable.ic_baseline_search_24 -> R.string.echo_return_search to true
        R.drawable.ic_baseline_arrow_forward_24 -> R.string.echo_return_go to true
        R.drawable.ic_baseline_done_24 -> R.string.echo_return_done to true
        R.drawable.ic_baseline_keyboard_tab_24 -> R.string.echo_return_next to false
        R.drawable.ic_baseline_keyboard_tab_reverse_24 -> R.string.echo_return_previous to false
        else -> R.string.echo_return_newline to false
    }
    val variant = if (isAccent) Variant.Accent else Variant.Alternative
    keyView.mainText.text = context.getString(labelRes)
    keyView.mainText.setTypeface(
        keyView.mainText.typeface,
        if (isAccent) Typeface.BOLD else Typeface.NORMAL
    )
    keyView.mainText.setTextColor(
        if (isAccent) theme.accentKeyTextColor else theme.altKeyTextColor
    )
    keyView.applyKeyBackground(variant)
}

class NumberSpaceKey(
    percentWidth: Float = 0.22699f,
    variant: Variant = Variant.Alternative
) : KeyDef(
    Appearance.Text(
        displayText = "空格",
        textSize = 16.5f,
        textStyle = Typeface.NORMAL,
        percentWidth = percentWidth,
        variant = variant,
        viewId = R.id.button_mini_space,
        soundEffect = InputFeedbacks.SoundEffect.SpaceBar
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_space)))
    )
)

class T9DigitKey(
    label: String,
    digit: Char,
    percentWidth: Float = 0.25767f
) : KeyDef(
    Appearance.AltText(
        displayText = label,
        altText = digit.toString(),
        textSize = 19.5f,
        percentWidth = percentWidth,
        variant = Variant.Normal,
        altOnTop = true
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction(digit.toString())),
        Behavior.SwipeUp(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_KP_0 + (digit - '0')), NumLockState))
    )
)

class T9SeparatorKey(
    percentWidth: Float = 0.25767f
) : KeyDef(
    Appearance.AltText(
        displayText = "@#",
        altText = "1",
        textSize = 19.5f,
        percentWidth = percentWidth,
        variant = Variant.Normal,
        viewId = R.id.button_t9_sep,
        altOnTop = true
    ),
    setOf(
        Behavior.Press(KeyAction.FcitxKeyAction("'")),
        Behavior.SwipeUp(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_KP_1), NumLockState))
    ),
    arrayOf(
        Popup.Keyboard.Explicit(arrayOf("@", "#", "/", ":", ";", "_", "-", "~"))
    )
)

class T9ResetKey(
    percentWidth: Float = 0.22699f
) : KeyDef(
    Appearance.Text(
        displayText = "重输",
        textSize = 16.5f,
        textStyle = Typeface.NORMAL,
        percentWidth = percentWidth,
        variant = Variant.Alternative,
        viewId = R.id.button_t9_reset
    ),
    setOf(
        Behavior.Press(KeyAction.ResetComposingAction)
    )
)

class ReturnKey(percentWidth: Float = 0.15f) : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_baseline_keyboard_return_24,
        percentWidth = percentWidth,
        variant = Variant.Accent,
        border = Border.Special,
        viewId = R.id.button_return,
        soundEffect = InputFeedbacks.SoundEffect.Return
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_Return)))
    ),
    arrayOf(
        Popup.Menu(
            arrayOf(
                Popup.Menu.Item(
                    "Emoji", R.drawable.ic_baseline_tag_faces_24, KeyAction.PickerSwitchAction()
                )
            )
        )
    ),
)

class ImageLayoutSwitchKey(
    @DrawableRes
    icon: Int,
    to: String,
    percentWidth: Float = 0.1f,
    variant: Variant = Variant.AltForeground,
    viewId: Int = -1
) : KeyDef(
    Appearance.Image(
        src = icon,
        percentWidth = percentWidth,
        variant = variant,
        viewId = viewId
    ),
    setOf(
        Behavior.Press(KeyAction.LayoutSwitchAction(to))
    )
)

class ImagePickerSwitchKey(
    @DrawableRes
    icon: Int,
    to: PickerWindow.Key,
    percentWidth: Float = 0.1f,
    variant: Variant = Variant.AltForeground,
    viewId: Int = -1
) : KeyDef(
    Appearance.Image(
        src = icon,
        percentWidth = percentWidth,
        variant = variant,
        viewId = viewId
    ),
    setOf(
        Behavior.Press(KeyAction.PickerSwitchAction(to))
    )
)

class TextPickerSwitchKey(
    text: String,
    to: PickerWindow.Key,
    percentWidth: Float = 0.1f,
    variant: Variant = Variant.AltForeground,
    viewId: Int = -1
) : KeyDef(
    Appearance.Text(
        displayText = text,
        textSize = 16f,
        percentWidth = percentWidth,
        variant = variant,
        viewId = viewId,
        textStyle = Typeface.BOLD
    ),
    setOf(
        Behavior.Press(KeyAction.PickerSwitchAction(to))
    )
)

class MiniSpaceKey : KeyDef(
    Appearance.Image(
        src = R.drawable.ic_baseline_space_bar_24,
        percentWidth = 0.15f,
        variant = Variant.Alternative,
        viewId = R.id.button_mini_space
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(FcitxKeyMapping.FcitxKey_space)))
    )
)

class NumPadKey(
    displayText: String,
    val sym: Int,
    textSize: Float = 16f,
    percentWidth: Float = 0.1f,
    variant: Variant = Variant.Normal
) : KeyDef(
    Appearance.Text(
        displayText,
        textSize = textSize,
        percentWidth = percentWidth,
        variant = variant
    ),
    setOf(
        Behavior.Press(KeyAction.SymAction(KeySym(sym), NumLockState))
    )
)
