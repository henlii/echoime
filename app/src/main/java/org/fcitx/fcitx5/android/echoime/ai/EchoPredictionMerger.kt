/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

/**
 * 四层预测候选融合与去重器：
 * - 第一阶段（纯本地 0～15ms）：剪贴板直推 > 个人历史短句 > 口语短句库 > libime 多步短语
 * - 第二阶段（云端异步补位）：剪贴板置顶 > 云端语境短句 > 个人历史 > 口语短句库 > libime
 */
object EchoPredictionMerger {

    fun mergeLocal(
        clipboard: List<String>,
        history: List<String>,
        colloquial: List<String>,
        libime: List<String>,
        afterPrefix: String = "",
        previousClause: String = "",
        currentClause: String = "",
        rawBefore: String = "",
        maxResults: Int = 10,
        preferNeuralOverColloquial: Boolean = false
    ): List<String> {
        val out = LinkedHashSet<String>()
        if (preferNeuralOverColloquial) {
            addSlice(out, clipboard, limit = 1, maxLen = 60, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
            addSlice(out, history, limit = 2, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
            addSlice(out, libime, limit = maxResults, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
            addSlice(out, colloquial, limit = 2, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        } else {
            addSlice(out, clipboard, limit = 2, maxLen = 60, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
            addSlice(out, history, limit = 4, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
            addSlice(out, colloquial, limit = 2, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
            addSlice(out, libime, limit = maxResults, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        }
        return out.toList()
    }

    fun mergeWithCloud(
        clipboard: List<String>,
        cloud: List<String>,
        history: List<String>,
        colloquial: List<String>,
        libime: List<String>,
        afterPrefix: String = "",
        previousClause: String = "",
        currentClause: String = "",
        rawBefore: String = "",
        maxResults: Int = 10
    ): List<String> {
        val out = LinkedHashSet<String>()
        addSlice(out, clipboard, limit = 1, maxLen = 60, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        addSlice(out, cloud, limit = 4, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        addSlice(out, history, limit = 3, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        addSlice(out, colloquial, limit = 2, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        addSlice(out, libime, limit = maxResults, maxLen = 24, afterPrefix = afterPrefix, previousClause = previousClause, currentClause = currentClause, rawBefore = rawBefore, totalCap = maxResults)
        return out.toList()
    }

    private val STRIP_PUNCT_REGEX = Regex("""[\s，,。\.！!？?；;：:、…~～"'“”‘’「」()（）]+""")

    private fun normalizeForDedup(text: String): String =
        STRIP_PUNCT_REGEX.replace(text.trim(), "")

    internal fun isRepetitiveWithContext(
        item: String,
        previousClause: String,
        currentClause: String,
        rawBefore: String
    ): Boolean {
        val normItem = normalizeForDedup(item)
        if (normItem.isEmpty()) return true
        val normPrev = normalizeForDedup(previousClause)
        val normCur = normalizeForDedup(currentClause)
        val normBefore = normalizeForDedup(rawBefore)

        if (normPrev.isNotEmpty()) {
            if (normItem == normPrev) return true
            if (normPrev.length >= 2 && (normItem.startsWith(normPrev) || normPrev.endsWith(normItem) && normItem.length >= 2)) {
                return true
            }
        }
        if (normCur.isNotEmpty() && normItem == normCur) return true
        if (normBefore.isNotEmpty() && normItem.length >= 2 && normBefore.endsWith(normItem)) return true
        return false
    }

    private fun addSlice(
        out: LinkedHashSet<String>,
        source: List<String>,
        limit: Int,
        maxLen: Int,
        afterPrefix: String,
        previousClause: String,
        currentClause: String,
        rawBefore: String,
        totalCap: Int
    ) {
        var added = 0
        for (raw in source) {
            if (added >= limit || out.size >= totalCap) return
            val item = raw.trim()
            if (item.isEmpty() || item.length > maxLen) continue
            if (afterPrefix.isNotEmpty() && afterPrefix.startsWith(item)) continue
            if (isRepetitiveWithContext(item, previousClause, currentClause, rawBefore)) continue
            if (out.add(item)) {
                added++
            }
        }
    }
}
