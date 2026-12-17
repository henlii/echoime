/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
package org.fcitx.fcitx5.android.echoime.ai

import org.fcitx.fcitx5.android.data.prefs.AppPrefs
import org.fcitx.fcitx5.android.echoime.rime.RimeBootstrap
import java.io.File
import kotlin.math.pow

/**
 * Android 端中英语音混输与中英排版辅助（与 Windows 端 voice_bilingual.rs 逻辑一致）：
 * - 从 WowType `history.tsv` 读取用户高频已学英文词；
 * - 构造在线 ASR 中英混读 prompt 与大模型语音润色词汇表；
 * - 为离线流式 Transducer 生成经 `tokens.txt` 校验的热词文件；
 * - 对语音结果执行本地标准英文大小写还原与可选中英文自动留白。
 */
object EchoBilingualVoiceHelper {

    private const val HALF_LIFE_MS = 30.0 * 24.0 * 3600.0 * 1000.0
    private const val MAX_ONLINE_PROMPT_CHARS = 200

    const val LEGACY_LLM_SYSTEM_PROMPT =
        "你是语音输入润色助手。将用户的口语语音转写整理为通顺书面语：去除嗯、啊、那个等口癖与重复卡顿，补全恰当标点，严格保持原意，只输出最终文本，不要解释。"

    const val DEFAULT_BILINGUAL_LLM_SYSTEM_PROMPT =
        "你是中英混说语音输入润色助手。修正同音错字、去除嗯、啊、那个等口癖与重复卡顿，补全恰当标点，严格保持原意不变；保留中英混说原貌，不要把英文翻译成中文，将明显被误听成中文谐音的常见英文术语还原为标准英文大小写（如多克→Docker、艾皮艾→API），只输出最终文本，不要解释。"

    private val CORE_VOICE_ENGLISH_SEEDS = listOf(
        "Docker", "GitHub", "API", "Python", "AI", "iOS", "Android", "Windows", "Linux", "JSON",
        "SQL", "Claude", "ChatGPT", "Gemini", "Cursor", "VSCode", "EchoIME", "WebDAV", "Rust",
        "Kotlin", "Nginx", "Redis", "K8s", "TypeScript", "Markdown", "PR", "Git", "SSH", "VPN"
    )

    private val TECH_CANONICAL_MAP: Map<String, String> = mapOf(
        "ai" to "AI", "ios" to "iOS", "api" to "API", "app" to "App", "wifi" to "WiFi",
        "pdf" to "PDF", "ppt" to "PPT", "doc" to "Doc", "xls" to "XLS", "zip" to "ZIP",
        "github" to "GitHub", "gitlab" to "GitLab", "gitee" to "Gitee",
        "iphone" to "iPhone", "ipad" to "iPad", "macos" to "macOS", "macbook" to "MacBook", "airpods" to "AirPods",
        "vscode" to "VSCode", "wechat" to "WeChat", "docker" to "Docker", "python" to "Python",
        "linux" to "Linux", "android" to "Android", "windows" to "Windows", "rust" to "Rust",
        "swift" to "Swift", "kotlin" to "Kotlin", "java" to "Java", "golang" to "Golang", "go" to "Go",
        "llm" to "LLM", "gpt" to "GPT", "chatgpt" to "ChatGPT", "claude" to "Claude", "gemini" to "Gemini",
        "openai" to "OpenAI", "deepseek" to "DeepSeek", "cursor" to "Cursor", "copilot" to "Copilot", "codex" to "Codex",
        "ollama" to "Ollama", "vllm" to "vLLM", "comfyui" to "ComfyUI", "lora" to "LoRA", "cuda" to "CUDA", "onnx" to "ONNX",
        "echoime" to "EchoIME", "rime" to "Rime", "webdav" to "WebDAV", "huggingface" to "HuggingFace",
        "nginx" to "Nginx", "redis" to "Redis", "mysql" to "MySQL", "postgres" to "Postgres", "sqlite" to "SQLite",
        "nodejs" to "NodeJS", "react" to "React", "nextjs" to "NextJS", "typescript" to "TypeScript", "javascript" to "JavaScript",
        "markdown" to "Markdown", "oauth" to "OAuth", "jwt" to "JWT", "grpc" to "gRPC", "graphql" to "GraphQL",
        "prometheus" to "Prometheus", "grafana" to "Grafana", "tailscale" to "Tailscale", "cloudflare" to "Cloudflare",
        "vercel" to "Vercel", "supabase" to "Supabase", "notion" to "Notion", "figma" to "Figma",
        "slack" to "Slack", "discord" to "Discord", "telegram" to "Telegram", "youtube" to "YouTube",
        "twitter" to "Twitter", "tiktok" to "TikTok", "bilibili" to "Bilibili", "steam" to "Steam", "xbox" to "Xbox",
        "sdk" to "SDK", "cli" to "CLI", "gui" to "GUI", "ui" to "UI", "ux" to "UX",
        "ip" to "IP", "id" to "ID", "os" to "OS", "io" to "IO", "url" to "URL",
        "ssh" to "SSH", "tcp" to "TCP", "udp" to "UDP", "dns" to "DNS", "vpn" to "VPN",
        "tls" to "TLS", "ssl" to "SSL", "http" to "HTTP", "https" to "HTTPS",
        "html" to "HTML", "css" to "CSS", "json" to "JSON", "yaml" to "YAML", "xml" to "XML",
        "sql" to "SQL", "cpu" to "CPU", "gpu" to "GPU", "ram" to "RAM", "ssd" to "SSD",
        "usb" to "USB", "apk" to "APK", "ipa" to "IPA", "exe" to "EXE", "dll" to "DLL",
        "asr" to "ASR", "tts" to "TTS", "ocr" to "OCR", "rag" to "RAG", "mcp" to "MCP",
        "ime" to "IME", "tsf" to "TSF", "git" to "Git", "vim" to "Vim", "npm" to "npm",
        "pip" to "pip", "vip" to "VIP", "bug" to "bug", "diy" to "DIY",
        "pr" to "PR", "mr" to "MR", "ci" to "CI", "cd" to "CD", "db" to "DB",
        "js" to "JS", "ts" to "TS", "py" to "py", "rs" to "rs", "vr" to "VR", "ar" to "AR",
        "k8s" to "K8s", "gpt4" to "GPT4", "gpt4o" to "GPT4o", "mp4" to "MP4", "mp3" to "MP3",
        "h264" to "H264", "h265" to "H265", "ipv4" to "IPv4", "ipv6" to "IPv6",
        "http2" to "HTTP2", "http3" to "HTTP3", "vue3" to "Vue3", "es6" to "ES6",
        "5g" to "5G", "4g" to "4G", "3d" to "3D", "2d" to "2D", "win11" to "Win11", "win10" to "Win10", "ps5" to "PS5"
    )

    private val json = kotlinx.serialization.json.Json {
        ignoreUnknownKeys = true
        encodeDefaults = true
    }

    private val SHORT_AMBIGUOUS_WORDS = setOf(
        "go", "ai", "id", "os", "io", "ip", "ui", "ux", "pr", "mr", "ci", "cd", "db",
        "js", "ts", "py", "rs", "vr", "ar"
    )

    private val COMMON_ENGLISH_WORDS = setOf(
        "windows", "rust", "swift", "react", "cursor", "notion", "slack", "discord",
        "steam", "zip", "doc", "app", "docker", "python", "java", "git", "vim", "bug",
        "diy", "vip", "copilot", "codex", "gemini", "claude", "oracle", "switch",
        "markdown", "telegram", "twitter", "lora"
    )

    private enum class VocabCaseStyle { UPPER, LOWER, MIXED }

    private fun detectVocabCaseStyle(file: File): VocabCaseStyle {
        var upper = 0
        var lower = 0
        runCatching {
            file.useLines(Charsets.UTF_8) { seq ->
                seq.take(4000).forEach { line ->
                    val tok = line.trim().substringBefore(' ').substringBefore('\t')
                    val stripped = tok.trimStart('▁')
                    if (stripped.length < 2 || !stripped.all { it.isAsciiLetter() }) return@forEach
                    when {
                        stripped.all { it in 'A'..'Z' } -> upper++
                        stripped.all { it in 'a'..'z' } -> lower++
                    }
                }
            }
        }
        val total = upper + lower
        return when {
            total < 10 -> VocabCaseStyle.MIXED
            upper * 100 >= total * 80 -> VocabCaseStyle.UPPER
            lower * 100 >= total * 80 -> VocabCaseStyle.LOWER
            else -> VocabCaseStyle.MIXED
        }
    }

    private fun sanitizeModelId(modelId: String): String {
        val sb = StringBuilder(modelId.length)
        for (c in modelId) {
            sb.append(if (c.isAsciiAlnum() || c == '_' || c == '-') c else '_')
        }
        return sb.toString().ifEmpty { "default" }
    }

    /**
     * 一次性无损迁移旧版默认配置：仅当配置仍是旧默认值（zh / 旧纯中文润色提示词）时切换为中英混读默认项，
     * 绝不覆盖用户手动改动过的内容。
     */
    fun migrateDefaultsIfNeeded(prefs: AppPrefs.EchoVoice) {
        if (prefs.asrBilingualMigratedV1.getValue()) return
        if (prefs.asrLanguage.getValue().trim().equals("zh", ignoreCase = true)) {
            prefs.asrLanguage.setValue("")
        }
        if (prefs.llmSystemPrompt.getValue().trim() == LEGACY_LLM_SYSTEM_PROMPT) {
            prefs.llmSystemPrompt.setValue(DEFAULT_BILINGUAL_LLM_SYSTEM_PROMPT)
        }
        val models = EchoConfiguredModelStore.loadAll(prefs)
        var changed = false
        val updated = models.map { m ->
            if (m.language.trim().equals("zh", ignoreCase = true)) {
                changed = true
                m.copy(language = "")
            } else {
                m
            }
        }
        if (changed) {
            val encoded = json.encodeToString(
                kotlinx.serialization.builtins.ListSerializer(EchoConfiguredModel.serializer()),
                updated
            )
            prefs.configuredModelsJson.setValue(encoded)
        }
        val savedProviders = EchoModelProviderStore.parseStoredProviders(prefs.modelProvidersJson.getValue())
        var provChanged = false
        val updatedProviders = savedProviders.map { p ->
            if (p.language.trim().equals("zh", ignoreCase = true)) {
                provChanged = true
                p.copy(language = "")
            } else {
                p
            }
        }
        if (provChanged) {
            val encodedProv = json.encodeToString(
                kotlinx.serialization.builtins.ListSerializer(EchoModelProvider.serializer()),
                updatedProviders
            )
            prefs.modelProvidersJson.setValue(encodedProv)
        }
        prefs.asrBilingualMigratedV1.setValue(true)
    }

    fun loadUserEnglishWords(
        historyFile: File = File(RimeBootstrap.wowtypeUserDir(), "history.tsv"),
        limit: Int = 35
    ): List<String> {
        if (limit <= 0 || !historyFile.isFile) return emptyList()
        val nowMs = System.currentTimeMillis()
        val bestByKey = HashMap<String, Pair<String, Double>>()
        runCatching {
            historyFile.forEachLine(Charsets.UTF_8) { line ->
                if (!line.startsWith("e\t")) return@forEachLine
                val parts = line.split('\t')
                if (parts.size < 5) return@forEachLine
                val word = parts[1].trim()
                if (word.length !in 2..32 || !word.all { it in 'a'..'z' || it in 'A'..'Z' }) {
                    return@forEachLine
                }
                if (parts[4].trim() != "1") return@forEachLine
                val count = parts[2].trim().toDoubleOrNull() ?: 1.0
                val tsMs = parts[3].trim().toLongOrNull() ?: 0L
                val age = (nowMs - tsMs).coerceAtLeast(0L).toDouble()
                val heat = count * 0.5.pow(age / HALF_LIFE_MS)
                val key = word.lowercase()
                val prev = bestByKey[key]
                if (prev == null || heat > prev.second) {
                    bestByKey[key] = word to heat
                }
            }
        }
        return bestByKey.values
            .sortedWith(compareByDescending<Pair<String, Double>> { it.second }.thenBy { it.first })
            .take(limit)
            .map { it.first }
    }

    private fun mergeGlossary(userEnglish: List<String>, maxItems: Int): List<String> {
        val seen = HashSet<String>()
        val out = ArrayList<String>(maxItems)
        for (w in userEnglish) {
            val trimmed = w.trim()
            if (trimmed.length < 2) continue
            if (seen.add(trimmed.lowercase())) {
                out.add(trimmed)
                if (out.size >= maxItems) return out
            }
        }
        for (seed in CORE_VOICE_ENGLISH_SEEDS) {
            if (seen.add(seed.lowercase())) {
                out.add(seed)
                if (out.size >= maxItems) break
            }
        }
        return out
    }

    fun buildOnlineAsrPrompt(userPrompt: String, userEnglish: List<String>): String {
        val custom = userPrompt.trim()
        if (custom.isNotEmpty()) return custom
        val prefix = "中英混说语音转写，请保留英文原词与标准大小写，不要把英文音译为中文。常见词："
        val sb = StringBuilder(prefix)
        var first = true
        for (word in mergeGlossary(userEnglish, 28)) {
            val sep = if (first) "" else "、"
            if (sb.length + sep.length + word.length > MAX_ONLINE_PROMPT_CHARS) break
            sb.append(sep).append(word)
            first = false
        }
        return sb.toString()
    }

    fun buildVoicePolishSystemPrompt(basePrompt: String, userEnglish: List<String>): String {
        val base = basePrompt.trim().ifEmpty { DEFAULT_BILINGUAL_LLM_SYSTEM_PROMPT }
        val words = userEnglish.map { it.trim() }.filter { it.isNotEmpty() }.take(25)
        if (words.isEmpty()) return base
        return "$base\n用户常用英文词汇参考（若语境匹配请优先还原为这些标准拼写）：${words.joinToString(", ")}"
    }

    private fun tokenizeWordWithTokensSet(word: String, tokens: Set<String>): List<String>? {
        if (word.isEmpty() || word.any { it.code > 127 }) return null
        for (upperVariant in booleanArrayOf(true, false)) {
            val normalized = if (upperVariant) word.uppercase() else word.lowercase()
            val sp = "▁$normalized"
            var pos = 0
            val pieces = ArrayList<String>()
            var ok = true
            while (pos < sp.length) {
                var matchedEnd = -1
                for (end in sp.length downTo (pos + 1)) {
                    val slice = sp.substring(pos, end)
                    if (slice in tokens) {
                        matchedEnd = end
                        break
                    }
                }
                if (matchedEnd > pos) {
                    pieces.add(sp.substring(pos, matchedEnd))
                    pos = matchedEnd
                } else {
                    ok = false
                    break
                }
            }
            if (ok && pieces.isNotEmpty()) return pieces
        }
        return null
    }

    /**
     * 为离线流式 Transducer 生成经 `tokens.txt` / `bpe.vocab` 校验的热词文件；
     * 按 `modelId` 隔离文件并通过临时文件原子替换落盘，避免跨进程并发读到半截内容。
     */
    fun prepareTransducerHotwordsFile(
        modelId: String,
        tokensPath: String,
        bpeVocabPath: String,
        userEnglish: List<String>,
        cacheDir: File
    ): String {
        val glossary = mergeGlossary(userEnglish, 60)
        if (glossary.isEmpty()) return ""
        val lines = ArrayList<String>()
        val dedup = HashSet<String>()
        val bpeVocabFile = bpeVocabPath.takeIf { it.isNotBlank() }?.let { File(it) }?.takeIf { it.isFile }
        if (bpeVocabFile != null) {
            val style = detectVocabCaseStyle(bpeVocabFile)
            for (word in glossary) {
                if (word.length >= 2 && word.all { it.isAsciiAlnum() }) {
                    val adapted = when (style) {
                        VocabCaseStyle.UPPER -> word.uppercase()
                        VocabCaseStyle.LOWER -> word.lowercase()
                        VocabCaseStyle.MIXED -> word
                    }
                    if (dedup.add(adapted)) {
                        lines.add(adapted)
                    }
                }
            }
        } else {
            val tokensFile = File(tokensPath)
            if (!tokensFile.isFile) return ""
            val tokens = HashSet<String>(4096)
            runCatching {
                tokensFile.forEachLine(Charsets.UTF_8) { line ->
                    val tok = line.trim().substringBefore(' ').substringBefore('\t')
                    if (tok.isNotEmpty()) tokens.add(tok)
                }
            }
            if (tokens.isEmpty()) return ""
            for (word in glossary) {
                if (word.length < 2 || !word.all { it.isAsciiAlnum() }) continue
                val pieces = tokenizeWordWithTokensSet(word, tokens)
                if (pieces != null) {
                    val joined = pieces.joinToString(" ")
                    if (dedup.add(joined)) {
                        lines.add(joined)
                    }
                }
            }
        }
        if (lines.isEmpty()) return ""
        return runCatching {
            val dir = File(cacheDir, "echoime-voice").apply { mkdirs() }
            val safeId = sanitizeModelId(modelId)
            val outFile = File(dir, "asr_hotwords_$safeId.txt")
            val content = lines.joinToString("\n") + "\n"
            val existing = if (outFile.isFile) runCatching { outFile.readText(Charsets.UTF_8) }.getOrNull() else null
            if (existing != content) {
                val tmpFile = File(dir, "asr_hotwords_${safeId}.tmp.${System.nanoTime()}")
                tmpFile.writeText(content, Charsets.UTF_8)
                if (!tmpFile.renameTo(outFile)) {
                    outFile.delete()
                    if (!tmpFile.renameTo(outFile)) {
                        tmpFile.delete()
                        return ""
                    }
                }
            }
            outFile.absolutePath
        }.getOrDefault("")
    }

    private fun isInsideUrlOrEmail(text: String, start: Int, end: Int): Boolean {
        var s = start
        while (s > 0 && !text[s - 1].isWhitespace() && !isHan(text[s - 1])) s--
        var e = end
        while (e < text.length && !text[e].isWhitespace() && !isHan(text[e])) e++
        val span = text.substring(s, e)
        return span.contains("://") || span.contains('@')
    }

    fun postProcessVoiceText(
        text: String,
        userEnglish: List<String>,
        autoSpaceCnEn: Boolean
    ): String {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return ""
        val userMap = HashMap<String, String>(userEnglish.size)
        for (w in userEnglish) {
            if (w.length >= 2 && w.all { it.code < 128 } && w.any { it in 'A'..'Z' }) {
                userMap[w.lowercase()] = w
            }
        }
        val hasCjk = trimmed.any { isHan(it) }
        val len = trimmed.length
        val out = StringBuilder(len + 8)
        var i = 0
        while (i < len) {
            if (trimmed[i].isAsciiAlnum()) {
                val start = i
                while (i < len && trimmed[i].isAsciiAlnum()) i++
                val end = i
                val prevChar = if (start > 0) trimmed[start - 1] else null
                val nextChar = if (end < len) trimmed[end] else null
                val attachedToCodeSep = (prevChar != null && prevChar in ".\\/@_-:#$?=&%+~") ||
                    (nextChar != null && nextChar in ".\\/@_-:?=&%+") ||
                    isInsideUrlOrEmail(trimmed, start, end)
                val token = trimmed.substring(start, end)
                if (attachedToCodeSep || !token.any { it.isAsciiLetter() }) {
                    out.append(token)
                    continue
                }
                val lower = token.lowercase()
                val userHit = userMap[lower]
                val techHit = TECH_CANONICAL_MAP[lower]
                val canonical = userHit ?: techHit
                if (canonical != null) {
                    val isAllLower = token.none { it in 'A'..'Z' }
                    val isAllUpper = token.none { it in 'a'..'z' }
                    if (!isAllLower && !isAllUpper) {
                        out.append(token)
                        continue
                    }
                    val nearCjk = (prevChar != null && isHan(prevChar)) || (nextChar != null && isHan(nextChar))
                    val prevWordAscii = start >= 2 && prevChar == ' ' && trimmed[start - 2].isAsciiLetter()
                    val nextWordAscii = end + 1 < len && nextChar == ' ' && trimmed[end + 1].isAsciiLetter()
                    val insideEnglishPhrase = prevWordAscii && nextWordAscii
                    val allowReplace = when {
                        lower in SHORT_AMBIGUOUS_WORDS -> hasCjk && (nearCjk || isAllUpper)
                        lower in COMMON_ENGLISH_WORDS -> hasCjk && !insideEnglishPhrase
                        userHit != null && techHit == null -> hasCjk || nearCjk
                        else -> true
                    }
                    if (allowReplace) {
                        out.append(canonical)
                    } else {
                        out.append(token)
                    }
                } else {
                    out.append(token)
                }
            } else {
                out.append(trimmed[i])
                i++
            }
        }
        val normalized = out.toString()
        return if (autoSpaceCnEn) formatCnEnSpacing(normalized) else normalized
    }

    fun isHan(c: Char): Boolean {
        val code = c.code
        return (code in 0x3400..0x4DBF) || (code in 0x4E00..0x9FFF) || (code in 0xF900..0xFAFF)
    }

    private fun Char.isAsciiLetter(): Boolean = this in 'a'..'z' || this in 'A'..'Z'

    private fun Char.isAsciiAlnum(): Boolean = isAsciiLetter() || this in '0'..'9'

    private fun isFixedSingleLetterCjk(ascii: Char, han: Char): Boolean {
        return when (ascii.uppercaseChar()) {
            'T' -> han == '恤'
            'U' -> han == '盘'
            'B' -> han == '超'
            'A' -> han == '股'
            'K' -> han == '歌'
            'X' -> han == '光'
            'P' -> han == '图'
            'Q' -> han == '弹'
            'V' -> han == '领'
            'C' -> han == '位'
            'N' -> han == '久'
            else -> false
        }
    }

    fun needsCnEnSpace(prev: Char, next: Char): Boolean {
        return (isHan(prev) && next.isAsciiAlnum()) || (prev.isAsciiAlnum() && isHan(next))
    }

    /**
     * 在整段文本的中英文/数字交界处补单个空格（保留 `T恤`/`U盘`/`B超` 等单字母固定搭配与已有空白）。
     */
    fun formatCnEnSpacing(text: String): String {
        if (text.isEmpty() || text.all { it.code < 128 }) return text
        val out = StringBuilder(text.length + 8)
        for (i in text.indices) {
            val c = text[i]
            if (i > 0) {
                val prev = text[i - 1]
                if (needsCnEnSpace(prev, c)) {
                    val skipFixed = prev.isAsciiLetter() && isHan(c) &&
                        (i == 1 || !text[i - 2].isAsciiAlnum()) &&
                        isFixedSingleLetterCjk(prev, c)
                    if (!skipFixed) {
                        out.append(' ')
                    }
                }
            }
            out.append(c)
        }
        return out.toString()
    }
}
