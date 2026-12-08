/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import java.util.UUID

enum class EchoAiActionMode {
    TRANSFORM,
    SMART_REPLY,
    GENERATE
}

/**
 * 键盘内嵌 AI 助手快捷动作规格（内置 + 用户自定义）。
 */
@Serializable
data class EchoAiActionSpec(
    val id: String,
    val label: String,
    val mode: EchoAiActionMode,
    val systemPrompt: String,
    val builtIn: Boolean = false,
    val preferClipboard: Boolean = false
)

enum class EchoStyleBucket(val label: String) {
    AUTO("自动"),
    WORK("工作"),
    CASUAL("熟人")
}

data class ResolvedStyleContext(
    val bucket: EchoStyleBucket,
    val instruction: String,
    val sourceTag: String,
    val matchedPersonalStyle: Boolean
)

data class SmartReplyOption(
    val tag: String,
    val text: String
)

/**
 * 内置 4 大类 AI 助手动作目录、按 App 用户说话习惯提示词构建器与 3 条帮回解析器。
 */
object EchoAiActionCatalog {

    const val ID_SMART_REPLY = "builtin_smart_reply"

    val BUILTIN_ACTIONS: List<EchoAiActionSpec> = listOf(
        EchoAiActionSpec(
            id = "builtin_translate_en",
            label = "翻译中英",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "你是中英互译助手。自动识别输入语言：中文译为地道自然的英文，英文译为通顺自然的中文；保留专有名词与代码标识，只输出译文，不要解释。",
            builtIn = true
        ),
        EchoAiActionSpec(
            id = "builtin_polish",
            label = "纠错顺句",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "你是中文润色助手。修正错别字、理顺语病、去除多余口癖并补全恰当标点，严格保持原意，只输出改写后的正文，不要解释。",
            builtIn = true
        ),
        EchoAiActionSpec(
            id = ID_SMART_REPLY,
            label = "AI 帮回",
            mode = EchoAiActionMode.SMART_REPLY,
            systemPrompt = "你是手机输入法的智能帮回助手。根据对方发来的消息，给出 3 条可直接发送的简短中文回复，严格按以下 3 行格式输出，每行一条，不要引号、不要多余解释：\n[习惯] 模仿用户在此应用里的真实说话习惯生成的回复\n[正式] 礼貌得体、适合工作或正式场合的回复\n[轻松] 轻松友好、自然亲和的口语回复",
            builtIn = true,
            preferClipboard = true
        ),
        EchoAiActionSpec(
            id = "builtin_summarize",
            label = "提炼要点",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "你是信息提炼助手。从长消息、通知或报错内容中提炼 2 至 4 条核心要点与结论，简明直接，每条一行，不要客套话。",
            builtIn = true,
            preferClipboard = true
        ),
        EchoAiActionSpec(
            id = "builtin_formal",
            label = "更正式",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "将用户的文字改写为专业、礼貌、清晰得体的工作群或邮件书面表达，保持原意不变，只输出改写后的正文，不要解释。",
            builtIn = true
        ),
        EchoAiActionSpec(
            id = "builtin_polite",
            label = "更委婉",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "将用户的文字改写为温和、体面、高情商的表达，避免生硬冲撞，保持原意不变，只输出改写后的正文，不要解释。",
            builtIn = true
        ),
        EchoAiActionSpec(
            id = "builtin_bullets",
            label = "整理成条",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "将用户的口语或杂乱内容整理为结构清晰的 1. 2. 3. 条目清单，保留全部关键信息，只输出整理结果，不要解释。",
            builtIn = true
        ),
        EchoAiActionSpec(
            id = "builtin_translate_ja",
            label = "译日文",
            mode = EchoAiActionMode.TRANSFORM,
            systemPrompt = "你是中日互译助手。中文译为自然地道的日文，日文译为通顺中文，只输出译文，不要罗马音也不要解释。",
            builtIn = true
        ),
        EchoAiActionSpec(
            id = "builtin_direct_ask",
            label = "指令直出",
            mode = EchoAiActionMode.GENERATE,
            systemPrompt = "直接按用户的要求或问题生成可直接发送的成品文本。力求简洁实用，不要开场白、不要客套话、不要额外解释。",
            builtIn = true
        )
    )

    private val TONE_PARTICLES = setOf('哈', '呀', '吧', '呢', '哦', '啦', '嘛', '啊', '哇', '呐')
    private val WORK_CUES = listOf(
        "您好", "您", "麻烦", "辛苦", "收到", "确认", "核对", "方案", "会议", "纪要",
        "进度", "汇报", "文档", "邮件", "需求", "上线", "排期", "同事", "领导", "客户",
        "合同", "发票", "报销", "请示", "审批", "同步", "沟通", "反馈", "评审", "谢谢",
        "感谢", "打扰", "稍后", "方便的话", "尽快", "附件", "项目", "请", "关于"
    )
    private val CASUAL_CUES = listOf(
        "哈哈", "笑死", "卧槽", "牛逼", "牛啊", "绝了", "吃啥", "吃饭", "火锅", "奶茶",
        "回家", "睡了", "起床", "出来玩", "走起", "行吧", "好嘞", "没毛病", "懒得", "困死",
        "太难了", "无语", "咋样", "干嘛", "在哪", "等我", "马上到", "咱", "哥们", "姐妹",
        "hhh", "233", "666"
    )
    private val TAG_HABIT_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*)?(?:[\[【]?\s*(?:你的习惯|习惯|本人习惯)\s*[\]】]?[:：]?\s*)""")
    private val TAG_FORMAL_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*)?(?:[\[【]?\s*(?:礼貌正式|正式|礼貌)\s*[\]】]?[:：]?\s*)""")
    private val TAG_CASUAL_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*)?(?:[\[【]?\s*(?:轻松口语|轻松|口语)\s*[\]】]?[:：]?\s*)""")
    private val TAG_WORK_PROFILE_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*)?(?:[\[【]?\s*(?:工作|工作口吻|正式)\s*[\]】]?[:：]?\s*)""")
    private val TAG_CASUAL_PROFILE_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*)?(?:[\[【]?\s*(?:熟人|日常|熟人口吻|日常口吻)\s*[\]】]?[:：]?\s*)""")
    private val LEADING_INDEX_REGEX = Regex("""^\s*(?:\d+[.、)）]\s*|[-*•·]\s*)+""")

    fun scoreTone(text: String): Pair<Int, Int> {
        val lower = text.trim().lowercase()
        if (lower.isEmpty()) return 0 to 0
        var workScore = 0
        var casualScore = 0
        for (cue in WORK_CUES) {
            if (lower.contains(cue)) workScore += if (cue == "您" || cue == "您好") 2 else 1
        }
        for (cue in CASUAL_CUES) {
            if (lower.contains(cue)) casualScore += 2
        }
        val particleCount = lower.count { it in TONE_PARTICLES }
        if (particleCount > 0) casualScore += minOf(particleCount, 2)
        return workScore to casualScore
    }

    fun classifyTextTone(text: String): EchoStyleBucket {
        val (workScore, casualScore) = scoreTone(text)
        if (workScore > casualScore) return EchoStyleBucket.WORK
        if (casualScore > workScore) return EchoStyleBucket.CASUAL
        val trimmed = text.trim()
        val hasFormalPunct = trimmed.contains('：') || trimmed.contains('；') || trimmed.contains('。')
        return if (trimmed.length >= 28 && hasFormalPunct && trimmed.none { it in TONE_PARTICLES }) {
            EchoStyleBucket.WORK
        } else {
            EchoStyleBucket.CASUAL
        }
    }

    /**
     * 综合判定当前帮回使用的语气桶（只返回 WORK 或 CASUAL）：
     * 1. 手动指定工作/熟人直接生效；
     * 2. 对方消息本身有明确语气特征时按对方消息判定（解决微信内领导与朋友混聊串味）；
     * 3. 对方消息中性时参考用户在当前 App 的历史短句占比（>= 60% 即采用该先验）；
     * 4. 最后按输入框类型（多行笔记/邮件偏工作，其余偏熟人）决定。
     */
    fun resolveEffectiveStyleBucket(
        requested: EchoStyleBucket,
        incomingMessage: String,
        appPhrases: List<String>,
        inputScene: InputScene = InputScene.GENERAL
    ): EchoStyleBucket {
        if (requested != EchoStyleBucket.AUTO) return requested
        val (workScore, casualScore) = scoreTone(incomingMessage)
        if (workScore != casualScore) {
            return if (workScore > casualScore) EchoStyleBucket.WORK else EchoStyleBucket.CASUAL
        }
        if (appPhrases.size >= 4) {
            var workCnt = 0
            for (p in appPhrases) {
                if (classifyTextTone(p) == EchoStyleBucket.WORK) workCnt++
            }
            if (workCnt * 10 >= appPhrases.size * 6) return EchoStyleBucket.WORK
            if ((appPhrases.size - workCnt) * 10 >= appPhrases.size * 6) return EchoStyleBucket.CASUAL
        }
        return if (inputScene == InputScene.NOTE) EchoStyleBucket.WORK else EchoStyleBucket.CASUAL
    }

    /**
     * 构建「AI 帮回」的个人风格上下文：
     * - 若用户已配置对应场景的个人风格画像，优先使用该画像（不上传原始历史句子）；
     * - 否则按判定出的语气桶（工作/熟人）从本应用及全局历史中抽取同桶样本。
     */
    fun buildUserStyleContext(
        requestedBucket: EchoStyleBucket,
        incomingMessage: String,
        appPackage: String,
        inputScene: InputScene,
        samples: UserStyleSamples,
        savedWorkProfile: String,
        savedCasualProfile: String
    ): ResolvedStyleContext {
        val bucket = resolveEffectiveStyleBucket(
            requested = requestedBucket,
            incomingMessage = incomingMessage,
            appPhrases = samples.appPhrases,
            inputScene = inputScene
        )
        val savedProfile = when (bucket) {
            EchoStyleBucket.WORK -> savedWorkProfile.trim()
            else -> savedCasualProfile.trim()
        }
        if (savedProfile.isNotEmpty()) {
            val sceneDesc = if (bucket == EchoStyleBucket.WORK) "工作/正式" else "熟人/日常"
            val tag = if (bucket == EchoStyleBucket.WORK) "已用工作画像" else "已用熟人画像"
            val instruction = "\n补充要求（当前场景：$sceneDesc，用户个人风格画像：$savedProfile）：\n第一条 [习惯] 请严格贴合上述个人风格画像生成自然回复。"
            return ResolvedStyleContext(
                bucket = bucket,
                instruction = instruction,
                sourceTag = tag,
                matchedPersonalStyle = true
            )
        }

        val appMatched = samples.appPhrases.filter { classifyTextTone(it) == bucket }.take(10)
        val merged = LinkedHashSet<String>()
        appMatched.forEach { merged.add(it) }
        if (merged.size < 10) {
            for (g in samples.globalPhrases) {
                if (merged.size >= 10) break
                if (classifyTextTone(g) == bucket) merged.add(g)
            }
        }
        val list = merged.toList()
        if (list.size < 2) {
            val fallbackTone = if (bucket == EchoStyleBucket.WORK) {
                "简洁干脆、礼貌清晰的工作口吻"
            } else {
                "简洁自然、像本人随手回复的日常口吻"
            }
            return ResolvedStyleContext(
                bucket = bucket,
                instruction = "\n补充要求：当前暂无足够历史样本，第一条 [习惯] 请直接生成$fallbackTone。",
                sourceTag = "自动·${bucket.label}",
                matchedPersonalStyle = false
            )
        }

        val avgLen = list.map { it.length }.average()
        val lengthStyle = when {
            avgLen <= 5.5 -> "偏好极简短句、直奔主题"
            avgLen <= 10.5 -> "偏好简洁完整的日常短句"
            else -> "偏好表达较完整的句子"
        }
        val particleRatio = list.count { s -> s.any { it in TONE_PARTICLES } }.toDouble() / list.size
        val toneStyle = if (particleRatio >= 0.35) "常带轻松语气词" else "语气克制干脆"
        val matchedFromApp = appMatched.isNotEmpty() && appPackage.isNotBlank()
        val scopeLabel = if (matchedFromApp) {
            "用户在此应用的${bucket.label}表达习惯"
        } else {
            "用户日常${bucket.label}表达习惯"
        }
        val examples = list.joinToString(" / ") { "「$it」" }
        val instruction = "\n补充要求（$scopeLabel：$lengthStyle，$toneStyle）：\n参考样本：$examples\n第一条 [习惯] 请贴合上述字数节奏、用词与口吻来回复对方，切勿生硬照抄样本原句。"
        val sourceTag = if (matchedFromApp) "本应用·${bucket.label}习惯" else "${bucket.label}习惯"
        return ResolvedStyleContext(
            bucket = bucket,
            instruction = instruction,
            sourceTag = sourceTag,
            matchedPersonalStyle = true
        )
    }

    /**
     * 为设置页「从本地历史一键总结个人风格画像」构造请求提示词。
     */
    fun buildStyleProfileSummaryPrompt(allSamples: List<String>): Pair<String, String> {
        val workCandidates = allSamples.filter { classifyTextTone(it) == EchoStyleBucket.WORK }.take(25)
        val casualCandidates = allSamples.filter { classifyTextTone(it) == EchoStyleBucket.CASUAL }.take(25)
        val systemPrompt = "你是个人打字风格提炼助手。根据用户的历史常用短句，分别用不超过 45 个字总结用户的「工作/正式口吻」和「熟人/日常口吻」（涵盖句长习惯、常用词、语气特征），严格按以下两行输出，不要多余解释：\n[工作] 一句话总结\n[熟人] 一句话总结"
        val userContent = buildString {
            if (workCandidates.isNotEmpty()) {
                append("工作/正式倾向样本：").append(workCandidates.joinToString(" / ")).append('\n')
            }
            if (casualCandidates.isNotEmpty()) {
                append("日常/熟人倾向样本：").append(casualCandidates.joinToString(" / "))
            }
            if (workCandidates.isEmpty() && casualCandidates.isEmpty()) {
                append("全部样本：").append(allSamples.take(30).joinToString(" / "))
            }
        }
        return systemPrompt to userContent
    }

    fun parseSummarizedStyleProfiles(raw: String): Pair<String, String> {
        if (raw.isBlank()) return "" to ""
        var work = ""
        var casual = ""
        val fallback = mutableListOf<String>()
        for (rawLine in raw.lineSequence()) {
            val trimmed = rawLine.trim()
            if (trimmed.isEmpty()) continue
            when {
                TAG_WORK_PROFILE_REGEX.containsMatchIn(trimmed) &&
                    (trimmed.contains("工作") || trimmed.contains("正式")) -> {
                    work = TAG_WORK_PROFILE_REGEX.replaceFirst(trimmed, "").trim().trim('"', '“', '”', ' ')
                }
                TAG_CASUAL_PROFILE_REGEX.containsMatchIn(trimmed) &&
                    (trimmed.contains("熟人") || trimmed.contains("日常")) -> {
                    casual = TAG_CASUAL_PROFILE_REGEX.replaceFirst(trimmed, "").trim().trim('"', '“', '”', ' ')
                }
                else -> {
                    val clean = LEADING_INDEX_REGEX.replaceFirst(trimmed, "").trim().trim('"', '“', '”', ' ')
                    if (clean.isNotEmpty()) fallback.add(clean)
                }
            }
        }
        if (work.isEmpty() && fallback.isNotEmpty()) work = fallback[0]
        if (casual.isEmpty() && fallback.size >= 2) casual = fallback[1]
        return work to casual
    }

    /**
     * 基于当前 App 的本地历史短句样本，生成注入「AI 帮回」的系统提示片段。
     * 返回 Pair(提示片段, 是否命中历史样本)。
     */
    fun buildUserStyleInstruction(
        appPackage: String,
        samples: UserStyleSamples
    ): Pair<String, Boolean> {
        val merged = LinkedHashSet<String>()
        samples.appPhrases.take(12).forEach { merged.add(it) }
        if (merged.size < 12) {
            for (g in samples.globalPhrases) {
                if (merged.size >= 12) break
                merged.add(g)
            }
        }
        val list = merged.toList()
        if (list.size < 2) {
            val fallback = "\n补充要求：当前应用暂无足够历史输入样本，第一条 [习惯] 请直接生成简洁、自然、像本人随手回复的日常口吻。"
            return fallback to false
        }

        val avgLen = list.map { it.length }.average()
        val lengthStyle = when {
            avgLen <= 5.5 -> "偏好极简短句、直奔主题"
            avgLen <= 10.5 -> "偏好简洁完整的日常短句"
            else -> "偏好表达较完整的句子"
        }
        val particleRatio = list.count { s -> s.any { it in TONE_PARTICLES } }.toDouble() / list.size
        val toneStyle = if (particleRatio >= 0.35) "常带轻松语气词" else "语气克制干脆"
        val scopeLabel = if (samples.appPhrases.isNotEmpty() && appPackage.isNotBlank()) {
            "用户在此应用里的常见表达习惯"
        } else {
            "用户日常高频表达习惯"
        }
        val examples = list.joinToString(" / ") { "「$it」" }
        val instruction = "\n补充要求（$scopeLabel：$lengthStyle，$toneStyle）：\n参考样本：$examples\n第一条 [习惯] 请贴合上述字数节奏、用词与口吻来回复对方，切勿生硬照抄样本原句。"
        return instruction to true
    }

    /**
     * 解析「AI 帮回」输出的 3 条回复（兼容标签行、序号行与纯文本兜底）。
     */
    fun parseSmartReplies(raw: String): List<SmartReplyOption> {
        if (raw.isBlank()) return emptyList()
        val defaultTags = listOf("你的习惯", "礼貌正式", "轻松口语")
        val results = mutableListOf<SmartReplyOption>()
        val seenText = HashSet<String>()

        for (rawLine in raw.lineSequence()) {
            if (results.size >= 3) break
            var line = rawLine.trim()
            if (line.isEmpty()) continue
            var matchedTag: String? = null
            when {
                TAG_HABIT_REGEX.containsMatchIn(line) &&
                    (line.contains("习惯")) -> {
                    matchedTag = "你的习惯"
                    line = TAG_HABIT_REGEX.replaceFirst(line, "")
                }
                TAG_FORMAL_REGEX.containsMatchIn(line) &&
                    (line.contains("正式") || line.contains("礼貌")) -> {
                    matchedTag = "礼貌正式"
                    line = TAG_FORMAL_REGEX.replaceFirst(line, "")
                }
                TAG_CASUAL_REGEX.containsMatchIn(line) &&
                    (line.contains("轻松") || line.contains("口语")) -> {
                    matchedTag = "轻松口语"
                    line = TAG_CASUAL_REGEX.replaceFirst(line, "")
                }
                else -> {
                    line = LEADING_INDEX_REGEX.replaceFirst(line, "")
                }
            }
            line = line.trim().trim('"', '\'', '“', '”', '‘', '’', '`', ' ')
            if (line.isEmpty() || !seenText.add(line)) continue
            val tag = matchedTag ?: defaultTags.getOrElse(results.size) { "推荐回复" }
            results.add(SmartReplyOption(tag = tag, text = line))
        }
        return results
    }
}

/**
 * 自定义 AI 快捷指令持久化工具。
 */
object EchoAiActionStore {

    private val json = Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    fun parseCustomActions(rawJson: String): List<EchoAiActionSpec> {
        val trimmed = rawJson.trim()
        if (trimmed.isEmpty()) return emptyList()
        return runCatching {
            json.decodeFromString<List<EchoAiActionSpec>>(trimmed)
                .map { it.copy(builtIn = false) }
        }.getOrDefault(emptyList())
    }

    fun encodeCustomActions(list: List<EchoAiActionSpec>): String =
        json.encodeToString(list.map { it.copy(builtIn = false) })

    fun upsertAction(
        list: List<EchoAiActionSpec>,
        action: EchoAiActionSpec
    ): List<EchoAiActionSpec> {
        val normalized = action.copy(
            id = action.id.trim().ifEmpty { "custom_ai_${UUID.randomUUID()}" },
            label = action.label.trim(),
            systemPrompt = action.systemPrompt.trim(),
            builtIn = false
        )
        val idx = list.indexOfFirst { it.id == normalized.id }
        return if (idx >= 0) {
            list.toMutableList().apply { set(idx, normalized) }
        } else {
            list + normalized
        }
    }

    fun deleteAction(list: List<EchoAiActionSpec>, id: String): List<EchoAiActionSpec> =
        list.filterNot { it.id == id }

    fun allActions(customList: List<EchoAiActionSpec>): List<EchoAiActionSpec> =
        customList + EchoAiActionCatalog.BUILTIN_ACTIONS

    fun loadCustom(voicePrefs: AppPrefs.EchoVoice): List<EchoAiActionSpec> =
        parseCustomActions(voicePrefs.customAiActionsJson.getValue())

    fun saveCustom(voicePrefs: AppPrefs.EchoVoice, action: EchoAiActionSpec): EchoAiActionSpec {
        val targetId = action.id.trim().ifEmpty { "custom_ai_${UUID.randomUUID()}" }
        val updated = upsertAction(loadCustom(voicePrefs), action.copy(id = targetId))
        voicePrefs.customAiActionsJson.setValue(encodeCustomActions(updated))
        return updated.first { it.id == targetId }
    }

    fun removeCustom(voicePrefs: AppPrefs.EchoVoice, id: String) {
        val updated = deleteAction(loadCustom(voicePrefs), id)
        voicePrefs.customAiActionsJson.setValue(encodeCustomActions(updated))
    }
}
