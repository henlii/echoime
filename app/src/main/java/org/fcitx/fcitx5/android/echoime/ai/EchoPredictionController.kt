/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */

package org.fcitx.fcitx5.android.echoime.ai

import android.view.inputmethod.EditorInfo
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.fcitx.fcitx5.android.core.CapabilityFlag
import org.fcitx.fcitx5.android.core.CapabilityFlags
import org.fcitx.fcitx5.android.core.FcitxEvent
import org.fcitx.fcitx5.android.core.InputMethodEntry
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.input.bar.KawaiiBarComponent
import org.fcitx.fcitx5.android.input.broadcast.InputBroadcastReceiver
import org.fcitx.fcitx5.android.input.candidates.horizontal.HorizontalCandidateComponent
import org.fcitx.fcitx5.android.input.dependency.inputMethodService
import org.fcitx.fcitx5.android.input.keyboard.KeyboardWindow
import org.fcitx.fcitx5.android.input.wm.InputWindow
import org.mechdancer.dependency.Dependent
import org.mechdancer.dependency.UniqueComponent
import org.mechdancer.dependency.manager.ManagedHandler
import org.mechdancer.dependency.manager.managedHandler
import org.mechdancer.dependency.manager.must
import timber.log.Timber

/**
 * 端侧中文实时上下文预测控制器：
 * - 在输入上屏后（候选与 preedit 归空）和光标移动后（onSelectionUpdate，180ms 防抖）触发预测；
 * - 遇到密码框、非中文输入法、选区非空或已有 Rime 候选时自动让位；
 * - 选中预测词后立即上屏、写入会话内二元学习，并链式预测下一词。
 */
class EchoPredictionController :
    UniqueComponent<EchoPredictionController>(),
    Dependent,
    ManagedHandler by managedHandler(),
    InputBroadcastReceiver {

    private val service by manager.inputMethodService()
    private val horizontalCandidate: HorizontalCandidateComponent by manager.must()
    private val kawaiiBar: KawaiiBarComponent by manager.must()

    private val localPredictionEnabled by AppPrefs.getInstance().keyboard.localPrediction

    private var predictJob: Job? = null
    private var preeditEmpty: Boolean = true
    private var rimeCandidatesEmpty: Boolean = true
    private var isPasswordOrSensitive: Boolean = false
    private var isChineseIme: Boolean = true
    private var isShowingPredictions: Boolean = false
    private var lastContextClause: String = ""
    private var lastPredictionCommitTimeMs: Long = 0L

    override fun onStartInput(info: EditorInfo, capFlags: CapabilityFlags) {
        isPasswordOrSensitive = capFlags.has(CapabilityFlag.Password) ||
            capFlags.has(CapabilityFlag.Sensitive) ||
            capFlags.has(CapabilityFlag.Number) ||
            capFlags.has(CapabilityFlag.Dialable) ||
            capFlags.has(CapabilityFlag.Email) ||
            capFlags.has(CapabilityFlag.Url)
        clearPredictions()
    }

    override fun onImeUpdate(ime: InputMethodEntry) {
        isChineseIme = ime.uniqueName.contains("rime", ignoreCase = true) ||
            ime.uniqueName.contains("pinyin", ignoreCase = true) ||
            ime.languageCode.startsWith("zh", ignoreCase = true)
        if (!isChineseIme) {
            clearPredictions()
        }
    }

    override fun onPreeditEmptyStateUpdate(empty: Boolean) {
        val wasComposing = !preeditEmpty
        preeditEmpty = empty
        if (!empty) {
            clearPredictions()
        } else if (wasComposing && canPredict()) {
            schedulePredict(POST_COMMIT_DELAY_MS)
        }
    }

    override fun onWindowAttached(window: InputWindow) {
        if (window !is KeyboardWindow) {
            clearPredictions()
        }
    }

    override fun onCandidateUpdate(data: FcitxEvent.CandidateListEvent.Data) {
        rimeCandidatesEmpty = data.candidates.isEmpty()
        if (!rimeCandidatesEmpty) {
            // 真正的 Rime/Fcitx 候选到来，立刻让位且不回退 Idle 避免闪烁
            predictJob?.cancel()
            predictJob = null
            if (isShowingPredictions) {
                isShowingPredictions = false
                lastContextClause = ""
                kawaiiBar.setLocalPredictionActive(false, null, restoreToIdle = false)
            }
            return
        }
        // 候选归空且无 preedit（通常是刚选词上屏），短延迟触发预测
        if (preeditEmpty && canPredict()) {
            schedulePredict(POST_COMMIT_DELAY_MS)
        }
    }

    override fun onSelectionUpdate(start: Int, end: Int) {
        if (start != end) {
            // 正在框选文本，不弹出预测
            clearPredictions()
            return
        }
        if (!canPredict()) {
            clearPredictions()
            return
        }
        // 刚点完预测词上屏触发的 onSelectionUpdate 交给链式预测处理，避免重复抖动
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

    private fun schedulePredict(delayMs: Long) {
        predictJob?.cancel()
        predictJob = service.lifecycleScope.launch {
            delay(delayMs)
            if (!canPredict()) {
                clearPredictions()
                return@launch
            }
            val ic = service.currentInputConnection
            if (ic == null) {
                clearPredictions()
                return@launch
            }
            val before = runCatching { ic.getTextBeforeCursor(CONTEXT_FETCH_CHARS, 0) }.getOrNull()
            val clause = EchoLocalPredictor.extractTrailingChineseClause(before, MAX_CLAUSE_CHARS)
            if (clause.isEmpty()) {
                clearPredictions()
                return@launch
            }
            val words = EchoLocalPredictor.predict(clause, MAX_PREDICTIONS)
            if (!canPredict()) {
                clearPredictions()
                return@launch
            }
            if (words.isEmpty()) {
                clearPredictions()
                return@launch
            }
            lastContextClause = clause
            isShowingPredictions = true
            Timber.i("EchoLocalPredictor predicted %d words (ctxLen=%d)", words.size, clause.length)
            horizontalCandidate.showLocalPredictions(words) { selectedWord ->
                onPredictionSelected(selectedWord)
            }
            kawaiiBar.setLocalPredictionActive(
                active = true,
                onDismiss = { dismissPredictions() }
            )
        }
    }

    private fun onPredictionSelected(word: String) {
        val prevClause = lastContextClause
        lastPredictionCommitTimeMs = System.currentTimeMillis()
        service.commitText(word)
        EchoLocalPredictor.buildLearnPair(prevClause, word)?.let { (prev, next) ->
            service.lifecycleScope.launch {
                EchoLocalPredictor.learn(prev, next)
            }
        }
        // 链式预测下一词
        if (canPredict()) {
            schedulePredict(CHAIN_PREDICT_DELAY_MS)
        } else {
            clearPredictions()
        }
    }

    fun dismissPredictions() {
        clearPredictions()
    }

    private fun clearPredictions() {
        predictJob?.cancel()
        predictJob = null
        if (!isShowingPredictions) return
        isShowingPredictions = false
        lastContextClause = ""
        horizontalCandidate.clearLocalPredictions()
        kawaiiBar.setLocalPredictionActive(false, null)
    }

    fun release() {
        predictJob?.cancel()
        predictJob = null
        isShowingPredictions = false
        lastContextClause = ""
    }

    companion object {
        private const val CONTEXT_FETCH_CHARS = 32
        private const val MAX_CLAUSE_CHARS = 12
        private const val MAX_PREDICTIONS = 12
        private const val POST_COMMIT_DELAY_MS = 50L
        private const val CURSOR_MOVE_DEBOUNCE_MS = 180L
        private const val CHAIN_PREDICT_DELAY_MS = 40L
        private const val CHAIN_SUPPRESS_MS = 150L
    }
}
