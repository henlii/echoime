// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
//! 九宫格（T9）拼音解码、音节图构建与左侧候选音节筛选。
//!
//! 输入格式支持混合「已锁定小写音节 + 隔音符 `'` + 未锁定 T9 数字 `2-9`」，例如：
//! - 纯 T9 数字：`"64426"` -> `ni hao` / `mi hao` ...
//! - 手动分词：`"64'426"`
//! - 左侧音节栏锁定首音节：`"mi'426"`

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::graph::{Edge, EdgeKind, GraphMode, SyllableGraph, TypoKind};
use crate::lexicon::Lexicon;
use crate::syllable::{is_jianpin_letter, ParsedInput, Syllable, SyllableQuery, MAX_SYLLABLE_LEN, SYLLABLES};

/// 单个小写 ASCII 字母对应的 T9 数字键（`'2'..='9'`）。
pub fn letter_to_digit(b: u8) -> Option<u8> {
    match b.to_ascii_lowercase() {
        b'a' | b'b' | b'c' => Some(b'2'),
        b'd' | b'e' | b'f' => Some(b'3'),
        b'g' | b'h' | b'i' => Some(b'4'),
        b'j' | b'k' | b'l' => Some(b'5'),
        b'm' | b'n' | b'o' => Some(b'6'),
        b'p' | b'q' | b'r' | b's' => Some(b'7'),
        b't' | b'u' | b'v' => Some(b'8'),
        b'w' | b'x' | b'y' | b'z' => Some(b'9'),
        _ => None,
    }
}

/// T9 数字键对应的所有小写字母。
pub fn digit_letters(d: u8) -> &'static [u8] {
    match d {
        b'2' => b"abc",
        b'3' => b"def",
        b'4' => b"ghi",
        b'5' => b"jkl",
        b'6' => b"mno",
        b'7' => b"pqrs",
        b'8' => b"tuv",
        b'9' => b"wxyz",
        _ => b"",
    }
}

/// 把一个拼音音节编码为 T9 数字串（例如 `"ni"` -> `"64"`）。
pub fn encode_syllable(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if let Some(d) = letter_to_digit(b) {
            out.push(d as char);
        }
    }
    out
}

struct T9Index {
    /// 完整音节按 T9 数字串精确分组。
    exact: HashMap<String, Vec<Syllable>>,
    /// 按 T9 数字前缀（1..=MAX_SYLLABLE_LEN-1）分组的补全音节（不含精确相等的）。
    prefix: HashMap<String, Vec<Syllable>>,
}

static INDEX: OnceLock<T9Index> = OnceLock::new();

fn index() -> &'static T9Index {
    INDEX.get_or_init(|| {
        let mut exact: HashMap<String, Vec<Syllable>> = HashMap::new();
        let mut prefix: HashMap<String, Vec<Syllable>> = HashMap::new();
        for &text in SYLLABLES.iter() {
            let Some(syl) = Syllable::from_text(text) else {
                continue;
            };
            let code = encode_syllable(text);
            if code.is_empty() {
                continue;
            }
            exact.entry(code.clone()).or_default().push(syl);
            for len in 1..code.len() {
                prefix.entry(code[..len].to_string()).or_default().push(syl);
            }
        }
        for list in prefix.values_mut() {
            list.sort_by(|a, b| a.text.len().cmp(&b.text.len()).then_with(|| a.text.cmp(b.text)));
        }
        T9Index { exact, prefix }
    })
}

/// 合法 T9 输入字符：`'2'..='9'`、已锁定小写字母 `'a'..='z'`、隔音符 `'\''`。
pub fn is_t9_input_char(b: u8) -> bool {
    matches!(b, b'2'..=b'9' | b'a'..=b'z' | b'\'')
}

/// 把 T9 混合输入串解析为字符数组与强制切分点。
fn parse_t9(raw: &str) -> Option<ParsedInput> {
    let mut letters = Vec::with_capacity(raw.len());
    let mut forced_boundaries = Vec::new();
    for b in raw.bytes() {
        if b == b'\'' {
            if !letters.is_empty() && forced_boundaries.last().copied() != Some(letters.len()) {
                forced_boundaries.push(letters.len());
            }
        } else if b.is_ascii_lowercase() || matches!(b, b'2'..=b'9') {
            letters.push(b);
        } else if b.is_ascii_uppercase() {
            letters.push(b.to_ascii_lowercase());
        } else if !b.is_ascii_whitespace() {
            return None;
        }
    }
    if letters.is_empty() {
        return None;
    }
    Some(ParsedInput {
        letters,
        forced_boundaries,
        erhua_at: Vec::new(),
    })
}

fn push_edge_unique(edges: &mut [Vec<Edge>], edge: Edge) {
    let bucket = &mut edges[edge.start];
    if let Some(existing) = bucket
        .iter_mut()
        .find(|e| e.end == edge.end && e.kind == edge.kind)
    {
        // 同起止同音节时，精确边优先；同为纠错边则保留代价更低的一条（如 DoubleTap 优于邻键替换）
        if (!edge.typo && existing.typo)
            || (edge.typo
                && existing.typo
                && edge.typo_penalty(8.0, 1.5) < existing.typo_penalty(8.0, 1.5))
        {
            *existing = edge;
        }
    } else {
        bucket.push(edge);
    }
}

/// T9 九宫格数字键的上下左右正交邻键（不做对角邻键，避免 3x3 键位歧义爆炸）。
fn t9_neighbors(d: u8) -> &'static [u8] {
    match d {
        b'2' => b"35",
        b'3' => b"26",
        b'4' => b"57",
        b'5' => b"2468",
        b'6' => b"359",
        b'7' => b"48",
        b'8' => b"579",
        b'9' => b"68",
        _ => b"",
    }
}

/// 为 T9 输入构建带 1 处容错的音节图（仅用于精确路径拼不出整词时的兜底）。
///
/// 支持三种最常见九宫格误触：相邻两数字按反、同键连击多按、上下左右邻键误触。
pub fn build_t9_typo_graph(raw: &str) -> Option<SyllableGraph> {
    build_t9_graph_inner(raw, false, false, true)
}

/// 为 T9 输入构建音节图。
///
/// - `completion`: 是否对整串末尾尚未打完的数字加入补全边（如 `6442` -> `ni ha...`）。
/// - `jianpin`: 是否对数字段加入单键简拼边（如 `96` -> `w m` -> `我们`）。
pub fn build_t9_graph(raw: &str, completion: bool, jianpin: bool) -> Option<SyllableGraph> {
    build_t9_graph_inner(raw, completion, jianpin, false)
}

fn build_t9_graph_inner(
    raw: &str,
    completion: bool,
    jianpin: bool,
    typo: bool,
) -> Option<SyllableGraph> {
    let parsed = parse_t9(raw)?;
    let n = parsed.letters.len();
    let mut edges = vec![Vec::new(); n + 1];
    let idx = index();

    // 按 forced_boundaries 切出连续段，段内不跨界建边。
    let mut seg_start = 0usize;
    let boundaries: Vec<usize> = parsed
        .forced_boundaries
        .iter()
        .copied()
        .chain(std::iter::once(n))
        .collect();

    for seg_end in boundaries {
        if seg_end <= seg_start {
            continue;
        }
        let seg = &parsed.letters[seg_start..seg_end];
        let is_letters = seg.iter().all(|b| b.is_ascii_lowercase());
        let is_digits = seg.iter().all(|b| matches!(b, b'2'..=b'9'));

        if is_letters {
            // 已锁定的精确音节段：按全拼精确建边
            if let Ok(s) = std::str::from_utf8(seg) {
                if let Some(syl) = Syllable::from_text(s) {
                    push_edge_unique(
                        &mut edges,
                        Edge {
                            start: seg_start,
                            end: seg_end,
                            kind: EdgeKind::Full {
                                syllable: syl,
                                erhua: false,
                            },
                            typo: false,
                            swap: false,
                            typo_kind: TypoKind::None,
                            completion: 0,
                        },
                    );
                } else {
                    // 多音节连续锁定字母（兜底按全拼切）
                    for i in seg_start..seg_end {
                        let max_end = (i + MAX_SYLLABLE_LEN).min(seg_end);
                        for j in (i + 1)..=max_end {
                            if let Ok(sub) = std::str::from_utf8(&parsed.letters[i..j]) {
                                if let Some(syl) = Syllable::from_text(sub) {
                                    push_edge_unique(
                                        &mut edges,
                                        Edge {
                                            start: i,
                                            end: j,
                                            kind: EdgeKind::Full {
                                                syllable: syl,
                                                erhua: false,
                                            },
                                            typo: false,
                                            swap: false,
                                            typo_kind: TypoKind::None,
                                            completion: 0,
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
            }
        } else if is_digits {
            // 1. 精确完整音节边
            for i in seg_start..seg_end {
                let max_end = (i + MAX_SYLLABLE_LEN).min(seg_end);
                for j in (i + 1)..=max_end {
                    if let Ok(code) = std::str::from_utf8(&parsed.letters[i..j]) {
                        if let Some(syls) = idx.exact.get(code) {
                            for &syl in syls {
                                push_edge_unique(
                                    &mut edges,
                                    Edge {
                                        start: i,
                                        end: j,
                                        kind: EdgeKind::Full {
                                            syllable: syl,
                                            erhua: false,
                                        },
                                        typo: false,
                                        swap: false,
                                        typo_kind: TypoKind::None,
                                        completion: 0,
                                    },
                                );
                            }
                        }
                    }
                }
            }

            // 2. 整串末尾补全边（仅在最后一段末尾 1..=3 位上触发，控制分支数）
            if completion && seg_end == n {
                let comp_start_min = seg_end.saturating_sub(3).max(seg_start);
                for i in comp_start_min..seg_end {
                    let typed_len = seg_end - i;
                    if typed_len == 1 {
                        // 末尾单数字直接按合法声母建简拼边（仅 3-4 条），避免按字母序截断丢失音节
                        let d = parsed.letters[i];
                        for &ch in digit_letters(d) {
                            if is_jianpin_letter(ch) {
                                push_edge_unique(
                                    &mut edges,
                                    Edge {
                                        start: i,
                                        end: seg_end,
                                        kind: EdgeKind::Jianpin { letter: ch },
                                        typo: false,
                                        swap: false,
                                        typo_kind: TypoKind::None,
                                        completion: 1,
                                    },
                                );
                            }
                        }
                    } else if let Ok(code) = std::str::from_utf8(&parsed.letters[i..seg_end]) {
                        if let Some(syls) = idx.prefix.get(code) {
                            for &syl in syls.iter().take(24) {
                                let extra = syl.text.len().saturating_sub(typed_len).min(255) as u8;
                                push_edge_unique(
                                    &mut edges,
                                    Edge {
                                        start: i,
                                        end: seg_end,
                                        kind: EdgeKind::Full {
                                            syllable: syl,
                                            erhua: false,
                                        },
                                        typo: false,
                                        swap: false,
                                        typo_kind: TypoKind::None,
                                        completion: extra,
                                    },
                                );
                            }
                        }
                    }
                }
            }

            // 3. 简拼边（每个数字展开为其合法声母字母）
            if jianpin {
                for i in seg_start..seg_end {
                    let d = parsed.letters[i];
                    for &ch in digit_letters(d) {
                        if is_jianpin_letter(ch) {
                            push_edge_unique(
                                &mut edges,
                                Edge {
                                    start: i,
                                    end: i + 1,
                                    kind: EdgeKind::Jianpin { letter: ch },
                                    typo: false,
                                    swap: false,
                                    typo_kind: TypoKind::None,
                                    completion: 0,
                                },
                            );
                        }
                    }
                }
            }

            // 4. 九宫格轻量容错边（按反 / 连击多按 / 上下左右邻键替换）
            if typo {
                let mut buf: Vec<u8> = Vec::with_capacity(MAX_SYLLABLE_LEN + 1);
                for i in seg_start..seg_end {
                    let max_end = (i + MAX_SYLLABLE_LEN + 1).min(seg_end);
                    for j in (i + 2)..=max_end {
                        let span = &parsed.letters[i..j];
                        let len = span.len();
                        if len <= MAX_SYLLABLE_LEN {
                            // 4a. 相邻两键按反
                            for k in 0..len.saturating_sub(1) {
                                if span[k] == span[k + 1] {
                                    continue;
                                }
                                buf.clear();
                                buf.extend_from_slice(span);
                                buf.swap(k, k + 1);
                                if let Ok(code) = std::str::from_utf8(&buf) {
                                    if let Some(syls) = idx.exact.get(code) {
                                        for &syl in syls {
                                            push_edge_unique(
                                                &mut edges,
                                                Edge {
                                                    start: i,
                                                    end: j,
                                                    kind: EdgeKind::Full {
                                                        syllable: syl,
                                                        erhua: false,
                                                    },
                                                    typo: true,
                                                    swap: true,
                                                    typo_kind: TypoKind::Swap,
                                                    completion: 0,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                            // 4b. 正交邻键替换
                            for k in 0..len {
                                for &nd in t9_neighbors(span[k]) {
                                    buf.clear();
                                    buf.extend_from_slice(span);
                                    buf[k] = nd;
                                    if let Ok(code) = std::str::from_utf8(&buf) {
                                        if let Some(syls) = idx.exact.get(code) {
                                            for &syl in syls {
                                                push_edge_unique(
                                                    &mut edges,
                                                    Edge {
                                                        start: i,
                                                        end: j,
                                                        kind: EdgeKind::Full {
                                                            syllable: syl,
                                                            erhua: false,
                                                        },
                                                        typo: true,
                                                        swap: false,
                                                        typo_kind: TypoKind::SameRowNeighbor,
                                                        completion: 0,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        // 4c. 同数字连击多按
                        if len >= 3 {
                            for k in 1..len {
                                if span[k] != span[k - 1] {
                                    continue;
                                }
                                buf.clear();
                                buf.extend_from_slice(&span[..k]);
                                buf.extend_from_slice(&span[k + 1..]);
                                if let Ok(code) = std::str::from_utf8(&buf) {
                                    if let Some(syls) = idx.exact.get(code) {
                                        for &syl in syls {
                                            push_edge_unique(
                                                &mut edges,
                                                Edge {
                                                    start: i,
                                                    end: j,
                                                    kind: EdgeKind::Full {
                                                        syllable: syl,
                                                        erhua: false,
                                                    },
                                                    typo: true,
                                                    swap: false,
                                                    typo_kind: TypoKind::DoubleTap,
                                                    completion: 0,
                                                },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        seg_start = seg_end;
    }

    let mode = if jianpin {
        GraphMode::Mixed
    } else {
        GraphMode::Full
    };
    Some(SyllableGraph::from_parts(parsed, edges, mode))
}

/// 统计输入串中未锁定数字的个数。
pub fn digit_count(raw: &str) -> usize {
    raw.bytes().filter(|b| matches!(b, b'2'..=b'9')).count()
}

/// 把消耗的 T9 有效字符数（字母或 `2-9`，不含 `'`）换算回原始输入串的字节位置。
/// 若恰好落在隔音符 `'` 之前，一并吸收紧随其后的 `'`，避免选词后剩余串以 `'` 开头。
pub fn t9_chars_to_bytes(raw: &str, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let bytes = raw.as_bytes();
    let mut seen = 0usize;
    let mut pos = 0usize;
    while pos < bytes.len() && seen < count {
        let b = bytes[pos];
        if b.is_ascii_alphabetic() || matches!(b, b'2'..=b'9') {
            seen += 1;
        }
        pos += 1;
    }
    while pos < bytes.len() && bytes[pos] == b'\'' {
        pos += 1;
    }
    pos
}

/// 定位 `raw` 中第一个尚未锁定的 T9 数字段的字节范围 `(start, end)`。
pub fn first_digit_span(raw: &str) -> Option<(usize, usize)> {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if matches!(bytes[i], b'2'..=b'9') {
            let start = i;
            while i < bytes.len() && matches!(bytes[i], b'2'..=b'9') {
                i += 1;
            }
            return Some((start, i));
        }
        i += 1;
    }
    None
}

/// 计算当前 T9 剩余输入第一个未锁定数字段的候选拼音音节（供九键左侧音节筛选栏使用）。
pub fn leading_syllables(raw: &str, candidate_pinyins: &[String], lexicon: &dyn Lexicon) -> Vec<String> {
    let Some((span_start, span_end)) = first_digit_span(raw) else {
        return Vec::new();
    };
    let digits = &raw[span_start..span_end];
    if digits.is_empty() {
        return Vec::new();
    }

    // 计算 span_start 之前已经锁定的音节数，用于在候选词 pinyin 中定位对应位置的音节
    let locked_prefix_syllables = raw[..span_start]
        .split('\'')
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .count();

    let mut out = Vec::new();
    let mut seen = HashSet::new();

    // 1. 优先从已排好序的候选词中提取该位置对应的首音节（保证首选候选的拼音排在最前）
    for pinyin in candidate_pinyins.iter().take(24) {
        let mut parts = pinyin.split_whitespace();
        if let Some(syl) = parts.nth(locked_prefix_syllables) {
            let clean = syl.trim_end_matches('r');
            let target = if Syllable::from_text(syl).is_some() {
                syl
            } else if Syllable::from_text(clean).is_some() {
                clean
            } else {
                continue;
            };
            let code = encode_syllable(target);
            if !code.is_empty() && digits.starts_with(&code) && seen.insert(target.to_string()) {
                out.push(target.to_string());
                if out.len() >= 16 {
                    return out;
                }
            }
        }
    }

    // 2. 补充全部与 digits 前缀匹配的合法音节，按「能切完剩余数字优先 + 单音节最高词频降序」排序
    let idx = index();
    let mut extra: Vec<(bool, f64, &'static str)> = Vec::new();
    let max_len = digits.len().min(MAX_SYLLABLE_LEN);
    for len in (1..=max_len).rev() {
        let prefix_digits = &digits[..len];
        let rest_digits = &digits[len..];
        let rest_ok = rest_digits.is_empty()
            || build_t9_graph(rest_digits, true, false)
                .is_some_and(|g| g.has_complete_path());
        if let Some(syls) = idx.exact.get(prefix_digits) {
            for &syl in syls {
                if seen.contains(syl.text) {
                    continue;
                }
                let freq = lexicon
                    .lookup(&[SyllableQuery::Full {
                        id: syl.id,
                        erhua: false,
                    }])
                    .into_iter()
                    .map(|e| e.freq)
                    .fold(0.0_f64, f64::max);
                extra.push((rest_ok, freq, syl.text));
            }
        }
    }
    extra.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(b.2))
    });
    for (_, _, text) in extra {
        if seen.insert(text.to_string()) {
            out.push(text.to_string());
            if out.len() >= 16 {
                break;
            }
        }
    }
    out
}

/// 退格解锁：如果 `input` 以 `"<letters>'"` 结尾（左侧栏锁定的音节），将其还原为对应的 T9 数字串。
pub fn unlock_trailing_syllable(input: &str) -> Option<String> {
    let without_quote = input.strip_suffix('\'')?;
    if without_quote.is_empty() {
        return None;
    }
    let bytes = without_quote.as_bytes();
    let mut start = bytes.len();
    while start > 0 && bytes[start - 1].is_ascii_lowercase() {
        start -= 1;
    }
    if start == bytes.len() {
        return None;
    }
    let locked = &without_quote[start..];
    let digits = encode_syllable(locked);
    if digits.is_empty() {
        return None;
    }
    let mut restored = String::with_capacity(input.len());
    restored.push_str(&without_quote[..start]);
    restored.push_str(&digits);
    Some(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::MemoryLexicon;
    use crate::session::{keysym, Key, Session};
    use crate::Engine;

    fn test_engine() -> Engine {
        let tsv = "\
ni hao\t你好\t90000\n\
mi hao\t秘号\t500\n\
wo men\t我们\t120000\n\
jin tian\t今天\t80000\n\
tian qi\t天气\t70000\n\
shu ru fa\t输入法\t60000\n\
wei xin\t微信\t75000\n\
zhong guo\t中国\t110000\n\
ni\t你\t90000\n\
mi\t米\t30000\n\
hao\t好\t85000\n\
wo\t我\t100000\n\
men\t们\t60000\n";
        let lex = MemoryLexicon::from_tsv_str(tsv).unwrap();
        Engine::new(
            std::sync::Arc::new(lex),
            std::sync::Arc::new(crate::lm::BigramLm::default()),
        )
    }

    #[test]
    fn t9_encode_and_graph_basic() {
        assert_eq!(encode_syllable("ni"), "64");
        assert_eq!(encode_syllable("hao"), "426");
        assert_eq!(encode_syllable("zhong"), "94664");
        let g = build_t9_graph("64426", true, false).unwrap();
        assert!(g.has_complete_path());
    }

    #[test]
    fn t9_engine_decodes_phrases_and_jianpin() {
        let engine = test_engine();
        let cands = engine.try_t9_input("64426").unwrap();
        assert_eq!(cands.first().map(|c| c.text.as_str()), Some("你好"));

        let cands = engine.try_t9_input("96636").unwrap();
        assert_eq!(cands.first().map(|c| c.text.as_str()), Some("我们"));

        let cands = engine.try_t9_input("7487832").unwrap();
        assert_eq!(cands.first().map(|c| c.text.as_str()), Some("输入法"));

        let cands = engine.try_t9_input("934946").unwrap();
        assert_eq!(cands.first().map(|c| c.text.as_str()), Some("微信"));

        // 短码简拼：96 -> 我们
        let cands = engine.try_t9_input("96").unwrap();
        assert!(cands.iter().take(5).any(|c| c.text == "我们"));
    }

    #[test]
    fn t9_session_syllable_pick_and_backspace_unlock() {
        let engine = test_engine();
        let mut session = Session::with_engine(&engine);
        session.set_t9(true);

        for d in "64426".bytes() {
            let f = session.key(&Key::press(u32::from(d)));
            assert!(f.handled);
        }
        assert_eq!(session.candidates().first().map(|c| c.text.as_str()), Some("你好"));
        let syls = session.t9_syllables();
        assert!(syls.contains(&"ni".to_string()));
        assert!(syls.contains(&"mi".to_string()));

        // 锁定首音节为 mi
        let _ = session.t9_pick_syllable("mi");
        assert_eq!(session.input(), "mi'426");
        assert!(session.candidates().first().is_some_and(|c| c.pinyin.starts_with("mi")));
        assert!(session.candidates().iter().any(|c| c.text == "秘号"));

        // 删掉 426，再退格解锁 mi' -> 64
        for _ in 0..3 {
            session.key(&Key::press(keysym::BACKSPACE));
        }
        assert_eq!(session.input(), "mi'");
        session.key(&Key::press(keysym::BACKSPACE));
        assert_eq!(session.input(), "64");

        // 小键盘 KP_2 不应进入 T9 组词
        session.reset(false);
        let kp = session.key(&Key::press(0xffb2));
        assert!(!kp.handled);
        assert!(!session.composing());
    }

    #[test]
    fn t9_real_lexicon_accuracy_and_latency() {
        let data_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../runtime/wowtype-data");
        let lex_path = data_dir.join("lexicon.tsv");
        if !lex_path.exists() {
            return;
        }
        let lex = MemoryLexicon::from_tsv_path_cached(&lex_path).unwrap();
        let words_lm = data_dir.join("words.lm");
        let lm: std::sync::Arc<dyn crate::lm::LanguageModel> = if words_lm.exists() {
            std::sync::Arc::new(crate::wordlm::WordLm::load(&words_lm).unwrap())
        } else {
            std::sync::Arc::new(crate::lm::BigramLm::default())
        };
        let engine = Engine::new(std::sync::Arc::new(lex), lm);
        let nnlm_path = data_dir.join("nnlm.bin");
        if nnlm_path.exists() {
            let _ = engine.load_nnlm(&nnlm_path);
        }

        let cases: &[(&str, &str)] = &[
            ("64426", "你好"),
            ("96636", "我们"),
            ("5468426", "今天"),
            ("7487832", "输入法"),
            ("934946", "微信"),
            ("94664486", "中国"),
            ("284269474", "不好意思"),
            ("5468426842674", "今天天气"),
            ("644", "你好"),
            ("96", "我们"),
            ("773", "输入法"),
            ("64'426", "你好"),
        ];

        let mut total_ms = 0.0_f64;
        let mut top1 = 0usize;
        let mut top5 = 0usize;
        for &(digits, expected) in cases {
            let t0 = std::time::Instant::now();
            let cands = engine.try_t9_input(digits).unwrap();
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            total_ms += ms;
            let pos = cands.iter().position(|c| c.text == expected);
            if pos == Some(0) {
                top1 += 1;
            }
            if pos.is_some_and(|i| i < 5) {
                top5 += 1;
            }
            let preview: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            println!("T9 {digits:14} -> expected={expected:4} rank={pos:?} ({ms:5.2}ms) top5={preview:?}");
        }
        let avg_ms = total_ms / cases.len() as f64;
        println!("T9 real-lexicon summary: top1={top1}/{} top5={top5}/{} avg={avg_ms:.2}ms", cases.len(), cases.len());
        assert!(top5 >= 10, "expected at least 10/12 top5 hits, got {top5}");
        assert!(avg_ms < 30.0, "expected avg latency < 30ms, got {avg_ms:.2}ms");
    }
}
