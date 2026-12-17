/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.view.View
import androidx.annotation.Keep
import androidx.core.view.allViews
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.InputMethodEntry
import org.fcitx.fcitx5.android.core.KeyState
import org.fcitx.fcitx5.android.core.KeyStates
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.input.popup.PopupAction
import splitties.views.imageResource

@SuppressLint("ViewConstructor")
class TextKeyboard(
    context: Context,
    theme: Theme
) : BaseKeyboard(context, theme, Layout) {

    enum class CapsState { None, Once, Lock }

    companion object {
        const val Name = "Text"

        fun nextCapsState(current: CapsState, lock: Boolean): CapsState =
            if (lock) {
                when (current) {
                    CapsState.Lock -> CapsState.None
                    else -> CapsState.Lock
                }
            } else {
                when (current) {
                    CapsState.None -> CapsState.Once
                    CapsState.Once -> CapsState.Lock
                    CapsState.Lock -> CapsState.None
                }
            }

        val Layout: List<List<KeyDef>> = listOf(
            listOf(
                AlphabetKey("Q", "1"),
                AlphabetKey("W", "2"),
                AlphabetKey("E", "3"),
                AlphabetKey("R", "4"),
                AlphabetKey("T", "5"),
                AlphabetKey("Y", "6"),
                AlphabetKey("U", "7"),
                AlphabetKey("I", "8"),
                AlphabetKey("O", "9"),
                AlphabetKey("P", "0")
            ),
            listOf(
                AlphabetKey("A", "-"),
                AlphabetKey("S", "/"),
                AlphabetKey("D", ":"),
                AlphabetKey("F", ";"),
                AlphabetKey("G", "("),
                AlphabetKey("H", ")"),
                AlphabetKey("J", "~"),
                AlphabetKey("K", "“"),
                AlphabetKey("L", "”")
            ),
            listOf(
                CapsKey(),
                AlphabetKey("Z", "@"),
                AlphabetKey("X", ".", literalPunctuation = true),
                AlphabetKey("C", "#"),
                AlphabetKey("V", "、"),
                AlphabetKey("B", "?"),
                AlphabetKey("N", "!"),
                AlphabetKey("M", "…"),
                BackspaceKey()
            ),
            listOf(
                LayoutSwitchKey("123", NumberKeyboard.Name, 0.152f, KeyDef.Appearance.Variant.Alternative, textSize = 16.5f),
                SymbolSwitchKey("符", 0.098f, KeyDef.Appearance.Variant.Alternative, textSize = 16.5f),
                PeriodCommaKey(0.097f, KeyDef.Appearance.Variant.Normal),
                SpaceKey(),
                LanguageKey(0.110f, KeyDef.Appearance.Variant.Normal),
                TextReturnKey(0.216f)
            )
        )
    }

    val caps: ImageKeyView by lazy { findViewById(R.id.button_caps) }
    val backspace: ImageKeyView by lazy { findViewById(R.id.button_backspace) }
    val quickphrase: ImageKeyView by lazy { findViewById(R.id.button_quickphrase) }
    val lang: ImageKeyView by lazy { findViewById(R.id.button_lang) }
    val space: TextKeyView by lazy { findViewById(R.id.button_space) }
    val `return`: TextKeyView by lazy { findViewById(R.id.button_return) }

    private val showLangSwitchKey = AppPrefs.getInstance().keyboard.showLangSwitchKey
    private val useBuiltInVoice = AppPrefs.getInstance().echoVoice.useBuiltInVoice

    @Keep
    private val showLangSwitchKeyListener = ManagedPreference.OnChangeListener<Boolean> { _, v ->
        updateLangSwitchKey(v)
    }

    @Keep
    private val useBuiltInVoiceListener = ManagedPreference.OnChangeListener<Boolean> { _, _ ->
        updateSpaceAppearance()
    }

    private val keepLettersUppercase by AppPrefs.getInstance().keyboard.keepLettersUppercase

    init {
        caps.layoutMarginRight = 0.08f
        backspace.layoutMarginLeft = 0.08f
        updateLangSwitchKey(showLangSwitchKey.getValue())
        showLangSwitchKey.registerOnChangeListener(showLangSwitchKeyListener)
        updateSpaceAppearance()
        useBuiltInVoice.registerOnChangeListener(useBuiltInVoiceListener)
        org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.ensureLoaded(context)
    }

    private val textKeys: List<TextKeyView> by lazy {
        allViews.filterIsInstance(TextKeyView::class.java).toList()
    }

    private var capsState: CapsState = CapsState.None

    private fun transformAlphabet(c: String): String {
        return when (capsState) {
            CapsState.None -> c.lowercase()
            else -> c.uppercase()
        }
    }

    private var punctuationMapping: Map<String, String> = mapOf()
    private fun transformPunctuation(p: String) = punctuationMapping.getOrDefault(p, p)

    override fun onAction(action: KeyAction, source: KeyActionListener.Source) {
        var transformed = action
        when (action) {
            is KeyAction.FcitxKeyAction -> when (source) {
                KeyActionListener.Source.Keyboard -> {
                    val explicitShift = action.states.has(KeyState.Shift) || action.states.has(KeyState.CapsLock)
                    if (!explicitShift) {
                        when (capsState) {
                            CapsState.None -> {
                                val lower = action.act.lowercase()
                                val spatialAlts = if (isChineseMode && lower.length == 1 && lower[0] in 'a'..'z' && !lastTouchUpX.isNaN() && !lastTouchUpY.isNaN()) {
                                    val landscape = resources.configuration.orientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE
                                    org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.onLetterTap(
                                        primaryChar = lower[0],
                                        touchX = lastTouchUpX,
                                        touchY = lastTouchUpY,
                                        boxes = collectLetterKeyBoxes(),
                                        landscape = landscape
                                    )
                                } else {
                                    ""
                                }
                                transformed = action.copy(act = lower, spatialAlts = spatialAlts)
                            }
                            CapsState.Once -> {
                                transformed = action.copy(
                                    act = action.act.uppercase(),
                                    states = KeyStates(KeyState.Virtual, KeyState.Shift)
                                )
                                resetCapsState()
                            }
                            CapsState.Lock -> {
                                transformed = action.copy(
                                    act = action.act.uppercase(),
                                    states = KeyStates(KeyState.Virtual, KeyState.CapsLock)
                                )
                            }
                        }
                    }
                }
                KeyActionListener.Source.Popup -> {
                    if (capsState == CapsState.Once) {
                        resetCapsState()
                    }
                }
            }
            is KeyAction.CapsAction -> switchCapsState(action.lock)
            else -> {}
        }
        super.onAction(transformed, source)
    }

    override fun onAttach() {
        capsState = CapsState.None
        updateCapsButtonIcon()
        updateAlphabetKeys()
        org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.onSessionBoundary(flush = false)
    }

    override fun onDetach() {
        org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.onSessionBoundary(flush = true)
        super.onDetach()
    }

    override fun onReturnDrawableUpdate(returnDrawable: Int) {
        applyWeChatReturnKeyStyle(`return`, returnDrawable, theme, context)
    }

    private fun updateSpaceAppearance() {
        space.mainText.text = if (isChineseMode) "空格" else "Space"
        space.showCenterIcon(useBuiltInVoice.getValue())
    }

    override fun onPunctuationUpdate(mapping: Map<String, String>) {
        punctuationMapping = mapping
        updatePunctuationKeys()
    }

    private var isChineseMode: Boolean = true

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
        updatePeriodCommaKey()
        if (capsState != CapsState.None) {
            resetCapsState()
        } else {
            updateAlphabetKeys()
        }
    }

    private fun updatePeriodCommaKey() {
        textKeys.forEach { keyView ->
            val altDef = keyView.def as? KeyDef.Appearance.AltText ?: return@forEach
            if (keyView is AltTextKeyView && altDef.displayText == ",") {
                keyView.mainText.text = if (isChineseMode) "，" else ","
                keyView.mainText.setTextColor(theme.keyTextColor)
                keyView.altText.text = if (isChineseMode) "。" else "."
            }
        }
    }

    private fun transformPopupPreview(c: String, transform: Boolean = true): String {
        if (!transform || c.length != 1) return c
        if (c[0].isLetter()) return transformAlphabet(c)
        return transformPunctuation(c)
    }

    override fun onPopupAction(action: PopupAction) {
        val newAction = when (action) {
            is PopupAction.PreviewAction -> action.copy(content = transformPopupPreview(action.content))
            is PopupAction.PreviewUpdateAction -> action.copy(
                content = transformPopupPreview(action.content, transform = action.transform)
            )
            is PopupAction.ShowKeyboardAction -> {
                when (action.keyboard) {
                    is KeyDef.Popup.Keyboard.Preset -> {
                        val label = action.keyboard.label
                        if (label.length == 1 && label[0].isLetter())
                            action.copy(
                                keyboard = action.keyboard.copy(label = transformAlphabet(label))
                            )
                        else action
                    }
                    is KeyDef.Popup.Keyboard.Explicit -> action
                }
            }
            else -> action
        }
        super.onPopupAction(newAction)
    }

    private fun switchCapsState(lock: Boolean = false) {
        capsState = nextCapsState(capsState, lock)
        updateCapsButtonIcon()
        updateAlphabetKeys()
    }

    private fun resetCapsState() {
        capsState = CapsState.None
        updateCapsButtonIcon()
        updateAlphabetKeys()
    }

    private fun updateCapsButtonIcon() {
        val (iconRes, variant, tintColor) = when (capsState) {
            CapsState.None -> Triple(
                R.drawable.ic_capslock_none,
                KeyDef.Appearance.Variant.Alternative,
                theme.altKeyTextColor
            )
            CapsState.Once -> Triple(
                R.drawable.ic_capslock_once,
                KeyDef.Appearance.Variant.Normal,
                theme.keyTextColor
            )
            CapsState.Lock -> Triple(
                R.drawable.ic_capslock_lock,
                KeyDef.Appearance.Variant.Accent,
                theme.accentKeyTextColor
            )
        }
        caps.applyKeyBackground(variant)
        caps.img.apply {
            imageResource = iconRes
            imageTintList = ColorStateList.valueOf(tintColor)
        }
    }

    private fun updateLangSwitchKey(visible: Boolean) {
        lang.visibility = if (visible) View.VISIBLE else View.GONE
    }

    private fun updateAlphabetKeys() {
        textKeys.forEach {
            if (it.def !is KeyDef.Appearance.AltText) return@forEach
            it.mainText.text = it.def.displayText.let { str ->
                if (str.length != 1 || !str[0].isLetter()) return@forEach
                if (isChineseMode || keepLettersUppercase) str.uppercase() else transformAlphabet(str)
            }
        }
    }

    private fun updatePunctuationKeys() {
        textKeys.forEach {
            if (it is AltTextKeyView) {
                if (it.id == R.id.button_lang) return@forEach
                it.def as KeyDef.Appearance.AltText
                if (it.def.displayText == ",") {
                    updatePeriodCommaKey()
                    return@forEach
                }
                it.altText.text = if (it.def.literalAltText) {
                    it.def.altText
                } else {
                    transformPunctuation(it.def.altText)
                }
            } else {
                if (it.id == R.id.button_return || it.id == R.id.button_space) return@forEach
                it.def as KeyDef.Appearance.Text
                it.mainText.text = it.def.displayText.let { str ->
                    if (str.isEmpty() || str[0].run { isLetter() || isWhitespace() }) return@forEach
                    transformPunctuation(str)
                }
            }
        }
    }

}