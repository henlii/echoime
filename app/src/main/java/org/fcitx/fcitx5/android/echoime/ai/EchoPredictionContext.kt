/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import android.text.InputType
import android.view.inputmethod.EditorInfo

/**
 * 光标紧邻前方的标点类型分类：
 * 用于区分句中停顿、冒号引出、句末新起句与引号内续写。
 */
enum class TrailingPunctuation {
    NONE,
    COMMA_PAUSE,
    COLON_INTRO,
    SENTENCE_END,
    OPEN_QUOTE
}

/**
 * 输入框粗粒度场景分类（仅基于 Android 标准 EditorInfo 标志，不依赖特定厂商包名）。
 */
enum class InputScene(val zhLabel: String) {
    CHAT("聊天"),
    SEARCH("搜索"),
    NOTE("笔记"),
    GENERAL("通用")
}

/**
 * 近期非敏感剪贴板文本摘要。
 */
data class ClipboardSnippet(
    val text: String,
    val timestampMs: Long
)

/**
 * 单次预测触发时的多信号上下文快照。
 */
data class PredictionContextSnapshot(
    val rawBefore: String,
    val trailingPunctuation: TrailingPunctuation,
    val trailingPunctChar: Char?,
    val currentClause: String,
    val previousClause: String,
    val afterPrefix: String,
    val appPackage: String,
    val scene: InputScene,
    val clipboardSnippets: List<ClipboardSnippet>
) {
    val canTrigger: Boolean
        get() = currentClause.isNotEmpty() ||
            (trailingPunctuation != TrailingPunctuation.NONE && previousClause.isNotEmpty())
}

/**
 * 输入框上下文解析器与隐私脱敏工具。
 */
object EchoPredictionContextParser {

    private const val MAX_RAW_BEFORE = 100
    private const val MAX_CURRENT_CLAUSE = 16
    private const val MAX_PREVIOUS_CLAUSE = 24
    private const val MAX_AFTER_PREFIX = 16

    private val SECRET_REGEX = Regex(
        """(sk-[A-Za-z0-9_-]{8,}|ghp_[A-Za-z0-9]{10,}|Bearer\s+\S+|-----BEGIN\s+[A-Z ]+-----)"""
    )
    private val EMAIL_REGEX = Regex("""[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}""")
    private val LONG_DIGITS_8_REGEX = Regex("""\d{8,}""")
    private val LONG_DIGITS_6_REGEX = Regex("""\d{6,}""")
    private val URL_PREFIX_REGEX = Regex("""https?://""", RegexOption.IGNORE_CASE)

    fun isCjkIdeograph(c: Char): Boolean {
        val code = c.code
        return (code in 0x4E00..0x9FFF) ||
            (code in 0x3400..0x4DBF) ||
            (code in 0xF900..0xFAFF)
    }

    fun containsCjk(text: CharSequence): Boolean {
        for (i in 0 until text.length) {
            if (isCjkIdeograph(text[i])) return true
        }
        return false
    }

    fun classifyPunctuation(c: Char): TrailingPunctuation = when (c) {
        '，', ',', '、', '；', ';' -> TrailingPunctuation.COMMA_PAUSE
        '：', ':' -> TrailingPunctuation.COLON_INTRO
        '。', '.', '！', '!', '？', '?', '…', '\n' -> TrailingPunctuation.SENTENCE_END
        '“', '「', '『', '（', '(', '《' -> TrailingPunctuation.OPEN_QUOTE
        else -> TrailingPunctuation.NONE
    }

    fun isZeroWidth(c: Char): Boolean {
        val code = c.code
        return code == 0x200B || code == 0xFEFF || code == 0x200C || code == 0x200D
    }

    fun classifyScene(imeOptions: Int, inputType: Int): InputScene {
        val action = imeOptions and EditorInfo.IME_MASK_ACTION
        return when {
            action == EditorInfo.IME_ACTION_SEND -> InputScene.CHAT
            action == EditorInfo.IME_ACTION_SEARCH -> InputScene.SEARCH
            (inputType and InputType.TYPE_TEXT_FLAG_MULTI_LINE) != 0 -> InputScene.NOTE
            else -> InputScene.GENERAL
        }
    }

    fun parse(
        beforeCursor: CharSequence?,
        afterCursor: CharSequence? = null,
        appPackage: String = "",
        scene: InputScene = InputScene.GENERAL,
        clipboardSnippets: List<ClipboardSnippet> = emptyList()
    ): PredictionContextSnapshot {
        val afterPrefix = extractAfterPrefix(afterCursor)
        if (beforeCursor.isNullOrEmpty()) {
            return PredictionContextSnapshot(
                rawBefore = "",
                trailingPunctuation = TrailingPunctuation.NONE,
                trailingPunctChar = null,
                currentClause = "",
                previousClause = "",
                afterPrefix = afterPrefix,
                appPackage = appPackage,
                scene = scene,
                clipboardSnippets = clipboardSnippets
            )
        }

        var end = beforeCursor.length
        while (end > 0 && isZeroWidth(beforeCursor[end - 1])) {
            end--
        }
        val rawStart = (end - MAX_RAW_BEFORE).coerceAtLeast(0)
        val rawBefore = beforeCursor.subSequence(rawStart, end).toString()
        if (rawBefore.isEmpty()) {
            return PredictionContextSnapshot(
                rawBefore = "",
                trailingPunctuation = TrailingPunctuation.NONE,
                trailingPunctChar = null,
                currentClause = "",
                previousClause = "",
                afterPrefix = afterPrefix,
                appPackage = appPackage,
                scene = scene,
                clipboardSnippets = clipboardSnippets
            )
        }

        // 若标点后紧跟至多 2 个空格，仍视为标点后触发
        var inspectIdx = rawBefore.length - 1
        var skippedSpaces = 0
        while (inspectIdx > 0 && rawBefore[inspectIdx] == ' ' && skippedSpaces < 2) {
            inspectIdx--
            skippedSpaces++
        }
        val lastChar = rawBefore[inspectIdx]
        val punctType = classifyPunctuation(lastChar)

        if (punctType != TrailingPunctuation.NONE) {
            val prevClause = extractClauseBeforeIndex(rawBefore, inspectIdx, MAX_PREVIOUS_CLAUSE)
            return PredictionContextSnapshot(
                rawBefore = rawBefore,
                trailingPunctuation = punctType,
                trailingPunctChar = lastChar,
                currentClause = "",
                previousClause = prevClause,
                afterPrefix = afterPrefix,
                appPackage = appPackage,
                scene = scene,
                clipboardSnippets = clipboardSnippets
            )
        }

        // 末尾不是标点：允许纯汉字结尾，或中英混排/中文后接短数字结尾（如「用Docker」「买了3」「看PR」）；
        // 纯英文、网址、邮箱、长串验证码数字或普通空格结尾不触发联想。
        val tailChar = rawBefore.last()
        val isMixedAsciiTail = (tailChar in 'a'..'z' || tailChar in 'A'..'Z' || tailChar in '0'..'9')
        if (!isCjkIdeograph(tailChar) && !isMixedAsciiTail) {
            return PredictionContextSnapshot(
                rawBefore = rawBefore,
                trailingPunctuation = TrailingPunctuation.NONE,
                trailingPunctChar = null,
                currentClause = "",
                previousClause = "",
                afterPrefix = afterPrefix,
                appPackage = appPackage,
                scene = scene,
                clipboardSnippets = clipboardSnippets
            )
        }

        var clauseStart = rawBefore.length
        var hasCjk = false
        var trailingDigits = 0
        var countingTrailingDigits = tailChar in '0'..'9'
        var spacesSeen = 0
        while (clauseStart > 0 && (rawBefore.length - clauseStart) < MAX_CURRENT_CLAUSE) {
            val ch = rawBefore[clauseStart - 1]
            val ok = isCjkIdeograph(ch) ||
                (isMixedAsciiTail && (ch in 'a'..'z' || ch in 'A'..'Z' || ch in '0'..'9' || (ch == ' ' && spacesSeen == 0)))
            if (!ok) break
            if (ch == ' ') {
                spacesSeen++
            }
            if (isCjkIdeograph(ch)) {
                hasCjk = true
                countingTrailingDigits = false
            } else if (countingTrailingDigits && ch in '0'..'9') {
                trailingDigits++
            } else {
                countingTrailingDigits = false
            }
            clauseStart--
        }
        val currentClause = rawBefore.substring(clauseStart).trimStart()
        // 非汉字结尾必须当前分句内含汉字且末尾非 6 位以上数字（避免验证码/手机号误触发）
        if (!isCjkIdeograph(tailChar) && (!hasCjk || trailingDigits >= 6 || currentClause.isEmpty())) {
            return PredictionContextSnapshot(
                rawBefore = rawBefore,
                trailingPunctuation = TrailingPunctuation.NONE,
                trailingPunctChar = null,
                currentClause = "",
                previousClause = "",
                afterPrefix = afterPrefix,
                appPackage = appPackage,
                scene = scene,
                clipboardSnippets = clipboardSnippets
            )
        }

        // 若当前分句之前还有标点，再提取上一分句供双分句上下文参考
        var prevClause = ""
        if (clauseStart > 0) {
            var pIdx = clauseStart - 1
            while (pIdx >= 0 && rawBefore[pIdx] == ' ') pIdx--
            if (pIdx >= 0 && classifyPunctuation(rawBefore[pIdx]) != TrailingPunctuation.NONE) {
                prevClause = extractClauseBeforeIndex(rawBefore, pIdx, MAX_PREVIOUS_CLAUSE)
            }
        }

        return PredictionContextSnapshot(
            rawBefore = rawBefore,
            trailingPunctuation = TrailingPunctuation.NONE,
            trailingPunctChar = null,
            currentClause = currentClause,
            previousClause = prevClause,
            afterPrefix = afterPrefix,
            appPackage = appPackage,
            scene = scene,
            clipboardSnippets = clipboardSnippets
        )
    }

    private fun extractClauseBeforeIndex(text: String, punctIndex: Int, maxChars: Int): String {
        var end = punctIndex
        while (end > 0 && (text[end - 1] == ' ' || isZeroWidth(text[end - 1]))) {
            end--
        }
        if (end <= 0) return ""
        var start = end
        while (start > 0 && (end - start) < maxChars) {
            val c = text[start - 1]
            if (classifyPunctuation(c) != TrailingPunctuation.NONE || c == '\r' || c == '\t') {
                break
            }
            start--
        }
        val candidate = text.substring(start, end).trim()
        return if (containsCjk(candidate)) candidate else ""
    }

    private fun extractAfterPrefix(afterCursor: CharSequence?): String {
        if (afterCursor.isNullOrEmpty()) return ""
        val sb = StringBuilder()
        for (i in 0 until afterCursor.length) {
            val c = afterCursor[i]
            if (isZeroWidth(c)) continue
            if (c == '\n' || c == '\r') break
            sb.append(c)
            if (sb.length >= MAX_AFTER_PREFIX) break
        }
        return sb.toString().trim()
    }

    /**
     * 判断文本是否包含敏感信息（不写入本地个人历史库）。
     */
    fun isSensitiveForHistory(text: String): Boolean {
        val t = text.trim()
        if (t.isEmpty()) return true
        if (URL_PREFIX_REGEX.containsMatchIn(t)) return true
        if (EMAIL_REGEX.containsMatchIn(t)) return true
        if (LONG_DIGITS_8_REGEX.containsMatchIn(t)) return true
        if (SECRET_REGEX.containsMatchIn(t)) return true
        return false
    }

    /**
     * 判断文本是否含密钥或凭据特征（禁止送入云端预测）。
     */
    fun hasSecretPattern(text: String): Boolean {
        return SECRET_REGEX.containsMatchIn(text)
    }

    /**
     * 发送到云端大模型前对上文和剪贴板进行敏感字段脱敏。
     */
    fun maskSensitiveForCloud(text: String): String {
        if (text.isEmpty()) return ""
        var masked = SECRET_REGEX.replace(text, "[已脱敏]")
        masked = EMAIL_REGEX.replace(masked, "[邮箱]")
        masked = LONG_DIGITS_6_REGEX.replace(masked, "[数字]")
        return masked
    }
}
