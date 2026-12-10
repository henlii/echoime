/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
//! 严格门控的 QWERTY 物理邻键与字母错序拼音纠错器。
//!
//! 设计原则：
//! - **零误伤硬门控**：只要原始输入能完整切分为标准普通话拼音音节（例如 `jiucuo` -> `jiu` + `cuo`），
//!   立刻返回空列表，绝不改动或干扰精确候选排序；
//! - **仅在破损拼音时介入**：当输入包含非法音节（例如邻键误触 `jiucup`、`womwn`、`shenmr`、`zhegr`，
//!   字母错序 `nihoa`、`mingtina`，或重复按键 `niihao`）时，在编辑距离 1（长串允许最多 2 处局部修复）内
//!   搜索最合理的合法拼音切分，供引擎向 Rime 临时查询纠错候选。

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// 标准普通话全拼合法音节表（含 `v` 替代 `ü` 及雾凇常用 `lv`/`nv`/`lve`/`nve`）。
const STANDARD_SYLLABLES: &[&str] = &[
    "a", "ai", "an", "ang", "ao",
    "ba", "bai", "ban", "bang", "bao", "bei", "ben", "beng", "bi", "bian", "biao", "bie", "bin", "bing", "bo", "bu",
    "ca", "cai", "can", "cang", "cao", "ce", "cei", "cen", "ceng", "cha", "chai", "chan", "chang", "chao", "che", "chen", "cheng", "chi", "chong", "chou", "chu", "chua", "chuai", "chuan", "chuang", "chui", "chun", "chuo", "ci", "cong", "cou", "cu", "cuan", "cui", "cun", "cuo",
    "da", "dai", "dan", "dang", "dao", "de", "dei", "den", "deng", "di", "dia", "dian", "diao", "die", "ding", "diu", "dong", "dou", "du", "duan", "dui", "dun", "duo",
    "e", "ei", "en", "eng", "er",
    "fa", "fan", "fang", "fei", "fen", "feng", "fiao", "fo", "fou", "fu",
    "ga", "gai", "gan", "gang", "gao", "ge", "gei", "gen", "geng", "gong", "gou", "gu", "gua", "guai", "guan", "guang", "gui", "gun", "guo",
    "ha", "hai", "han", "hang", "hao", "he", "hei", "hen", "heng", "hong", "hou", "hu", "hua", "huai", "huan", "huang", "hui", "hun", "huo",
    "ji", "jia", "jian", "jiang", "jiao", "jie", "jin", "jing", "jiong", "jiu", "ju", "juan", "jue", "jun",
    "ka", "kai", "kan", "kang", "kao", "ke", "kei", "ken", "keng", "kong", "kou", "ku", "kua", "kuai", "kuan", "kuang", "kui", "kun", "kuo",
    "la", "lai", "lan", "lang", "lao", "le", "lei", "leng", "li", "lia", "lian", "liang", "liao", "lie", "lin", "ling", "liu", "lo", "long", "lou", "lu", "luan", "lue", "lun", "luo", "lv", "lve",
    "ma", "mai", "man", "mang", "mao", "me", "mei", "men", "meng", "mi", "mian", "miao", "mie", "min", "ming", "miu", "mo", "mou", "mu",
    "na", "nai", "nan", "nang", "nao", "ne", "nei", "nen", "neng", "ni", "nian", "niang", "niao", "nie", "nin", "ning", "niu", "nong", "nou", "nu", "nuan", "nue", "nun", "nuo", "nv", "nve",
    "o", "ou",
    "pa", "pai", "pan", "pang", "pao", "pei", "pen", "peng", "pi", "pian", "piao", "pie", "pin", "ping", "po", "pou", "pu",
    "qi", "qia", "qian", "qiang", "qiao", "qie", "qin", "qing", "qiong", "qiu", "qu", "quan", "que", "qun",
    "ran", "rang", "rao", "re", "ren", "reng", "ri", "rong", "rou", "ru", "rua", "ruan", "rui", "run", "ruo",
    "sa", "sai", "san", "sang", "sao", "se", "sen", "seng", "sha", "shai", "shan", "shang", "shao", "she", "shei", "shen", "sheng", "shi", "shou", "shu", "shua", "shuai", "shuan", "shuang", "shui", "shun", "shuo", "si", "song", "sou", "su", "suan", "sui", "sun", "suo",
    "ta", "tai", "tan", "tang", "tao", "te", "tei", "teng", "ti", "tian", "tiao", "tie", "ting", "tong", "tou", "tu", "tuan", "tui", "tun", "tuo",
    "wa", "wai", "wan", "wang", "wei", "wen", "weng", "wo", "wu",
    "xi", "xia", "xian", "xiang", "xiao", "xie", "xin", "xing", "xiong", "xiu", "xu", "xuan", "xue", "xun",
    "ya", "yan", "yang", "yao", "ye", "yi", "yin", "ying", "yo", "yong", "you", "yu", "yuan", "yue", "yun",
    "za", "zai", "zan", "zang", "zao", "ze", "zei", "zen", "zeng", "zha", "zhai", "zhan", "zhang", "zhao", "zhe", "zhei", "zhen", "zheng", "zhi", "zhong", "zhou", "zhu", "zhua", "zhuai", "zhuan", "zhuang", "zhui", "zhun", "zhuo", "zi", "zong", "zou", "zu", "zuan", "zui", "zun", "zuo",
];

fn syllable_set() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| STANDARD_SYLLABLES.iter().copied().collect())
}

fn qwerty_neighbors(b: u8) -> &'static [u8] {
    match b {
        b'q' => b"wa",
        b'w' => b"qesa",
        b'e' => b"wrds",
        b'r' => b"etfd",
        b't' => b"rygf",
        b'y' => b"tuhg",
        b'u' => b"yijh",
        b'i' => b"uokj",
        b'o' => b"iplk",
        b'p' => b"ol",
        b'a' => b"qwsz",
        b's' => b"awedxz",
        b'd' => b"serfcx",
        b'f' => b"drtgvc",
        b'g' => b"ftyhbv",
        b'h' => b"gyujnb",
        b'j' => b"huikmn",
        b'k' => b"jiolm",
        b'l' => b"kop",
        b'z' => b"asx",
        b'x' => b"zsdc",
        b'c' => b"xdfv",
        b'v' => b"cfgb",
        b'b' => b"vghn",
        b'n' => b"bhjm",
        b'm' => b"njk",
        _ => b"",
    }
}

/// 若 `raw` 可完整切分为标准普通话拼音音节，返回最少音节数；否则返回 `None`。
pub fn min_valid_syllable_count(raw: &str) -> Option<usize> {
    let n = raw.len();
    if n == 0 || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let set = syllable_set();
    let mut dp = vec![usize::MAX; n + 1];
    dp[0] = 0;
    for i in 0..n {
        if dp[i] == usize::MAX {
            continue;
        }
        let max_len = (n - i).min(6);
        for len in 1..=max_len {
            if set.contains(&raw[i..i + len]) {
                dp[i + len] = dp[i + len].min(dp[i] + 1);
            }
        }
    }
    if dp[n] == usize::MAX {
        None
    } else {
        Some(dp[n])
    }
}

/// 判断原始拼音串是否已能完整切分为合法普通话全拼音节。
pub fn can_segment_valid_pinyin(raw: &str) -> bool {
    min_valid_syllable_count(raw).is_some()
}

/// 严格门控修复破损全拼输入，返回最多 2 条最优合法拼音候选。
///
/// - 若 `raw` 已是合法全拼（`can_segment_valid_pinyin(raw) == true`），直接返回空列表（零误伤）。
/// - 仅在无法完整切分为合法拼音时，按「相邻字母错序 → 重复按键去重 → QWERTY 邻键替换」优先级搜索编辑距离 1 的修复。
pub fn repair_broken_pinyin(raw: &str) -> Vec<String> {
    if raw.len() < 3 || raw.len() > 24 || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
    }
    if can_segment_valid_pinyin(raw) {
        return Vec::new();
    }

    let bytes = raw.as_bytes();
    let n = bytes.len();
    // candidate -> (edit_cost, syllable_count)
    let mut best: HashMap<String, (u8, usize)> = HashMap::new();
    let mut record = |cand: String, cost: u8| {
        if let Some(syls) = min_valid_syllable_count(&cand) {
            best.entry(cand)
                .and_modify(|e| {
                    if (cost, syls) < *e {
                        *e = (cost, syls);
                    }
                })
                .or_insert((cost, syls));
        }
    };

    // 1. 相邻字母错序（如 nihoa -> nihao, mingtina -> mingtian）
    for i in 0..n - 1 {
        if bytes[i] != bytes[i + 1] {
            let mut buf = bytes.to_vec();
            buf.swap(i, i + 1);
            if let Ok(s) = String::from_utf8(buf) {
                record(s, 1);
            }
        }
    }

    // 2. 重复误触去重（如 niihao -> nihao, zhongguoo -> zhongguo）
    for i in 0..n - 1 {
        if bytes[i] == bytes[i + 1] {
            let mut buf = Vec::with_capacity(n - 1);
            buf.extend_from_slice(&bytes[..i]);
            buf.extend_from_slice(&bytes[i + 1..]);
            if let Ok(s) = String::from_utf8(buf) {
                record(s, 1);
            }
        }
    }

    // 3. QWERTY 物理邻键单字替换（如 jiucup -> jiucuo, womwn -> women, shenmr -> shenme）
    for i in 0..n {
        for &nb in qwerty_neighbors(bytes[i]) {
            let mut buf = bytes.to_vec();
            buf[i] = nb;
            if let Ok(s) = String::from_utf8(buf) {
                record(s, 2);
            }
        }
    }

    let mut ranked: Vec<(String, (u8, usize))> = best.into_iter().collect();
    ranked.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| a.0.len().cmp(&b.0.len()))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.into_iter().take(2).map(|(s, _)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_pinyin_is_never_modified() {
        let valid_cases = [
            "jiucuo",
            "nihao",
            "zhongguo",
            "weixin",
            "shurufa",
            "xian",
            "fangan",
            "pingguo",
            "women",
            "shenme",
            "zhege",
            "mingtian",
            "xiexie",
            "diannao",
            "wenjian",
            "gongzuo",
        ];
        for raw in valid_cases {
            assert!(can_segment_valid_pinyin(raw), "expected valid pinyin: {raw}");
            assert!(
                repair_broken_pinyin(raw).is_empty(),
                "must NEVER mutate valid pinyin: {raw}"
            );
        }
    }

    #[test]
    fn broken_typos_are_repaired_accurately() {
        let cases = [
            ("jiucup", "jiucuo"),
            ("womwn", "women"),
            ("shenmr", "shenme"),
            ("zhegr", "zhege"),
            ("nihoa", "nihao"),
            ("pungguo", "pingguo"),
            ("xiexiw", "xiexie"),
            ("mingtiam", "mingtian"),
            ("shurufq", "shurufa"),
            ("gongzup", "gongzuo"),
            ("niihao", "nihao"),
            ("diannqo", "diannao"),
            ("wenjiah", "wenjian"),
        ];
        for (typo, expected) in cases {
            let repairs = repair_broken_pinyin(typo);
            assert!(
                repairs.iter().any(|r| r == expected),
                "expected {typo} -> {expected}, got {repairs:?}"
            );
        }
    }
}
