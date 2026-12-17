/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
//! 中英语音混输辅助：
//! - 从 WowType `history.tsv` 读取用户高频已学英文词；
//! - 构造在线 ASR 中英混读提示词与大模型润色词汇表；
//! - 为离线流式 Transducer 生成经 `tokens.txt` 校验的动态热词文件；
//! - 对语音识别输出执行本地轻量后处理（标准英文大小写还原 + 可选中英自动留白）。

use echoime_core::{autospace, lookup_tech_english_word, tech_english_words};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const HALF_LIFE_MS: f64 = 30.0 * 24.0 * 3600.0 * 1000.0;
const MAX_ONLINE_PROMPT_CHARS: usize = 200;

/// 常见英文混读基础热词种子（当用户个人英文词不足时补齐）。
const CORE_VOICE_ENGLISH_SEEDS: &[&str] = &[
    "Docker", "GitHub", "API", "Python", "AI", "iOS", "Android", "Windows", "Linux", "JSON",
    "SQL", "Claude", "ChatGPT", "Gemini", "Cursor", "VSCode", "EchoIME", "WebDAV", "Rust",
    "Kotlin", "Nginx", "Redis", "K8s", "TypeScript", "Markdown", "PR", "Git", "SSH", "VPN",
];

/// 在纯英文语境中容易与普通英文小写词冲突的 2 字母缩写，只在紧邻中文字符或原本全大写时做大小写还原。
fn is_short_ambiguous_word(lower: &str) -> bool {
    matches!(
        lower,
        "go" | "ai" | "id" | "os" | "io" | "ip" | "ui" | "ux" | "pr" | "mr" | "ci" | "cd" | "db"
            | "js" | "ts" | "py" | "rs" | "vr" | "ar"
    )
}

/// 在纯英文句中本身也是高频普通词（如 open the windows / how did he react），
/// 仅在含中文语境且不夹在英文短语中间时才按科技专有名词大写。
fn is_common_english_noun_or_verb(lower: &str) -> bool {
    matches!(
        lower,
        "windows"
            | "rust"
            | "swift"
            | "react"
            | "cursor"
            | "notion"
            | "slack"
            | "discord"
            | "steam"
            | "zip"
            | "doc"
            | "app"
            | "docker"
            | "python"
            | "java"
            | "git"
            | "vim"
            | "bug"
            | "diy"
            | "vip"
            | "copilot"
            | "codex"
            | "gemini"
            | "claude"
            | "oracle"
            | "switch"
            | "markdown"
            | "telegram"
            | "twitter"
            | "lora"
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VocabCaseStyle {
    Upper,
    Lower,
    Mixed,
}

/// 探测 `bpe.vocab` / `tokens.txt` 中英文子词的大小写风格，防止向全大写词表写入混合大小写热词被静默跳过。
fn detect_vocab_case_style(path: &Path) -> VocabCaseStyle {
    let Ok(raw) = fs::read_to_string(path) else {
        return VocabCaseStyle::Mixed;
    };
    let mut upper = 0usize;
    let mut lower = 0usize;
    for line in raw.lines().take(4000) {
        let Some(tok) = line.split_whitespace().next() else {
            continue;
        };
        let stripped = tok.trim_start_matches('▁');
        if stripped.len() < 2 || !stripped.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        if stripped.bytes().all(|b| b.is_ascii_uppercase()) {
            upper += 1;
        } else if stripped.bytes().all(|b| b.is_ascii_lowercase()) {
            lower += 1;
        }
    }
    let total = upper + lower;
    if total < 10 {
        VocabCaseStyle::Mixed
    } else if upper * 100 >= total * 80 {
        VocabCaseStyle::Upper
    } else if lower * 100 >= total * 80 {
        VocabCaseStyle::Lower
    } else {
        VocabCaseStyle::Mixed
    }
}

fn sanitize_model_id(model_id: &str) -> String {
    let s: String = model_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if s.is_empty() {
        "default".to_string()
    } else {
        s
    }
}

/// 读取用户已学英文词（按衰减热度降序返回前 `limit` 个）。
pub fn load_user_english_words(history_path: &Path, limit: usize) -> Vec<String> {
    if limit == 0 || !history_path.is_file() {
        return Vec::new();
    }
    let Ok(raw) = fs::read_to_string(history_path) else {
        return Vec::new();
    };
    let now_ms = crate::sync_clipboard::now_ms();
    let mut best_by_key: HashMap<String, (String, f64)> = HashMap::new();
    for line in raw.lines() {
        let mut parts = line.split('\t');
        if parts.next() != Some("e") {
            continue;
        }
        let Some(word) = parts.next().map(str::trim) else {
            continue;
        };
        if word.len() < 2 || word.len() > 32 || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let count: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1.0);
        let ts_ms: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let learned = parts.next().map(|s| s.trim() == "1").unwrap_or(false);
        if !learned {
            continue;
        }
        let age = now_ms.saturating_sub(ts_ms) as f64;
        let heat = count * 0.5f64.powf(age / HALF_LIFE_MS);
        let key = word.to_ascii_lowercase();
        best_by_key
            .entry(key)
            .and_modify(|cur| {
                if heat > cur.1 {
                    *cur = (word.to_string(), heat);
                }
            })
            .or_insert_with(|| (word.to_string(), heat));
    }
    let mut items: Vec<(String, f64)> = best_by_key.into_values().collect();
    items.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items.into_iter().take(limit).map(|(w, _)| w).collect()
}

/// 从默认 WowType 用户目录加载高频已学英文词。
pub fn load_default_user_english_words(limit: usize) -> Vec<String> {
    let history = echoime_core::wowtype_engine::default_echoime_wowtype_dir().join("history.tsv");
    load_user_english_words(&history, limit)
}

/// 合并用户高频英文词与核心科技词种子（按小写去重，用户词优先）。
fn merge_glossary(user_english: &[String], max_items: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(max_items);
    for w in user_english {
        let trimmed = w.trim();
        if trimmed.len() < 2 {
            continue;
        }
        let key = trimmed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(trimmed.to_string());
            if out.len() >= max_items {
                return out;
            }
        }
    }
    for &seed in CORE_VOICE_ENGLISH_SEEDS {
        let key = seed.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(seed.to_string());
            if out.len() >= max_items {
                break;
            }
        }
    }
    out
}

/// 构造在线 ASR 请求使用的 `prompt`：
/// - 若用户手动填写了 `user_prompt`，完全尊重用户设置；
/// - 若留空，则自动拼出精简的中英混读提示与高频英文词汇（严格不超过 200 字符）。
pub fn build_online_asr_prompt(user_prompt: &str, user_english: &[String]) -> String {
    let custom = user_prompt.trim();
    if !custom.is_empty() {
        return custom.to_string();
    }
    let prefix = "中英混说语音转写，请保留英文原词与标准大小写，不要把英文音译为中文。常见词：";
    let mut out = String::from(prefix);
    let mut first = true;
    for word in merge_glossary(user_english, 28) {
        let sep = if first { "" } else { "、" };
        let next_chars = out.chars().count() + sep.chars().count() + word.chars().count();
        if next_chars > MAX_ONLINE_PROMPT_CHARS {
            break;
        }
        out.push_str(sep);
        out.push_str(&word);
        first = false;
    }
    out
}

/// 为大模型语音润色拼接用户常用英文词汇参考，帮助还原被听成中文谐音的英文术语。
pub fn build_voice_polish_system_prompt(base_prompt: &str, user_english: &[String]) -> String {
    let base = base_prompt.trim();
    if user_english.is_empty() {
        return base.to_string();
    }
    let words: Vec<&str> = user_english
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .take(25)
        .collect();
    if words.is_empty() {
        return base.to_string();
    }
    format!(
        "{base}\n用户常用英文词汇参考（若语境匹配请优先还原为这些标准拼写）：{}",
        words.join(", ")
    )
}

/// 使用模型自身 `tokens.txt` 对单个英文词做贪心最长子词切分（兼容 SentencePiece `▁` 大小写词表）。
fn tokenize_word_with_tokens_set(word: &str, tokens: &HashSet<String>) -> Option<Vec<String>> {
    if word.is_empty() || !word.is_ascii() {
        return None;
    }
    for upper_variant in [true, false] {
        let normalized = if upper_variant {
            word.to_ascii_uppercase()
        } else {
            word.to_ascii_lowercase()
        };
        let sp = format!("▁{normalized}");
        let bytes = sp.as_bytes();
        let mut pos = 0usize;
        let mut pieces: Vec<String> = Vec::new();
        let mut ok = true;
        while pos < bytes.len() {
            let mut matched: Option<(usize, &str)> = None;
            // 从当前位置向左缩短寻找最长合法 UTF-8 子串匹配
            let mut end = bytes.len();
            while end > pos {
                if sp.is_char_boundary(end) {
                    let slice = &sp[pos..end];
                    if tokens.contains(slice) {
                        matched = Some((end, slice));
                        break;
                    }
                }
                end -= 1;
            }
            if let Some((next_pos, tok)) = matched {
                pieces.push(tok.to_string());
                pos = next_pos;
            } else {
                ok = false;
                break;
            }
        }
        if ok && !pieces.is_empty() {
            return Some(pieces);
        }
    }
    None
}

/// 为离线流式 Transducer 准备热词文件：
/// - 若模型自带 `bpe.vocab`，自动探测词表英文大小写风格后写入热词（配合 `--modeling-unit=cjkchar+bpe --bpe-vocab=...`）；
/// - 否则读取 `tokens.txt` 校验并按 BPE 预切分，仅保留 100% 在词表内的热词；若无匹配则返回 `None`。
/// - 按 `model_id` 隔离文件名并通过临时文件原子替换落盘，避免并发读取竞争。
pub fn prepare_transducer_hotwords_file(
    model_id: &str,
    tokens_path: &Path,
    bpe_vocab_path: Option<&Path>,
    user_english: &[String],
    cache_dir: &Path,
) -> Option<PathBuf> {
    let glossary = merge_glossary(user_english, 60);
    if glossary.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut dedup: HashSet<String> = HashSet::new();
    if let Some(vocab_path) = bpe_vocab_path.filter(|p| p.is_file()) {
        let style = detect_vocab_case_style(vocab_path);
        for word in glossary {
            if word.len() >= 2 && word.bytes().all(|b| b.is_ascii_alphanumeric()) {
                let adapted = match style {
                    VocabCaseStyle::Upper => word.to_ascii_uppercase(),
                    VocabCaseStyle::Lower => word.to_ascii_lowercase(),
                    VocabCaseStyle::Mixed => word,
                };
                if dedup.insert(adapted.clone()) {
                    lines.push(adapted);
                }
            }
        }
    } else {
        let raw_tokens = fs::read_to_string(tokens_path).ok()?;
        let tokens: HashSet<String> = raw_tokens
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
        if tokens.is_empty() {
            return None;
        }
        for word in glossary {
            if word.len() < 2 || !word.bytes().all(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            if let Some(pieces) = tokenize_word_with_tokens_set(&word, &tokens) {
                let joined = pieces.join(" ");
                if dedup.insert(joined.clone()) {
                    lines.push(joined);
                }
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    let _ = fs::create_dir_all(cache_dir);
    let safe_id = sanitize_model_id(model_id);
    let out_path = cache_dir.join(format!("asr_hotwords_{safe_id}.txt"));
    let content = format!("{}\n", lines.join("\n"));
    let needs_write = fs::read_to_string(&out_path)
        .map(|existing| existing != content)
        .unwrap_or(true);
    if needs_write {
        let tmp_path = cache_dir.join(format!(
            "asr_hotwords_{safe_id}.tmp.{}",
            std::process::id()
        ));
        if fs::write(&tmp_path, content.as_bytes()).is_err() {
            return None;
        }
        if fs::rename(&tmp_path, &out_path).is_err() {
            let _ = fs::remove_file(&out_path);
            if fs::rename(&tmp_path, &out_path).is_err() {
                let _ = fs::remove_file(&tmp_path);
                return None;
            }
        }
    }
    Some(out_path)
}

/// 判断字符偏移 `idx` 是否落在含 `://` 或 `@` 的完整 URL/邮箱段内。
fn is_inside_url_or_email(chars: &[char], start: usize, end: usize) -> bool {
    let mut s = start;
    while s > 0 && !chars[s - 1].is_whitespace() && !autospace::is_han(chars[s - 1]) {
        s -= 1;
    }
    let mut e = end;
    while e < chars.len() && !chars[e].is_whitespace() && !autospace::is_han(chars[e]) {
        e += 1;
    }
    let span: String = chars[s..e].iter().collect();
    span.contains("://") || span.contains('@')
}

/// 对语音识别结果执行本地轻量后处理：
/// 1. 按「内置科技词表 / 用户已学大小写词」还原独立英文词的标准大小写（跳过 URL/Query/邮箱/路径，保护纯英文句中的普通词）；
/// 2. 当 `auto_space_cn_en` 开启时，在中英文/数字交界处补单个空格。
pub fn post_process_voice_text(
    text: &str,
    user_english: &[String],
    auto_space_cn_en: bool,
) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // 仅收录包含大写字母的用户已学词（如 EchoIME / MyApp），防止偶发全小写记录反向覆盖内置标准写法
    let user_map: HashMap<String, String> = user_english
        .iter()
        .filter(|w| w.len() >= 2 && w.is_ascii() && w.bytes().any(|b| b.is_ascii_uppercase()))
        .map(|w| (w.to_ascii_lowercase(), w.clone()))
        .collect();
    let has_cjk = trimmed.chars().any(autospace::is_han);
    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(trimmed.len() + 8);
    let mut i = 0usize;

    while i < len {
        if chars[i].is_ascii_alphanumeric() {
            let start = i;
            while i < len && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let end = i;
            let prev_char = start.checked_sub(1).map(|idx| chars[idx]);
            let next_char = chars.get(end).copied();
            // 跳过 URL/Query/路径/邮箱/变量名等带连接符的片段
            let attached_to_code_sep = prev_char.is_some_and(|c| {
                matches!(
                    c,
                    '.' | '/' | '\\' | '@' | '_' | '-' | ':' | '#' | '$' | '?' | '=' | '&' | '%' | '+' | '~'
                )
            }) || next_char.is_some_and(|c| {
                matches!(
                    c,
                    '.' | '/' | '\\' | '@' | '_' | '-' | ':' | '?' | '=' | '&' | '%' | '+'
                )
            }) || is_inside_url_or_email(&chars, start, end);
            let token: String = chars[start..end].iter().collect();
            if attached_to_code_sep || !token.bytes().any(|b| b.is_ascii_alphabetic()) {
                out.push_str(&token);
                continue;
            }
            let lower = token.to_ascii_lowercase();
            let user_hit = user_map.get(&lower).map(String::as_str);
            let tech_hit = lookup_tech_english_word(&lower);
            let canonical = user_hit.or(tech_hit);
            if let Some(target) = canonical {
                let is_all_lower = token.bytes().all(|b| !b.is_ascii_uppercase());
                let is_all_upper = token.bytes().all(|b| !b.is_ascii_lowercase());
                if !is_all_lower && !is_all_upper {
                    out.push_str(&token);
                    continue;
                }
                let near_cjk = prev_char.is_some_and(autospace::is_han)
                    || next_char.is_some_and(autospace::is_han);
                let prev_word_ascii = start >= 2
                    && prev_char == Some(' ')
                    && chars[start - 2].is_ascii_alphabetic();
                let next_word_ascii = end + 1 < len
                    && next_char == Some(' ')
                    && chars[end + 1].is_ascii_alphabetic();
                let inside_english_phrase = prev_word_ascii && next_word_ascii;
                let allow_replace = if is_short_ambiguous_word(&lower) {
                    // 短歧义词（go/ai/id/...）：仅在贴近中文汉字或原本全大写时还原
                    has_cjk && (near_cjk || is_all_upper)
                } else if is_common_english_noun_or_verb(&lower) {
                    // 常见普通英文词（windows/react/rust/docker/...）：仅在含中文且非纯英文短语内部时还原
                    has_cjk && !inside_english_phrase
                } else if user_hit.is_some() && tech_hit.is_none() {
                    // 用户自定义词：在中文语境下还原，避免纯英文句误改普通词
                    has_cjk || near_cjk
                } else {
                    true
                };
                if allow_replace {
                    out.push_str(target);
                } else {
                    out.push_str(&token);
                }
            } else {
                out.push_str(&token);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }

    // 引用 tech_english_words 确保核心表链接可用
    let _ = tech_english_words().len();

    if auto_space_cn_en {
        autospace::format_cn_en_spacing(&out)
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_prompt_respects_custom_and_generates_bilingual_default() {
        let user_en = vec!["EchoIME".to_string(), "Cursor".to_string()];
        assert_eq!(build_online_asr_prompt("自定义提示", &user_en), "自定义提示");
        let generated = build_online_asr_prompt("", &user_en);
        assert!(generated.contains("EchoIME"), "{generated}");
        assert!(generated.contains("Cursor"), "{generated}");
        assert!(generated.contains("Docker"), "{generated}");
        assert!(generated.chars().count() <= MAX_ONLINE_PROMPT_CHARS, "{generated}");
    }

    #[test]
    fn polish_prompt_appends_user_glossary() {
        let base = "你是中英混说语音输入润色助手。";
        let out = build_voice_polish_system_prompt(base, &["EchoIME".to_string(), "Tailscale".to_string()]);
        assert!(out.starts_with(base));
        assert!(out.contains("EchoIME, Tailscale"));
        assert_eq!(build_voice_polish_system_prompt(base, &[]), base);
    }

    #[test]
    fn post_process_normalizes_casing_and_protects_urls_and_english_phrases() {
        let user_en = vec!["EchoIME".to_string()];
        assert_eq!(
            post_process_voice_text("帮我用docker部署python和echoime到github", &user_en, true),
            "帮我用 Docker 部署 Python 和 EchoIME 到 GitHub"
        );
        assert_eq!(
            post_process_voice_text("帮我用docker部署python", &user_en, false),
            "帮我用Docker部署Python"
        );
        // 保护 URL/Query 和纯英文短语中的普通词 go / windows / react
        assert_eq!(
            post_process_voice_text("打开https://github.com/test/api?q=python&lang=go", &user_en, true),
            "打开 https://github.com/test/api?q=python&lang=go"
        );
        assert_eq!(
            post_process_voice_text("I go to work every day", &user_en, false),
            "I go to work every day"
        );
        assert_eq!(
            post_process_voice_text("他说 let us go home", &user_en, false),
            "他说 let us go home"
        );
        assert_eq!(
            post_process_voice_text("open the windows and see how he will react", &user_en, false),
            "open the windows and see how he will react"
        );
    }

    #[test]
    fn transducer_hotwords_tokenizes_against_tokens_txt_and_adapts_bpe_vocab_case() {
        let tmp = std::env::temp_dir().join(format!("echoime_hw_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp);
        let tokens = tmp.join("tokens.txt");
        fs::write(&tokens, "▁DOC 1\nKER 2\n▁GIT 3\nHUB 4\n").unwrap();
        let hw = prepare_transducer_hotwords_file(
            "x_asr",
            &tokens,
            None,
            &["Docker".to_string(), "GitHub".to_string(), "UnknownWord".to_string()],
            &tmp,
        )
        .expect("should generate hotwords file");
        let content = fs::read_to_string(&hw).unwrap();
        assert!(content.contains("▁DOC KER"), "{content}");
        assert!(content.contains("▁GIT HUB"), "{content}");
        assert!(!content.contains("UnknownWord"), "{content}");

        // 全大写 bpe.vocab 应自动转大写，避免被 sherpa-onnx ssentencepiece 跳过
        let bpe_vocab = tmp.join("bpe.vocab");
        fs::write(
            &bpe_vocab,
            "▁THE 0\n▁AND 0\n▁FOR 0\n▁YOU 0\n▁WITH 0\n▁THAT 0\n▁THIS 0\n▁FROM 0\n▁HAVE 0\n▁DOCKER 0\n▁GITHUB 0\n",
        )
        .unwrap();
        let hw_upper = prepare_transducer_hotwords_file(
            "bpe_model",
            &tokens,
            Some(&bpe_vocab),
            &["Docker".to_string(), "GitHub".to_string()],
            &tmp,
        )
        .expect("should generate upper bpe hotwords");
        let upper_content = fs::read_to_string(&hw_upper).unwrap();
        assert!(upper_content.contains("DOCKER\n"), "{upper_content}");
        assert!(upper_content.contains("GITHUB\n"), "{upper_content}");
        let _ = fs::remove_dir_all(&tmp);
    }
}
