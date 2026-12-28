/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 独立高频简拼优先索引（对标 WeType `bwcjpmac_jianpin.bin` 思路）：
 * - 零运行时磁盘 I/O，随库内嵌，Windows / Android 双端行为完全一致；
 * - 仅用于纯 2~4 字母简拼输入时纠偏百科/书面词频对现代口语与科技词的压制；
 * - 在 `promote_key_picks` 与持久化纠偏之前生效，用户个人学习永远高于静态先验。
 */
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct JianpinEntry {
    pub word: &'static str,
    pub pinyin: &'static str,
    pub boost: f64,
}

pub struct JianpinPriority {
    by_key: HashMap<&'static str, Vec<JianpinEntry>>,
}

const BUILTIN_TSV: &str = include_str!("../data/jianpin_priority.tsv");
static GLOBAL: OnceLock<JianpinPriority> = OnceLock::new();

impl JianpinPriority {
    pub fn global() -> &'static Self {
        GLOBAL.get_or_init(|| Self::parse(BUILTIN_TSV))
    }

    fn parse(text: &'static str) -> Self {
        let mut by_key: HashMap<&'static str, Vec<JianpinEntry>> = HashMap::new();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut cols = line.split('\t');
            let (Some(key), Some(word), Some(pinyin), Some(boost_str)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            if !(2..=4).contains(&key.len()) || !key.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }
            let Ok(boost) = boost_str.parse::<f64>() else {
                continue;
            };
            if !boost.is_finite() || boost <= 0.0 {
                continue;
            }
            by_key.entry(key).or_default().push(JianpinEntry {
                word,
                pinyin,
                boost: boost.min(6.0),
            });
        }
        Self { by_key }
    }

    pub fn lookup(&self, key: &str) -> &[JianpinEntry] {
        self.by_key.get(key).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn key_count(&self) -> usize {
        self.by_key.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_jianpin_priority_loads_key_entries() {
        let idx = JianpinPriority::global();
        assert!(idx.key_count() >= 100, "简拼优先表键数过少: {}", idx.key_count());
        assert!(idx.lookup("wx").iter().any(|e| e.word == "微信"));
        assert!(idx.lookup("jtb").iter().any(|e| e.word == "剪贴板"));
        assert!(idx.lookup("dsj").iter().any(|e| e.word == "大数据"));
        assert!(idx.lookup("xzy").iter().any(|e| e.word == "先这样"));
    }
}
