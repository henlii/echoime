/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.keyboard

import android.content.Context
import android.graphics.Rect
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import androidx.annotation.CallSuper
import androidx.annotation.DrawableRes
import androidx.constraintlayout.widget.ConstraintLayout
import androidx.constraintlayout.widget.Guideline
import androidx.core.view.children
import androidx.core.view.updateLayoutParams
import org.fcitx.fcitx5.android.core.FcitxKeyMapping
import org.fcitx.fcitx5.android.core.InputMethodEntry
import org.fcitx.fcitx5.android.core.KeyStates
import org.fcitx.fcitx5.android.core.KeySym
import org.fcitx.fcitx5.android.data.InputFeedbacks
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.data.theme.Theme
import org.fcitx.fcitx5.android.input.keyboard.CustomGestureView.GestureType
import org.fcitx.fcitx5.android.input.keyboard.CustomGestureView.OnGestureListener
import org.fcitx.fcitx5.android.input.popup.PopupAction
import org.fcitx.fcitx5.android.input.popup.PopupActionListener
import splitties.dimensions.dp
import splitties.views.dsl.constraintlayout.above
import splitties.views.dsl.constraintlayout.below
import splitties.views.dsl.constraintlayout.bottomOfParent
import splitties.views.dsl.constraintlayout.bottomToBottomOf
import splitties.views.dsl.constraintlayout.centerHorizontally
import splitties.views.dsl.constraintlayout.centerVertically
import splitties.views.dsl.constraintlayout.constraintLayout
import splitties.views.dsl.constraintlayout.lParams
import splitties.views.dsl.constraintlayout.leftOfParent
import splitties.views.dsl.constraintlayout.leftToRightOf
import splitties.views.dsl.constraintlayout.rightOfParent
import splitties.views.dsl.constraintlayout.rightToLeftOf
import splitties.views.dsl.constraintlayout.topOfParent
import splitties.views.dsl.core.add
import kotlin.math.absoluteValue
import kotlin.math.roundToInt

abstract class BaseKeyboard(
    context: Context,
    protected val theme: Theme,
    private val keyLayout: List<List<KeyDef>>,
    private val leftSidebarWidthPercent: Float = 0f
) : ConstraintLayout(context) {

    var keyActionListener: KeyActionListener? = null

    private val prefs = AppPrefs.getInstance()

    private val popupOnKeyPress by prefs.keyboard.popupOnKeyPress
    private val expandKeypressArea by prefs.keyboard.expandKeypressArea
    private val swipeSymbolDirection by prefs.keyboard.swipeSymbolDirection

    private val spaceSwipeMoveCursor = prefs.keyboard.spaceSwipeMoveCursor
    private val keyboardSwipeMoveCursor = prefs.keyboard.keyboardSwipeMoveCursor
    private val spaceKeyLongPressBehavior by prefs.keyboard.spaceKeyLongPressBehavior
    private val useBuiltInVoice by prefs.echoVoice.useBuiltInVoice
    private val spaceKeys = mutableListOf<KeyView>()
    private val spaceSwipeChangeListener = ManagedPreference.OnChangeListener<Boolean> { _, _ ->
        updateSpaceSwipeEnabled()
    }
    private val keyboardSwipeChangeListener = ManagedPreference.OnChangeListener<Boolean> { _, _ ->
        updateSpaceSwipeEnabled()
    }

    private fun updateSpaceSwipeEnabled() {
        val enableOnSpace = !keyboardSwipeMoveCursor.getValue() && spaceSwipeMoveCursor.getValue()
        spaceKeys.forEach {
            it.swipeEnabled = enableOnSpace
        }
    }

    private var voiceHoldActive = false
    private var voiceCancelZone = false
    private val voiceCancelThresholdY = dp(56f)

    // 全键盘区水平滑动移动光标状态（单指、避开退格键与字母上下滑、避开双手连打）
    private val cursorActivateSlop = dp(28f)
    private val cursorVerticalBlockSlop = dp(24f)
    private val cursorStepPx = dp(12f)
    private var cursorPointerId = MotionEvent.INVALID_POINTER_ID
    private var cursorDownX = 0f
    private var cursorDownY = 0f
    private var cursorLastX = 0f
    private var cursorUnconsumedX = 0f
    private var cursorSliding = false
    private var cursorBlockedForGesture = false

    private val vivoKeypressWorkaround by prefs.advanced.vivoKeypressWorkaround

    private val hapticOnRepeat by prefs.keyboard.hapticOnRepeat

    var popupActionListener: PopupActionListener? = null

    private val selectionSwipeThreshold = dp(10f)
    private val inputSwipeThreshold = dp(36f)

    // a rather large threshold effectively disables swipe of the direction
    private val disabledSwipeThreshold = dp(800f)

    private val keyRows: List<ConstraintLayout>

    protected var lastTouchUpX: Float = Float.NaN
        private set
    protected var lastTouchUpY: Float = Float.NaN
        private set
    private var cachedLetterKeyBoxes: Map<Char, org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.KeyBox>? = null

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        super.onLayout(changed, left, top, right, bottom)
        if (changed) {
            cachedLetterKeyBoxes = null
        }
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        val action = ev.actionMasked
        val recordUp = action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP
        if (recordUp) {
            val idx = ev.actionIndex
            lastTouchUpX = ev.getX(idx)
            lastTouchUpY = ev.getY(idx)
        }
        return try {
            super.dispatchTouchEvent(ev)
        } finally {
            if (recordUp) {
                lastTouchUpX = Float.NaN
                lastTouchUpY = Float.NaN
            }
        }
    }

    protected fun collectLetterKeyBoxes(): Map<Char, org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.KeyBox> {
        cachedLetterKeyBoxes?.let { return it }
        val out = HashMap<Char, org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.KeyBox>(26)
        val rowRect = Rect()
        val keyRect = Rect()
        for (row in keyRows) {
            row.getHitRect(rowRect)
            if (rowRect.width() <= 0 || rowRect.height() <= 0) continue
            for (child in row.children) {
                val kv = child as? TextKeyView ?: continue
                if (kv.visibility != View.VISIBLE) continue
                val label = when (val d = kv.def) {
                    is KeyDef.Appearance.AltText -> d.displayText
                    is KeyDef.Appearance.Text -> d.displayText
                    else -> continue
                }
                if (label.length != 1) continue
                val ch = label[0].lowercaseChar()
                if (ch !in 'a'..'z') continue
                kv.getHitRect(keyRect)
                if (keyRect.width() <= 0 || keyRect.height() <= 0) continue
                keyRect.offset(rowRect.left, rowRect.top)
                // 扣除边缘扩展热区（layoutMarginLeft / layoutMarginRight），还原真实视觉键帽区域
                val fullW = keyRect.width().toFloat()
                val visualLeft = keyRect.left + fullW * kv.layoutMarginLeft
                val visualRight = keyRect.right - fullW * kv.layoutMarginRight
                if (visualRight <= visualLeft) continue
                out[ch] = org.fcitx.fcitx5.android.echoime.ai.EchoSpatialTouchModel.KeyBox(
                    ch = ch,
                    left = visualLeft,
                    top = keyRect.top.toFloat(),
                    right = visualRight,
                    bottom = keyRect.bottom.toFloat()
                )
            }
        }
        if (out.size >= 26) {
            cachedLetterKeyBoxes = out
        }
        return out
    }

    protected var leftSidebarHost: FrameLayout? = null
        private set

    init {
        isMotionEventSplittingEnabled = true
        keyRows = keyLayout.map { row ->
            val keyViews = row.map(::createKeyView)
            constraintLayout Row@{
                isMotionEventSplittingEnabled = true
                var totalWidth = 0f
                keyViews.forEachIndexed { index, view ->
                    add(view, lParams {
                        centerVertically()
                        if (index == 0) {
                            leftOfParent()
                            horizontalChainStyle = LayoutParams.CHAIN_PACKED
                        } else {
                            leftToRightOf(keyViews[index - 1])
                        }
                        if (index == keyViews.size - 1) {
                            rightOfParent()
                            // for RTL
                            horizontalChainStyle = LayoutParams.CHAIN_PACKED
                        } else {
                            rightToLeftOf(keyViews[index + 1])
                        }
                        val def = row[index]
                        matchConstraintPercentWidth = def.appearance.percentWidth
                    })
                    row[index].appearance.percentWidth.let {
                        // 0f means fill remaining space, thus does not need expanding
                        totalWidth += if (it != 0f) it else 1f
                    }
                }
                if (expandKeypressArea && totalWidth < 1f) {
                    val free = (1f - totalWidth) / 2f
                    keyViews.first().apply {
                        updateLayoutParams<LayoutParams> {
                            matchConstraintPercentWidth += free
                        }
                        layoutMarginLeft = free / (row.first().appearance.percentWidth + free)
                    }
                    keyViews.last().apply {
                        updateLayoutParams<LayoutParams> {
                            matchConstraintPercentWidth += free
                        }
                        layoutMarginRight = free / (row.last().appearance.percentWidth + free)
                    }
                }
            }
        }
        val hasLeftSidebar = leftSidebarWidthPercent > 0f && keyRows.size >= 4
        val sidebarGuideline = if (hasLeftSidebar) {
            Guideline(context).apply {
                id = View.generateViewId()
            }.also { g ->
                add(g, LayoutParams(0, 0).apply {
                    orientation = LayoutParams.VERTICAL
                    guidePercent = leftSidebarWidthPercent
                })
            }
        } else null
        val sidebar = if (hasLeftSidebar) {
            FrameLayout(context).apply {
                id = org.fcitx.fcitx5.android.R.id.left_sidebar_host
            }.also { leftSidebarHost = it }
        } else null

        keyRows.forEachIndexed { index, row ->
            add(row, lParams {
                if (index == 0) topOfParent()
                else below(keyRows[index - 1])
                if (index == keyRows.size - 1) bottomOfParent()
                else above(keyRows[index + 1])
                if (sidebarGuideline != null && index < 3) {
                    leftToRightOf(sidebarGuideline)
                    rightOfParent()
                } else {
                    centerHorizontally()
                }
            })
        }
        if (sidebar != null && sidebarGuideline != null) {
            add(sidebar, lParams {
                leftOfParent()
                rightToLeftOf(sidebarGuideline)
                topOfParent()
                bottomToBottomOf(keyRows[2])
            })
        }
        spaceSwipeMoveCursor.registerOnChangeListener(spaceSwipeChangeListener)
        keyboardSwipeMoveCursor.registerOnChangeListener(keyboardSwipeChangeListener)
    }

    private fun createKeyView(def: KeyDef): KeyView {
        return when (def.appearance) {
            is KeyDef.Appearance.AltText -> AltTextKeyView(context, theme, def.appearance)
            is KeyDef.Appearance.ImageText -> ImageTextKeyView(context, theme, def.appearance)
            is KeyDef.Appearance.Text -> TextKeyView(context, theme, def.appearance)
            is KeyDef.Appearance.Image -> ImageKeyView(context, theme, def.appearance)
        }.apply {
            soundEffect = when (def) {
                is SpaceKey -> InputFeedbacks.SoundEffect.SpaceBar
                is MiniSpaceKey -> InputFeedbacks.SoundEffect.SpaceBar
                is BackspaceKey -> InputFeedbacks.SoundEffect.Delete
                is ReturnKey -> InputFeedbacks.SoundEffect.Return
                else -> InputFeedbacks.SoundEffect.Standard
            }
            if (def is SpaceKey) {
                spaceKeys.add(this)
                trackPointerAfterLongPress = true
                swipeEnabled = !keyboardSwipeMoveCursor.getValue() && spaceSwipeMoveCursor.getValue()
                swipeRepeatEnabled = true
                swipeThresholdX = selectionSwipeThreshold
                swipeThresholdY = disabledSwipeThreshold
                onGestureListener = OnGestureListener { view, event ->
                    if (voiceHoldActive) {
                        when (event.type) {
                            GestureType.Move -> {
                                val inCancel = event.y < -voiceCancelThresholdY
                                if (inCancel != voiceCancelZone) {
                                    voiceCancelZone = inCancel
                                    onAction(KeyAction.VoiceHoldMoveAction(inCancel))
                                }
                                true
                            }
                            GestureType.Up -> {
                                val cancel = event.isCancel || voiceCancelZone
                                voiceHoldActive = false
                                voiceCancelZone = false
                                onAction(KeyAction.VoiceHoldEndAction(cancel))
                                true
                            }
                            else -> true
                        }
                    } else {
                        when (event.type) {
                            GestureType.Move -> when (val count = event.countX) {
                                0 -> false
                                else -> {
                                    val sym =
                                        if (count > 0) FcitxKeyMapping.FcitxKey_Right else FcitxKeyMapping.FcitxKey_Left
                                    val action = KeyAction.SymAction(KeySym(sym), KeyStates.Virtual)
                                    repeat(count.absoluteValue) {
                                        onAction(action)
                                        if (hapticOnRepeat) InputFeedbacks.hapticFeedback(view)
                                    }
                                    true
                                }
                            }
                            else -> false
                        }
                    }
                }
            } else if (def is BackspaceKey) {
                swipeEnabled = true
                swipeRepeatEnabled = true
                swipeThresholdX = selectionSwipeThreshold
                swipeThresholdY = inputSwipeThreshold
                onGestureListener = OnGestureListener { view, event ->
                    when (event.type) {
                        GestureType.Move -> {
                            if (event.totalY < 0) {
                                true
                            } else {
                                val count = event.countX
                                if (count != 0) {
                                    onAction(KeyAction.MoveSelectionAction(count))
                                    if (hapticOnRepeat) InputFeedbacks.hapticFeedback(view)
                                    true
                                } else false
                            }
                        }
                        GestureType.Up -> {
                            if (!event.isCancel && event.totalY < 0 && event.totalX.absoluteValue <= 2) {
                                onAction(KeyAction.ClearBeforeCursorAction)
                                InputFeedbacks.hapticFeedback(view)
                                true
                            } else {
                                onAction(KeyAction.DeleteSelectionAction(event.totalX))
                                false
                            }
                        }
                        else -> false
                    }
                }
            }
            val hasSwipeBehavior = def.behaviors.any { it is KeyDef.Behavior.Swipe }
            def.behaviors.forEach {
                when (it) {
                    is KeyDef.Behavior.Press -> {
                        setOnClickListener { _ ->
                            onAction(it.action)
                        }
                    }
                    is KeyDef.Behavior.LongPress -> {
                        setOnLongClickListener { _ ->
                            cursorBlockedForGesture = true
                            if (def is SpaceKey &&
                                spaceKeyLongPressBehavior == SpaceLongPressBehavior.VoiceInput &&
                                useBuiltInVoice
                            ) {
                                voiceHoldActive = true
                                voiceCancelZone = false
                                onAction(KeyAction.VoiceHoldStartAction)
                            } else {
                                onAction(it.action)
                            }
                            true
                        }
                    }
                    is KeyDef.Behavior.Repeat -> {
                        repeatEnabled = true
                        onRepeatListener = { view ->
                            onAction(it.action)
                            if (hapticOnRepeat) InputFeedbacks.hapticFeedback(view)
                        }
                    }
                    is KeyDef.Behavior.Swipe -> {
                        swipeEnabled = true
                        swipeThresholdX = disabledSwipeThreshold
                        swipeThresholdY = inputSwipeThreshold
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        onGestureListener = OnGestureListener { view, event ->
                            when (event.type) {
                                GestureType.Up -> {
                                    if (!event.consumed && swipeSymbolDirection.checkY(event.totalY)) {
                                        onAction(it.action)
                                        true
                                    } else {
                                        false
                                    }
                                }
                                else -> false
                            } || oldOnGestureListener.onGesture(view, event)
                        }
                    }
                    is KeyDef.Behavior.SwipeUp -> {
                        swipeEnabled = true
                        swipeThresholdX = disabledSwipeThreshold
                        swipeThresholdY = inputSwipeThreshold
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        onGestureListener = OnGestureListener { view, event ->
                            when (event.type) {
                                GestureType.Up -> {
                                    val allowSwipeUp =
                                        !hasSwipeBehavior || swipeSymbolDirection != SwipeSymbolDirection.Up
                                    if (!event.consumed && allowSwipeUp && event.totalY < 0) {
                                        onAction(it.action)
                                        true
                                    } else {
                                        false
                                    }
                                }
                                else -> false
                            } || oldOnGestureListener.onGesture(view, event)
                        }
                    }
                    is KeyDef.Behavior.SwipeDown -> {
                        swipeEnabled = true
                        swipeThresholdX = disabledSwipeThreshold
                        swipeThresholdY = inputSwipeThreshold
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        onGestureListener = OnGestureListener { view, event ->
                            when (event.type) {
                                GestureType.Up -> {
                                    val allowSwipeDown =
                                        !hasSwipeBehavior || swipeSymbolDirection != SwipeSymbolDirection.Down
                                    if (!event.consumed && allowSwipeDown && event.totalY > 0) {
                                        onAction(it.action)
                                        true
                                    } else {
                                        false
                                    }
                                }
                                else -> false
                            } || oldOnGestureListener.onGesture(view, event)
                        }
                    }
                    is KeyDef.Behavior.DoubleTap -> {
                        doubleTapEnabled = true
                        onDoubleTapListener = { _ ->
                            onAction(it.action)
                        }
                    }
                }
            }
            def.popup?.forEach {
                when (it) {
                    // TODO: gesture processing middleware
                    is KeyDef.Popup.Menu -> {
                        setOnLongClickListener { view ->
                            view as KeyView
                            onPopupAction(PopupAction.ShowMenuAction(view.id, it, view.bounds))
                            // do not consume this LongClick gesture
                            false
                        }
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        swipeEnabled = true
                        onGestureListener = OnGestureListener { view, event ->
                            view as KeyView
                            when (event.type) {
                                GestureType.Move -> {
                                    onPopupChangeFocus(view.id, event.x, event.y)
                                }
                                GestureType.Up -> {
                                    onPopupTrigger(view.id)
                                }
                                else -> false
                            } || oldOnGestureListener.onGesture(view, event)
                        }
                    }
                    is KeyDef.Popup.Keyboard -> {
                        setOnLongClickListener { view ->
                            view as KeyView
                            onPopupAction(PopupAction.ShowKeyboardAction(view.id, it, view.bounds))
                            // do not consume this LongClick gesture
                            false
                        }
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        swipeEnabled = true
                        onGestureListener = OnGestureListener { view, event ->
                            view as KeyView
                            when (event.type) {
                                GestureType.Move -> {
                                    onPopupChangeFocus(view.id, event.x, event.y)
                                }
                                GestureType.Up -> {
                                    onPopupTrigger(view.id)
                                }
                                else -> false
                            } || oldOnGestureListener.onGesture(view, event)
                        }
                    }
                    is KeyDef.Popup.AltPreview -> {
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        onGestureListener = OnGestureListener { view, event ->
                            view as KeyView
                            if (popupOnKeyPress) {
                                when (event.type) {
                                    GestureType.Down -> onPopupAction(
                                        PopupAction.PreviewAction(view.id, it.content, view.bounds)
                                    )
                                    GestureType.Move -> {
                                        val isSwipeAlt =
                                            hasSwipeBehavior && swipeSymbolDirection.checkY(event.totalY)
                                        val allowSwipeUp =
                                            !hasSwipeBehavior || swipeSymbolDirection != SwipeSymbolDirection.Up
                                        val allowSwipeDown =
                                            !hasSwipeBehavior || swipeSymbolDirection != SwipeSymbolDirection.Down
                                        val swipeUpText = it.swipeUpContent
                                        val swipeDownText = it.swipeDownContent
                                        val isSwipeUp =
                                            swipeUpText != null && allowSwipeUp && event.totalY < 0
                                        val isSwipeDown =
                                            swipeDownText != null && allowSwipeDown && event.totalY > 0
                                        when {
                                            isSwipeAlt -> onPopupAction(
                                                PopupAction.PreviewUpdateAction(
                                                    view.id,
                                                    it.alternative,
                                                    transform = it.transformAlternative
                                                )
                                            )
                                            isSwipeUp -> onPopupAction(
                                                PopupAction.PreviewUpdateAction(
                                                    view.id,
                                                    swipeUpText,
                                                    transform = it.transformSwipeUp
                                                )
                                            )
                                            isSwipeDown -> onPopupAction(
                                                PopupAction.PreviewUpdateAction(
                                                    view.id,
                                                    swipeDownText,
                                                    transform = it.transformSwipeDown
                                                )
                                            )
                                            else -> onPopupAction(
                                                PopupAction.PreviewUpdateAction(view.id, it.content)
                                            )
                                        }
                                    }
                                    GestureType.Up -> {
                                        onPopupAction(PopupAction.DismissAction(view.id))
                                    }
                                }
                            }
                            // never consume gesture in preview popup
                            oldOnGestureListener.onGesture(view, event)
                        }
                    }
                    is KeyDef.Popup.Preview -> {
                        val oldOnGestureListener = onGestureListener ?: OnGestureListener.Empty
                        onGestureListener = OnGestureListener { view, event ->
                            view as KeyView
                            if (popupOnKeyPress) {
                                when (event.type) {
                                    GestureType.Down -> onPopupAction(
                                        PopupAction.PreviewAction(view.id, it.content, view.bounds)
                                    )
                                    GestureType.Up -> {
                                        onPopupAction(PopupAction.DismissAction(view.id))
                                    }
                                    else -> {}
                                }
                            }
                            // never consume gesture in preview popup
                            oldOnGestureListener.onGesture(view, event)
                        }
                    }
                }
            }
        }
    }

    private class TouchTarget(val view: KeyView, val hitRect: Rect)

    /**
     * HashMap of [PointerId (Int)][MotionEvent.getPointerId] to [TouchTarget]
     * for custom touch event dispatching
     */
    private val touchTargets = hashMapOf<Int, TouchTarget>()
    private var fallbackTarget: TouchTarget? = null

    private fun releaseAllTouchTargets() {
        touchTargets.forEach {
            val keyView = it.value.view
            keyView.cancelGestures()
            onPopupAction(PopupAction.DismissAction(keyView.id))
        }
        touchTargets.clear()
        fallbackTarget?.let {
            it.view.cancelGestures()
            onPopupAction(PopupAction.DismissAction(it.view.id))
        }
        fallbackTarget = null
    }

    private fun findTouchTarget(event: MotionEvent, pointerIndex: Int): TouchTarget? {
        val x0 = event.getX(pointerIndex).roundToInt()
        val y0 = event.getY(pointerIndex).roundToInt()
        val rowHitRect = Rect()
        val row = keyRows.find {
            it.getHitRect(rowHitRect)
            rowHitRect.contains(x0, y0)
        } ?: keyRows.minByOrNull {
            it.getHitRect(rowHitRect)
            when {
                y0 < rowHitRect.top -> rowHitRect.top - y0
                y0 > rowHitRect.bottom -> y0 - rowHitRect.bottom
                else -> 0
            }
        }?.also { it.getHitRect(rowHitRect) } ?: return null
        val x1 = x0 - rowHitRect.left
        val y1 = y0 - rowHitRect.top
        val keyHitRect = Rect()
        val visibleKeys = row.children.filterIsInstance<KeyView>().filter { it.visibility == View.VISIBLE }.toList()
        val key = visibleKeys.find {
            it.getHitRect(keyHitRect)
            keyHitRect.contains(x1, y1)
        } ?: visibleKeys.minByOrNull {
            it.getHitRect(keyHitRect)
            when {
                x1 < keyHitRect.left -> keyHitRect.left - x1
                x1 > keyHitRect.right -> x1 - keyHitRect.right
                else -> 0
            }
        }?.also { it.getHitRect(keyHitRect) } ?: return null
        keyHitRect.offset(rowHitRect.left, rowHitRect.top)
        return TouchTarget(key, keyHitRect)
    }

    private fun dispatchMotionEventToTarget(
        event: MotionEvent,
        action: Int,
        pointerIndex: Int,
        target: TouchTarget
    ) {
        val childX = event.getX(pointerIndex) - target.hitRect.left
        val childY = event.getY(pointerIndex) - target.hitRect.top
        val e = MotionEvent.obtain(
            event.downTime, event.eventTime, action,
            childX, childY, event.getPressure(pointerIndex), event.getSize(pointerIndex),
            event.metaState, event.xPrecision, event.yPrecision,
            event.deviceId, event.edgeFlags
        )
        target.view.dispatchTouchEvent(e)
    }

    private fun resetCursorSlideState() {
        cursorSliding = false
        cursorBlockedForGesture = false
        cursorPointerId = MotionEvent.INVALID_POINTER_ID
        cursorUnconsumedX = 0f
    }

    private fun emitCursorSteps(steps: Int) {
        if (steps == 0) return
        val sym = if (steps > 0) FcitxKeyMapping.FcitxKey_Right else FcitxKeyMapping.FcitxKey_Left
        val action = KeyAction.SymAction(KeySym(sym), KeyStates.Virtual)
        repeat(steps.absoluteValue) {
            onAction(action)
            if (hapticOnRepeat) InputFeedbacks.hapticFeedback(this)
        }
    }

    private fun checkEnterCursorSlide(ev: MotionEvent): Boolean {
        if (!keyboardSwipeMoveCursor.getValue() || cursorBlockedForGesture || voiceHoldActive) {
            return false
        }
        if (ev.pointerCount != 1 || cursorPointerId == MotionEvent.INVALID_POINTER_ID) {
            cursorBlockedForGesture = true
            return false
        }
        val idx = ev.findPointerIndex(cursorPointerId)
        if (idx < 0) return false
        val dx = ev.getX(idx) - cursorDownX
        val dy = ev.getY(idx) - cursorDownY
        if (dy.absoluteValue >= cursorVerticalBlockSlop && dy.absoluteValue >= dx.absoluteValue) {
            cursorBlockedForGesture = true
            return false
        }
        if (dx.absoluteValue >= cursorActivateSlop && dx.absoluteValue > dy.absoluteValue * 1.45f) {
            cursorSliding = true
            cursorLastX = ev.getX(idx)
            cursorUnconsumedX = 0f
            InputFeedbacks.hapticFeedback(this)
            emitCursorSteps(if (dx > 0f) 1 else -1)
            return true
        }
        return false
    }

    private fun handleCursorSlideMove(ev: MotionEvent) {
        val idx = ev.findPointerIndex(cursorPointerId)
        if (idx < 0) return
        val curX = ev.getX(idx)
        val delta = curX - cursorLastX + cursorUnconsumedX
        val steps = (delta / cursorStepPx).toInt()
        cursorUnconsumedX = delta % cursorStepPx
        cursorLastX = curX
        emitCursorSteps(steps)
    }

    override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
        val sidebar = leftSidebarHost
        if (sidebar != null && ev.actionMasked == MotionEvent.ACTION_DOWN) {
            val inSidebar = ev.x >= sidebar.left && ev.x <= sidebar.right &&
                ev.y >= sidebar.top && ev.y <= sidebar.bottom
            if (inSidebar) {
                resetCursorSlideState()
                cursorBlockedForGesture = true
                return false
            }
        }
        if (vivoKeypressWorkaround && ev.actionMasked == MotionEvent.ACTION_DOWN) {
            return true
        }
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                resetCursorSlideState()
                if (keyboardSwipeMoveCursor.getValue() && ev.pointerCount == 1) {
                    val hit = findTouchTarget(ev, 0)?.view
                    if (hit?.id == org.fcitx.fcitx5.android.R.id.button_backspace) {
                        cursorBlockedForGesture = true
                    } else {
                        cursorPointerId = ev.getPointerId(0)
                        cursorDownX = ev.x
                        cursorDownY = ev.y
                    }
                }
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                if (!cursorSliding) {
                    cursorBlockedForGesture = true
                }
            }
            MotionEvent.ACTION_MOVE -> {
                if (cursorSliding) return true
                if (checkEnterCursorSlide(ev)) {
                    fallbackTarget?.let {
                        it.view.cancelGestures()
                        onPopupAction(PopupAction.DismissAction(it.view.id))
                    }
                    fallbackTarget = null
                    return true
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                resetCursorSlideState()
            }
        }
        return super.onInterceptTouchEvent(ev)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (cursorSliding) {
            when (event.actionMasked) {
                MotionEvent.ACTION_MOVE -> {
                    handleCursorSlideMove(event)
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    resetCursorSlideState()
                    return true
                }
            }
            return true
        }
        if (vivoKeypressWorkaround) {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    resetCursorSlideState()
                    releaseAllTouchTargets()
                    val pid = event.getPointerId(0)
                    val target = findTouchTarget(event, 0) ?: return false
                    if (keyboardSwipeMoveCursor.getValue() && target.view.id != org.fcitx.fcitx5.android.R.id.button_backspace) {
                        cursorPointerId = pid
                        cursorDownX = event.x
                        cursorDownY = event.y
                    } else {
                        cursorBlockedForGesture = true
                    }
                    touchTargets[pid] = target
                    dispatchMotionEventToTarget(event, MotionEvent.ACTION_DOWN, 0, target)
                    return true
                }
                MotionEvent.ACTION_POINTER_DOWN -> {
                    cursorBlockedForGesture = true
                    val i = event.actionIndex
                    val pid = event.getPointerId(i)
                    val target = findTouchTarget(event, i) ?: return true
                    touchTargets[pid] = target
                    dispatchMotionEventToTarget(event, MotionEvent.ACTION_DOWN, i, target)
                    return true
                }
                MotionEvent.ACTION_MOVE -> {
                    if (checkEnterCursorSlide(event)) {
                        releaseAllTouchTargets()
                        return true
                    }
                    for (i in 0 until event.pointerCount) {
                        val pid = event.getPointerId(i)
                        val target = touchTargets[pid] ?: continue
                        dispatchMotionEventToTarget(event, MotionEvent.ACTION_MOVE, i, target)
                    }
                    return true
                }
                MotionEvent.ACTION_POINTER_UP -> {
                    val i = event.actionIndex
                    val pid = event.getPointerId(i)
                    val target = touchTargets[pid] ?: return true
                    dispatchMotionEventToTarget(event, MotionEvent.ACTION_UP, i, target)
                    touchTargets.remove(pid)
                    return true
                }
                MotionEvent.ACTION_UP -> {
                    resetCursorSlideState()
                    val pid = event.getPointerId(0)
                    val target = touchTargets[pid]
                    if (target == null) {
                        releaseAllTouchTargets()
                        return true
                    }
                    dispatchMotionEventToTarget(event, MotionEvent.ACTION_UP, 0, target)
                    touchTargets.remove(pid)
                    return true
                }
                MotionEvent.ACTION_CANCEL -> {
                    resetCursorSlideState()
                    releaseAllTouchTargets()
                    return true
                }
            }
        }
        if (!vivoKeypressWorkaround) {
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    val target = findTouchTarget(event, 0) ?: return super.onTouchEvent(event)
                    fallbackTarget = target
                    dispatchMotionEventToTarget(event, MotionEvent.ACTION_DOWN, 0, target)
                    return true
                }
                MotionEvent.ACTION_MOVE -> {
                    val target = fallbackTarget
                    if (target != null) {
                        if (checkEnterCursorSlide(event)) {
                            target.view.cancelGestures()
                            onPopupAction(PopupAction.DismissAction(target.view.id))
                            fallbackTarget = null
                            return true
                        }
                        dispatchMotionEventToTarget(event, MotionEvent.ACTION_MOVE, 0, target)
                        return true
                    }
                }
                MotionEvent.ACTION_UP -> {
                    val target = fallbackTarget
                    if (target != null) {
                        resetCursorSlideState()
                        dispatchMotionEventToTarget(event, MotionEvent.ACTION_UP, 0, target)
                        fallbackTarget = null
                        return true
                    }
                }
                MotionEvent.ACTION_CANCEL -> {
                    val target = fallbackTarget
                    if (target != null) {
                        resetCursorSlideState()
                        target.view.cancelGestures()
                        onPopupAction(PopupAction.DismissAction(target.view.id))
                        fallbackTarget = null
                        return true
                    }
                }
            }
        }
        return super.onTouchEvent(event)
    }

    @CallSuper
    protected open fun onAction(
        action: KeyAction,
        source: KeyActionListener.Source = KeyActionListener.Source.Keyboard
    ) {
        keyActionListener?.onKeyAction(action, source)
    }

    @CallSuper
    protected open fun onPopupAction(action: PopupAction) {
        popupActionListener?.onPopupAction(action)
    }

    private fun onPopupChangeFocus(viewId: Int, x: Float, y: Float): Boolean {
        val changeFocusAction = PopupAction.ChangeFocusAction(viewId, x, y)
        popupActionListener?.onPopupAction(changeFocusAction)
        return changeFocusAction.outResult
    }

    private fun onPopupTrigger(viewId: Int): Boolean {
        val triggerAction = PopupAction.TriggerAction(viewId)
        // ask popup keyboard whether there's a pending KeyAction
        onPopupAction(triggerAction)
        val action = triggerAction.outAction ?: return false
        onAction(action, KeyActionListener.Source.Popup)
        onPopupAction(PopupAction.DismissAction(viewId))
        return true
    }

    open fun onAttach() {
        // do nothing by default
    }

    open fun onReturnDrawableUpdate(@DrawableRes returnDrawable: Int) {
        // do nothing by default
    }

    open fun onPunctuationUpdate(mapping: Map<String, String>) {
        // do nothing by default
    }

    open fun onInputMethodUpdate(ime: InputMethodEntry) {
        // do nothing by default
    }

    open fun onDetach() {
        if (voiceHoldActive) {
            voiceHoldActive = false
            voiceCancelZone = false
            onAction(KeyAction.VoiceHoldEndAction(cancel = true))
        }
        resetCursorSlideState()
        releaseAllTouchTargets()
    }

}