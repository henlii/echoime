//! 词级二元语言模型（紧凑二进制格式，`wowtype-lmbuild` 从语料训练）。
//!
//! 和 [`crate::lm::BigramLm`] 不同，这里的分数是**相对一元的提升**：
//! `ln P(cur | prev) - ln P(cur)`。词本身有多常用已经由词库词频管了（束搜索里的 lexical），
//! 语言模型只负责「这两个词连着出现是不是比各自随便出现更常见」，不重复计一元。
//!
//! P(cur | prev) 用绝对折扣插值：`max(c - d, 0) / H(prev) + λ(prev) · P(cur)`，
//! 没见过的搭配就是 `ln λ(prev)`（≤ 0，常接各种词的 prev 罚得轻）；模型里没有的词给 0。
//!
//! 文件格式（小端）：
//!
//! ```text
//! "WTLM" u32 版本=1
//! u32 词数 n  u32 二元组数 m
//! n × { u8 字节长 + UTF-8 }        词表，0 号是 <s>
//! n × f32  ln λ(prev)
//! (n+1) × u32  每个 prev 的二元组起点
//! m × u32  cur 编号（同一 prev 内升序）
//! m × f32  分数
//! ```
//!
//! 版本标记（见 [`crate::datamark`]）：官方发布的模型词表 1 号词是 `wowtype-data: words.lm <版本> <来源>`，
//! 没有搭配、回退分 0（λ = 1）。格式版本还是 1：0.4.0 及以前的读取代码把它当成一个普通的词，
//! 输入里永远打不出这样的词，查不到它，读新文件照常；这里读到时把它认成标记、不放进词表的查找。
//! 加标记以前发布的 lm-2026.11.09 没有这个词，按字节数认（[`crate::datamark::LEGACY_OFFICIAL_LM`]）。
//! 训练完用 [`set_data_marker`] 加标记（`tools/datamark.py stamp` 是同样的做法）。

use std::path::Path;

use anyhow::{bail, Context, Result};

use crate::datamark::{self, DataMarker};
use crate::lm::LanguageModel;

pub const MAGIC: &[u8; 4] = b"WTLM";
pub const VERSION: u32 = 1;
/// 带紧凑三元表扩展的语言模型版本（完全向后兼容 v1 文件）。
pub const VERSION_TRIGRAM: u32 = 2;
pub const BOS: &str = "<s>";

/// 模型里没有的词，回退分最低给到这里（自然对数）。
/// 实测（rime-ice + words.lm）：不设下限时中低频词 top1 82.5%、整句 84.8%，−1.5 时 87.8%、86.2%；
/// 再高（−0.5）中低频 88.8%，但整句回落到 84.8%、简拼也降。设成 0 以前出过「分崩离兮」。
pub const OOV_FLOOR: f64 = -1.5;
const EMPTY_SLOT: u32 = 0;

pub struct WordLm {
    /// 词 -> 编号的开放寻址表：存「编号 + 1」，0 是空位。和词本身分开放，
    /// 束搜索每次查词不用为 String 分配内存、算 SipHash（#227）
    slots: Vec<u32>,
    /// 词表的字连成一整块，第 i 个词是 `word_bytes[word_end[i-1]..word_end[i]]`（#233：几十万个
    /// String 各一次堆分配，比字本身多占好几倍）
    word_bytes: Vec<u8>,
    word_end: Vec<u32>,
    backoff: Vec<f32>,
    starts: Vec<u32>,
    curs: Vec<u32>,
    scores: Vec<f32>,
    /// v2 三元表（按 `(pair_key, cur)` 升序排列，`pair_key = (prev2 << 32) | prev1`）。v1 文件为空。
    tri_keys: Vec<u64>,
    tri_curs: Vec<u32>,
    tri_scores: Vec<f32>,
    marker: Option<DataMarker>,
}

impl WordLm {
    /// 从文件读。边读边放进最后的数组，不先把整个文件读进内存（#233：38 MB 的模型以前载入时
    /// 要多占一份文件大小的内存）。
    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref();
        let file = std::fs::File::open(path).with_context(|| format!("读取 {}", path.display()))?;
        let mut reader = std::io::BufReader::with_capacity(1 << 16, file);
        Self::parse(&mut reader).with_context(|| format!("解析 {}", path.display()))
    }

    pub fn from_bytes(mut data: &[u8]) -> Result<Self> {
        Self::parse(&mut data)
    }

    fn parse(r: &mut impl std::io::Read) -> Result<Self> {
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic).context("文件截断")?;
        if &magic != MAGIC {
            bail!("不是 WowType 词级语言模型");
        }
        let version = read_u32(r)?;
        if version != VERSION && version != VERSION_TRIGRAM {
            bail!("版本 {version} 不认识");
        }
        let n = read_u32(r)? as usize;
        let m = read_u32(r)? as usize;
        let mut word_bytes = Vec::new();
        let mut word_end = Vec::with_capacity(n.min(1 << 20));
        let mut marker = None;
        for i in 0..n {
            let mut len = [0u8; 1];
            r.read_exact(&mut len).context("文件截断")?;
            let start = word_bytes.len();
            word_bytes.resize(start + usize::from(len[0]), 0);
            r.read_exact(&mut word_bytes[start..]).context("文件截断")?;
            let w = std::str::from_utf8(&word_bytes[start..]).context("词表不是 UTF-8")?;
            if i == 1 && w.starts_with(datamark::KEY) {
                // 版本标记：不当词查（下面建查找表时跳过它）
                marker = DataMarker::parse(w);
            }
            word_end.push(u32::try_from(word_bytes.len()).context("词表太大")?);
        }
        word_bytes.shrink_to_fit();
        let word_at = |i: usize| {
            let start = if i == 0 { 0 } else { word_end[i - 1] as usize };
            &word_bytes[start..word_end[i] as usize]
        };
        let mut slot_count = 1usize;
        while slot_count < n.saturating_mul(2).max(2) {
            slot_count = slot_count.checked_mul(2).context("词表太大")?;
        }
        let mut slots = vec![EMPTY_SLOT; slot_count];
        for id in 0..n {
            let word = word_at(id);
            // 版本标记留在词表里（搭配的编号不变），但不进查找表
            if id == 1 && word.starts_with(datamark::KEY.as_bytes()) {
                continue;
            }
            let mut slot = hash_bytes(word) as usize & (slot_count - 1);
            loop {
                let stored = slots[slot];
                // 空位放下；同一个词出现两次时用后面的编号（和原来 HashMap::insert 一样）
                if stored == EMPTY_SLOT || word_at(stored as usize - 1) == word {
                    slots[slot] = id as u32 + 1;
                    break;
                }
                slot = (slot + 1) & (slot_count - 1);
            }
        }
        let backoff = read_f32s(r, n)?;
        let starts = read_u32s(r, n + 1)?;
        let curs = read_u32s(r, m)?;
        let scores = read_f32s(r, m)?;
        if starts.last().copied() != Some(m as u32) || starts.windows(2).any(|w| w[0] > w[1]) {
            bail!("二元组索引坏了");
        }
        if curs.iter().any(|&c| c as usize >= n) {
            bail!("二元组词编号越界");
        }
        if backoff.iter().any(|v| !v.is_finite()) || scores.iter().any(|v| !v.is_finite()) {
            bail!("二元组分数或回退值非法");
        }
        let (tri_keys, tri_curs, tri_scores) = if version == VERSION_TRIGRAM {
            let t = read_u32(r)? as usize;
            let keys = read_u64s(r, t)?;
            let t_curs = read_u32s(r, t)?;
            let t_scores = read_f32s(r, t)?;
            // 校验三元表按 (pair_key, cur) 严格升序、分数有限且词编号合法
            if t_curs.iter().any(|&c| c as usize >= n)
                || keys
                    .iter()
                    .any(|&k| ((k >> 32) as usize) >= n || ((k & 0xffff_ffff) as usize) >= n)
            {
                bail!("三元组词编号越界");
            }
            if t_scores.iter().any(|s| !s.is_finite()) {
                bail!("三元组分数非法");
            }
            for i in 1..t {
                if (keys[i - 1], t_curs[i - 1]) >= (keys[i], t_curs[i]) {
                    bail!("三元组索引未按严格升序排列");
                }
            }
            (keys, t_curs, t_scores)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let mut rest = Vec::new();
        r.read_to_end(&mut rest)?;
        if !rest.is_empty() {
            bail!("文件末尾多了 {} 字节", rest.len());
        }
        Ok(Self {
            slots,
            word_bytes,
            word_end,
            backoff,
            starts,
            curs,
            scores,
            tri_keys,
            tri_curs,
            tri_scores,
            marker,
        })
    }

    /// 第 i 个词的字。
    fn word_bytes(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.word_end[i - 1] as usize };
        &self.word_bytes[start..self.word_end[i] as usize]
    }

    /// 词表里的版本标记（官方发布的模型才有；加标记以前的 lm-2026.11.09 没有）。
    pub fn data_marker(&self) -> Option<&DataMarker> {
        self.marker.as_ref()
    }

    pub fn words(&self) -> usize {
        self.word_end.len()
    }

    pub fn bigrams(&self) -> usize {
        self.curs.len()
    }

    pub fn trigrams(&self) -> usize {
        self.tri_keys.len()
    }

    fn triple(&self, prev2: u32, prev1: u32, cur: u32) -> Option<f32> {
        if self.tri_keys.is_empty() {
            return None;
        }
        let key = (u64::from(prev2) << 32) | u64::from(prev1);
        let lo = self.tri_keys.partition_point(|&k| k < key);
        if lo >= self.tri_keys.len() || self.tri_keys[lo] != key {
            return None;
        }
        let hi = lo + self.tri_keys[lo..].partition_point(|&k| k == key);
        self.tri_curs[lo..hi]
            .binary_search(&cur)
            .ok()
            .map(|off| self.tri_scores[lo + off])
    }

    fn pair(&self, prev: u32, cur: u32) -> Option<f32> {
        let (a, b) = (
            self.starts[prev as usize] as usize,
            self.starts[prev as usize + 1] as usize,
        );
        let row = &self.curs[a..b];
        row.binary_search(&cur).ok().map(|i| self.scores[a + i])
    }

    fn id(&self, word: &str) -> Option<u32> {
        let mask = self.slots.len() - 1;
        let mut slot = hash_word(word) as usize & mask;
        loop {
            let stored = self.slots[slot];
            if stored == EMPTY_SLOT {
                return None;
            }
            let id = stored - 1;
            if self.word_bytes(id as usize) == word.as_bytes() {
                return Some(id);
            }
            slot = (slot + 1) & mask;
        }
    }
}

fn hash_word(word: &str) -> u64 {
    hash_bytes(word.as_bytes())
}

fn hash_bytes(word: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in word {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

impl LanguageModel for WordLm {
    fn score(&self, prev: Option<&str>, cur: &str) -> f64 {
        // 前一个词不在模型里：没有可用的信息，给 0
        let Some(p) = self.id(prev.unwrap_or(BOS)) else {
            return 0.0;
        };
        let Some(c) = self.id(cur) else {
            return (self.backoff[p as usize] as f64).max(OOV_FLOOR);
        };
        match self.pair(p, c) {
            Some(s) => s as f64,
            None => self.backoff[p as usize] as f64,
        }
    }

    fn score_trigram(&self, prev2: Option<&str>, prev1: Option<&str>, cur: &str) -> f64 {
        if !self.tri_keys.is_empty() {
            if let (Some(p2_s), Some(p1_s)) = (prev2, prev1) {
                if let (Some(p2), Some(p1), Some(c)) = (self.id(p2_s), self.id(p1_s), self.id(cur))
                {
                    if let Some(s) = self.triple(p2, p1, c) {
                        return f64::from(s);
                    }
                }
            }
        }
        self.score(prev1, cur)
    }

    fn top_next_trigram_only(&self, prev2: &str, prev1: &str, limit: usize) -> Vec<(String, f64)> {
        if limit == 0 || self.tri_keys.is_empty() {
            return Vec::new();
        }
        let (Some(p2), Some(p1)) = (self.id(prev2), self.id(prev1)) else {
            return Vec::new();
        };
        let key = (u64::from(p2) << 32) | u64::from(p1);
        let lo = self.tri_keys.partition_point(|&k| k < key);
        if lo >= self.tri_keys.len() || self.tri_keys[lo] != key {
            return Vec::new();
        }
        let hi = lo + self.tri_keys[lo..].partition_point(|&k| k == key);
        // 与 top_next_prob 保持一致的出度先验量纲，避免冷僻高 PMI 词压过常用词
        let mut tri: Vec<(u32, f64)> = (lo..hi)
            .filter_map(|i| {
                let cid = self.tri_curs[i];
                if cid == 0 {
                    return None;
                }
                let deg = self.starts[cid as usize + 1] - self.starts[cid as usize];
                let score = f64::from(self.tri_scores[i])
                    + 0.85 * (f64::from(deg) + 1.0).ln()
                    + 0.8;
                Some((cid, score))
            })
            .collect();
        tri.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut out: Vec<(String, f64)> = Vec::with_capacity(limit.min(tri.len()));
        for (cid, sc) in tri {
            if let Ok(w) = std::str::from_utf8(self.word_bytes(cid as usize)) {
                if w != BOS {
                    out.push((w.to_string(), sc));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        out
    }

    fn top_next_trigram(&self, prev2: &str, prev1: &str, limit: usize) -> Vec<(String, f64)> {
        if limit == 0 {
            return Vec::new();
        }
        let mut out = self.top_next_trigram_only(prev2, prev1, limit);
        if out.len() < limit {
            for (w, sc) in self.top_next_prob(prev1, limit) {
                if !out.iter().any(|(ew, _)| ew == &w) {
                    out.push((w, sc));
                    if out.len() >= limit {
                        break;
                    }
                }
            }
        }
        out
    }

    fn knows_word(&self, word: &str) -> Option<bool> {
        Some(self.id(word).is_some())
    }

    fn has_bigram(&self, prev: &str, cur: &str) -> bool {
        match (self.id(prev), self.id(cur)) {
            (Some(p), Some(c)) => self.pair(p, c).is_some(),
            _ => false,
        }
    }

    fn top_next(&self, prev: &str, limit: usize) -> Vec<(String, f64)> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(p) = self.id(prev) else {
            return Vec::new();
        };
        let (a, b) = (
            self.starts[p as usize] as usize,
            self.starts[p as usize + 1] as usize,
        );
        if a >= b {
            return Vec::new();
        }
        let mut idx: Vec<(u32, f32)> = (a..b)
            .map(|i| (self.curs[i], self.scores[i]))
            .collect();
        let cmp = |x: &(u32, f32), y: &(u32, f32)| {
            y.1.total_cmp(&x.1)
                .then_with(|| self.word_bytes(x.0 as usize).cmp(self.word_bytes(y.0 as usize)))
        };
        if idx.len() > limit {
            idx.select_nth_unstable_by(limit, cmp);
            idx.truncate(limit);
        }
        idx.sort_by(cmp);
        idx.into_iter()
            .map(|(cur, sc)| {
                (
                    String::from_utf8_lossy(self.word_bytes(cur as usize)).into_owned(),
                    sc as f64,
                )
            })
            .collect()
    }

    fn top_next_prob(&self, prev: &str, limit: usize) -> Vec<(String, f64)> {
        if limit == 0 {
            return Vec::new();
        }
        let Some(p) = self.id(prev) else {
            return Vec::new();
        };
        let (a, b) = (
            self.starts[p as usize] as usize,
            self.starts[p as usize + 1] as usize,
        );
        if a >= b {
            return Vec::new();
        }
        let mut idx: Vec<(u32, f64)> = (a..b)
            .map(|i| {
                let cur = self.curs[i];
                let deg = self.starts[cur as usize + 1] - self.starts[cur as usize];
                let score = f64::from(self.scores[i]) + 0.85 * (f64::from(deg) + 1.0).ln();
                (cur, score)
            })
            .collect();
        let cmp = |x: &(u32, f64), y: &(u32, f64)| {
            y.1.total_cmp(&x.1)
                .then_with(|| self.word_bytes(x.0 as usize).cmp(self.word_bytes(y.0 as usize)))
        };
        if idx.len() > limit {
            idx.select_nth_unstable_by(limit, cmp);
            idx.truncate(limit);
        }
        idx.sort_by(cmp);
        idx.into_iter()
            .map(|(cur, sc)| {
                (
                    String::from_utf8_lossy(self.word_bytes(cur as usize)).into_owned(),
                    sc,
                )
            })
            .collect()
    }
}

fn read_u32(r: &mut impl std::io::Read) -> Result<u32> {
    let mut buf = [0u8; 4];
    r.read_exact(&mut buf).context("文件截断")?;
    Ok(u32::from_le_bytes(buf))
}

/// 读 n 个小端的 4 字节数，一小块一小块地转好放进最后的数组，不经过整份字节的副本。
fn read_words<T>(
    r: &mut impl std::io::Read,
    n: usize,
    conv: impl Fn([u8; 4]) -> T,
) -> Result<Vec<T>> {
    // 流的长度没法先知道：一次最多先开 1M 个，截断的文件不会因为头里写了个大数就先要几 GB
    let mut out = Vec::with_capacity(n.min(1 << 20));
    let mut chunk = [0u8; 1 << 14];
    let mut left = n;
    while left > 0 {
        let take = left.min(chunk.len() / 4);
        r.read_exact(&mut chunk[..take * 4]).context("文件截断")?;
        out.extend(
            chunk[..take * 4]
                .chunks_exact(4)
                .map(|c| conv([c[0], c[1], c[2], c[3]])),
        );
        left -= take;
    }
    Ok(out)
}

fn read_u32s(r: &mut impl std::io::Read, n: usize) -> Result<Vec<u32>> {
    read_words(r, n, u32::from_le_bytes)
}

fn read_f32s(r: &mut impl std::io::Read, n: usize) -> Result<Vec<f32>> {
    read_words(r, n, f32::from_le_bytes)
}

fn read_u64s(r: &mut impl std::io::Read, n: usize) -> Result<Vec<u64>> {
    let mut out = Vec::with_capacity(n.min(1 << 20));
    let mut chunk = [0u8; 1 << 14];
    let mut left = n;
    while left > 0 {
        let take = left.min(chunk.len() / 8);
        r.read_exact(&mut chunk[..take * 8]).context("文件截断")?;
        out.extend(chunk[..take * 8].chunks_exact(8).map(|c| {
            u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]])
        }));
        left -= take;
    }
    Ok(out)
}

struct Reader<'a> {
    d: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).context("文件截断")?;
        let s = self.d.get(self.at..end).context("文件截断")?;
        self.at = end;
        Ok(s)
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u32s(&mut self, n: usize) -> Result<Vec<u32>> {
        let bytes = n.checked_mul(4).context("文件截断")?;
        let b = self.take(bytes)?;
        Ok(b.chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }
    fn u64s(&mut self, n: usize) -> Result<Vec<u64>> {
        let bytes = n.checked_mul(8).context("文件截断")?;
        let b = self.take(bytes)?;
        Ok(b.chunks_exact(8)
            .map(|c| u64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
            .collect())
    }
}

/// 给模型文件加上（或换掉）版本标记：词表 1 号插入标记，原来 1 号及以后的词编号加一；
/// 已经有标记时只换掉那个词。同时支持 v1 与 v2（带三元表）格式，原版本不变。
pub fn set_data_marker(data: &[u8], marker: &DataMarker) -> Result<Vec<u8>> {
    let body = marker.body();
    if body.len() > 255 {
        bail!("标记太长（{} 字节，最多 255）", body.len());
    }
    let mut r = Reader { d: data, at: 0 };
    if r.take(4)? != MAGIC {
        bail!("不是 WowType 词级语言模型");
    }
    let version = r.u32()?;
    if version != VERSION && version != VERSION_TRIGRAM {
        bail!("版本 {version} 不认识");
    }
    let n = r.u32()? as usize;
    let m = r.u32()? as usize;
    if n == 0 {
        bail!("词表是空的（没有 <s>）");
    }
    let mut words = Vec::with_capacity(n);
    for _ in 0..n {
        let len = r.take(1)?[0] as usize;
        words.push(r.take(len)?);
    }
    let backoff_bytes = n.checked_mul(4).context("词表太大")?;
    let backoff = r.take(backoff_bytes)?;
    let starts_len = n.checked_add(1).context("词表太大")?;
    let starts = r.u32s(starts_len)?;
    let curs = r.u32s(m)?;
    let scores_bytes = m.checked_mul(4).context("二元组数太大")?;
    let scores = r.take(scores_bytes)?;
    if curs.iter().any(|&c| c as usize >= n) {
        bail!("二元组词编号越界");
    }
    let tri_part = if version == VERSION_TRIGRAM {
        let t = r.u32()? as usize;
        let t_keys = r.u64s(t)?;
        let t_curs = r.u32s(t)?;
        let t_scores_bytes = t.checked_mul(4).context("三元组数太大")?;
        let t_scores = r.take(t_scores_bytes)?;
        if t_curs.iter().any(|&c| c as usize >= n)
            || t_keys
                .iter()
                .any(|&k| ((k >> 32) as usize) >= n || ((k & 0xffff_ffff) as usize) >= n)
        {
            bail!("三元组词编号越界");
        }
        Some((t, t_keys, t_curs, t_scores))
    } else {
        None
    };
    if r.at != data.len() {
        bail!("文件末尾多了 {} 字节", data.len() - r.at);
    }
    let has = n > 1 && words[1].starts_with(datamark::KEY.as_bytes());
    if !has && n >= u32::MAX as usize {
        bail!("词表已达上限，无法插入版本标记");
    }

    let mut out = Vec::with_capacity(data.len() + body.len() + 16);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&((n + usize::from(!has)) as u32).to_le_bytes());
    out.extend_from_slice(&(m as u32).to_le_bytes());
    for (i, w) in words.iter().enumerate() {
        if i == 1 && has {
            continue;
        }
        out.push(w.len() as u8);
        out.extend_from_slice(w);
        if i == 0 {
            out.push(body.len() as u8);
            out.extend_from_slice(body.as_bytes());
        }
    }
    out.extend_from_slice(&backoff[..4]);
    if !has {
        out.extend_from_slice(&0f32.to_le_bytes());
    }
    out.extend_from_slice(&backoff[4..]);
    for (i, s) in starts.iter().enumerate() {
        out.extend_from_slice(&s.to_le_bytes());
        if i == 1 && !has {
            out.extend_from_slice(&s.to_le_bytes()); // 标记那一行是空的
        }
    }
    for &c in &curs {
        let c = if has || c == 0 { c } else { c + 1 };
        out.extend_from_slice(&c.to_le_bytes());
    }
    out.extend_from_slice(scores);
    if let Some((t, t_keys, t_curs, t_scores)) = tri_part {
        out.extend_from_slice(&(t as u32).to_le_bytes());
        let shift = |id: u32| if has || id == 0 { id } else { id + 1 };
        for &k in &t_keys {
            let p2 = shift((k >> 32) as u32);
            let p1 = shift((k & 0xffff_ffff) as u32);
            let nk = (u64::from(p2) << 32) | u64::from(p1);
            out.extend_from_slice(&nk.to_le_bytes());
        }
        for &c in &t_curs {
            out.extend_from_slice(&shift(c).to_le_bytes());
        }
        out.extend_from_slice(t_scores);
    }
    Ok(out)
}

/// 训练用：一元、二元计数 -> 模型文件。
pub struct Counts {
    /// 词表（0 号是 `<s>`）。
    pub words: Vec<String>,
    /// 每个词出现的次数（`<s>` 是句子数）。
    pub unigram: Vec<u64>,
    /// 每个词后面接了多少次别的词（含没进 `bigram` 的搭配），用来算折扣后剩下的概率。
    pub history: Vec<u64>,
    /// (prev << 32 | cur, 次数)。可以只给次数够 `min_count` 的。
    pub bigram: Vec<(u64, u32)>,
}

/// 训练参数。
#[derive(Clone, Copy, Debug)]
pub struct BuildConfig {
    /// 至少出现几次的搭配才存。
    pub min_count: u32,
    /// 最多存多少个搭配（按次数从多到少取）。
    pub max_bigrams: usize,
    /// 绝对折扣。
    pub discount: f64,
    /// 分数上限（自然对数），免得罕见词对把分数拉得太高。
    pub max_score: f64,
    /// 不在任何搭配里的词，至少出现几次才进词表。
    pub min_unigram: u64,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            min_count: 3,
            max_bigrams: 4_000_000,
            discount: 0.75,
            max_score: 6.0,
            min_unigram: 20,
        }
    }
}

/// 把计数写成 v1 模型文件，返回 (字节, 词数, 二元组数)。
pub fn build(counts: &Counts, config: BuildConfig) -> Result<(Vec<u8>, usize, usize)> {
    let (bytes, n, m, _) = build_inner(counts, None, 0, config)?;
    Ok((bytes, n, m))
}

/// 把一元、二元与三元计数 `(prev2, prev1, cur, count)` 写成 v2（`WTLM v2`）模型文件，
/// 返回 `(字节, 词数, 二元组数, 三元组数)`。
pub fn build_v2(
    counts: &Counts,
    trigrams: &[(u32, u32, u32, u32)],
    max_trigrams: usize,
    config: BuildConfig,
) -> Result<(Vec<u8>, usize, usize, usize)> {
    build_inner(counts, Some(trigrams), max_trigrams, config)
}

fn build_inner(
    counts: &Counts,
    trigrams: Option<&[(u32, u32, u32, u32)]>,
    max_trigrams: usize,
    config: BuildConfig,
) -> Result<(Vec<u8>, usize, usize, usize)> {
    let n_all = counts.words.len();
    let history = &counts.history;
    let mut kept: Vec<(u64, u32)> = counts
        .bigram
        .iter()
        .filter(|e| e.1 >= config.min_count)
        .copied()
        .collect();
    if kept.len() > config.max_bigrams {
        kept.select_nth_unstable_by(config.max_bigrams, |a, b| b.1.cmp(&a.1));
        kept.truncate(config.max_bigrams);
    }
    // 先归并、过滤并确定性裁剪三元组，再据此标记词表活跃词，避免重复低频条误丢或被裁词膨胀词表
    let kept_tri: Vec<((usize, usize, usize), u64)> = if let Some(tris) = trigrams {
        let mut merged: std::collections::HashMap<(usize, usize, usize), u64> =
            std::collections::HashMap::new();
        for &(p2, p1, c, cnt) in tris {
            let (p2, p1, c) = (p2 as usize, p1 as usize, c as usize);
            if p2 >= n_all || p1 >= n_all || c >= n_all {
                continue;
            }
            *merged.entry((p2, p1, c)).or_insert(0) += u64::from(cnt);
        }
        let mut kept_t: Vec<((usize, usize, usize), u64)> = merged
            .into_iter()
            .filter(|&(_, cnt)| cnt >= u64::from(config.min_count))
            .collect();
        if kept_t.len() > max_trigrams {
            let cmp = |a: &((usize, usize, usize), u64), b: &((usize, usize, usize), u64)| {
                b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0))
            };
            kept_t.select_nth_unstable_by(max_trigrams, cmp);
            kept_t.truncate(max_trigrams);
        }
        kept_t
    } else {
        Vec::new()
    };

    // 只留在搭配里出现过、或者自己够常见的词，重新编号（<s> 永远是 0）
    let mut in_pair = vec![false; n_all];
    for &(key, _) in &kept {
        in_pair[(key >> 32) as usize] = true;
        in_pair[(key & 0xffff_ffff) as usize] = true;
    }
    for &((p2, p1, c), _) in &kept_tri {
        in_pair[p2] = true;
        in_pair[p1] = true;
        in_pair[c] = true;
    }
    let mut remap = vec![u32::MAX; n_all];
    let mut words = Vec::new();
    for (i, w) in counts.words.iter().enumerate() {
        if i == 0 || in_pair[i] || counts.unigram[i] >= config.min_unigram.max(1) {
            if w.len() > 255 {
                continue;
            }
            remap[i] = words.len() as u32;
            words.push(i);
        }
    }
    let total: f64 = counts.unigram.iter().skip(1).sum::<u64>() as f64;
    if total <= 0.0 {
        bail!("语料里没有一个词");
    }
    let vocab = words.len() as f64;
    let p_uni = |i: usize| (counts.unigram[i] as f64 + 0.5) / (total + 0.5 * vocab);

    let mut rows: Vec<Vec<(u32, f32)>> = vec![Vec::new(); words.len()];
    let mut mass = vec![0.0f64; n_all];
    let mut bigram_counts: std::collections::HashMap<(usize, usize), u32> =
        std::collections::HashMap::new();
    for &(key, c) in &kept {
        let (p, q) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
        if remap[p] == u32::MAX || remap[q] == u32::MAX {
            continue;
        }
        mass[p] += (c as f64 - config.discount).max(0.0);
        bigram_counts.insert((p, q), c);
    }
    let lambda: Vec<f64> = (0..n_all)
        .map(|p| {
            if history[p] == 0 {
                1.0
            } else {
                (1.0 - mass[p] / history[p] as f64).clamp(1e-6, 1.0)
            }
        })
        .collect();
    let p_bigram = |p: usize, q: usize| -> f64 {
        let pu = p_uni(q);
        if let Some(&c) = bigram_counts.get(&(p, q)) {
            if history[p] > 0 {
                return (c as f64 - config.discount).max(0.0) / history[p] as f64 + lambda[p] * pu;
            }
        }
        lambda[p] * pu
    };
    for &(key, c) in &kept {
        let (p, q) = ((key >> 32) as usize, (key & 0xffff_ffff) as usize);
        if remap[p] == u32::MAX || remap[q] == u32::MAX {
            continue;
        }
        let pu = p_uni(q);
        let prob = if history[p] > 0 {
            (c as f64 - config.discount).max(0.0) / history[p] as f64 + lambda[p] * pu
        } else {
            lambda[p] * pu
        };
        let score = (prob / pu).ln().min(config.max_score);
        rows[remap[p] as usize].push((remap[q], score as f32));
    }

    let version = if trigrams.is_some() {
        VERSION_TRIGRAM
    } else {
        VERSION
    };
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&(words.len() as u32).to_le_bytes());
    let m: usize = rows.iter().map(Vec::len).sum();
    out.extend_from_slice(&(m as u32).to_le_bytes());
    for &i in &words {
        let w = counts.words[i].as_bytes();
        out.push(w.len() as u8);
        out.extend_from_slice(w);
    }
    for &i in &words {
        out.extend_from_slice(&(lambda[i].ln() as f32).to_le_bytes());
    }
    let mut start = 0u32;
    out.extend_from_slice(&start.to_le_bytes());
    for row in rows.iter_mut() {
        row.sort_by_key(|e| e.0);
        start += row.len() as u32;
        out.extend_from_slice(&start.to_le_bytes());
    }
    for row in &rows {
        for &(c, _) in row {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    for row in &rows {
        for &(_, s) in row {
            out.extend_from_slice(&s.to_le_bytes());
        }
    }

    let mut t_count = 0usize;
    if trigrams.is_some() {
        let kept_tri: Vec<((usize, usize, usize), u64)> = kept_tri
            .into_iter()
            .filter(|&((p2, p1, c), _)| {
                remap[p2] != u32::MAX && remap[p1] != u32::MAX && remap[c] != u32::MAX
            })
            .collect();
        let mut pair_sum: std::collections::HashMap<(usize, usize), u64> =
            std::collections::HashMap::new();
        let mut pair_mass: std::collections::HashMap<(usize, usize), f64> =
            std::collections::HashMap::new();
        for &((p2, p1, _), cnt) in &kept_tri {
            *pair_sum.entry((p2, p1)).or_insert(0) += cnt;
            *pair_mass.entry((p2, p1)).or_insert(0.0) += (cnt as f64 - config.discount).max(0.0);
        }
        let mut tri_entries: Vec<(u64, u32, f32)> = Vec::with_capacity(kept_tri.len());
        for ((p2, p1, c), cnt) in kept_tri {
            let sum = *pair_sum.get(&(p2, p1)).unwrap_or(&cnt);
            let bg_cnt = u64::from(*bigram_counts.get(&(p2, p1)).unwrap_or(&0));
            let denom = sum.max(bg_cnt).max(1) as f64;
            let mass_p = *pair_mass.get(&(p2, p1)).unwrap_or(&0.0);
            let lam = (1.0 - mass_p / denom).clamp(1e-6, 1.0);
            let p_bg = p_bigram(p1, c);
            let p_tri = (cnt as f64 - config.discount).max(0.0) / denom + lam * p_bg;
            let score = (p_tri / p_uni(c))
                .ln()
                .clamp(-config.max_score, config.max_score) as f32;
            let pair_key = (u64::from(remap[p2]) << 32) | u64::from(remap[p1]);
            tri_entries.push((pair_key, remap[c], score));
        }
        tri_entries.sort_by_key(|&(k, c, _)| (k, c));
        t_count = tri_entries.len();
        out.extend_from_slice(&(t_count as u32).to_le_bytes());
        for &(k, _, _) in &tri_entries {
            out.extend_from_slice(&k.to_le_bytes());
        }
        for &(_, c, _) in &tri_entries {
            out.extend_from_slice(&c.to_le_bytes());
        }
        for &(_, _, s) in &tri_entries {
            out.extend_from_slice(&s.to_le_bytes());
        }
    }
    Ok((out, words.len(), m, t_count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_scores() {
        let words: Vec<String> = ["<s>", "我们", "明天", "见", "面"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let bigram = vec![
            (key(0, 1), 10),
            (key(1, 2), 8),
            (key(2, 3), 6),
            (key(2, 4), 1), // 少于 min_count，裁掉
        ];
        let counts = Counts {
            words,
            unigram: vec![10, 10, 9, 6, 50],
            history: vec![10, 8, 7, 0, 0],
            bigram,
        };
        let (bytes, n, m) = build(&counts, BuildConfig::default()).unwrap();
        assert_eq!((n, m), (5, 3));
        let lm = WordLm::from_bytes(&bytes).unwrap();
        assert!(lm.has_bigram("我们", "明天"));
        assert!(!lm.has_bigram("明天", "面"));
        // 见过的搭配比没见过的好；没见过的 ≤ 0
        assert!(lm.score(Some("明天"), "见") > 0.0);
        assert!(lm.score(Some("明天"), "面") <= 0.0);
        assert!(lm.score(None, "我们") > 0.0);
        assert_eq!(lm.score(Some("不认识"), "见"), 0.0);
        // 不认识的词和「认识但没搭配过」的词同分，不会比常用词高
        assert_eq!(
            lm.score(Some("明天"), "不认识"),
            lm.score(Some("明天"), "面")
        );
        assert_eq!(lm.top_next("明天", 1)[0].0, "见");
        assert_eq!(lm.top_next_prob("明天", 1)[0].0, "见");
    }

    #[test]
    fn top_next_prob_prefers_high_out_degree_common_word() {
        let words: Vec<String> = ["<s>", "主要是", "冷僻词", "因为", "a", "b", "c", "d", "e"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        // 「主要是 -> 冷僻词」与「主要是 -> 因为」计数相近，但「因为」后面能接很多词（高出度）
        let bigram = vec![
            (key(1, 2), 10),
            (key(1, 3), 10),
            (key(3, 4), 10),
            (key(3, 5), 10),
            (key(3, 6), 10),
            (key(3, 7), 10),
            (key(3, 8), 10),
        ];
        let counts = Counts {
            words,
            unigram: vec![10, 20, 10, 15, 10, 10, 10, 10, 10],
            history: vec![10, 20, 0, 50, 0, 0, 0, 0, 0],
            bigram,
        };
        let (bytes, _, _) = build(&counts, BuildConfig::default()).unwrap();
        let lm = WordLm::from_bytes(&bytes).unwrap();
        let prob = lm.top_next_prob("主要是", 2);
        assert_eq!(prob[0].0, "因为");
    }

    /// 加了标记的模型分数一样；标记能读出来、能换；文件开头就能认出标记。
    #[test]
    fn data_marker_round_trip() {
        let words: Vec<String> = ["<s>", "我们", "明天", "见", "面"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let counts = Counts {
            words,
            unigram: vec![10, 10, 9, 6, 50],
            history: vec![10, 8, 7, 0, 0],
            bigram: vec![(key(0, 1), 10), (key(1, 2), 8), (key(2, 3), 6), (key(2, 1), 3)],
        };
        let (bytes, _, _) = build(&counts, BuildConfig::default()).unwrap();
        let plain = WordLm::from_bytes(&bytes).unwrap();
        assert!(plain.data_marker().is_none());
        assert!(datamark::scan(&bytes).is_none());

        let marker = DataMarker::new("words.lm", "2026.11.20.0", "lm-2026.11.20 测试").unwrap();
        let marked = set_data_marker(&bytes, &marker).unwrap();
        let lm = WordLm::from_bytes(&marked).unwrap();
        assert_eq!(lm.data_marker(), Some(&marker));
        assert_eq!(datamark::scan(&marked).as_ref(), Some(&marker));
        assert_eq!(lm.words(), plain.words() + 1);
        assert_eq!(lm.bigrams(), plain.bigrams());
        let probes = [
            (None, "我们"),
            (Some("我们"), "明天"),
            (Some("明天"), "见"),
            (Some("明天"), "我们"),
            (Some("明天"), "面"),
            (Some("见"), "面"),
            (Some("明天"), "不认识"),
            (Some("不认识"), "见"),
        ];
        for (prev, cur) in probes {
            assert_eq!(lm.score(prev, cur), plain.score(prev, cur), "{prev:?} {cur}");
        }
        assert_eq!(lm.top_next("明天", 5), plain.top_next("明天", 5));
        assert_eq!(lm.top_next("<s>", 5), plain.top_next("<s>", 5));
        assert_eq!(lm.knows_word(&marker.body()), Some(false));

        // 换标记：词数不变
        let newer = DataMarker::new("words.lm", "2026.12.01.0", "").unwrap();
        let again = set_data_marker(&marked, &newer).unwrap();
        let lm2 = WordLm::from_bytes(&again).unwrap();
        assert_eq!(lm2.data_marker(), Some(&newer));
        assert_eq!(lm2.words(), lm.words());
        assert_eq!(lm2.score(Some("明天"), "见"), plain.score(Some("明天"), "见"));
        // 坏文件、多出来的字节：报错，不乱写
        assert!(set_data_marker(&bytes[..bytes.len() - 1], &marker).is_err());
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(set_data_marker(&longer, &marker).is_err());
    }

    #[test]
    fn round_trip_v2_trigram_scores_and_predict() {
        let words: Vec<String> = ["<s>", "不好意思", "打扰", "了", "一下", "大家"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let counts = Counts {
            words,
            unigram: vec![20, 20, 20, 30, 25, 40],
            history: vec![20, 20, 20, 0, 0, 0],
            bigram: vec![
                (key(1, 2), 15),
                (key(2, 5), 14), // 二元里「打扰 -> 大家」更高
                (key(2, 3), 4),
            ],
        };
        let trigrams = vec![
            (1, 2, 3, 12), // 三元里「不好意思 打扰 -> 了」占主导
            (1, 2, 4, 6),
        ];
        let (bytes, n, m, t) = build_v2(&counts, &trigrams, 100, BuildConfig::default()).unwrap();
        assert_eq!((n, m, t), (6, 3, 2));
        let lm = WordLm::from_bytes(&bytes).unwrap();
        assert_eq!(lm.trigrams(), 2);
        // 三元命中高于纯二元回退
        assert!(
            lm.score_trigram(Some("不好意思"), Some("打扰"), "了")
                > lm.score(Some("打扰"), "了")
        );
        // 未命中的三元平滑回退到二元
        assert_eq!(
            lm.score_trigram(Some("不好意思"), Some("打扰"), "大家"),
            lm.score(Some("打扰"), "大家")
        );
        let top = lm.top_next_trigram("不好意思", "打扰", 3);
        assert_eq!(top[0].0, "了");
        assert_eq!(top[1].0, "一下");
        assert_eq!(top[2].0, "大家");

        // v2 同样支持 set_data_marker 且不破坏三元表分数
        let marker = DataMarker::new("words.lm", "2026.12.28.0", "v2 test").unwrap();
        let marked = set_data_marker(&bytes, &marker).unwrap();
        let lm_marked = WordLm::from_bytes(&marked).unwrap();
        assert_eq!(lm_marked.data_marker(), Some(&marker));
        assert_eq!(lm_marked.trigrams(), 2);
        assert_eq!(
            lm_marked.score_trigram(Some("不好意思"), Some("打扰"), "了"),
            lm.score_trigram(Some("不好意思"), Some("打扰"), "了")
        );
        assert_eq!(
            lm_marked.top_next_trigram("不好意思", "打扰", 3),
            top
        );
    }

    #[test]
    fn rejects_malformed_v2_trigram() {
        let words: Vec<String> = ["<s>", "甲", "乙", "丙"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        let counts = Counts {
            words,
            unigram: vec![10, 10, 10, 10],
            history: vec![10, 10, 10, 0],
            bigram: vec![(key(1, 2), 6), (key(2, 3), 6)],
        };
        let (bytes, _, _, _) =
            build_v2(&counts, &[(1, 2, 3, 5)], 10, BuildConfig::default()).unwrap();
        // 1. 篡改三元分数为 NaN
        let mut nan_bytes = bytes.clone();
        let len = nan_bytes.len();
        nan_bytes[len - 4..len].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(WordLm::from_bytes(&nan_bytes).is_err());

        // 2. 篡改三元 cur 编号越界
        let mut oob_bytes = bytes.clone();
        oob_bytes[len - 8..len - 4].copy_from_slice(&999u32.to_le_bytes());
        assert!(WordLm::from_bytes(&oob_bytes).is_err());
    }

    #[test]
    fn rejects_malformed_v1_bigram_and_handles_zero_history() {
        let words: Vec<String> = ["<s>", "甲", "乙"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let key = |a: u64, b: u64| a << 32 | b;
        // history[1] == 0 但存在 (1, 2) 二元组：不得除零产出 NaN/Inf
        let zero_hist_counts = Counts {
            words: words.clone(),
            unigram: vec![10, 10, 10],
            history: vec![10, 0, 0],
            bigram: vec![(key(1, 2), 6)],
        };
        let (zero_bytes, n, m) = build(&zero_hist_counts, BuildConfig::default()).unwrap();
        assert_eq!((n, m), (3, 1));
        let lm_zero = WordLm::from_bytes(&zero_bytes).unwrap();
        assert!(lm_zero.score(Some("甲"), "乙").is_finite());

        // 篡改二元 score 为 NaN -> 拒绝
        let mut nan_score = zero_bytes.clone();
        let len = nan_score.len();
        nan_score[len - 4..len].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(WordLm::from_bytes(&nan_score).is_err());

        // 篡改二元 cur 越界 -> 拒绝
        let mut oob_cur = zero_bytes.clone();
        oob_cur[len - 8..len - 4].copy_from_slice(&99u32.to_le_bytes());
        assert!(WordLm::from_bytes(&oob_cur).is_err());

        // 篡改 backoff 为 Inf -> 拒绝（位于 starts 之前，长度为 n*4）
        let backoff_end = len - 8 - (n + 1) * 4;
        let mut inf_backoff = zero_bytes;
        inf_backoff[backoff_end - 4..backoff_end].copy_from_slice(&f32::INFINITY.to_le_bytes());
        assert!(WordLm::from_bytes(&inf_backoff).is_err());
    }
}
