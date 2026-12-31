/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2026 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.FrameLayout
import androidx.annotation.Keep
import androidx.core.content.ContextCompat
import androidx.lifecycle.lifecycleScope
import androidx.transition.Slide
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.CapabilityFlag
import org.fcitx.fcitx5.android.core.CapabilityFlags
import org.fcitx.fcitx5.android.core.FcitxEvent
import org.fcitx.fcitx5.android.core.FormattedText
import org.fcitx.fcitx5.android.core.InputMethodEntry
import org.fcitx.fcitx5.android.core.RawConfig
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent
import org.fcitx.fcitx5.android.input.broadcast.InputBroadcastReceiver
import org.fcitx.fcitx5.android.input.broadcast.ReturnKeyDrawableComponent
import org.fcitx.fcitx5.android.input.dependency.fcitx
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.dependency.theme
import org.fcitx.fcitx5.android.input.picker.PickerWindow
import org.fcitx.fcitx5.android.input.popup.PopupActionListener
import org.fcitx.fcitx5.android.input.popup.PopupComponent
import org.fcitx.fcitx5.android.input.wm.EssentialWindow
import org.fcitx.fcitx5.android.input.wm.InputWindow
import org.fcitx.fcitx5.android.input.wm.InputWindowManager
import org.mechdancer.dependency.manager.must
import splitties.views.dsl.core.add
import splitties.views.dsl.core.frameLayout
import splitties.views.dsl.core.lParams
import splitties.views.dsl.core.matchParent

class KeyboardWindow : InputWindow.SimpleInputWindow<KeyboardWindow>(), EssentialWindow,
    InputBroadcastReceiver {

    private val service by manager.inputMethodService()
    private val fcitx by manager.fcitx()
    private val theme by manager.theme()
    private val commonKeyActionListener: CommonKeyActionListener by manager.must()
    private val windowManager: InputWindowManager by manager.must()
    private val popup: PopupComponent by manager.must()
    private val bar: KawaiiBarComponent by manager.must()
    private val returnKeyDrawable: ReturnKeyDrawableComponent by manager.must()

    companion object : EssentialWindow.Key {
        const val PrimaryLayout = "__primary__"
    }

    override val key: EssentialWindow.Key
        get() = KeyboardWindow

    override fun enterAnimation(lastWindow: InputWindow) = Slide().apply {
        slideEdge = Gravity.BOTTOM
    }.takeIf {
        // disable animation switching between picker
        lastWindow !is PickerWindow
    }

    override fun exitAnimation(nextWindow: InputWindow) =
        super.exitAnimation(nextWindow).takeIf {
            // disable animation switching between picker
            nextWindow !is PickerWindow
        }

    private lateinit var keyboardView: FrameLayout

    private val keyboards: HashMap<String, BaseKeyboard> by lazy {
        hashMapOf(
            TextKeyboard.Name to TextKeyboard(context, theme),
            T9Keyboard.Name to T9Keyboard(context, theme),
            NumberKeyboard.Name to NumberKeyboard(context, theme)
        )
    }
    private var currentKeyboardName = ""
    private var lastSymbolType: String by AppPrefs.getInstance().internal.lastSymbolLayout
    private val chineseKeyboardLayoutPref = AppPrefs.getInstance().keyboard.chineseKeyboardLayout
    private var currentIsChineseMode = true
    private var isPasswordInput = false
    private var hasClientPreedit = false
    private var hasPanelPreedit = false
    private var clientPreeditText = ""
    private var panelPreeditText = ""
    private var lastT9FetchedKey: String? = null
    private var t9RefreshPending = false
    private var t9SyllablesJob: Job? = null

    @Keep
    private val chineseLayoutListener = ManagedPreference.OnChangeListener<KeyboardLayoutMode> { _, _ ->
        if (currentKeyboardName != NumberKeyboard.Name) {
            switchLayout(PrimaryLayout, remember = false)
        }
    }

    private val currentKeyboard: BaseKeyboard? get() = keyboards[currentKeyboardName]

    private val keyActionListener = KeyActionListener { it, source ->
        if (it is KeyAction.LayoutSwitchAction) {
            switchLayout(it.act)
        } else {
            commonKeyActionListener.listener.onKeyAction(it, source)
        }
    }

    private val popupActionListener: PopupActionListener by lazy {
        popup.listener
    }

    private fun isChineseIme(ime: InputMethodEntry): Boolean {
        val isLatinSubMode = ime.subMode.label.equals("Latin", ignoreCase = true) ||
            ime.subMode.name.equals("Latin", ignoreCase = true)
        return (ime.languageCode.startsWith("zh") || ime.uniqueName == "wowtype" || ime.uniqueName == "rime") && !isLatinSubMode
    }

    private fun resolvePrimaryLayout(): String {
        if (isPasswordInput) return TextKeyboard.Name
        return if (currentIsChineseMode && chineseKeyboardLayoutPref.getValue() == KeyboardLayoutMode.T9) {
            T9Keyboard.Name
        } else {
            TextKeyboard.Name
        }
    }

    private fun syncT9EngineMode(enabled: Boolean) {
        service.lifecycleScope.launch {
            runCatching {
                fcitx.runIfReady {
                    setAddonSubConfig(
                        "wowtype",
                        "t9_mode",
                        RawConfig(arrayOf(RawConfig("Enabled", if (enabled) "1" else "0")))
                    )
                }
            }
        }
    }

    private fun scheduleT9SyllablesRefresh(force: Boolean = false) {
        val t9 = currentKeyboard as? T9Keyboard ?: return
        val composing = hasClientPreedit || hasPanelPreedit
        if (!composing) {
            t9RefreshPending = false
            lastT9FetchedKey = null
            t9SyllablesJob?.cancel()
            t9SyllablesJob = null
            t9.updateComposingState(false, emptyList())
            return
        }
        val currentKey = "$clientPreeditText\u0000$panelPreeditText"
        if (!force && currentKey == lastT9FetchedKey && !t9RefreshPending) {
            return
        }
        if (t9RefreshPending && !force) {
            return
        }
        t9RefreshPending = true
        t9SyllablesJob?.cancel()
        t9SyllablesJob = service.lifecycleScope.launch(Dispatchers.Main) {
            t9RefreshPending = false
            if (!(hasClientPreedit || hasPanelPreedit)) {
                lastT9FetchedKey = null
                if (currentKeyboard === t9) {
                    t9.updateComposingState(false, emptyList())
                }
                return@launch
            }
            val fetchKey = "$clientPreeditText\u0000$panelPreeditText"
            if (!force && fetchKey == lastT9FetchedKey) {
                return@launch
            }
            val syllables = runCatching {
                val raw = fcitx.runOnReady {
                    getAddonSubConfig("wowtype", "t9_syllables")
                }
                raw.findByName("cfg")?.findByName("Items")?.value
                    ?.split('\n')
                    ?.map { it.trim() }
                    ?.filter { it.isNotEmpty() }
                    ?: emptyList()
            }.getOrDefault(emptyList())
            if (currentKeyboard === t9 && (hasClientPreedit || hasPanelPreedit)) {
                lastT9FetchedKey = fetchKey
                t9.updateComposingState(true, syllables)
            }
        }
    }

    private fun syncT9StateOnAttach(t9: T9Keyboard) {
        val clientText = runCatching { fcitx.runImmediately { clientPreeditCached.toString() } }.getOrDefault("")
        val panelText = runCatching { fcitx.runImmediately { inputPanelCached.preedit.toString() } }.getOrDefault("")
        clientPreeditText = clientText
        panelPreeditText = panelText
        hasClientPreedit = clientText.isNotEmpty()
        hasPanelPreedit = panelText.isNotEmpty()
        if (hasClientPreedit || hasPanelPreedit) {
            scheduleT9SyllablesRefresh(force = true)
        } else {
            lastT9FetchedKey = null
            t9.updateComposingState(false, emptyList())
        }
    }

    // This will be called EXACTLY ONCE
    override fun onCreateView(): View {
        keyboardView = context.frameLayout(R.id.keyboard_view)
        chineseKeyboardLayoutPref.registerOnChangeListener(chineseLayoutListener)
        val ime = runCatching { fcitx.runImmediately { inputMethodEntryCached } }.getOrNull()
        if (ime != null) {
            currentIsChineseMode = isChineseIme(ime)
        }
        attachLayout(resolvePrimaryLayout())
        return keyboardView
    }

    private fun detachCurrentLayout() {
        t9RefreshPending = false
        t9SyllablesJob?.cancel()
        t9SyllablesJob = null
        currentKeyboard?.also {
            it.onDetach()
            keyboardView.removeView(it)
            it.keyActionListener = null
            it.popupActionListener = null
        }
    }

    private fun attachLayout(target: String) {
        currentKeyboardName = target
        syncT9EngineMode(target == T9Keyboard.Name)
        currentKeyboard?.let {
            it.keyActionListener = keyActionListener
            it.popupActionListener = popupActionListener
            keyboardView.apply { add(it, lParams(matchParent, matchParent)) }
            it.onAttach()
            it.onReturnDrawableUpdate(returnKeyDrawable.resourceId)
            it.onInputMethodUpdate(fcitx.runImmediately { inputMethodEntryCached })
            if (it is T9Keyboard) {
                syncT9StateOnAttach(it)
            }
        }
    }

    fun switchLayout(to: String, remember: Boolean = true) {
        ContextCompat.getMainExecutor(service).execute {
            val rawTarget = if (to == PrimaryLayout) resolvePrimaryLayout() else to
            val target = rawTarget.ifEmpty { lastSymbolType }
            if (keyboards.containsKey(target)) {
                if (remember && target != TextKeyboard.Name && target != T9Keyboard.Name) {
                    lastSymbolType = target
                }
                if (target == currentKeyboardName) {
                    syncT9EngineMode(target == T9Keyboard.Name)
                    return@execute
                }
                detachCurrentLayout()
                attachLayout(target)
                if (windowManager.isAttached(this)) {
                    notifyBarLayoutChanged()
                }
            } else {
                if (remember) {
                    lastSymbolType = PickerWindow.Key.Symbol.name
                }
                windowManager.attachWindow(PickerWindow.Key.Symbol)
            }
        }
    }

    override fun onStartInput(info: EditorInfo, capFlags: CapabilityFlags) {
        isPasswordInput = capFlags.has(CapabilityFlag.Password)
        val targetLayout = when (info.inputType and InputType.TYPE_MASK_CLASS) {
            InputType.TYPE_CLASS_NUMBER -> NumberKeyboard.Name
            InputType.TYPE_CLASS_PHONE -> NumberKeyboard.Name
            else -> PrimaryLayout
        }
        switchLayout(targetLayout, remember = false)
    }

    override fun onImeUpdate(ime: InputMethodEntry) {
        currentIsChineseMode = isChineseIme(ime)
        if (currentKeyboardName != NumberKeyboard.Name) {
            val desired = resolvePrimaryLayout()
            if (desired != currentKeyboardName) {
                switchLayout(desired, remember = false)
                return
            }
        }
        currentKeyboard?.onInputMethodUpdate(ime)
    }

    override fun onPreeditEmptyStateUpdate(empty: Boolean) {
        if (empty) {
            hasClientPreedit = false
            hasPanelPreedit = false
            clientPreeditText = ""
            panelPreeditText = ""
            if (currentKeyboard is T9Keyboard) {
                scheduleT9SyllablesRefresh()
            }
        }
    }

    override fun onClientPreeditUpdate(data: FormattedText) {
        val text = data.toString()
        val changed = text != clientPreeditText
        clientPreeditText = text
        hasClientPreedit = text.isNotEmpty()
        if (currentKeyboard is T9Keyboard && changed) {
            scheduleT9SyllablesRefresh()
        }
    }

    override fun onInputPanelUpdate(data: FcitxEvent.InputPanelEvent.Data) {
        val text = data.preedit.toString()
        val changed = text != panelPreeditText
        panelPreeditText = text
        hasPanelPreedit = text.isNotEmpty()
        if (currentKeyboard is T9Keyboard && changed) {
            scheduleT9SyllablesRefresh()
        }
    }

    override fun onCandidateUpdate(data: FcitxEvent.CandidateListEvent.Data) {
        if (currentKeyboard is T9Keyboard && data.candidates.isNotEmpty() && (hasClientPreedit || hasPanelPreedit)) {
            scheduleT9SyllablesRefresh()
        }
    }

    override fun onPunctuationUpdate(mapping: Map<String, String>) {
        currentKeyboard?.onPunctuationUpdate(mapping)
    }

    override fun onReturnKeyDrawableUpdate(resourceId: Int) {
        currentKeyboard?.onReturnDrawableUpdate(resourceId)
    }

    override fun onAttached() {
        syncT9EngineMode(currentKeyboardName == T9Keyboard.Name)
        currentKeyboard?.let {
            it.keyActionListener = keyActionListener
            it.popupActionListener = popupActionListener
            it.onAttach()
            if (it is T9Keyboard) {
                syncT9StateOnAttach(it)
            }
        }
        notifyBarLayoutChanged()
    }

    override fun onDetached() {
        t9RefreshPending = false
        t9SyllablesJob?.cancel()
        t9SyllablesJob = null
        currentKeyboard?.let {
            it.onDetach()
            it.keyActionListener = null
            it.popupActionListener = null
        }
        popup.dismissAll()
    }

    // Call this when
    // 1) the keyboard window was newly attached
    // 2) currently keyboard window is attached and switchLayout was used
    private fun notifyBarLayoutChanged() {
        bar.onKeyboardLayoutSwitched(currentKeyboardName == NumberKeyboard.Name)
    }
}
