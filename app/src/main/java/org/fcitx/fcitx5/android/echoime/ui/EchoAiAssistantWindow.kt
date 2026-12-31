/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ui

import android.content.ClipData
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.SystemClock
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.R
import org.fcitx.fcitx5.android.data.clipboard.ClipboardManager
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.data.theme.ThemeManager
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionCatalog
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionMode
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionSpec
import org.fcitx.fcitx5.android.echoime.ai.EchoAiActionStore
import org.fcitx.fcitx5.android.echoime.ai.EchoLlmClient
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlineEndpointKind
import org.fcitx.fcitx5.android.echoime.ai.EchoOnlinePresetStore
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionContextParser
import org.fcitx.fcitx5.android.echoime.ai.EchoPredictionHistoryStore
import org.fcitx.fcitx5.android.echoime.ai.EchoStyleBucket
import org.fcitx.fcitx5.android.echoime.ai.InputScene
import org.fcitx.fcitx5.android.echoime.ai.SmartReplyOption
import org.fcitx.fcitx5.android.input.FcitxInputMethodService
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.dependency.theme
import org.fcitx.fcitx5.android.input.keyboard.KeyboardWindow
import org.fcitx.fcitx5.android.input.wm.InputWindow
import org.fcitx.fcitx5.android.input.wm.InputWindowManager
import org.fcitx.fcitx5.android.utils.AppUtil
import org.mechdancer.dependency.manager.must
import splitties.dimensions.dp
import splitties.views.backgroundColor
import java.util.Locale

/**
 * 键盘内嵌「AI 助手」面板：
 * 覆盖随手翻译、一键润色与改语气、联动跨端剪贴板的「AI 帮回（按 App 总结用户习惯）/ 提炼要点」、
 * 随手指令直出，以及面板内直切 LLM 预设与流式逐字预览。
 */
class EchoAiAssistantWindow : InputWindow.ExtendedInputWindow<EchoAiAssistantWindow>() {

    private val service: FcitxInputMethodService by manager.inputMethodService()
    private val theme by manager.theme()
    private val windowManager: InputWindowManager by manager.must()

    private val voicePrefs get() = AppPrefs.getInstance().echoVoice
    private val keyBorder by ThemeManager.prefs.keyBorder

    override val title: String
        get() = context.getString(R.string.echo_ai_panel_title)

    override val returnButtonIcon: Int
        get() = R.drawable.ic_baseline_expand_less_24

    private enum class SourceKind {
        SELECTED,
        EDITOR,
        CLIPBOARD
    }

    private data class EditorSnapshot(
        val selectedText: String,
        val beforeText: String,
        val afterText: String,
        val isPasswordOrSensitive: Boolean,
        val isPrivateMode: Boolean,
        val appPackage: String,
        val inputScene: InputScene
    ) {
        val fullEditorText: String get() = beforeText + afterText
    }

    private var editorSnapshot: EditorSnapshot = EditorSnapshot("", "", "", false, false, "", InputScene.GENERAL)
    private var clipboardText: String = ""
    private var currentSource: SourceKind = SourceKind.EDITOR
    private var allActions: List<EchoAiActionSpec> = emptyList()
    private var activeAction: EchoAiActionSpec? = null
    private var lastResultText: String = ""
    private var lastUsedStyleHistory: Boolean = false
    private var selectedStyleBucket: EchoStyleBucket = EchoStyleBucket.AUTO
    private var lastStyleSourceTag: String = ""

    private var activeJob: Job? = null
    private var attachLoadJob: Job? = null
    private var requestSeq: Long = 0L
    @Volatile
    private var activeCancel: (() -> Unit)? = null
    private var presetPopup: PopupMenu? = null

    private val sourceToggleText by lazy {
        TextView(context).apply {
            textSize = 11.5f
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setTextColor(theme.keyTextColor)
        }
    }

    private val sourceToggleButton by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(context.dp(9), 0, context.dp(9), 0)
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = theme.keyBackgroundColor,
                strokeColor = theme.dividerColor,
                rippleColor = theme.keyPressHighlightColor
            )
            addView(sourceToggleText)
            setOnClickListener { toggleSource() }
        }
    }

    private val presetPickerText by lazy {
        TextView(context).apply {
            textSize = 11.5f
            maxLines = 1
            maxWidth = context.dp(116)
            ellipsize = TextUtils.TruncateAt.END
            setTextColor(theme.keyTextColor)
        }
    }

    private val presetPickerButton by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(context.dp(9), 0, context.dp(9), 0)
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = theme.keyBackgroundColor,
                strokeColor = theme.dividerColor,
                rippleColor = theme.keyPressHighlightColor
            )
            addView(presetPickerText)
            setOnClickListener { showLlmPresetMenu(this) }
        }
    }

    private val barExtension by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            addView(
                sourceToggleButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(30)
                ).apply { marginEnd = context.dp(6) }
            )
            addView(
                presetPickerButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(30)
                )
            )
        }
    }

    private val actionChipsRow by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(context.dp(8), context.dp(4), context.dp(8), context.dp(4))
        }
    }

    private val actionChipsScroll by lazy {
        HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            addView(
                actionChipsRow,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    LinearLayout.LayoutParams.MATCH_PARENT
                )
            )
        }
    }

    private val statusLineView by lazy {
        TextView(context).apply {
            textSize = 11.5f
            setTextColor(theme.candidateCommentColor)
            setPadding(context.dp(12), context.dp(2), context.dp(6), context.dp(4))
        }
    }

    private val styleBucketButton by lazy {
        TextView(context).apply {
            textSize = 11f
            gravity = Gravity.CENTER
            maxLines = 1
            setTextColor(theme.keyTextColor)
            setPadding(context.dp(8), context.dp(2), context.dp(8), context.dp(2))
            isClickable = true
            isFocusable = true
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = theme.keyBackgroundColor,
                strokeColor = theme.dividerColor,
                rippleColor = theme.keyPressHighlightColor
            )
            setOnClickListener { cycleStyleBucket() }
        }
    }

    private val statusRow by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, context.dp(2), context.dp(10), context.dp(2))
            addView(
                statusLineView,
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            )
            addView(
                styleBucketButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(24)
                )
            )
        }
    }

    private val bodyTextView by lazy {
        TextView(context).apply {
            textSize = 14f
            setTextColor(theme.keyTextColor)
            setLineSpacing(context.dp(3).toFloat(), 1.0f)
            setPadding(context.dp(12), context.dp(2), context.dp(12), context.dp(8))
        }
    }

    private val configActionButton by lazy {
        createActionCapsule(
            label = context.getString(R.string.echo_ai_panel_open_online_models),
            accent = true
        ) {
            AppUtil.launchMainToEchoOnlineModels(context)
        }.apply {
            visibility = View.GONE
        }
    }

    private val replyCardsContainer by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(context.dp(10), context.dp(2), context.dp(10), context.dp(6))
            visibility = View.GONE
        }
    }

    private val contentColumn by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(statusRow)
            addView(bodyTextView)
            addView(
                configActionButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(34)
                ).apply {
                    marginStart = context.dp(12)
                    topMargin = context.dp(4)
                }
            )
            addView(replyCardsContainer)
        }
    }

    private val contentScroll by lazy {
        ScrollView(context).apply {
            isVerticalScrollBarEnabled = true
            overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
            addView(
                contentColumn,
                FrameLayout.LayoutParams(
                    FrameLayout.LayoutParams.MATCH_PARENT,
                    FrameLayout.LayoutParams.WRAP_CONTENT
                )
            )
        }
    }

    private val replaceButtonText by lazy {
        TextView(context).apply {
            textSize = 12f
            setTypeface(null, Typeface.BOLD)
            setTextColor(theme.genericActiveForegroundColor)
        }
    }

    private val replaceButton by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(context.dp(12), 0, context.dp(12), 0)
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = theme.genericActiveBackgroundColor,
                strokeColor = theme.genericActiveBackgroundColor,
                rippleColor = theme.keyPressHighlightColor
            )
            addView(replaceButtonText)
            setOnClickListener { applyResultToEditor(replace = true) }
        }
    }

    private val appendButton by lazy {
        createActionCapsule(context.getString(R.string.echo_ai_panel_append), accent = false) {
            applyResultToEditor(replace = false)
        }
    }

    private val copyButton by lazy {
        createActionCapsule(context.getString(R.string.echo_ai_panel_copy), accent = false) {
            copyTextToClipboard(lastResultText)
        }
    }

    private val retryButton by lazy {
        createActionCapsule(context.getString(R.string.echo_ai_panel_retry), accent = false) {
            activeAction?.let { runAction(it) }
        }
    }

    private val bottomBar by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL or Gravity.END
            setPadding(context.dp(10), context.dp(4), context.dp(10), context.dp(6))
            visibility = View.GONE
            addView(
                retryButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                ).apply { marginEnd = context.dp(6) }
            )
            addView(
                copyButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                ).apply { marginEnd = context.dp(6) }
            )
            addView(
                appendButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                ).apply { marginEnd = context.dp(6) }
            )
            addView(
                replaceButton,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    context.dp(32)
                )
            )
        }
    }

    private val rootView by lazy {
        LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            if (!keyBorder) {
                backgroundColor = theme.barColor
            }
            addView(
                actionChipsScroll,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    context.dp(38)
                )
            )
            addView(
                View(context).apply { setBackgroundColor(theme.dividerColor) },
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    maxOf(1, context.dp(1))
                ).apply {
                    marginStart = context.dp(10)
                    marginEnd = context.dp(10)
                }
            )
            addView(
                contentScroll,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    0,
                    1f
                )
            )
            addView(
                bottomBar,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    context.dp(42)
                )
            )
        }
    }

    override fun onCreateView(): View = rootView

    override fun onCreateBarExtension(): View = barExtension

    override fun onAttached() {
        cancelRunningRequest()
        attachLoadJob?.cancel()
        attachLoadJob = null
        activeAction = null
        lastResultText = ""
        lastUsedStyleHistory = false
        selectedStyleBucket = EchoStyleBucket.AUTO
        lastStyleSourceTag = ""
        allActions = EchoAiActionStore.allActions(EchoAiActionStore.loadCustom(voicePrefs))
        captureEditorSnapshot()
        refreshPresetButtonLabel()
        refreshStyleBucketLabel()
        rebuildActionChips()

        attachLoadJob = service.lifecycleScope.launch {
            clipboardText = loadRecentClipboardText()
            currentSource = chooseInitialSource()
            refreshSourceButtonLabel()
            showSourcePreview()
        }
    }

    override fun onDetached() {
        attachLoadJob?.cancel()
        attachLoadJob = null
        cancelRunningRequest()
        presetPopup?.dismiss()
        presetPopup = null
    }

    private fun captureEditorSnapshot() {
        val info = service.currentInputEditorInfo
        val appPkg = info?.packageName.orEmpty()
        val scene = if (info != null) {
            EchoPredictionContextParser.classifyScene(info.imeOptions, info.inputType)
        } else {
            InputScene.GENERAL
        }
        val isPassword = isPasswordEditor(info)
        val isPrivate = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            info != null &&
            (info.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING) != 0
        if (isPassword) {
            editorSnapshot = EditorSnapshot("", "", "", true, isPrivate, appPkg, scene)
            return
        }
        val ic = service.currentInputConnection
        val selected = runCatching { ic?.getSelectedText(0)?.toString().orEmpty() }.getOrDefault("")
        val before = runCatching { ic?.getTextBeforeCursor(MAX_EDITOR_BEFORE, 0)?.toString().orEmpty() }.getOrDefault("")
        val after = runCatching { ic?.getTextAfterCursor(MAX_EDITOR_AFTER, 0)?.toString().orEmpty() }.getOrDefault("")
        editorSnapshot = EditorSnapshot(
            selectedText = selected,
            beforeText = before,
            afterText = after,
            isPasswordOrSensitive = false,
            isPrivateMode = isPrivate,
            appPackage = appPkg,
            inputScene = scene
        )
    }

    private fun isPasswordEditor(info: EditorInfo?): Boolean {
        if (info == null) return false
        val inputType = info.inputType
        val cls = inputType and InputType.TYPE_MASK_CLASS
        val variation = inputType and InputType.TYPE_MASK_VARIATION
        return when (cls) {
            InputType.TYPE_CLASS_TEXT -> variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            InputType.TYPE_CLASS_NUMBER -> variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD
            else -> false
        }
    }

    private suspend fun loadRecentClipboardText(): String {
        val recent = runCatching {
            ClipboardManager.getRecentNonSensitive(60 * 60_000L, 1).firstOrNull()?.text.orEmpty()
        }.getOrDefault("")
        if (recent.isNotBlank()) return recent.trim()
        val last = ClipboardManager.lastEntry
        return if (last != null && !last.sensitive) last.text.trim() else ""
    }

    private fun chooseInitialSource(): SourceKind {
        if (!editorSnapshot.isPasswordOrSensitive) {
            if (editorSnapshot.selectedText.isNotBlank()) return SourceKind.SELECTED
            if (editorSnapshot.fullEditorText.isNotBlank()) return SourceKind.EDITOR
        }
        if (clipboardText.isNotBlank()) return SourceKind.CLIPBOARD
        return SourceKind.EDITOR
    }

    private fun currentSourceText(): String = when (currentSource) {
        SourceKind.SELECTED -> editorSnapshot.selectedText.trim()
        SourceKind.EDITOR -> if (editorSnapshot.isPasswordOrSensitive) "" else editorSnapshot.fullEditorText.trim()
        SourceKind.CLIPBOARD -> clipboardText.trim()
    }

    private fun toggleSource() {
        cancelRunningRequest()
        activeAction = null
        lastResultText = ""
        currentSource = when (currentSource) {
            SourceKind.CLIPBOARD -> when {
                !editorSnapshot.isPasswordOrSensitive && editorSnapshot.selectedText.isNotBlank() -> SourceKind.SELECTED
                else -> SourceKind.EDITOR
            }
            SourceKind.SELECTED, SourceKind.EDITOR -> SourceKind.CLIPBOARD
        }
        refreshSourceButtonLabel()
        rebuildActionChips()
        showSourcePreview()
    }

    private fun refreshSourceButtonLabel() {
        sourceToggleText.text = when (currentSource) {
            SourceKind.SELECTED -> context.getString(R.string.echo_ai_source_selected)
            SourceKind.EDITOR -> context.getString(R.string.echo_ai_source_editor)
            SourceKind.CLIPBOARD -> context.getString(R.string.echo_ai_source_clipboard)
        }
    }

    private fun cycleStyleBucket() {
        selectedStyleBucket = when (selectedStyleBucket) {
            EchoStyleBucket.AUTO -> EchoStyleBucket.WORK
            EchoStyleBucket.WORK -> EchoStyleBucket.CASUAL
            EchoStyleBucket.CASUAL -> EchoStyleBucket.AUTO
        }
        refreshStyleBucketLabel()
        if (activeAction?.mode == EchoAiActionMode.SMART_REPLY) {
            runAction(activeAction!!)
        }
    }

    private fun refreshStyleBucketLabel() {
        styleBucketButton.text = context.getString(R.string.echo_ai_style_bucket_chip, selectedStyleBucket.label)
    }

    private fun refreshPresetButtonLabel() {
        val model = voicePrefs.llmModel.getValue().trim()
        val url = voicePrefs.llmPrimaryUrl.getValue().trim()
        presetPickerText.text = if (url.isEmpty() || model.isEmpty()) {
            context.getString(R.string.echo_ai_model_unconfigured)
        } else {
            val shortName = model.substringAfterLast('/').take(16)
            "$shortName ▾"
        }
    }

    private fun showLlmPresetMenu(anchor: View) {
        presetPopup?.dismiss()
        val llmModels = org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore
            .loadAll(voicePrefs)
            .filter { it.kind == org.fcitx.fcitx5.android.echoime.ai.EchoModelKind.LLM }
        val activeId = voicePrefs.selectedLlmModelId.getValue()
        val popup = PopupMenu(context, anchor)
        llmModels.forEachIndexed { index, m ->
            val mark = if (m.id == activeId) "✓ " else ""
            popup.menu.add(0, index, index, "$mark${m.name}")
        }
        val openSettingsId = llmModels.size + 100
        popup.menu.add(1, openSettingsId, openSettingsId, context.getString(R.string.echo_ai_panel_open_online_models))
        popup.setOnMenuItemClickListener { item ->
            if (item.itemId == openSettingsId) {
                AppUtil.launchMainToEchoOnlineModels(context)
                return@setOnMenuItemClickListener true
            }
            val chosen = llmModels.getOrNull(item.itemId) ?: return@setOnMenuItemClickListener false
            org.fcitx.fcitx5.android.echoime.ai.EchoConfiguredModelStore.selectForUsage(
                voicePrefs,
                org.fcitx.fcitx5.android.echoime.ai.EchoModelUsage.LLM,
                chosen.id
            )
            refreshPresetButtonLabel()
            Toast.makeText(
                service,
                context.getString(R.string.echo_online_preset_applied, chosen.name),
                Toast.LENGTH_SHORT
            ).show()
            if (activeAction != null) {
                runAction(activeAction!!)
            } else {
                showSourcePreview()
            }
            true
        }
        presetPopup = popup
        popup.show()
    }

    private fun rebuildActionChips() {
        actionChipsRow.removeAllViews()
        val chipHeight = context.dp(28)
        allActions.forEach { action ->
            val selected = activeAction?.id == action.id
            val fill = if (selected) theme.genericActiveBackgroundColor else theme.keyBackgroundColor
            val fg = if (selected) theme.genericActiveForegroundColor else theme.keyTextColor
            val stroke = if (selected) theme.genericActiveBackgroundColor else theme.dividerColor
            val chip = TextView(context).apply {
                text = action.label
                textSize = 12f
                gravity = Gravity.CENTER
                maxLines = 1
                setTextColor(fg)
                setTypeface(null, if (selected) Typeface.BOLD else Typeface.NORMAL)
                setPadding(context.dp(11), 0, context.dp(11), 0)
                isClickable = true
                isFocusable = true
                background = EchoToolbarCatalog.createCapsuleBackground(
                    context,
                    fillColor = fill,
                    strokeColor = stroke,
                    rippleColor = theme.keyPressHighlightColor
                )
                setOnClickListener { runAction(action) }
            }
            actionChipsRow.addView(
                chip,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT,
                    chipHeight
                ).apply { marginEnd = context.dp(6) }
            )
        }
    }

    private fun showSourcePreview() {
        replyCardsContainer.visibility = View.GONE
        bottomBar.visibility = View.GONE

        val llmUrl = voicePrefs.llmPrimaryUrl.getValue().trim()
        val llmModel = voicePrefs.llmModel.getValue().trim()
        if (llmUrl.isEmpty() || llmModel.isEmpty()) {
            statusLineView.text = context.getString(R.string.echo_ai_panel_need_llm_title)
            bodyTextView.visibility = View.VISIBLE
            bodyTextView.text = context.getString(R.string.echo_ai_panel_need_llm_desc)
            configActionButton.visibility = View.VISIBLE
            return
        }
        configActionButton.visibility = View.GONE
        bodyTextView.visibility = View.VISIBLE

        if (currentSource != SourceKind.CLIPBOARD && editorSnapshot.isPasswordOrSensitive) {
            statusLineView.text = context.getString(R.string.echo_ai_panel_password_blocked_title)
            bodyTextView.text = context.getString(R.string.echo_ai_panel_password_blocked_desc)
            return
        }
        val text = currentSourceText()
        if (text.isEmpty()) {
            statusLineView.text = context.getString(R.string.echo_ai_panel_empty_title)
            bodyTextView.text = context.getString(R.string.echo_ai_panel_empty_desc)
            return
        }
        val srcLabel = when (currentSource) {
            SourceKind.SELECTED -> context.getString(R.string.echo_ai_source_selected)
            SourceKind.EDITOR -> context.getString(R.string.echo_ai_source_editor)
            SourceKind.CLIPBOARD -> context.getString(R.string.echo_ai_source_clipboard)
        }
        statusLineView.text = context.getString(R.string.echo_ai_panel_source_ready, srcLabel, text.length)
        bodyTextView.text = if (text.length > 260) text.take(260) + "…" else text
    }

    private fun runAction(action: EchoAiActionSpec) {
        val llmUrl = voicePrefs.llmPrimaryUrl.getValue().trim()
        val llmModel = voicePrefs.llmModel.getValue().trim()
        if (llmUrl.isEmpty() || llmModel.isEmpty()) {
            showSourcePreview()
            return
        }

        // 帮回 / 提炼在输入框为空且剪贴板有内容时自动切到剪贴板
        if (action.preferClipboard && currentSource != SourceKind.CLIPBOARD && currentSourceText().isEmpty() && clipboardText.isNotBlank()) {
            currentSource = SourceKind.CLIPBOARD
            refreshSourceButtonLabel()
        }

        if (currentSource != SourceKind.CLIPBOARD && editorSnapshot.isPasswordOrSensitive) {
            showSourcePreview()
            return
        }

        val inputText = currentSourceText()
        if (inputText.isEmpty()) {
            Toast.makeText(service, R.string.echo_ai_panel_empty_toast, Toast.LENGTH_SHORT).show()
            showSourcePreview()
            return
        }

        cancelRunningRequest()
        val seq = ++requestSeq
        activeAction = action
        lastResultText = ""
        lastUsedStyleHistory = false
        rebuildActionChips()

        configActionButton.visibility = View.GONE
        replyCardsContainer.visibility = View.GONE
        replyCardsContainer.removeAllViews()
        bodyTextView.visibility = View.VISIBLE
        bodyTextView.text = ""
        bottomBar.visibility = View.GONE

        val shortModel = llmModel.substringAfterLast('/')
        statusLineView.text = context.getString(R.string.echo_ai_panel_generating, action.label, shortModel)

        val startedMs = SystemClock.elapsedRealtime()
        val snapshot = editorSnapshot
        val backupUrl = voicePrefs.llmBackupUrl.getValue().trim()
        val apiKey = voicePrefs.llmApiKey.getValue()
        val timeoutSec = voicePrefs.llmTimeoutSec.getValue()

        activeJob = service.lifecycleScope.launch {
            var effectiveSystemPrompt = action.systemPrompt
            var usedHistory = false
            var styleSourceTag = ""
            if (action.mode == EchoAiActionMode.SMART_REPLY && !snapshot.isPrivateMode && !snapshot.isPasswordOrSensitive) {
                val samples = withContext(Dispatchers.IO) {
                    EchoPredictionHistoryStore.getInstance(service).queryStyleSamplesForApp(snapshot.appPackage)
                }
                val styleCtx = EchoAiActionCatalog.buildUserStyleContext(
                    requestedBucket = selectedStyleBucket,
                    incomingMessage = inputText,
                    appPackage = snapshot.appPackage,
                    inputScene = snapshot.inputScene,
                    samples = samples,
                    savedWorkProfile = voicePrefs.styleProfileWork.getValue(),
                    savedCasualProfile = voicePrefs.styleProfileCasual.getValue()
                )
                effectiveSystemPrompt += styleCtx.instruction
                usedHistory = styleCtx.matchedPersonalStyle
                styleSourceTag = styleCtx.sourceTag
            }
            lastUsedStyleHistory = usedHistory
            lastStyleSourceTag = styleSourceTag

            val userPayload = if (action.mode == EchoAiActionMode.SMART_REPLY) {
                "对方消息：\n$inputText"
            } else {
                inputText
            }

            var lastUiUpdateMs = 0L
            val result = withContext(Dispatchers.IO) {
                EchoLlmClient(
                    primaryUrl = llmUrl,
                    backupUrl = backupUrl,
                    apiKey = apiKey,
                    timeoutSec = timeoutSec
                ).streamChatCompletion(
                    systemPrompt = effectiveSystemPrompt,
                    userContent = userPayload,
                    model = llmModel,
                    temperature = if (action.mode == EchoAiActionMode.SMART_REPLY) 0.45 else 0.3,
                    onCancelReady = { cancelFn -> activeCancel = cancelFn },
                    onDelta = { acc ->
                        val now = SystemClock.elapsedRealtime()
                        if (now - lastUiUpdateMs >= 45L) {
                            lastUiUpdateMs = now
                            service.lifecycleScope.launch(Dispatchers.Main) {
                                if (requestSeq == seq && activeAction?.id == action.id) {
                                    bodyTextView.text = acc
                                }
                            }
                        }
                    }
                )
            }
            activeCancel = null
            if (requestSeq != seq) return@launch

            val elapsedSec = String.format(Locale.ROOT, "%.1fs", (SystemClock.elapsedRealtime() - startedMs) / 1000.0)
            result.onSuccess { finalText ->
                lastResultText = finalText
                if (action.mode == EchoAiActionMode.SMART_REPLY) {
                    val options = EchoAiActionCatalog.parseSmartReplies(finalText)
                    if (options.isNotEmpty()) {
                        statusLineView.text = if (styleSourceTag.isNotEmpty()) {
                            context.getString(R.string.echo_ai_panel_done_reply_tag, elapsedSec, shortModel, styleSourceTag)
                        } else {
                            context.getString(R.string.echo_ai_panel_done, action.label, elapsedSec, shortModel)
                        }
                        renderSmartReplyCards(options)
                        bottomBar.visibility = View.GONE
                        return@onSuccess
                    }
                }
                statusLineView.text = context.getString(R.string.echo_ai_panel_done, action.label, elapsedSec, shortModel)
                bodyTextView.visibility = View.VISIBLE
                bodyTextView.text = finalText
                replaceButtonText.text = if (currentSource == SourceKind.CLIPBOARD) {
                    context.getString(R.string.echo_ai_panel_commit)
                } else {
                    context.getString(R.string.echo_ai_panel_replace)
                }
                replaceButton.visibility = View.VISIBLE
                appendButton.visibility = if (currentSource == SourceKind.CLIPBOARD) View.GONE else View.VISIBLE
                copyButton.visibility = View.VISIBLE
                retryButton.visibility = View.VISIBLE
                bottomBar.visibility = View.VISIBLE
            }.onFailure { err ->
                if (err is CancellationException) throw err
                statusLineView.text = context.getString(R.string.echo_ai_panel_failed, err.message ?: err.javaClass.simpleName)
                bodyTextView.visibility = View.VISIBLE
                bodyTextView.text = currentSourceText().take(180)
                replaceButton.visibility = View.GONE
                appendButton.visibility = View.GONE
                copyButton.visibility = View.GONE
                retryButton.visibility = View.VISIBLE
                bottomBar.visibility = View.VISIBLE
            }
        }
    }

    private fun renderSmartReplyCards(options: List<SmartReplyOption>) {
        bodyTextView.visibility = View.GONE
        replyCardsContainer.removeAllViews()
        replyCardsContainer.visibility = View.VISIBLE

        options.forEachIndexed { idx, opt ->
            val card = LinearLayout(context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                isClickable = true
                isFocusable = true
                setPadding(context.dp(10), context.dp(8), context.dp(8), context.dp(8))
                background = EchoToolbarCatalog.createCapsuleBackground(
                    context,
                    fillColor = theme.keyBackgroundColor,
                    strokeColor = theme.dividerColor,
                    rippleColor = theme.keyPressHighlightColor,
                    cornerRadiusDp = 12f
                )
                setOnClickListener {
                    commitTextAndClose(opt.text, replace = currentSource == SourceKind.SELECTED)
                }
            }

            val textCol = LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
            }
            val badgeRow = LinearLayout(context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
            }
            val badge = TextView(context).apply {
                text = opt.tag
                textSize = 10.5f
                setTypeface(null, Typeface.BOLD)
                setTextColor(if (idx == 0) theme.genericActiveForegroundColor else theme.keyTextColor)
                setPadding(context.dp(6), context.dp(1), context.dp(6), context.dp(1))
                background = GradientDrawable().apply {
                    shape = GradientDrawable.RECTANGLE
                    cornerRadius = context.dp(6f)
                    setColor(if (idx == 0) theme.genericActiveBackgroundColor else theme.altKeyBackgroundColor)
                }
            }
            badgeRow.addView(badge)
            if (idx == 0 && lastStyleSourceTag.isNotEmpty()) {
                badgeRow.addView(TextView(context).apply {
                    text = lastStyleSourceTag
                    textSize = 10f
                    setTextColor(theme.candidateCommentColor)
                    setPadding(context.dp(6), 0, 0, 0)
                })
            }
            textCol.addView(badgeRow)
            textCol.addView(TextView(context).apply {
                text = opt.text
                textSize = 13.5f
                setTextColor(theme.keyTextColor)
                setPadding(0, context.dp(4), 0, 0)
            })
            card.addView(
                textCol,
                LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            )

            val copyIcon = ImageView(context).apply {
                setImageResource(R.drawable.ic_baseline_content_copy_24)
                imageTintList = ColorStateList.valueOf(theme.candidateCommentColor)
                scaleType = ImageView.ScaleType.CENTER_INSIDE
                setPadding(context.dp(6), context.dp(6), context.dp(6), context.dp(6))
                contentDescription = context.getString(R.string.echo_ai_panel_copy)
                setOnClickListener { copyTextToClipboard(opt.text) }
            }
            card.addView(copyIcon, LinearLayout.LayoutParams(context.dp(32), context.dp(32)))

            replyCardsContainer.addView(
                card,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    LinearLayout.LayoutParams.WRAP_CONTENT
                ).apply { bottomMargin = context.dp(6) }
            )
        }
    }

    private fun applyResultToEditor(replace: Boolean) {
        val text = lastResultText.trim()
        if (text.isEmpty()) return
        commitTextAndClose(text, replace = replace && currentSource != SourceKind.CLIPBOARD)
    }

    private fun commitTextAndClose(text: String, replace: Boolean) {
        val snapshot = editorSnapshot
        val src = currentSource
        service.postFcitxJob {
            reset()
            service.lifecycleScope.launch(Dispatchers.Main) {
                val ic = service.currentInputConnection
                if (ic != null) {
                    if (replace && src == SourceKind.SELECTED && snapshot.selectedText.isNotEmpty()) {
                        val curSel = runCatching { ic.getSelectedText(0)?.toString().orEmpty() }.getOrDefault("")
                        when {
                            curSel == snapshot.selectedText -> ic.commitText(text, 1)
                            curSel.isEmpty() -> {
                                ic.commitText(text, 1)
                                Toast.makeText(service, R.string.echo_ai_panel_appended_fallback, Toast.LENGTH_SHORT).show()
                            }
                            else -> {
                                // 选区已变更为其他文本，禁止覆盖误删
                                Toast.makeText(service, R.string.echo_ai_panel_appended_fallback, Toast.LENGTH_SHORT).show()
                                return@launch
                            }
                        }
                    } else if (replace && src == SourceKind.EDITOR && !snapshot.isPasswordOrSensitive) {
                        val curBefore = runCatching {
                            ic.getTextBeforeCursor(snapshot.beforeText.length.coerceAtLeast(1), 0)?.toString().orEmpty()
                        }.getOrDefault("")
                        val curAfter = runCatching {
                            ic.getTextAfterCursor(snapshot.afterText.length.coerceAtLeast(1), 0)?.toString().orEmpty()
                        }.getOrDefault("")
                        val canReplaceSafely = curBefore == snapshot.beforeText && curAfter == snapshot.afterText
                        if (canReplaceSafely) {
                            ic.beginBatchEdit()
                            try {
                                ic.deleteSurroundingText(snapshot.beforeText.length, snapshot.afterText.length)
                                ic.commitText(text, 1)
                            } finally {
                                ic.endBatchEdit()
                            }
                        } else {
                            ic.commitText(text, 1)
                            Toast.makeText(service, R.string.echo_ai_panel_appended_fallback, Toast.LENGTH_SHORT).show()
                        }
                    } else {
                        ic.commitText(text, 1)
                    }
                }
                windowManager.attachWindow(KeyboardWindow)
            }
        }
    }

    private fun copyTextToClipboard(text: String) {
        if (text.isBlank()) return
        runCatching {
            val cm = service.getSystemService(Context.CLIPBOARD_SERVICE) as? android.content.ClipboardManager
            cm?.setPrimaryClip(ClipData.newPlainText("EchoIME AI", text))
            Toast.makeText(service, R.string.echo_ai_panel_copied_toast, Toast.LENGTH_SHORT).show()
        }
    }

    private fun cancelRunningRequest() {
        requestSeq++
        activeCancel?.invoke()
        activeCancel = null
        activeJob?.cancel()
        activeJob = null
    }

    private fun createActionCapsule(label: String, accent: Boolean, onClick: () -> Unit): View {
        val fill = if (accent) theme.genericActiveBackgroundColor else theme.keyBackgroundColor
        val fg = if (accent) theme.genericActiveForegroundColor else theme.keyTextColor
        val stroke = if (accent) theme.genericActiveBackgroundColor else theme.dividerColor
        return TextView(context).apply {
            text = label
            textSize = 12f
            gravity = Gravity.CENTER
            setTextColor(fg)
            setTypeface(null, if (accent) Typeface.BOLD else Typeface.NORMAL)
            setPadding(context.dp(11), 0, context.dp(11), 0)
            isClickable = true
            isFocusable = true
            background = EchoToolbarCatalog.createCapsuleBackground(
                context,
                fillColor = fill,
                strokeColor = stroke,
                rippleColor = theme.keyPressHighlightColor
            )
            setOnClickListener { onClick() }
        }
    }

    companion object {
        private const val MAX_EDITOR_BEFORE = 800
        private const val MAX_EDITOR_AFTER = 400
    }
}
