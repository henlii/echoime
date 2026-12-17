/*
 * SPDX-License-Identifier: LGPL-2.1-or-later
 * SPDX-FileCopyrightText: Copyright 2021-2025 Fcitx5 for Android Contributors
 */
package org.fcitx.fcitx5.android.input.bar

import android.graphics.Color
import android.os.Build
import android.util.Size
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InlineSuggestion
import android.view.inputmethod.InlineSuggestionsResponse
import android.view.inputmethod.InputMethodSubtype
import android.widget.FrameLayout
import android.widget.PopupMenu
import android.widget.Toast
import android.widget.ViewAnimator
import android.widget.inline.InlineContentView
import androidx.annotation.Keep
import androidx.annotation.RequiresApi
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.core.Action
import org.fcitx.fcitx5.android.core.CapabilityFlag
import org.fcitx.fcitx5.android.core.CapabilityFlags
import org.fcitx.fcitx5.android.core.FcitxEvent.CandidateListEvent
import org.fcitx.fcitx5.android.daemon.launchOnReady
import org.fcitx.fcitx5.android.data.clipboard.ClipboardManager
import org.fcitx.fcitx5.android.data.clipboard.db.ClipboardEntry
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.prefs.ManagedPreference
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.echoime.sync.EchoFileTransferEngine
import org.fcitx.fcitx5.android.echoime.sync.SyncClipboardCoordinator
import org.fcitx.fcitx5.android.echoime.sync.SyncClipboardHash
import org.fcitx.fcitx5.android.echoime.ui.EchoToolbarCatalog
import org.fcitx.fcitx5.android.echoime.update.EchoUpdateManager
import org.fcitx.fcitx5.android.echoime.voice.EchoVoiceController
import org.fcitx.fcitx5.android.input.bar.ExpandButtonStateMachine.State.ClickToAttachWindow
import org.fcitx.fcitx5.android.input.bar.ExpandButtonStateMachine.State.ClickToDetachWindow
import org.fcitx.fcitx5.android.input.bar.ExpandButtonStateMachine.State.Hidden
import org.fcitx.fcitx5.android.input.bar.KawaiiBarStateMachine.BooleanKey.CandidateEmpty
import org.fcitx.fcitx5.android.input.bar.KawaiiBarStateMachine.BooleanKey.PreeditEmpty
import org.fcitx.fcitx5.android.input.bar.KawaiiBarStateMachine.TransitionEvent.CandidatesUpdated
import org.fcitx.fcitx5.android.input.bar.KawaiiBarStateMachine.TransitionEvent.ExtendedWindowAttached
import org.fcitx.fcitx5.android.input.bar.KawaiiBarStateMachine.TransitionEvent.PreeditUpdated
import org.fcitx.fcitx5.android.input.bar.KawaiiBarStateMachine.TransitionEvent.WindowDetached
import org.fcitx.fcitx5.android.input.bar.ui.CandidateUi
import org.fcitx.fcitx5.android.input.bar.ui.IdleUi
import org.fcitx.fcitx5.android.input.bar.ui.TitleUi
import org.fcitx.fcitx5.android.input.bar.ui.ToolButton
import org.fcitx.fcitx5.android.input.broadcast.InputBroadcastReceiver
import org.fcitx.fcitx5.android.input.candidates.expanded.ExpandedCandidateStyle
import org.fcitx.fcitx5.android.input.candidates.expanded.window.FlexboxExpandedCandidateWindow
import org.fcitx.fcitx5.android.input.candidates.expanded.window.GridExpandedCandidateWindow
import org.fcitx.fcitx5.android.input.candidates.horizontal.HorizontalCandidateComponent
import org.fcitx.fcitx5.android.input.clipboard.ClipboardWindow
import org.fcitx.fcitx5.android.input.dependency.UniqueViewComponent
import org.fcitx.fcitx5.android.input.dependency.context
import org.fcitx.fcitx5.android.input.dependency.fcitx
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.dependency.theme
import org.fcitx.fcitx5.android.input.editing.TextEditingWindow
import org.fcitx.fcitx5.android.input.keyboard.CommonKeyActionListener
import org.fcitx.fcitx5.android.input.keyboard.CustomGestureView
import org.fcitx.fcitx5.android.input.keyboard.KeyboardWindow
import org.fcitx.fcitx5.android.input.picker.PickerWindow
import org.fcitx.fcitx5.android.input.popup.PopupComponent
import org.fcitx.fcitx5.android.input.status.StatusAreaWindow
import org.fcitx.fcitx5.android.input.wm.InputWindow
import org.fcitx.fcitx5.android.input.wm.InputWindowManager
import org.fcitx.fcitx5.android.utils.AppUtil
import org.fcitx.fcitx5.android.utils.InputMethodUtil
import org.mechdancer.dependency.DynamicScope
import org.mechdancer.dependency.manager.must
import splitties.bitflags.hasFlag
import splitties.dimensions.dp
import splitties.views.backgroundColor
import splitties.views.dsl.core.add
import splitties.views.dsl.core.lParams
import splitties.views.dsl.core.matchParent
import java.util.Locale
import java.util.concurrent.Executor
import kotlin.coroutines.resume
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.hypot
import kotlin.math.min

class KawaiiBarComponent : UniqueViewComponent<KawaiiBarComponent, FrameLayout>(),
    InputBroadcastReceiver {

    private val context by manager.context()
    private val theme by manager.theme()
    private val service by manager.inputMethodService()
    private val fcitx by manager.fcitx()
    private val windowManager: InputWindowManager by manager.must()
    private val horizontalCandidate: HorizontalCandidateComponent by manager.must()
    private val commonKeyActionListener: CommonKeyActionListener by manager.must()
    private val popup: PopupComponent by manager.must()
    private val echoVoice: EchoVoiceController by manager.must()

    private val prefs = AppPrefs.getInstance()
    private val toolbarPinnedIds = prefs.internal.toolbarPinnedIds
    private val toolbarShowLabels = prefs.keyboard.toolbarShowLabels
    private val editorInfoInspector by prefs.internal.editorInfoInspector
    private var cachedStatusActions: Array<Action> = emptyArray()
    private var toolbarPopupMenu: PopupMenu? = null

    @Keep
    private val onToolbarPinnedIdsChanged =
        ManagedPreference.OnChangeListener<String> { _, _ ->
            service.lifecycleScope.launch {
                rebuildToolbarButtons()
            }
        }

    @Keep
    private val onToolbarShowLabelsChanged =
        ManagedPreference.OnChangeListener<Boolean> { _, _ ->
            service.lifecycleScope.launch {
                rebuildToolbarButtons()
            }
        }

    private fun rebuildToolbarButtons() {
        val allItems = EchoToolbarCatalog.buildAllItems(
            context,
            cachedStatusActions,
            includeEditorInfo = editorInfoInspector
        )
        val pinnedIds = EchoToolbarCatalog.parsePinnedIds(toolbarPinnedIds.getValue())
        val pinnedItems = EchoToolbarCatalog.resolvePinnedItems(allItems, pinnedIds)
        idleUi.buttonsUi.updateItems(
            items = pinnedItems,
            showLabels = toolbarShowLabels.getValue(),
            onClick = { item, anchor ->
                EchoToolbarCatalog.executeItem(
                    item = item,
                    anchor = anchor,
                    context = context,
                    service = service,
                    fcitx = fcitx,
                    windowManager = windowManager,
                    voiceController = echoVoice,
                    onPopupCreated = { menu ->
                        toolbarPopupMenu?.dismiss()
                        toolbarPopupMenu = menu
                    }
                )
            },
            onLongClick = { item, _ ->
                EchoToolbarCatalog.executeLongClick(item, service)
            }
        )
    }

    private val clipboardSuggestion = prefs.clipboard.clipboardSuggestion
    private val dismissedClipboardSuggestionKey = prefs.internal.dismissedClipboardSuggestionKey
    private val dismissedClipboardAttachmentKey = prefs.internal.dismissedClipboardAttachmentKey
    private val clipboardMaskSensitive by prefs.clipboard.clipboardMaskSensitive
    private val expandedCandidateStyle by prefs.keyboard.expandedCandidateStyle
    private val expandToolbarByDefault by prefs.keyboard.expandToolbarByDefault
    private val toolbarNumRowOnPassword by prefs.keyboard.toolbarNumRowOnPassword
    private val showVoiceInputButton by prefs.keyboard.showVoiceInputButton
    private val preferredVoiceInput by prefs.keyboard.preferredVoiceInput

    private var isClipboardFresh: Boolean = false
    private var currentClipboardSignature: String? = null
    private var currentClipboardTextHash: String? = null
    private var pendingRemoteAttachment: SyncClipboardCoordinator.RemoteAttachment? = null
    private var isInlineSuggestionPresent: Boolean = false
    private var isCapabilityFlagsPassword: Boolean = false
    private var isKeyboardLayoutNumber: Boolean = false
    private var isToolbarManuallyToggled: Boolean = false

    private enum class NumberRowState { Auto, ForceShow, ForceHide }

    private var numberRowState = NumberRowState.Auto

    @Keep
    private val onClipboardUpdateListener =
        ClipboardManager.OnClipboardUpdateListener {
            if (!clipboardSuggestion.getValue()) return@OnClipboardUpdateListener
            service.lifecycleScope.launch {
                pendingRemoteAttachment = null
                if (it.text.isEmpty()) {
                    isClipboardFresh = false
                    currentClipboardSignature = null
                    currentClipboardTextHash = null
                } else {
                    SyncClipboardCoordinator.getLatestAttachment()?.let { cachedAtt ->
                        if (cachedAtt.updatedAtMs <= it.timestamp) {
                            dismissedClipboardAttachmentKey.setValue(clipboardAttachmentSignature(cachedAtt))
                        }
                    }
                    val sig = clipboardTextSignature(it.timestamp, it.text)
                    if (!shouldShowClipboardSuggestion(sig, dismissedClipboardSuggestionKey.getValue())) {
                        isClipboardFresh = false
                        currentClipboardSignature = null
                        currentClipboardTextHash = null
                    } else {
                        idleUi.clipboardUi.setIcon(R.drawable.ic_clipboard)
                        idleUi.clipboardUi.text.text = if (it.sensitive && clipboardMaskSensitive) {
                            ClipboardEntry.BULLET.repeat(min(24, it.text.length))
                        } else {
                            it.text.replace('\n', ' ').trim().take(24)
                        }
                        currentClipboardSignature = sig
                        currentClipboardTextHash = SyncClipboardHash.hashText(it.text)
                        isClipboardFresh = true
                    }
                }
                evalIdleUiState()
            }
        }

    @Keep
    private val onRemoteAttachmentListener =
        SyncClipboardCoordinator.OnAttachmentUpdateListener { attachment ->
            if (!clipboardSuggestion.getValue()) return@OnAttachmentUpdateListener
            service.lifecycleScope.launch {
                if (attachment == null || !attachment.localFile.isFile) {
                    if (pendingRemoteAttachment != null) {
                        pendingRemoteAttachment = null
                        isClipboardFresh = false
                        currentClipboardSignature = null
                        currentClipboardTextHash = null
                        evalIdleUiState()
                    }
                    return@launch
                }
                val sig = clipboardAttachmentSignature(attachment)
                if (!shouldShowAttachmentSuggestion(
                        attachment = attachment,
                        dismissedSignature = dismissedClipboardAttachmentKey.getValue(),
                        dismissedHash = prefs.internal.lastDismissedAttachmentHash.getValue()
                    )
                ) {
                    return@launch
                }
                pendingRemoteAttachment = attachment
                idleUi.clipboardUi.setIcon(R.drawable.ic_baseline_send_24)
                val prefix = context.getString(
                    if (attachment.isImage) R.string.echo_bar_image_prefix else R.string.echo_bar_file_prefix
                )
                idleUi.clipboardUi.text.text = "$prefix ${attachment.fileName}".take(24)
                currentClipboardSignature = sig
                currentClipboardTextHash = null
                isClipboardFresh = true
                evalIdleUiState()
            }
        }

    @Keep
    private val onClipboardSuggestionUpdateListener =
        ManagedPreference.OnChangeListener<Boolean> { _, it ->
            if (!it) {
                isClipboardFresh = false
                currentClipboardSignature = null
                currentClipboardTextHash = null
                pendingRemoteAttachment = null
                evalIdleUiState()
            }
        }

    private fun dismissCurrentClipboardSuggestion() {
        val attachment = pendingRemoteAttachment
        val textHash = currentClipboardTextHash
        val sig = currentClipboardSignature
        val isAttachment = attachment != null || sig?.startsWith("file:") == true
        if (!sig.isNullOrEmpty()) {
            if (isAttachment) {
                dismissedClipboardAttachmentKey.setValue(sig)
            } else {
                dismissedClipboardSuggestionKey.setValue(sig)
            }
        }
        if (isAttachment) {
            attachment?.hash?.takeIf { it.isNotBlank() }?.let {
                SyncClipboardCoordinator.markAttachmentDismissed(it)
            }
        } else if (!textHash.isNullOrBlank()) {
            SyncClipboardCoordinator.markTextDismissed(textHash)
        }
        isClipboardFresh = false
        currentClipboardSignature = null
        currentClipboardTextHash = null
        pendingRemoteAttachment = null
        evalIdleUiState()
    }

    private fun evalIdleUiState(fromUser: Boolean = false) {
        val newState = when {
            numberRowState == NumberRowState.ForceShow -> IdleUi.State.NumberRow
            isInlineSuggestionPresent -> IdleUi.State.InlineSuggestion
            isCapabilityFlagsPassword && !isKeyboardLayoutNumber && numberRowState != NumberRowState.ForceHide -> IdleUi.State.NumberRow
            /**
             * state matrix:
             *                               expandToolbarByDefault
             *                          |   \   |    true |   false
             * isToolbarManuallyToggled |  true |   Empty | Toolbar
             *                          | false | Toolbar |   Empty
             */
            expandToolbarByDefault == isToolbarManuallyToggled -> IdleUi.State.Empty
            else -> IdleUi.State.Toolbar
        }
        if (newState != idleUi.currentState) {
            idleUi.updateState(newState, fromUser)
        }
        idleUi.setClipboardSuggestionVisible(
            isClipboardFresh && newState != IdleUi.State.InlineSuggestion && newState != IdleUi.State.NumberRow
        )
    }

    private val hideKeyboardCallback = View.OnClickListener {
        service.requestHideSelf(0)
    }

    private val swipeDownExpandCallback = CustomGestureView.OnGestureListener { _, e ->
        if (e.type == CustomGestureView.GestureType.Up && e.totalY > 0) {
            service.requestHideSelf(0)
            true
        } else false
    }

    // Combined gesture: determine primary direction by comparing totalX and totalY.
    // - If horizontal is dominant and left, show number row (when allowed).
    // - If vertical is dominant and down, hide keyboard.
    private val swipeHideKeyboardCallback = CustomGestureView.OnGestureListener { v, e ->
        require(v is ToolButton)
        val numberRowAvailable = isCapabilityFlagsPassword && !isKeyboardLayoutNumber
        if (numberRowAvailable) {
            val dir = if (context.resources.configuration.layoutDirection == View.LAYOUT_DIRECTION_LTR) 1 else -1
            // `e.x` and `e.y` are relative to the view's top-left corner
            val centerX = e.x - v.width / 2f
            val centerY = e.y - v.height / 2f

            val distance = hypot(centerX, centerY)
            // the button is ↓, so apply -90 degrees offset
            var angle = atan2(-centerX, centerY) * (180f / PI.toFloat())

            when (e.type) {
                CustomGestureView.GestureType.Move -> {
                    angle = if (angle in -45f..45f) {
                        angle.coerceIn(-10f, 10f)
                    } else abs(angle).coerceIn(90f - 10f, 90f + 10f) * dir
                    v.iconRotation = angle
                }
                CustomGestureView.GestureType.Up -> {
                    val handled = when (angle) {
                        in -45f..45f if distance > v.swipeThresholdX -> {
                            service.requestHideSelf(0)
                            true
                        }
                        !in -45f..45f if distance > v.swipeThresholdY -> {
                            v.iconRotation = 90f * dir
                            numberRowState = NumberRowState.ForceShow
                            evalIdleUiState(fromUser = true)
                            true
                        }
                        else -> false
                    }
                    v.iconRotation = 0f
                    return@OnGestureListener handled
                }
                else -> {}
            }
        }

        if (e.type == CustomGestureView.GestureType.Up && abs(e.totalY) > abs(e.totalX) && e.totalY > 0) {
            service.requestHideSelf(0)
            true
        } else false
    }

    private var voiceInputSubtype: Pair<String, InputMethodSubtype>? = null

    private val switchToVoiceInputCallback = View.OnClickListener {
        val (id, subtype) = voiceInputSubtype ?: return@OnClickListener
        InputMethodUtil.switchInputMethod(service, id, subtype)
    }

    private val idleUi: IdleUi by lazy {
        IdleUi(context, theme, popup, commonKeyActionListener).apply {
            EchoUpdateManager.ensureInitialized(context)
            menuButton.setUpdateBadgeVisible(EchoUpdateManager.availableUpdate.value != null)
            service.lifecycleScope.launch {
                EchoUpdateManager.availableUpdate.collect { upd ->
                    menuButton.setUpdateBadgeVisible(upd != null)
                }
            }
            EchoUpdateManager.checkInBackgroundIfDue(force = false)
            menuButton.setOnClickListener {
                windowManager.attachWindow(StatusAreaWindow())
            }
            hideKeyboardButton.apply {
                setOnClickListener(hideKeyboardCallback)
                swipeEnabled = true
                swipeThresholdY = dp(HEIGHT.toFloat())
                swipeThresholdX = swipeThresholdY
                onGestureListener = swipeHideKeyboardCallback
            }
            clipboardUi.suggestionView.apply {
                setOnClickListener {
                    val attachment = pendingRemoteAttachment
                    dismissCurrentClipboardSuggestion()
                    if (attachment != null) {
                        handleRemoteAttachmentTap(attachment)
                    } else {
                        ClipboardManager.lastEntry?.let {
                            service.commitText(it.text)
                        }
                    }
                }
                setOnLongClickListener {
                    if (pendingRemoteAttachment != null) {
                        AppUtil.launchMainToEchoTransfer(context)
                        return@setOnLongClickListener true
                    }
                    ClipboardManager.lastEntry?.let {
                        AppUtil.launchClipboardEdit(context, it.id, true)
                    }
                    true
                }
            }
            clipboardUi.closeButton.setOnClickListener {
                dismissCurrentClipboardSuggestion()
            }
            numberRow.apply {
                onCollapseListener = {
                    numberRowState = NumberRowState.ForceHide
                    evalIdleUiState(fromUser = true)
                }
            }
        }
    }

    private val candidateUi by lazy {
        CandidateUi(context, theme, horizontalCandidate.view).apply {
            expandButton.apply {
                swipeEnabled = true
                swipeThresholdY = dp(HEIGHT.toFloat())
                onGestureListener = swipeDownExpandCallback
            }
        }
    }

    private val titleUi by lazy {
        TitleUi(context, theme)
    }

    private val barStateMachine = KawaiiBarStateMachine.new {
        switchUiByState(it)
    }

    val expandButtonStateMachine = ExpandButtonStateMachine.new {
        when (it) {
            ClickToAttachWindow -> {
                candidateUi.setExpandedMode(false)
                setExpandButtonToAttach()
                setExpandButtonEnabled(true)
            }
            ClickToDetachWindow -> {
                candidateUi.setExpandedMode(true)
                setExpandButtonToDetach()
                setExpandButtonEnabled(true)
            }
            Hidden -> {
                candidateUi.setExpandedMode(false)
                setExpandButtonEnabled(false)
            }
        }
    }

    // set expand candidate button to create expand candidate
    private fun setExpandButtonToAttach() {
        candidateUi.expandButton.setOnClickListener {
            windowManager.attachWindow(
                when (expandedCandidateStyle) {
                    ExpandedCandidateStyle.Grid -> GridExpandedCandidateWindow()
                    ExpandedCandidateStyle.Flexbox -> FlexboxExpandedCandidateWindow()
                }
            )
        }
        candidateUi.expandButton.setIcon(R.drawable.ic_baseline_expand_more_24)
        candidateUi.expandButton.contentDescription = context.getString(R.string.expand_candidates_list)
    }

    // set expand candidate button to close expand candidate
    private fun setExpandButtonToDetach() {
        candidateUi.expandButton.setOnClickListener {
            windowManager.attachWindow(KeyboardWindow)
        }
        candidateUi.expandButton.setIcon(R.drawable.ic_baseline_expand_less_24)
        candidateUi.expandButton.contentDescription = context.getString(R.string.hide_candidates_list)
    }

    // should be used with setExpandButtonToAttach or setExpandButtonToDetach
    private fun setExpandButtonEnabled(enabled: Boolean) {
        candidateUi.expandButton.visibility = if (enabled) View.VISIBLE else View.INVISIBLE
    }

    private fun switchUiByState(state: KawaiiBarStateMachine.State) {
        val index = state.ordinal
        if (view.displayedChild == index) return
        val new = view.getChildAt(index)
        if (new != titleUi.root) {
            titleUi.setReturnButtonOnClickListener { }
            titleUi.setTitle("")
            titleUi.removeExtension()
        }
        view.displayedChild = index
    }

    override val view by lazy {
        ViewAnimator(context).apply {
            backgroundColor =
                if (ThemeManager.prefs.keyBorder.getValue()) Color.TRANSPARENT
                else theme.barColor
            add(idleUi.root, lParams(matchParent, matchParent))
            add(candidateUi.root, lParams(matchParent, matchParent))
            add(titleUi.root, lParams(matchParent, matchParent))
        }
    }

    override fun onScopeSetupFinished(scope: DynamicScope) {
        val lastText = ClipboardManager.lastEntry?.takeIf { it.text.isNotEmpty() }
        val lastAttachment = SyncClipboardCoordinator.getLatestAttachment()?.takeIf { it.localFile.isFile }
        val preferAttachment = lastAttachment != null &&
            (lastText == null || lastAttachment.updatedAtMs >= lastText.timestamp)
        if (preferAttachment) {
            if (shouldShowAttachmentSuggestion(
                    attachment = lastAttachment,
                    dismissedSignature = dismissedClipboardAttachmentKey.getValue(),
                    dismissedHash = prefs.internal.lastDismissedAttachmentHash.getValue()
                )
            ) {
                onRemoteAttachmentListener.onAttachmentUpdate(lastAttachment)
            }
        } else if (lastText != null) {
            val sig = clipboardTextSignature(lastText.timestamp, lastText.text)
            if (shouldShowClipboardSuggestion(sig, dismissedClipboardSuggestionKey.getValue())) {
                onClipboardUpdateListener.onUpdate(lastText)
            }
        }
        ClipboardManager.addOnUpdateListener(onClipboardUpdateListener)
        SyncClipboardCoordinator.addAttachmentListener(onRemoteAttachmentListener)
        clipboardSuggestion.registerOnChangeListener(onClipboardSuggestionUpdateListener)
        toolbarPinnedIds.registerOnChangeListener(onToolbarPinnedIdsChanged)
        toolbarShowLabels.registerOnChangeListener(onToolbarShowLabelsChanged)
        rebuildToolbarButtons()
        fcitx.launchOnReady { f ->
            val actions = f.statusArea()
            service.lifecycleScope.launch {
                cachedStatusActions = actions
                rebuildToolbarButtons()
            }
        }
    }

    override fun onStatusAreaUpdate(actions: Array<Action>) {
        cachedStatusActions = actions
        rebuildToolbarButtons()
    }

    private fun handleRemoteAttachmentTap(attachment: SyncClipboardCoordinator.RemoteAttachment) {
        if (attachment.isImage && attachment.localFile.isFile) {
            val committed = runCatching {
                val uri = EchoFileTransferEngine.getShareableUri(context, attachment.localFile)
                service.commitMediaContent(uri, attachment.mimeType, attachment.fileName)
            }.getOrDefault(false)
            if (committed) {
                return
            }
            Toast.makeText(
                context,
                R.string.echo_commit_image_unsupported,
                Toast.LENGTH_SHORT
            ).show()
        }
        AppUtil.launchMainToEchoTransfer(context)
    }

    override fun onStartInput(info: EditorInfo, capFlags: CapabilityFlags) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            idleUi.privateMode(info.imeOptions.hasFlag(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING))
        }
        isCapabilityFlagsPassword = toolbarNumRowOnPassword && capFlags.has(CapabilityFlag.Password)
        isInlineSuggestionPresent = false
        numberRowState = NumberRowState.Auto
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            idleUi.inlineSuggestionsBar.clear()
        }
        voiceInputSubtype = InputMethodUtil.findVoiceSubtype(preferredVoiceInput)
        val shouldShowVoiceInput =
            showVoiceInputButton && voiceInputSubtype != null && !capFlags.has(CapabilityFlag.Password)
        idleUi.setHideKeyboardIsVoiceInput(
            shouldShowVoiceInput,
            if (shouldShowVoiceInput) switchToVoiceInputCallback else hideKeyboardCallback
        )
        evalIdleUiState()
    }

    override fun onPreeditEmptyStateUpdate(empty: Boolean) {
        barStateMachine.push(PreeditUpdated, PreeditEmpty to empty)
    }

    override fun onCandidateUpdate(data: CandidateListEvent.Data) {
        barStateMachine.push(CandidatesUpdated, CandidateEmpty to data.candidates.isEmpty())
    }

    fun setLocalPredictionActive(
        active: Boolean,
        onDismiss: (() -> Unit)?,
        restoreToIdle: Boolean = true
    ) {
        if (active) {
            barStateMachine.push(CandidatesUpdated, CandidateEmpty to false)
            candidateUi.expandButton.setIcon(R.drawable.ic_baseline_close_24)
            candidateUi.expandButton.contentDescription =
                context.getString(R.string.echo_dismiss_predictions)
            candidateUi.expandButton.setOnClickListener {
                onDismiss?.invoke()
            }
            setExpandButtonEnabled(true)
        } else {
            setExpandButtonToAttach()
            setExpandButtonEnabled(false)
            if (restoreToIdle) {
                barStateMachine.push(CandidatesUpdated, CandidateEmpty to true)
            }
        }
    }

    override fun onWindowAttached(window: InputWindow) {
        when (window) {
            is InputWindow.ExtendedInputWindow<*> -> {
                titleUi.setTitle(window.title)
                titleUi.setReturnButtonIcon(
                    window.returnButtonIcon,
                    asCapsule = window is StatusAreaWindow || window is org.fcitx.fcitx5.android.echoime.ui.EchoAiAssistantWindow
                )
                window.onCreateBarExtension()?.let { titleUi.addExtension(it, window.showTitle) }
                titleUi.setReturnButtonOnClickListener {
                    if (!window.onReturnClick()) {
                        windowManager.attachWindow(KeyboardWindow)
                    }
                }
                barStateMachine.push(ExtendedWindowAttached)
            }
            else -> {}
        }
    }

    override fun onWindowDetached(window: InputWindow) {
        toolbarPopupMenu?.dismiss()
        toolbarPopupMenu = null
        barStateMachine.push(WindowDetached)
    }

    private val suggestionSize by lazy {
        Size(ViewGroup.LayoutParams.WRAP_CONTENT, context.dp(HEIGHT))
    }

    private val directExecutor by lazy {
        Executor { it.run() }
    }

    @RequiresApi(Build.VERSION_CODES.R)
    fun handleInlineSuggestions(response: InlineSuggestionsResponse): Boolean {
        val suggestions = response.inlineSuggestions
        if (suggestions.isEmpty()) {
            isInlineSuggestionPresent = false
            evalIdleUiState()
            idleUi.inlineSuggestionsBar.clear()
            return true
        }
        var pinned: InlineSuggestion? = null
        val scrollable = mutableListOf<InlineSuggestion>()
        var extraPinnedCount = 0
        suggestions.forEach {
            if (it.info.isPinned) {
                if (pinned == null) {
                    pinned = it
                } else {
                    scrollable.add(extraPinnedCount++, it)
                }
            } else {
                scrollable.add(it)
            }
        }
        service.lifecycleScope.launch {
            idleUi.inlineSuggestionsBar.setPinnedView(
                pinned?.let { inflateInlineContentView(it) }
            )
        }
        service.lifecycleScope.launch {
            val views = scrollable.map { s ->
                service.lifecycleScope.async {
                    inflateInlineContentView(s)
                }
            }.awaitAll()
            idleUi.inlineSuggestionsBar.setScrollableViews(views)
        }
        isInlineSuggestionPresent = true
        evalIdleUiState()
        return true
    }

    @RequiresApi(Build.VERSION_CODES.R)
    private suspend fun inflateInlineContentView(suggestion: InlineSuggestion): InlineContentView? {
        return suspendCancellableCoroutine { c ->
            // callback view might be null
            suggestion.inflate(context, suggestionSize, directExecutor) { v ->
                c.resume(v)
            }
        }
    }

    companion object {
        const val HEIGHT = 40

        fun clipboardTextSignature(timestamp: Long, text: String): String {
            if (text.isEmpty()) return ""
            val digest = java.security.MessageDigest.getInstance("SHA-256")
                .digest(text.toByteArray(Charsets.UTF_8))
            val hex = StringBuilder(digest.size * 2)
            for (b in digest) {
                hex.append(String.format("%02x", b))
            }
            return "text:$timestamp:$hex"
        }

        fun clipboardAttachmentSignature(attachment: SyncClipboardCoordinator.RemoteAttachment): String {
            val normalizedHash = attachment.hash.trim().uppercase(Locale.ROOT)
            if (normalizedHash.isNotEmpty()) {
                return "file:hash:$normalizedHash"
            }
            return "file:meta:${attachment.fileName}:${attachment.size}"
        }

        fun shouldShowAttachmentSuggestion(
            attachment: SyncClipboardCoordinator.RemoteAttachment,
            dismissedSignature: String,
            dismissedHash: String
        ): Boolean {
            val sig = clipboardAttachmentSignature(attachment)
            if (!shouldShowClipboardSuggestion(sig, dismissedSignature)) return false
            val normHash = attachment.hash.trim().uppercase(Locale.ROOT)
            val normDismissed = dismissedHash.trim().uppercase(Locale.ROOT)
            if (normHash.isNotEmpty() && normDismissed.isNotEmpty() && normHash == normDismissed) {
                return false
            }
            return true
        }

        fun shouldShowClipboardSuggestion(signature: String, dismissedSignature: String): Boolean {
            return signature.isNotEmpty() && signature != dismissedSignature
        }
    }

    fun onKeyboardLayoutSwitched(isNumber: Boolean) {
        isKeyboardLayoutNumber = isNumber
        evalIdleUiState()
    }

}
