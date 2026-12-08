/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */

package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.fcitx.fcitx5.android.core.data.DataManager
import timber.log.Timber
import java.io.File

/**
 * 端侧中文实时上下文预测器：
 * 复用随包内置的 libime 语言模型（zh_CN.lm + zh_CN.lm.predict），
 * 离线低延迟预测下一词，并支持会话内二元词组学习。
 */
object EchoLocalPredictor {

    private const val LM_RELATIVE_PATH = "usr/share/libime/zh_CN.lm"
    private const val DEFAULT_MAX_CONTEXT_CHARS = 12
    private const val DEFAULT_MAX_RESULTS = 12

    @JvmStatic
    private external fun nativePredict(
        lmPath: String,
        context: String,
        afterPunctuation: Boolean,
        maxResults: Int
    ): Array<String>

    @JvmStatic
    private external fun nativeLearn(
        lmPath: String,
        prevWord: String,
        nextWord: String
    )

    private fun resolveLmPath(): String? {
        val file = File(DataManager.dataDir, LM_RELATIVE_PATH)
        return if (file.isFile) file.absolutePath else null
    }

    /**
     * 从光标前文本提取末尾连续中文分句（最多 [maxChars] 个汉字）。
     * 遇到标点、空白、换行、英文或数字时截断。
     */
    fun extractTrailingChineseClause(
        beforeText: CharSequence?,
        maxChars: Int = DEFAULT_MAX_CONTEXT_CHARS
    ): String {
        if (beforeText.isNullOrEmpty() || maxChars <= 0) return ""
        var end = beforeText.length
        // 忽略末尾不可见控制字符（如零宽字符）
        while (end > 0 && beforeText[end - 1].code == 0x200B) {
            end--
        }
        var start = end
        while (start > 0 && (end - start) < maxChars) {
            if (!isCjkIdeograph(beforeText[start - 1])) {
                break
            }
            start--
        }
        return if (start < end) beforeText.subSequence(start, end).toString() else ""
    }

    /**
     * 从上屏前文分句与本次选中的预测词构造用于 HistoryBigram 学习的词对。
     */
    fun buildLearnPair(beforeClause: String, committedWord: String): Pair<String, String>? {
        val prev = beforeClause.trim()
        val next = committedWord.trim()
        if (prev.isEmpty() || next.isEmpty()) return null
        val prevTail = if (prev.length > 4) prev.substring(prev.length - 4) else prev
        return prevTail to next
    }

    private fun isCjkIdeograph(c: Char): Boolean {
        val code = c.code
        return (code in 0x4E00..0x9FFF) ||
            (code in 0x3400..0x4DBF) ||
            (code in 0xF900..0xFAFF)
    }

    suspend fun predict(
        context: String,
        afterPunctuation: Boolean = false,
        maxResults: Int = DEFAULT_MAX_RESULTS
    ): List<String> = withContext(Dispatchers.IO) {
        if (context.isEmpty() || maxResults <= 0) return@withContext emptyList()
        val lmPath = resolveLmPath() ?: return@withContext emptyList()
        try {
            nativePredict(lmPath, context, afterPunctuation, maxResults).asList()
        } catch (t: Throwable) {
            Timber.w(t, "EchoLocalPredictor.predict failed")
            emptyList()
        }
    }

    suspend fun learn(prevWord: String, nextWord: String) = withContext(Dispatchers.IO) {
        if (prevWord.isEmpty() || nextWord.isEmpty()) return@withContext
        val lmPath = resolveLmPath() ?: return@withContext
        try {
            nativeLearn(lmPath, prevWord, nextWord)
        } catch (t: Throwable) {
            Timber.w(t, "EchoLocalPredictor.learn failed")
        }
    }
}
