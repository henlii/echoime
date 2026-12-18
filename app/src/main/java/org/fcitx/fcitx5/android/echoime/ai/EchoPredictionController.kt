/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */

package org.fcitx.fcitx5.android.echoime.ai

import android.os.Build
import android.view.inputmethod.EditorInfo
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.core.CapabilityFlag
import org.fcitx.fcitx5.android.core.CapabilityFlags
import org.fcitx.fcitx5.android.core.FcitxEvent
import org.fcitx.fcitx5.android.core.InputMethodEntry
import org.fcitx.fcitx5.android.core.RawConfig
import org.fcitx.fcitx5.android.data.clipboard.ClipboardManager
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent
import org.fcitx.fcitx5.android.input.broadcast.InputBroadcastReceiver
import org.fcitx.fcitx5.android.input.candidates.horizontal.HorizontalCandidateComponent
import org.fcitx.fcitx5.android.input.dependency.fcitx
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.keyboard.KeyboardWindow
import org.fcitx.fcitx5.android.input.wm.InputWindow
import org.mechdancer.dependency.Dependent
import org.mechdancer.dependency.UniqueComponent
import org.mechdancer.dependency.manager.ManagedHandler
import org.mechdancer.dependency.manager.managedHandler
import org.mechdancer.dependency.manager.must
import splitties.bitflags.hasFlag
import timber.log.Timber
import java.net.URLEncoder

/**
 * EchoIME 四层综合短句预测控制器：
 * - 第一阶段（0～15ms 离线）：剪贴板结构化直推 + 个人历史短句库 + 口语短句衔接库 + libime 多步束搜索；
 * - 第二阶段（可选云端）：在停顿防抖后调用用户自配 OpenAI 兼容快模型异步补位，无闪烁融合；
 * - 遇到密码框、敏感框、隐私模式（NO_PERSONALIZED_LEARNING）、非中文输入法或 Rime 候选中自动让位。
 */
class EchoPredictionController :
    UniqueComponent<EchoPredictionController>(),
    Dependent,
    ManagedHandler by managedHandler(),
    InputBroadcastReceiver {

    private val service by manager.inputMethodService()
    private val fcitx by manager.fcitx()
    private val horizontalCandidate: HorizontalCandidateComponent by manager.must()
    private val kawaiiBar: KawaiiBarComponent by manager.must()

    private val prefs = AppPrefs.getInstance()
    private val localPredictionEnabled by prefs.echoPrediction.localPrediction
    private val predPrefs get() = prefs.echoPrediction
    private val voicePrefs get() = prefs.echoVoice

    private var predictJob: Job? = null
    private var cloudJob: Job? = null
    @Volatile
    private var requestToken: Long = 0L

    @Volatile
    private var preeditEmpty: Boolean = true
    @Volatile
    private var rimeCandidatesEmpty: Boolean = true
    @Volatile
    private var isPasswordOrSensitive: Boolean = false
    @Volatile
    private var isPrivateMode: Boolean = false
    @Volatile
    private var isChineseIme: Boolean = true
    private var isShowingPredictions: Boolean = false

    private var currentAppPackage: String = ""
    private var currentScene: InputScene = InputScene.GENERAL
    private var lastContext: PredictionContextSnapshot? = null
    private var dismissedRawBefore: String? = null
    private var lastPredictionCommitTimeMs: Long = 0L

    // 会话草稿追踪，用于学习真实上屏与发送后的完整分句
    private var sessionDraftText: String = ""
    private var lastRecordedDraftHash: Int = 0

    // 云端短句预测内存 LRU 缓存（最多 32 条）
    private val cloudCache = object : LinkedHashMap<String, List<String>>(32, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, List<String>>?): Boolean {
            return size > CLOUD_CACHE_SIZE
        }
    }

    override fun onStartInput(info: EditorInfo, capFlags: CapabilityFlags) {
        flushSessionDraftToHistory()
        isPasswordOrSensitive = capFlags.has(CapabilityFlag.Password) ||
            capFlags.has(CapabilityFlag.Sensitive) ||
            capFlags.has(CapabilityFlag.Number) ||
            capFlags.has(CapabilityFlag.Dialable) ||
            capFlags.has(CapabilityFlag.Email) ||
            capFlags.has(CapabilityFlag.Url)
        isPrivateMode = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            info.imeOptions.hasFlag(EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING)
        currentAppPackage = info.packageName.orEmpty()
        currentScene = EchoPredictionContextParser.classifyScene(info.imeOptions, info.inputType)
        sessionDraftText = ""
        lastObservedBefore = ""
        lastRecordedDraftHash = 0
        dismissedRawBefore = null
        clearPredictions()
        syncSurroundingContextFromEditor(forceClear = isPasswordOrSensitive || isPrivateMode)
    }

    private var lastObservedBefore: String = ""
    private var lastSyncedLeft: String? = null
    private var lastSyncedRight: String? = null
    private var contextSyncJob: Job? = null

    private fun pushSurroundingContext(left: String, right: String) {
        if (left == lastSyncedLeft && right == lastSyncedRight) return
        lastSyncedLeft = left
        lastSyncedRight = right
        service.lifecycleScope.launch {
            runCatching {
                fcitx.runIfReady {
                    setAddonSubConfig(
                        "wowtype",
                        "context",
                        RawConfig(arrayOf(RawConfig("Left", left), RawConfig("Right", right)))
                    )
                }
            }
        }
    }

    private fun syncSurroundingContextFromEditor(
        forceClear: Boolean = false,
        debounceMs: Long = 0L
    ) {
        contextSyncJob?.cancel()
        contextSyncJob = null
        if (forceClear || isPasswordOrSensitive || isPrivateMode) {
            pushSurroundingContext("", "")
            return
        }
        if (!preeditEmpty) return
        contextSyncJob = service.lifecycleScope.launch {
            if (debounceMs > 0L) delay(debounceMs)
            if (!preeditEmpty || isPasswordOrSensitive || isPrivateMode) return@launch
            val ic = service.currentInputConnection ?: return@launch
            val (left, right) = withContext(Dispatchers.IO) {
                val l = runCatching { ic.getTextBeforeCursor(CONTEXT_FETCH_CHARS, 0)?.toString().orEmpty() }
                    .getOrDefault("")
                val r = runCatching { ic.getTextAfterCursor(AFTER_FETCH_CHARS, 0)?.toString().orEmpty() }
                    .getOrDefault("")
                l to r
            }
            if (!preeditEmpty || isPasswordOrSensitive || isPrivateMode || service.currentInputConnection !== ic) {
                return@launch
            }
            pushSurroundingContext(left, right)
        }
    }

    override fun onImeUpdate(ime: InputMethodEntry) {
        val isLatinSubMode = ime.subMode.label.equals("Latin", ignoreCase = true) ||
            ime.subMode.name.equals("Latin", ignoreCase = true) ||
            ime.subMode.label == "A" ||
            ime.subMode.icon == "fcitx_rime_latin"
        isChineseIme = !isLatinSubMode &&
            !ime.languageCode.startsWith("en", ignoreCase = true) &&
            (ime.uniqueName.contains("rime", ignoreCase = true) ||
                ime.uniqueName.contains("pinyin", ignoreCase = true) ||
                ime.languageCode.startsWith("zh", ignoreCase = true))
        if (!isChineseIme) {
            clearPredictions()
        }
    }

    override fun onPreeditEmptyStateUpdate(empty: Boolean) {
        val wasComposing = !preeditEmpty
        preeditEmpty = empty
        if (!empty) {
            contextSyncJob?.cancel()
            contextSyncJob = null
            clearPredictions()
        } else {
            syncSurroundingContextFromEditor(debounceMs = 0L)
            if (wasComposing && canPredict()) {
                schedulePredict(POST_COMMIT_DELAY_MS)
            }
        }
    }

    override fun onWindowAttached(window: InputWindow) {
        if (window !is KeyboardWindow) {
            flushSessionDraftToHistory()
            clearPredictions()
        }
    }

    override fun onCandidateUpdate(data: FcitxEvent.CandidateListEvent.Data) {
        rimeCandidatesEmpty = data.candidates.isEmpty()
        if (!rimeCandidatesEmpty) {
            // 真正的 Rime/Fcitx 候选到来，立刻让位且不回退 Idle 避免闪烁
            cancelJobs()
            if (isShowingPredictions) {
                isShowingPredictions = false
                lastContext = null
                kawaiiBar.setLocalPredictionActive(false, null, restoreToIdle = false)
            }
            return
        }
        if (preeditEmpty && canPredict()) {
            schedulePredict(POST_COMMIT_DELAY_MS)
        }
    }

    override fun onSelectionUpdate(start: Int, end: Int) {
        if (start != end) {
            clearPredictions()
            syncSurroundingContextFromEditor(debounceMs = CONTEXT_SYNC_DEBOUNCE_MS)
            return
        }
        syncSurroundingContextFromEditor(debounceMs = CONTEXT_SYNC_DEBOUNCE_MS)
        if (!canPredict()) {
            clearPredictions()
            return
        }
        if (System.currentTimeMillis() - lastPredictionCommitTimeMs < CHAIN_SUPPRESS_MS) {
            return
        }
        schedulePredict(CURSOR_MOVE_DEBOUNCE_MS)
    }

    private fun canPredict(): Boolean {
        return localPredictionEnabled &&
            isChineseIme &&
            !isPasswordOrSensitive &&
            preeditEmpty &&
            rimeCandidatesEmpty
    }

    private fun canLearnHistory(): Boolean {
        return !isPasswordOrSensitive &&
            !isPrivateMode &&
            predPrefs.historyLearningEnabled.getValue()
    }

    private fun schedulePredict(delayMs: Long) {
        cancelJobs()
        val token = ++requestToken
        predictJob = service.lifecycleScope.launch {
            delay(delayMs)
            if (token != requestToken || !canPredict()) {
                if (!canPredict()) clearPredictions()
                return@launch
            }
            val ic = service.currentInputConnection
            if (ic == null) {
                clearPredictions()
                return@launch
            }
            val (before, after) = withContext(Dispatchers.IO) {
                val b = runCatching { ic.getTextBeforeCursor(CONTEXT_FETCH_CHARS, 0) }.getOrNull()
                val a = runCatching { ic.getTextAfterCursor(AFTER_FETCH_CHARS, 0) }.getOrNull()
                b to a
            }
            if (token != requestToken || !canPredict()) {
                if (!canPredict()) clearPredictions()
                return@launch
            }

            val beforeStr = before?.toString().orEmpty()
            val afterStr = after?.toString().orEmpty()
            pushSurroundingContext(
                if (isPasswordOrSensitive || isPrivateMode) "" else beforeStr,
                if (isPasswordOrSensitive || isPrivateMode) "" else afterStr
            )
            val isBackspaceShrink = beforeStr.isNotEmpty() &&
                lastObservedBefore.startsWith(beforeStr) &&
                beforeStr.length < lastObservedBefore.length
            lastObservedBefore = beforeStr
            observeSessionDraft(beforeStr)
            if (isBackspaceShrink) {
                dismissedRawBefore = beforeStr
                hidePredictionBarOnly()
                return@launch
            }

            if (dismissedRawBefore != null && dismissedRawBefore == beforeStr) {
                return@launch
            }
            if (dismissedRawBefore != null && dismissedRawBefore != beforeStr) {
                dismissedRawBefore = null
            }

            val clipSnippets = if (predPrefs.clipboardAssistEnabled.getValue() && !isPrivateMode) {
                ClipboardManager.getRecentNonSensitive(CLIPBOARD_WINDOW_MS, CLIPBOARD_LIMIT)
                    .map { ClipboardSnippet(it.text, it.timestamp) }
            } else {
                emptyList()
            }

            val ctx = EchoPredictionContextParser.parse(
                beforeCursor = before,
                afterCursor = after,
                appPackage = currentAppPackage,
                scene = currentScene,
                clipboardSnippets = clipSnippets
            )
            if (!ctx.canTrigger) {
                clearPredictions()
                return@launch
            }

            // 第一阶段：本地四源融合（0～15ms）
            val (clipCands, historyCands, colloquialCands, libimeCands) = withContext(Dispatchers.IO) {
                val clip = if (predPrefs.clipboardAssistEnabled.getValue()) {
                    EchoClipboardPredictor.predict(ctx, maxResults = 2)
                } else {
                    emptyList()
                }
                val history = if (canLearnHistory()) {
                    EchoPredictionHistoryStore.getInstance(service).query(ctx, maxResults = 6)
                } else {
                    emptyList()
                }
                val colloquial = EchoColloquialPhraseBank.predict(ctx, maxResults = 2)
                val wowtypeCands = queryWowtypeAssociateAsync(
                    reqToken = token,
                    beforeStr = beforeStr,
                    afterStr = afterStr,
                    limit = 16
                )
                if (token != requestToken || !canPredict()) {
                    return@withContext LocalStageResult(emptyList(), emptyList(), emptyList(), emptyList())
                }
                val libime = if (wowtypeCands.isNotEmpty()) {
                    wowtypeCands
                } else if (ctx.trailingPunctuation == TrailingPunctuation.NONE && ctx.currentClause.isNotEmpty()) {
                    EchoLocalPredictor.predict(
                        context = ctx.currentClause,
                        afterPunctuation = false,
                        maxResults = 16
                    )
                } else {
                    emptyList()
                }
                LocalStageResult(clip, history, colloquial, libime)
            }

            if (token != requestToken || !canPredict()) {
                if (!canPredict()) clearPredictions()
                return@launch
            }

            val localMerged = EchoPredictionMerger.mergeLocal(
                clipboard = clipCands,
                history = historyCands,
                colloquial = colloquialCands,
                libime = libimeCands,
                afterPrefix = ctx.afterPrefix,
                previousClause = ctx.previousClause,
                currentClause = ctx.currentClause,
                rawBefore = ctx.rawBefore,
                maxResults = MAX_PREDICTIONS,
                preferNeuralOverColloquial = ctx.trailingPunctuation == TrailingPunctuation.NONE && libimeCands.isNotEmpty()
            )

            lastContext = ctx
            if (localMerged.isNotEmpty()) {
                showPredictions(localMerged)
                Timber.i(
                    "EchoPredictionController local=%d (punct=%s, clip=%d, hist=%d, col=%d, lm=%d)",
                    localMerged.size,
                    ctx.trailingPunctuation,
                    clipCands.size,
                    historyCands.size,
                    colloquialCands.size,
                    libimeCands.size
                )
            } else {
                hidePredictionBarOnly()
            }

            // 第二阶段：可选云端快模型异步短句补位
            maybeScheduleCloudPrediction(
                token = token,
                ctx = ctx,
                clipCands = clipCands,
                historyCands = historyCands,
                colloquialCands = colloquialCands,
                libimeCands = libimeCands
            )
        }
    }

    private fun maybeScheduleCloudPrediction(
        token: Long,
        ctx: PredictionContextSnapshot,
        clipCands: List<String>,
        historyCands: List<String>,
        colloquialCands: List<String>,
        libimeCands: List<String>
    ) {
        if (isPrivateMode || !predPrefs.cloudPredictionEnabled.getValue()) return
        val resolved = EchoConfiguredModelStore.resolveForUsage(voicePrefs, EchoModelUsage.CLOUD_PRED)
        val primaryUrl = resolved?.baseUrl?.trim()?.ifEmpty { null } ?: voicePrefs.llmPrimaryUrl.getValue().trim()
        val backupUrl = resolved?.backupUrl?.trim()?.ifEmpty { null } ?: voicePrefs.llmBackupUrl.getValue().trim()
        val apiKey = resolved?.apiKey?.trim()?.ifEmpty { null } ?: voicePrefs.llmApiKey.getValue().trim()
        val timeoutSec = (resolved?.timeoutSec ?: 5).coerceIn(3, 15)
        val effectiveModel = resolved?.model?.trim()?.ifEmpty { null }
            ?: predPrefs.cloudPredictionModel.getValue().trim().ifEmpty { voicePrefs.llmModel.getValue().trim() }
        if (primaryUrl.isEmpty() || effectiveModel.isEmpty()) return

        val includeClipboard = predPrefs.cloudPredictionUseClipboard.getValue()
        val clipKey = if (includeClipboard) {
            ctx.clipboardSnippets.firstOrNull()?.text?.take(48).orEmpty().hashCode()
        } else {
            0
        }
        val cacheKey = "${primaryUrl.hashCode()}|$effectiveModel|${ctx.scene.name}|${ctx.rawBefore.takeLast(40)}|$clipKey"

        val cached = synchronized(cloudCache) { cloudCache[cacheKey] }
        if (cached != null) {
            val merged = EchoPredictionMerger.mergeWithCloud(
                clipboard = clipCands,
                cloud = cached,
                history = historyCands,
                colloquial = colloquialCands,
                libime = libimeCands,
                afterPrefix = ctx.afterPrefix,
                previousClause = ctx.previousClause,
                currentClause = ctx.currentClause,
                rawBefore = ctx.rawBefore,
                maxResults = MAX_PREDICTIONS
            )
            if (merged.isNotEmpty() && token == requestToken && canPredict()) {
                showPredictions(merged)
            }
            return
        }

        val debounceMs = predPrefs.cloudPredictionDebounceMs.getValue().coerceIn(150, 1500).toLong()
        cloudJob?.cancel()
        cloudJob = service.lifecycleScope.launch {
            delay(debounceMs)
            if (token != requestToken || !canPredict()) return@launch
            val cloudResult = withContext(Dispatchers.IO) {
                val client = EchoLlmClient(
                    primaryUrl = primaryUrl,
                    backupUrl = backupUrl,
                    apiKey = apiKey,
                    timeoutSec = timeoutSec
                )
                client.predictShortSentences(
                    ctx = ctx,
                    model = effectiveModel,
                    includeClipboard = includeClipboard,
                    localHints = historyCands.take(2),
                    maxResults = 4
                )
            }
            if (token != requestToken || !canPredict()) return@launch
            val cloudWords = cloudResult.getOrNull().orEmpty()
            if (cloudWords.isEmpty()) return@launch

            synchronized(cloudCache) {
                cloudCache[cacheKey] = cloudWords
            }
            val merged = EchoPredictionMerger.mergeWithCloud(
                clipboard = clipCands,
                cloud = cloudWords,
                history = historyCands,
                colloquial = colloquialCands,
                libime = libimeCands,
                afterPrefix = ctx.afterPrefix,
                previousClause = ctx.previousClause,
                currentClause = ctx.currentClause,
                rawBefore = ctx.rawBefore,
                maxResults = MAX_PREDICTIONS
            )
            if (merged.isNotEmpty()) {
                showPredictions(merged)
                Timber.i("EchoPredictionController cloud merged=%d (cloud=%d)", merged.size, cloudWords.size)
            }
        }
    }

    private fun showPredictions(words: List<String>) {
        isShowingPredictions = true
        horizontalCandidate.showLocalPredictions(words) { selectedWord ->
            onPredictionSelected(selectedWord)
        }
        kawaiiBar.setLocalPredictionActive(
            active = true,
            onDismiss = { dismissPredictions() }
        )
    }

    private fun observeSessionDraft(beforeStr: String) {
        if (!canLearnHistory()) return
        val trimmed = beforeStr.trim()
        // 输入框从有内容骤变为空（常见于聊天发送按钮），落盘学习刚才的完整句子
        if (sessionDraftText.length >= 2 && trimmed.isEmpty()) {
            flushSessionDraftToHistory()
            sessionDraftText = ""
            return
        }
        // 退格删字时同步收缩草稿，不把半截删改误当作已发送
        if (trimmed.isNotEmpty() && sessionDraftText.startsWith(trimmed) && trimmed.length < sessionDraftText.length) {
            sessionDraftText = trimmed
            return
        }
        if (trimmed.isNotEmpty()) {
            sessionDraftText = trimmed
            val lastChar = trimmed.last()
            val punct = EchoPredictionContextParser.classifyPunctuation(lastChar)
            if (punct == TrailingPunctuation.SENTENCE_END && trimmed.length >= 3) {
                recordDraftAsync(trimmed)
            }
        }
    }

    private fun flushSessionDraftToHistory() {
        if (!canLearnHistory()) return
        val draft = sessionDraftText.trim()
        if (draft.length < 2) return
        recordDraftAsync(draft)
    }

    private fun recordDraftAsync(text: String) {
        val hash = text.hashCode()
        if (hash == lastRecordedDraftHash) return
        lastRecordedDraftHash = hash
        val appPkg = currentAppPackage
        service.lifecycleScope.launch(Dispatchers.IO) {
            EchoPredictionHistoryStore.getInstance(service).recordText(text, appPkg)
        }
    }

    private fun onPredictionSelected(word: String) {
        val ctx = lastContext
        lastPredictionCommitTimeMs = System.currentTimeMillis()
        dismissedRawBefore = null
        service.commitText(word)

        if (ctx != null) {
            if (canLearnHistory()) {
                service.lifecycleScope.launch(Dispatchers.IO) {
                    EchoPredictionHistoryStore.getInstance(service).recordPredictionAccepted(ctx, word)
                }
                val leftCtx = ctx.rawBefore
                service.lifecycleScope.launch {
                    runCatching {
                        fcitx.runIfReady {
                            setAddonSubConfig(
                                "wowtype",
                                "learn",
                                RawConfig(arrayOf(RawConfig("Left", leftCtx), RawConfig("Word", word)))
                            )
                        }
                    }
                }
            }
            val prevClause = if (ctx.currentClause.isNotEmpty()) ctx.currentClause else ctx.previousClause
            EchoLocalPredictor.buildLearnPair(prevClause, word)?.let { (prev, next) ->
                service.lifecycleScope.launch {
                    EchoLocalPredictor.learn(prev, next)
                }
            }
        }

        if (canPredict()) {
            schedulePredict(CHAIN_PREDICT_DELAY_MS)
        } else {
            clearPredictions()
        }
    }

    fun dismissPredictions() {
        dismissedRawBefore = lastContext?.rawBefore
        clearPredictions()
    }

    private fun cancelJobs() {
        predictJob?.cancel()
        predictJob = null
        cloudJob?.cancel()
        cloudJob = null
    }

    private fun hidePredictionBarOnly() {
        if (!isShowingPredictions) return
        isShowingPredictions = false
        horizontalCandidate.clearLocalPredictions()
        kawaiiBar.setLocalPredictionActive(false, null)
    }

    private fun clearPredictions(keepToken: Boolean = false) {
        cancelJobs()
        if (!keepToken) {
            requestToken++
        }
        if (!isShowingPredictions) return
        isShowingPredictions = false
        lastContext = null
        horizontalCandidate.clearLocalPredictions()
        kawaiiBar.setLocalPredictionActive(false, null)
    }

    private suspend fun queryWowtypeAssociateAsync(
        reqToken: Long,
        beforeStr: String,
        afterStr: String,
        limit: Int
    ): List<String> = try {
        val tokStr = reqToken.toString()
        fcitx.runIfReady {
            setAddonSubConfig(
                "wowtype",
                "associate_start",
                RawConfig(
                    arrayOf(
                        RawConfig("Token", tokStr),
                        RawConfig("Left", beforeStr),
                        RawConfig("Right", afterStr),
                        RawConfig("Limit", limit.toString())
                    )
                )
            )
        }
        val encTok = URLEncoder.encode(tokStr, "UTF-8")
        var result: List<String> = emptyList()
        var waitMs = ASSOC_POLL_INTERVAL_MS
        for (step in 0 until ASSOC_POLL_MAX_STEPS) {
            if (reqToken != requestToken || !canPredict()) break
            delay(waitMs)
            waitMs = when (step) {
                0 -> 18L
                1 -> 24L
                else -> 32L
            }
            if (reqToken != requestToken || !canPredict()) break
            val raw = fcitx.runOnReady {
                getAddonSubConfig("wowtype", "associate_poll?token=$encTok")
            }
            val items = raw.findByName("cfg")?.findByName("Items")?.value.orEmpty()
            when {
                items.startsWith("READY") -> {
                    val body = if (items.length > 5 && items[5] == '\n') items.substring(6) else ""
                    result = body
                        .lines()
                        .map { it.trim() }
                        .filter { it.isNotEmpty() }
                    break
                }
                items == "STALE" -> break
            }
        }
        result
    } catch (e: kotlinx.coroutines.CancellationException) {
        throw e
    } catch (_: Throwable) {
        emptyList()
    }

    fun release() {
        flushSessionDraftToHistory()
        contextSyncJob?.cancel()
        contextSyncJob = null
        cancelJobs()
        requestToken++
        isShowingPredictions = false
        lastContext = null
        sessionDraftText = ""
    }

    private data class LocalStageResult(
        val clipboard: List<String>,
        val history: List<String>,
        val colloquial: List<String>,
        val libime: List<String>
    )

    companion object {
        private const val CONTEXT_FETCH_CHARS = 160
        private const val AFTER_FETCH_CHARS = 24
        private const val MAX_PREDICTIONS = 24
        private const val POST_COMMIT_DELAY_MS = 120L
        private const val CURSOR_MOVE_DEBOUNCE_MS = 140L
        private const val CONTEXT_SYNC_DEBOUNCE_MS = 65L
        private const val ASSOC_POLL_INTERVAL_MS = 12L
        private const val ASSOC_POLL_MAX_STEPS = 25
        private const val CHAIN_PREDICT_DELAY_MS = 45L
        private const val CHAIN_SUPPRESS_MS = 150L
        private const val CLIPBOARD_WINDOW_MS = 10 * 60_000L
        private const val CLIPBOARD_LIMIT = 5
        private const val CLOUD_CACHE_SIZE = 32
    }
}
