/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

/**
 * 第一层：剪贴板与上下文结构化直推预测（纯本地，0 延迟）。
 * 仅在上下文出现明确提示词或冒号引出时，从近期非敏感剪贴板中抽取匹配片段。
 */
object EchoClipboardPredictor {

    private val OTP_CUE = Regex("""(验证码|取件码|提货码|校验码|动态码|码是|码[：:])""")
    private val OTP_IN_TEXT = Regex("""(?:验证码|校验码|动态码|取件码|提货码|code|OTP)[：:\s为是]*([A-Za-z0-9]{4,8})""", RegexOption.IGNORE_CASE)
    private val STANDALONE_OTP = Regex("""^\d{4,6}$""")

    private val PHONE_CUE = Regex("""(电话|手机|号码|联系|打给|号是)""")
    private val PHONE_PATTERN = Regex("""(?<!\d)(1[3-9]\d{9}|0\d{2,3}-?\d{7,8})(?!\d)""")

    private val URL_CUE = Regex("""(链接|网址|发你|看下|看这个)""")
    private val URL_PATTERN = Regex("""https?://[^\s\u4E00-\u9FFF]+""", RegexOption.IGNORE_CASE)

    private val EMAIL_CUE = Regex("""(邮箱|邮件|email|发到)""", RegexOption.IGNORE_CASE)
    private val EMAIL_PATTERN = Regex("""[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}""")

    private val TRACKING_CUE = Regex("""(单号|快递|订单|运单)""")
    private val TRACKING_CARRIER = Regex("""\b(?:SF|YT|JT|JD|ZTO|STO)\w{8,20}\b""", RegexOption.IGNORE_CASE)
    private val TRACKING_LABELED = Regex("""单号[：:\s]*([A-Za-z0-9-]{8,24})""")

    private val ADDRESS_CUE = Regex("""(地址|寄到|送到|位置|住在)""")
    private val ADDRESS_MARKER = Regex("""[省市区县路街号栋室楼]""")

    private val GENERAL_PASTE_CUE = Regex("""(如下[：:]|是[：:]|发你[：:]?|给你[：:]?|看下[：:]|看这个[：:])""")
    private val COLON_ENTITY_CUE = Regex("""(地址|电话|手机|邮箱|链接|单号|验证码|内容|账号)[：:]$""")

    fun predict(
        ctx: PredictionContextSnapshot,
        maxResults: Int = 2
    ): List<String> {
        if (maxResults <= 0 || ctx.clipboardSnippets.isEmpty() || ctx.rawBefore.isEmpty()) {
            return emptyList()
        }
        val tailCue = ctx.rawBefore.takeLast(12)
        val results = LinkedHashSet<String>()

        fun addCandidate(raw: String) {
            val value = raw.trim()
            if (value.isEmpty() || results.size >= maxResults) return
            if (EchoPredictionContextParser.hasSecretPattern(value)) return
            if (ctx.rawBefore.contains(value)) return
            if (ctx.afterPrefix.isNotEmpty() && ctx.afterPrefix.startsWith(value)) return
            results.add(value)
        }

        // 1. 验证码 / 取件码
        if (OTP_CUE.containsMatchIn(tailCue)) {
            for (snippet in ctx.clipboardSnippets) {
                val text = snippet.text.trim()
                val labeled = OTP_IN_TEXT.find(text)?.groupValues?.getOrNull(1)
                if (labeled != null) {
                    addCandidate(labeled)
                } else if (STANDALONE_OTP.matches(text)) {
                    addCandidate(text)
                }
                if (results.size >= maxResults) return results.toList()
            }
        }

        // 2. 手机号 / 固话
        if (PHONE_CUE.containsMatchIn(tailCue)) {
            for (snippet in ctx.clipboardSnippets) {
                PHONE_PATTERN.find(snippet.text)?.value?.let(::addCandidate)
                if (results.size >= maxResults) return results.toList()
            }
        }

        // 3. 链接 / 网址
        if (URL_CUE.containsMatchIn(tailCue)) {
            for (snippet in ctx.clipboardSnippets) {
                URL_PATTERN.find(snippet.text)?.value?.let(::addCandidate)
                if (results.size >= maxResults) return results.toList()
            }
        }

        // 4. 邮箱
        if (EMAIL_CUE.containsMatchIn(tailCue)) {
            for (snippet in ctx.clipboardSnippets) {
                EMAIL_PATTERN.find(snippet.text)?.value?.let(::addCandidate)
                if (results.size >= maxResults) return results.toList()
            }
        }

        // 5. 快递 / 订单号
        if (TRACKING_CUE.containsMatchIn(tailCue)) {
            for (snippet in ctx.clipboardSnippets) {
                val text = snippet.text
                val match = TRACKING_CARRIER.find(text)?.value
                    ?: TRACKING_LABELED.find(text)?.groupValues?.getOrNull(1)
                if (match != null) addCandidate(match)
                if (results.size >= maxResults) return results.toList()
            }
        }

        // 6. 收货 / 联系地址
        if (ADDRESS_CUE.containsMatchIn(tailCue)) {
            for (snippet in ctx.clipboardSnippets) {
                val singleLine = snippet.text.replace('\n', ' ').trim()
                if (singleLine.length in 6..60 &&
                    ADDRESS_MARKER.findAll(singleLine).count() >= 2
                ) {
                    addCandidate(singleLine)
                }
                if (results.size >= maxResults) return results.toList()
            }
        }

        // 7. 通用冒号 / 粘贴提示语
        if (results.isEmpty() &&
            (GENERAL_PASTE_CUE.containsMatchIn(tailCue) ||
                (ctx.trailingPunctuation == TrailingPunctuation.COLON_INTRO && COLON_ENTITY_CUE.containsMatchIn(tailCue)))
        ) {
            val latest = ctx.clipboardSnippets.firstOrNull()?.text?.trim().orEmpty()
            if (latest.length in 2..48 && !latest.contains('\n')) {
                addCandidate(latest)
            }
        }

        return results.toList()
    }
}
