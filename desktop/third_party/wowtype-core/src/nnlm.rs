//! 字级神经语言模型：给整句候选重排。读两种文件，结构完全一样：
//!
//! - WowType 自己训的 `nnlm.bin`（WTNN 格式，随安装包分发，训练和导出见 `tools/nnlm/train.py`）；
//! - 微信输入法自带的 `nlrgpt2_nnlm.bin`：腾讯的，**不随 WowType 分发**，用户在设置里从微信输入法的
//!   安装包导入。文件格式和模型结构见 `docs/DATA.md` 的 NNLM 一节，简单说：
//!
//! - 文件 = 1 字节标志 + u32 长度 + TFLite 模型 + 字表哈希表 + 末尾一段 JSON；
//! - 模型是 3 层 GPT-2（d=256，4 头，词表 5594 个字，最长 512 位置），权重全是 float32；
//! - 字表的值里直接带了字的码位和编号，所以不用重算哈希就能还原出「字 -> 编号」。
//!
//! 推理是纯 Rust 的逐字前向（带 KV 缓存），一步约 4M 次乘加。同一个前缀算过就缓存起来，
//! 用户接着打字时，前面的字不用再算。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};

const D: usize = 256;
const HEADS: usize = 4;
const HEAD_DIM: usize = 64;
const FF: usize = 1024;
const MAX_POS: usize = 512;
const LAYERS: usize = 3;

/// 特殊编号（模型训练时的约定）。
pub const UNK: u32 = 1;
pub const BOS: u32 = 2;

/// 上下文最多取光标前多少个字（与块式截断配合，保证前缀 KV 缓存高命中）。
const MAX_CONTEXT: usize = 96;
/// 块式截断保留下限与步长（`KEEP_MIN + STRIDE == MAX_CONTEXT`）。
const CONTEXT_KEEP_MIN: usize = 64;
const CONTEXT_STRIDE: usize = 32;
/// 前缀缓存最多存多少个状态（每个约 7 KB）。
const CACHE_CAP: usize = 8000;
/// 每个缓存状态预留的下一字 Top-K 数量（用于 O(1) 联想与批量束搜索）。
const TOP_CACHE_K: usize = 24;

struct Layer {
    ln1_g: Vec<f32>,
    ln1_b: Vec<f32>,
    attn_w: Vec<f32>, // [3D, D]
    attn_b: Vec<f32>,
    proj_w: Vec<f32>, // [D, D]
    proj_b: Vec<f32>,
    ln2_g: Vec<f32>,
    ln2_b: Vec<f32>,
    fc_w: Vec<f32>, // [FF, D]
    fc_b: Vec<f32>,
    out_w: Vec<f32>, // [D, FF]
    out_b: Vec<f32>,
}

/// 一个前缀算完后留下的东西：最后一个字在各层的 k、v，以及最后一层的输出和 log-sum-exp。
/// 下一个字的 log 概率 = wte[字]·y - lse。
struct State {
    kv: Vec<f32>, // [LAYERS][2][D]
    y: Vec<f32>,  // [D]
    lse: f32,
    top: Vec<(char, f32)>,
}

struct CacheEntry {
    state: Arc<State>,
    used: u64,
}

pub struct Nnlm {
    vocab: HashMap<char, u32>,
    id_to_char: Vec<Option<char>>,
    wte: Vec<f32>, // [V, D]
    wpe: Vec<f32>, // [MAX_POS, D]
    layers: Vec<Layer>,
    lnf_g: Vec<f32>,
    lnf_b: Vec<f32>,
    vocab_size: usize,
    /// WTNN 文件头里的说明（第一行是 `wowtype-data:` 版本标记，后面是 JSON：名字、版本、语料、许可证）；
    /// 微信的模型没有。
    meta: Option<String>,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    states: HashMap<Vec<u32>, CacheEntry>,
    clock: u64,
}

impl Nnlm {
    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref();
        let data = std::fs::read(path).with_context(|| format!("读取 {}", path.display()))?;
        Self::from_bytes(&data).with_context(|| format!("解析 {}", path.display()))
    }

    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        if data.starts_with(WTNN_MAGIC) {
            return Self::from_wtnn(data);
        }
        if data.len() < 16 || data[0] != 1 {
            bail!("不是 nlrgpt2_nnlm.bin（文件头不对）");
        }
        let tfl_len = u32_at(data, 1)? as usize;
        let tfl_end = 5usize.checked_add(tfl_len).context("TFLite 段长度溢出")?;
        let tfl = data.get(5..tfl_end).context("TFLite 段越界")?;
        let mut tensors = read_tflite_tensors(tfl)?;
        let vocab = read_vocab(data, tfl_end)?;

        const P: &str = "tfgpt2lm_head_custom_model/transformer/";
        // 词表大小从 wte 的长度推出来
        let wte_key = tensors
            .keys()
            .find(|k| k.contains(&format!("{P}wte/Gather/resource")))
            .cloned()
            .context("找不到 wte")?;
        let wte = tensors.remove(&wte_key).unwrap().1;
        if wte.len() % D != 0 {
            bail!("wte 长度 {} 不是 {D} 的倍数", wte.len());
        }
        if wte.iter().any(|v| !v.is_finite()) {
            bail!("wte 权重里有非有限数");
        }
        let vocab_size = wte.len() / D;
        if vocab_size < 1000 || vocab.values().any(|&id| id as usize >= vocab_size) {
            bail!("字表和模型对不上（词表 {vocab_size}）");
        }
        let mut take = |pattern: &[&str], shape: &[usize]| -> Result<Vec<f32>> {
            let hits: Vec<String> = tensors
                .keys()
                .filter(|k| pattern.iter().all(|p| k.contains(p)))
                .cloned()
                .collect();
            if hits.len() != 1 {
                bail!("找不到唯一的权重 {pattern:?}（命中 {}）", hits.len());
            }
            let (got_shape, values) = tensors.remove(&hits[0]).unwrap();
            let expected = shape
                .iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .context("权重形状溢出")?;
            if values.len() != expected {
                bail!("权重 {pattern:?} 形状 {got_shape:?}，期望 {shape:?}");
            }
            if values.iter().any(|v| !v.is_finite()) {
                bail!("权重 {pattern:?} 里有非有限数");
            }
            Ok(values)
        };
        let wpe = take(&[&format!("{P}Gather/resource")], &[MAX_POS, D])?;
        let mut layers = Vec::with_capacity(LAYERS);
        for l in 0..LAYERS {
            let h = format!("h_._{l}/");
            let h = h.as_str();
            layers.push(Layer {
                ln1_g: take(&[h, "ln_1/batchnorm/mul/"], &[D])?,
                ln1_b: take(&[h, "ln_1/batchnorm/ReadVariableOp/"], &[D])?,
                attn_w: take(&[h, "attn/c_attn/MatMul"], &[3 * D, D])?,
                attn_b: take(&[h, "attn/c_attn/add/"], &[3 * D])?,
                proj_w: take(&[h, "attn/c_proj/MatMul"], &[D, D])?,
                proj_b: take(&[h, "attn/c_proj/add/"], &[D])?,
                ln2_g: take(&[h, "ln_2/batchnorm/mul/"], &[D])?,
                ln2_b: take(&[h, "ln_2/batchnorm/ReadVariableOp/"], &[D])?,
                fc_w: take(&[h, "mlp/c_fc/MatMul"], &[FF, D])?,
                fc_b: take(&[h, "mlp/c_fc/add/"], &[FF])?,
                out_w: take(&[h, "mlp/c_proj/MatMul"], &[D, FF])?,
                out_b: take(&[h, "mlp/c_proj/add/"], &[D])?,
            });
        }
        let lnf_g = take(&[&format!("{P}ln_f/batchnorm/mul/")], &[D])?;
        let lnf_b = take(&[&format!("{P}ln_f/batchnorm/ReadVariableOp/")], &[D])?;
        let id_to_char = build_id_to_char(&vocab, vocab_size);
        Ok(Self {
            vocab,
            id_to_char,
            wte,
            wpe,
            layers,
            lnf_g,
            lnf_b,
            vocab_size,
            meta: None,
            cache: Mutex::new(Cache::default()),
        })
    }

    /// WowType 自己的格式（`tools/nnlm/train.py` 导出）：
    /// `WTNN`、u32 版本、u32 说明长度 + 说明（第一行是 `wowtype-data:` 版本标记，后面是 JSON）、
    /// u32 词表大小 V、u32 字数 N、N 组 (u32 码位, u32 编号)、
    /// float16 权重（wte、wpe、每层 12 个、ln_f 两个，顺序和形状同推理代码）。
    fn from_wtnn(data: &[u8]) -> Result<Self> {
        let version = u32_at(data, 4)?;
        if version != 1 {
            bail!("WTNN 版本 {version} 不认识");
        }
        let meta_len = u32_at(data, 8)? as usize;
        let meta_end = 12usize.checked_add(meta_len).context("WTNN 说明长度溢出")?;
        let meta = data.get(12..meta_end).context("WTNN 说明越界")?;
        let meta = std::str::from_utf8(meta).ok().map(str::to_owned);
        let mut at = meta_end;
        let vocab_size = u32_at(data, at)? as usize;
        let n_at = at.checked_add(4).context("WTNN 越界")?;
        let n = u32_at(data, n_at)? as usize;
        if !(1000..65536).contains(&vocab_size) || n > vocab_size {
            bail!("WTNN 词表大小不对（{vocab_size}，{n} 个字）");
        }
        at = at.checked_add(8).context("WTNN 越界")?;
        let vocab_bytes = n.checked_mul(8).context("WTNN 字表长度溢出")?;
        let vocab_end = at.checked_add(vocab_bytes).context("WTNN 字表越界")?;
        if vocab_end > data.len() {
            bail!("WTNN 字表不完整");
        }
        let mut vocab = HashMap::with_capacity(n);
        for _ in 0..n {
            let cp = u32_at(data, at)?;
            let id = u32_at(data, at + 4)?;
            at += 8;
            if id as usize >= vocab_size {
                bail!("WTNN 字表编号越界");
            }
            if let Some(ch) = char::from_u32(cp) {
                vocab.insert(ch, id);
            }
        }
        let mut take = |len: usize| -> Result<Vec<f32>> {
            let nbytes = len.checked_mul(2).context("WTNN 权重长度溢出")?;
            let end = at.checked_add(nbytes).context("WTNN 权重越界")?;
            let bytes = data.get(at..end).context("WTNN 权重不完整")?;
            at = end;
            let vals: Vec<f32> = bytes
                .chunks_exact(2)
                .map(|b| f16_to_f32(u16::from_le_bytes([b[0], b[1]])))
                .collect();
            if vals.iter().any(|v| !v.is_finite()) {
                bail!("WTNN 权重里有非有限数");
            }
            Ok(vals)
        };
        let wte = take(vocab_size.checked_mul(D).context("WTNN wte 溢出")?)?;
        let wpe = take(MAX_POS * D)?;
        let mut layers = Vec::with_capacity(LAYERS);
        for _ in 0..LAYERS {
            layers.push(Layer {
                ln1_g: take(D)?,
                ln1_b: take(D)?,
                attn_w: take(3 * D * D)?,
                attn_b: take(3 * D)?,
                proj_w: take(D * D)?,
                proj_b: take(D)?,
                ln2_g: take(D)?,
                ln2_b: take(D)?,
                fc_w: take(FF * D)?,
                fc_b: take(FF)?,
                out_w: take(D * FF)?,
                out_b: take(D)?,
            });
        }
        let lnf_g = take(D)?;
        let lnf_b = take(D)?;
        let id_to_char = build_id_to_char(&vocab, vocab_size);
        Ok(Self {
            vocab,
            id_to_char,
            wte,
            wpe,
            layers,
            lnf_g,
            lnf_b,
            vocab_size,
            meta,
            cache: Mutex::new(Cache::default()),
        })
    }

    pub fn vocab_size(&self) -> usize {
        self.vocab_size
    }

    /// 模型自带的说明（WTNN 的版本标记和 JSON）；微信的模型是 None。
    pub fn meta(&self) -> Option<&str> {
        self.meta.as_deref()
    }

    /// 字 -> 编号；不认识的字给 `<unk>`。
    pub fn token(&self, ch: char) -> u32 {
        self.vocab.get(&ch).copied().unwrap_or(UNK)
    }

    pub fn knows(&self, ch: char) -> bool {
        self.vocab.contains_key(&ch)
    }

    /// 光标前的文本转成编号前缀：`<s>` + 至多 96 个字。
    /// 保留跨行语境（换行归一为 `。`），超长时优先按句末标点或 32 字块对齐截断以稳定前缀 KV 缓存。
    pub fn context_tokens(&self, context: &str) -> Vec<u32> {
        let mut chars: Vec<char> = Vec::with_capacity(context.chars().count().min(256));
        let mut pending_break = false;
        for ch in context.chars() {
            if ch == '\n' || ch == '\r' {
                if !chars.is_empty() {
                    pending_break = true;
                }
                continue;
            }
            if ch.is_whitespace() {
                continue;
            }
            if pending_break {
                pending_break = false;
                if let Some(&prev) = chars.last() {
                    if !matches!(
                        prev,
                        '。' | '！' | '？' | '；' | '，' | '：' | '.' | '!' | '?' | ';' | ',' | ':'
                    ) {
                        chars.push('。');
                    }
                }
            }
            chars.push(ch);
        }
        let n = chars.len();
        let start = if n <= MAX_CONTEXT {
            0
        } else {
            let win_start = n - MAX_CONTEXT;
            let win_end = n - CONTEXT_STRIDE;
            if let Some(rel) = chars[win_start..win_end]
                .iter()
                .position(|&c| matches!(c, '。' | '！' | '？' | '!' | '?'))
            {
                win_start + rel + 1
            } else {
                ((n - CONTEXT_KEEP_MIN) / CONTEXT_STRIDE) * CONTEXT_STRIDE
            }
        };
        let mut out = Vec::with_capacity(n - start + 1);
        out.push(BOS);
        out.extend(chars[start..].iter().map(|&c| self.token(c)));
        out
    }

    /// 光标后文本（右文）转成编号：仅取当前行首部至多 `max_chars` 个非空白字。
    pub fn right_context_tokens(&self, right: &str, max_chars: usize) -> Vec<u32> {
        if max_chars == 0 || right.is_empty() {
            return Vec::new();
        }
        let first_line = right.split(['\n', '\r']).next().unwrap_or("");
        first_line
            .chars()
            .filter(|c| !c.is_whitespace())
            .take(max_chars)
            .map(|c| self.token(c))
            .collect()
    }

    /// log P(text | prefix)，逐字相加（自然对数）。prefix 必须以 `<s>` 开头。
    pub fn score(&self, prefix: &[u32], text: &str) -> f64 {
        let tokens: Vec<u32> = text
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| self.token(c))
            .collect();
        self.score_tokens(prefix, &tokens)
    }

    pub fn score_tokens(&self, prefix: &[u32], tokens: &[u32]) -> f64 {
        self.score_tokens_many(prefix, &[tokens])[0]
    }

    /// 同 [`Nnlm::score`]，一次给几句（束搜索的几条整句）。结果和一句一句地 `score` 一位不差。
    ///
    /// 几句要算的字一层一层（同样长的前缀）放在一起算：每一步的大头是把十几 MB 权重从内存里读一遍，
    /// 一起算时每行权重读一次给这一层的几句都用上（#227：接着打一个字，8 条整句要新算二三十步，
    /// 以前一步一步算要十几毫秒）。
    pub fn score_many(&self, prefix: &[u32], texts: &[&str]) -> Vec<f64> {
        let tokens: Vec<Vec<u32>> = texts
            .iter()
            .map(|text| {
                text.chars()
                    .filter(|c| !c.is_whitespace())
                    .map(|c| self.token(c))
                    .collect()
            })
            .collect();
        let refs: Vec<&[u32]> = tokens.iter().map(Vec::as_slice).collect();
        self.score_tokens_many(prefix, &refs)
    }

    /// 结合右文（光标后文本）联合打分，分别返回 `(left_sum, right_sum)`，
    /// 供候选重排与联想分别按需加权/归一化；单次批量前向复用同一份 KV 缓存。
    pub fn score_many_split_right(
        &self,
        prefix: &[u32],
        texts: &[&str],
        right_tokens: &[u32],
    ) -> Vec<(f64, f64)> {
        if right_tokens.is_empty() {
            return self
                .score_many(prefix, texts)
                .into_iter()
                .map(|l| (l, 0.0))
                .collect();
        }
        let mut out = vec![(0.0f64, 0.0f64); texts.len()];
        let mut combined: Vec<(usize, usize, Vec<u32>)> = Vec::with_capacity(texts.len());
        let mut seqs: Vec<(usize, Vec<u32>)> = Vec::with_capacity(texts.len());
        for (i, text) in texts.iter().enumerate() {
            let mut toks: Vec<u32> = text
                .chars()
                .filter(|c| !c.is_whitespace())
                .map(|c| self.token(c))
                .collect();
            let cand_len = toks.len();
            if prefix.is_empty() || cand_len == 0 {
                continue;
            }
            toks.extend_from_slice(right_tokens);
            let mut seq: Vec<u32> = prefix.to_vec();
            let over = (seq.len() + toks.len()).saturating_sub(MAX_POS);
            if over > 0 {
                let keep = seq.len().saturating_sub(over).max(1);
                let cut = seq.len() - keep;
                seq.drain(1..1 + cut.min(seq.len() - 1));
                if seq.len() + toks.len() > MAX_POS {
                    continue;
                }
            }
            seq.extend_from_slice(&toks[..toks.len() - 1]);
            let idx = combined.len();
            combined.push((i, cand_len, toks));
            seqs.push((idx, seq));
        }
        if seqs.is_empty() {
            return out;
        }
        let all: Vec<&[u32]> = seqs.iter().map(|(_, s)| s.as_slice()).collect();
        let states = self.ensure_many_states(&all);
        for (idx, seq) in &seqs {
            let (out_i, cand_len, ref toks) = combined[*idx];
            let base = seq.len() + 1 - toks.len();
            let mut left_sum = 0.0f64;
            let mut right_sum = 0.0f64;
            for (j, &tok) in toks.iter().enumerate() {
                let Some(state) = states.get(&seq[..base + j]) else {
                    continue;
                };
                let lp = (self.logit(tok, &state.y) - state.lse) as f64;
                if j < cand_len {
                    left_sum += lp;
                } else {
                    right_sum += lp;
                }
            }
            out[out_i] = (left_sum, right_sum);
        }
        out
    }

    /// 结合右文（光标后文本）联合打分：`log P(text | prefix) + right_weight * log P(right | prefix + text)`。
    pub fn score_many_with_right(
        &self,
        prefix: &[u32],
        texts: &[&str],
        right_tokens: &[u32],
        right_weight: f64,
    ) -> Vec<f64> {
        if right_tokens.is_empty() || right_weight <= 0.0 {
            return self.score_many(prefix, texts);
        }
        self.score_many_split_right(prefix, texts, right_tokens)
            .into_iter()
            .map(|(l, r)| l + right_weight * r)
            .collect()
    }

    fn score_tokens_many(&self, prefix: &[u32], texts: &[&[u32]]) -> Vec<f64> {
        let mut out = vec![0.0f64; texts.len()];
        // 每句：(在 out 里的下标, 上下文 + 这句除最后一个字以外的字)；读的是这些前缀各自的状态
        let mut seqs: Vec<(usize, Vec<u32>)> = Vec::new();
        for (i, tokens) in texts.iter().enumerate() {
            if prefix.is_empty() || tokens.is_empty() {
                continue;
            }
            let mut seq: Vec<u32> = prefix.to_vec();
            // 太长就截掉开头的上下文（保留 <s>）
            let over = (seq.len() + tokens.len()).saturating_sub(MAX_POS);
            if over > 0 {
                let keep = seq.len().saturating_sub(over).max(1);
                let cut = seq.len() - keep;
                seq.drain(1..1 + cut.min(seq.len() - 1));
                if seq.len() + tokens.len() > MAX_POS {
                    continue;
                }
            }
            seq.extend_from_slice(&tokens[..tokens.len() - 1]);
            seqs.push((i, seq));
        }
        if seqs.is_empty() {
            return out;
        }
        let all: Vec<&[u32]> = seqs.iter().map(|(_, s)| s.as_slice()).collect();
        let states = self.ensure_many_states(&all);
        for (i, seq) in &seqs {
            let tokens = texts[*i];
            let base = seq.len() + 1 - tokens.len();
            let mut total = 0.0f64;
            for (j, &tok) in tokens.iter().enumerate() {
                let Some(state) = states.get(&seq[..base + j]) else {
                    continue;
                };
                total += (self.logit(tok, &state.y) - state.lse) as f64;
            }
            out[*i] = total;
        }
        out
    }

    /// 短持锁单前缀快速命中查询；未命中时返回 None，由调用方在锁外前向补齐。
    fn lookup_cached_state(&self, prefix: &[u32]) -> Option<Arc<State>> {
        let mut cache = self.cache.lock().ok()?;
        let clock = cache.clock + 1;
        let state = {
            let entry = cache.states.get_mut(prefix)?;
            entry.used = clock;
            Arc::clone(&entry.state)
        };
        cache.clock = clock;
        Some(state)
    }

    /// 接在 prefix 后面、下一个字是 ch 的 log 概率（只算一步，同一个前缀算过就是查表）。
    /// 联想用它按「接得上」排候选词：只看词的第一个字，几十个候选也只算一次前向。
    pub fn next_char_logprob(&self, prefix: &[u32], ch: char) -> f32 {
        if prefix.is_empty() || prefix.len() >= MAX_POS {
            return 0.0;
        }
        let state = match self.lookup_cached_state(prefix) {
            Some(s) => s,
            None => {
                let states = self.ensure_many_states(&[prefix]);
                let Some(s) = states.get(prefix) else {
                    return 0.0;
                };
                Arc::clone(s)
            }
        };
        self.logit(self.token(ch), &state.y) - state.lse
    }

    /// 下一个字的 log 概率分布里最大的几个。
    pub fn top_next(&self, prefix: &[u32], k: usize) -> Vec<(char, f32)> {
        if prefix.is_empty() || prefix.len() >= MAX_POS || k == 0 {
            return Vec::new();
        }
        let state = match self.lookup_cached_state(prefix) {
            Some(s) => s,
            None => {
                let states = self.ensure_many_states(&[prefix]);
                let Some(s) = states.get(prefix) else {
                    return Vec::new();
                };
                Arc::clone(s)
            }
        };
        self.top_from_state(&state, k)
    }

    /// 批量查询多个前缀的下一字 Top-K：同长度前缀共享一次前向与权重读取，并直接复用缓存的 `state.top`。
    pub fn top_next_many(&self, prefixes: &[&[u32]], k: usize) -> Vec<Vec<(char, f32)>> {
        let mut out = vec![Vec::new(); prefixes.len()];
        if prefixes.is_empty() || k == 0 {
            return out;
        }
        let valid: Vec<(usize, &[u32])> = prefixes
            .iter()
            .enumerate()
            .filter(|(_, p)| !p.is_empty() && p.len() < MAX_POS)
            .map(|(i, p)| (i, *p))
            .collect();
        if valid.is_empty() {
            return out;
        }
        let all: Vec<&[u32]> = valid.iter().map(|(_, p)| *p).collect();
        let states = self.ensure_many_states(&all);
        for (i, prefix) in valid {
            if let Some(state) = states.get(prefix) {
                out[i] = self.top_from_state(state, k);
            }
        }
        out
    }

    fn top_from_state(&self, state: &State, k: usize) -> Vec<(char, f32)> {
        if k <= state.top.len() {
            return state.top[..k].to_vec();
        }
        let mut all: Vec<(char, f32)> = self
            .id_to_char
            .iter()
            .enumerate()
            .filter_map(|(t, ch)| {
                let c = (*ch)?;
                Some((c, self.logit(t as u32, &state.y) - state.lse))
            })
            .collect();
        all.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all.truncate(k);
        all
    }

    fn logit(&self, tok: u32, y: &[f32]) -> f32 {
        let t = (tok as usize).min(self.vocab_size - 1);
        dot(&self.wte[t * D..(t + 1) * D], y)
    }

    /// 保证每个 seq 和它们所有前缀的状态都在返回表与缓存里：
    /// 先短持锁批量拉取已命中前缀的 `Arc<State>`，在锁外分层前向计算缺失前缀（[`Nnlm::step_many`]），
    /// 最后短持锁回写缓存并按需淘汰，避免重前向阻塞其他线程。
    fn ensure_many_states(&self, seqs: &[&[u32]]) -> HashMap<Vec<u32>, Arc<State>> {
        let mut local: HashMap<Vec<u32>, Arc<State>> = HashMap::new();
        // 要算的前缀：(长度, 属于哪个 seq)，同样的前缀只算一次
        let mut todo: Vec<(usize, usize)> = Vec::new();
        {
            let Ok(mut cache) = self.cache.lock() else {
                return local;
            };
            cache.clock += 1;
            let clock = cache.clock;
            for (n, seq) in seqs.iter().enumerate() {
                let mut have = 0usize;
                for end in 1..=seq.len() {
                    let prefix = &seq[..end];
                    if let Some(entry) = cache.states.get_mut(prefix) {
                        entry.used = clock;
                        local
                            .entry(prefix.to_vec())
                            .or_insert_with(|| Arc::clone(&entry.state));
                        have = end;
                    } else {
                        break;
                    }
                }
                for end in (have + 1)..=seq.len() {
                    let dup = todo
                        .iter()
                        .any(|&(e, m)| e == end && seqs[m][..end] == seq[..end]);
                    if !dup {
                        todo.push((end, n));
                    }
                }
            }
        }
        if todo.is_empty() {
            return local;
        }
        todo.sort_by_key(|&(end, n)| (end, n));
        let mut computed: Vec<(Vec<u32>, Arc<State>)> = Vec::with_capacity(todo.len());
        let mut at = 0;
        while at < todo.len() {
            let end = todo[at].0;
            let level = todo[at..].iter().take_while(|t| t.0 == end).count();
            let batch = &todo[at..at + level];
            at += level;
            let states = {
                let items: Vec<(u32, Vec<&State>)> = batch
                    .iter()
                    .map(|&(end, n)| {
                        let seq = seqs[n];
                        let past = (1..end)
                            .map(|i| local.get(&seq[..i]).expect("前缀已算").as_ref())
                            .collect();
                        (seq[end - 1], past)
                    })
                    .collect();
                self.step_many(&items, end - 1)
            };
            for (&(end, n), state) in batch.iter().zip(states) {
                let key = seqs[n][..end].to_vec();
                let arc = Arc::new(state);
                local.insert(key.clone(), Arc::clone(&arc));
                computed.push((key, arc));
            }
        }
        if let Ok(mut cache) = self.cache.lock() {
            cache.clock += 1;
            let clock = cache.clock;
            for (key, state) in computed {
                cache
                    .states
                    .insert(key, CacheEntry { state, used: clock });
            }
            if cache.states.len() > CACHE_CAP {
                cache.evict();
            }
        }
        local
    }

    /// 同一个位置 `pos` 上的几步前向（每步：这个字、它前面各字的状态）一起算。
    ///
    /// 每步的每个数和单独算时完全一样（同样的运算、同样的先后），只是矩阵乘时每行权重读一次、
    /// 给这几步各乘一遍：权重十几 MB，一步一步算时每步都要从内存里重新读一遍。
    fn step_many(&self, items: &[(u32, Vec<&State>)], pos: usize) -> Vec<State> {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx") {
            // SAFETY: 刚查过这台机器支持 AVX
            return unsafe { self.step_many_avx(items, pos) };
        }
        self.step_many_impl(items, pos)
    }

    /// 同 [`Nnlm::step_many_impl`]，按 AVX 编译：点积的 8 路累加正好是一个 256 位寄存器，一次乘、一次加，
    /// 不用 SSE 的两个 128 位寄存器各来一遍。只是向量宽了，每路的乘、加和先后都没变（Rust 不会自己把乘加
    /// 并成 FMA），算出来一位不差。
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx")]
    unsafe fn step_many_avx(&self, items: &[(u32, Vec<&State>)], pos: usize) -> Vec<State> {
        self.step_many_impl(items, pos)
    }

    #[inline(always)]
    fn step_many_impl(&self, items: &[(u32, Vec<&State>)], pos: usize) -> Vec<State> {
        let k = items.len();
        let mut x: Vec<Vec<f32>> = items
            .iter()
            .map(|(tok, _)| {
                let t = (*tok as usize).min(self.vocab_size - 1);
                (0..D)
                    .map(|i| self.wte[t * D + i] + self.wpe[pos * D + i])
                    .collect()
            })
            .collect();
        let mut kv = vec![vec![0.0f32; LAYERS * 2 * D]; k];
        let mut a = vec![vec![0.0f32; D]; k];
        let mut qkv = vec![vec![0.0f32; 3 * D]; k];
        let mut o = vec![vec![0.0f32; D]; k];
        let mut h = vec![vec![0.0f32; FF]; k];
        for (l, layer) in self.layers.iter().enumerate() {
            for b in 0..k {
                layer_norm(&x[b], &layer.ln1_g, &layer.ln1_b, &mut a[b]);
            }
            matvec_many(&layer.attn_w, &layer.attn_b, &a, &mut qkv, false);
            for (b, (_, past)) in items.iter().enumerate() {
                let (q, rest) = qkv[b].split_at(D);
                let (key, v) = rest.split_at(D);
                kv[b][(l * 2) * D..(l * 2 + 1) * D].copy_from_slice(key);
                kv[b][(l * 2 + 1) * D..(l * 2 + 2) * D].copy_from_slice(v);
                attend(l, q, key, v, past, &mut o[b]);
            }
            matvec_many(&layer.proj_w, &layer.proj_b, &o, &mut x, true);
            for b in 0..k {
                layer_norm(&x[b], &layer.ln2_g, &layer.ln2_b, &mut a[b]);
            }
            matvec_many(&layer.fc_w, &layer.fc_b, &a, &mut h, false);
            for hb in h.iter_mut() {
                hb.iter_mut().for_each(|v| *v = gelu(*v));
            }
            matvec_many(&layer.out_w, &layer.out_b, &h, &mut x, true);
        }
        let mut y = vec![vec![0.0f32; D]; k];
        for b in 0..k {
            layer_norm(&x[b], &self.lnf_g, &self.lnf_b, &mut y[b]);
        }
        // log-sum-exp over 全部词表
        let mut max = vec![f32::NEG_INFINITY; k];
        let mut logits = vec![Vec::with_capacity(self.vocab_size); k];
        let mut rows = self.wte.chunks_exact(D * ROWS);
        for block in rows.by_ref() {
            for b in 0..k {
                for v in dot_rows(block, &y[b]) {
                    max[b] = max[b].max(v);
                    logits[b].push(v);
                }
            }
        }
        for row in rows.remainder().chunks_exact(D) {
            for b in 0..k {
                let v = dot(row, &y[b]);
                max[b] = max[b].max(v);
                logits[b].push(v);
            }
        }
        kv.into_iter()
            .zip(y)
            .enumerate()
            .map(|(b, (kv, y))| {
                let sum: f32 = logits[b].iter().map(|v| (v - max[b]).exp()).sum();
                let lse = max[b] + sum.ln();
                let top = extract_top_k(&logits[b], lse, &self.id_to_char, TOP_CACHE_K);
                State { kv, y, lse, top }
            })
            .collect()
    }
}

fn build_id_to_char(vocab: &HashMap<char, u32>, vocab_size: usize) -> Vec<Option<char>> {
    let mut table = vec![None; vocab_size];
    for (&ch, &id) in vocab {
        if let Some(slot) = table.get_mut(id as usize) {
            *slot = Some(ch);
        }
    }
    table
}

fn extract_top_k(logits: &[f32], lse: f32, id_to_char: &[Option<char>], k: usize) -> Vec<(char, f32)> {
    let mut top: Vec<(char, f32)> = Vec::with_capacity(k);
    for (t, &raw) in logits.iter().enumerate() {
        let Some(ch) = id_to_char.get(t).copied().flatten() else {
            continue;
        };
        let lp = raw - lse;
        if top.len() == k && lp <= top[k - 1].1 {
            continue;
        }
        let pos = top
            .iter()
            .position(|&(ec, elp)| lp > elp || (lp == elp && ch < ec))
            .unwrap_or(top.len());
        if top.len() < k {
            top.insert(pos, (ch, lp));
        } else {
            top.pop();
            top.insert(pos, (ch, lp));
        }
    }
    top
}

/// 第 l 层一步的自注意力：q、k、v 是这一步的，past 是前面各字的状态；结果写进 o。
#[inline(always)]
fn attend(l: usize, q: &[f32], k: &[f32], v: &[f32], past: &[&State], o: &mut [f32]) {
    let mut scores = vec![0.0f32; past.len() + 1];
    for head in 0..HEADS {
        let r = head * HEAD_DIM..(head + 1) * HEAD_DIM;
        let qh = &q[r.clone()];
        for (j, p) in past.iter().enumerate() {
            let pk = &p.kv[(l * 2) * D..(l * 2 + 1) * D];
            scores[j] = dot(qh, &pk[r.clone()]) * 0.125;
        }
        scores[past.len()] = dot(qh, &k[r.clone()]) * 0.125;
        let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut sum = 0.0;
        for s in scores.iter_mut() {
            *s = (*s - max).exp();
            sum += *s;
        }
        let oh = &mut o[r.clone()];
        oh.iter_mut().for_each(|x| *x = 0.0);
        for (j, p) in past.iter().enumerate() {
            let pv = &p.kv[(l * 2 + 1) * D..(l * 2 + 2) * D];
            let w = scores[j] / sum;
            for (dst, src) in oh.iter_mut().zip(&pv[r.clone()]) {
                *dst += w * src;
            }
        }
        let w = scores[past.len()] / sum;
        for (dst, src) in oh.iter_mut().zip(&v[r.clone()]) {
            *dst += w * src;
        }
    }
}

/// 对每个 b：out[b] = W·x[b] + b（`add` 时 out[b] += W·x[b] + b），W 按 [out, in] 行存。
/// 每个 out[b][r] 都是 `dot(W 第 r 行, x[b]) + b[r]`，和一个一个乘结果一样，只是每行权重读一次给所有 x 用。
#[inline(always)]
fn matvec_many(w: &[f32], bias: &[f32], x: &[Vec<f32>], out: &mut [Vec<f32>], add: bool) {
    let Some(first) = x.first() else {
        return;
    };
    let n = first.len();
    let put = |ob: &mut Vec<f32>, r: usize, v: f32| {
        if add {
            ob[r] += v;
        } else {
            ob[r] = v;
        }
    };
    let mut blocks = w.chunks_exact(n * ROWS);
    let mut r = 0;
    for block in blocks.by_ref() {
        for (xb, ob) in x.iter().zip(out.iter_mut()) {
            for (j, v) in dot_rows(block, xb).into_iter().enumerate() {
                put(ob, r + j, v + bias[r + j]);
            }
        }
        r += ROWS;
    }
    for row in blocks.remainder().chunks_exact(n) {
        for (xb, ob) in x.iter().zip(out.iter_mut()) {
            put(ob, r, dot(row, xb) + bias[r]);
        }
        r += 1;
    }
}

/// [`dot_rows`] 一次算几行。
const ROWS: usize = 4;

/// `block` 是连着的 [`ROWS`] 行（每行和 x 一样长），返回每行和 x 的 [`dot`]，每个数和单独调 `dot` 一位不差：
/// 每行还是自己的 8 路累加、同样的先后，只是几行交错着算。单独一个点积每一步都要等上一步的加法，
/// 几行交错时互不等待（#227）。
#[inline(always)]
fn dot_rows(block: &[f32], x: &[f32]) -> [f32; ROWS] {
    let n = x.len();
    let len = n / 8 * 8;
    let (r0, rest) = block.split_at(n);
    let (r1, rest) = rest.split_at(n);
    let (r2, r3) = rest.split_at(n);
    let rows = [r0, r1, r2, &r3[..n]];
    let (mut a0, mut a1, mut a2, mut a3) = ([0.0f32; 8], [0.0f32; 8], [0.0f32; 8], [0.0f32; 8]);
    let chunks = x[..len]
        .chunks_exact(8)
        .zip(r0[..len].chunks_exact(8))
        .zip(r1[..len].chunks_exact(8))
        .zip(r2[..len].chunks_exact(8))
        .zip(r3[..len].chunks_exact(8));
    for ((((xc, c0), c1), c2), c3) in chunks {
        for i in 0..8 {
            a0[i] += c0[i] * xc[i];
            a1[i] += c1[i] * xc[i];
            a2[i] += c2[i] * xc[i];
            a3[i] += c3[i] * xc[i];
        }
    }
    let acc = [a0, a1, a2, a3];
    std::array::from_fn(|j| {
        let mut s: f32 = acc[j].iter().sum();
        for (a, b) in rows[j][len..].iter().zip(&x[len..]) {
            s += a * b;
        }
        s
    })
}

impl Cache {
    /// 清掉最久没用的一半。
    fn evict(&mut self) {
        let mut ages: Vec<u64> = self.states.values().map(|s| s.used).collect();
        ages.sort_unstable();
        let cut = ages[ages.len() / 2];
        self.states.retain(|_, s| s.used > cut);
    }
}

#[inline(always)]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0.0f32; 8];
    let (ca, ra) = a.split_at(a.len() / 8 * 8);
    let (cb, rb) = b.split_at(ca.len());
    for (x, y) in ca.chunks_exact(8).zip(cb.chunks_exact(8)) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    let mut s: f32 = acc.iter().sum();
    for (x, y) in ra.iter().zip(rb) {
        s += x * y;
    }
    s
}

#[inline(always)]
fn layer_norm(x: &[f32], g: &[f32], b: &[f32], out: &mut [f32]) {
    let n = x.len() as f32;
    let mean = x.iter().sum::<f32>() / n;
    let var = x.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / n;
    let inv = 1.0 / (var + 1e-5).sqrt();
    for i in 0..x.len() {
        out[i] = (x[i] - mean) * inv * g[i] + b[i];
    }
}

#[inline(always)]
fn gelu(x: f32) -> f32 {
    const C: f32 = 0.797_884_6; // sqrt(2/pi)
    0.5 * x * (1.0 + (C * (x + 0.044715 * x * x * x)).tanh())
}

const WTNN_MAGIC: &[u8; 4] = b"WTNN";

/// IEEE 754 半精度 -> 单精度。
fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) as u32) << 31;
    let exp = ((h >> 10) & 0x1f) as u32;
    let frac = (h & 0x3ff) as u32;
    let bits = match exp {
        0 if frac == 0 => sign,
        0 => {
            // 非规格化数：规格化以后再拼
            let mut e = 127 - 15 + 1;
            let mut f = frac;
            while f & 0x400 == 0 {
                f <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((f & 0x3ff) << 13)
        }
        0x1f => sign | 0x7f80_0000 | (frac << 13),
        _ => sign | ((exp + 127 - 15) << 23) | (frac << 13),
    };
    f32::from_bits(bits)
}

fn u32_at(d: &[u8], at: usize) -> Result<u32> {
    let end = at.checked_add(4).context("越界")?;
    let b = d.get(at..end).context("越界")?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u16_at(d: &[u8], at: usize) -> Result<u16> {
    let end = at.checked_add(2).context("越界")?;
    let b = d.get(at..end).context("越界")?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

/// 字表哈希表：TFLite 段后面第一个 `flags=0x80000001` 的表。
///
/// 表头：flags u32、桶数 u32，然后每桶一个相对表头的 u32 偏移。每桶：n、n 个哈希、
/// n 个 u16（各值的累计结束偏移）、值字节。字的值是 `04 01 <u16 码位> <u8 编号>` 或
/// `14 01 <u16 码位> <u16 编号>`；`<s>` 这类特殊符号的值是别的格式，跳过（编号是约定好的）。
fn read_vocab(data: &[u8], from: usize) -> Result<HashMap<char, u32>> {
    let mut at = from;
    let max_scan = from.saturating_add(4096);
    let table = loop {
        if at.checked_add(12).is_none_or(|e| e > data.len()) || at > max_scan {
            bail!("找不到字表");
        }
        let flags = u32_at(data, at)?;
        let buckets = u32_at(data, at + 4)? as usize;
        if flags == 0x8000_0001 && (1000..100_000).contains(&buckets) {
            break at;
        }
        at += 1;
    };
    let buckets = u32_at(data, table.checked_add(4).context("字表越界")?)? as usize;
    let header_end = buckets
        .checked_mul(4)
        .and_then(|b| table.checked_add(8).and_then(|h| h.checked_add(b)))
        .context("字表桶表溢出")?;
    if header_end > data.len() {
        bail!("字表桶表越界");
    }
    let mut vocab = HashMap::new();
    for b in 0..buckets {
        let off = u32_at(data, table + 8 + 4 * b)? as usize;
        let base = table.checked_add(off).context("字表桶偏移溢出")?;
        let n = u32_at(data, base)? as usize;
        let hash_bytes = n.checked_mul(4).context("字表桶溢出")?;
        let ends = base
            .checked_add(4)
            .and_then(|v| v.checked_add(hash_bytes))
            .context("字表桶溢出")?;
        let end_bytes = n.checked_mul(2).context("字表桶溢出")?;
        let values = ends.checked_add(end_bytes).context("字表桶溢出")?;
        if values > data.len() {
            bail!("字表桶越界");
        }
        let mut prev = 0usize;
        for i in 0..n {
            let end = u16_at(data, ends + 2 * i)? as usize;
            if end < prev {
                bail!("字表值偏移倒退");
            }
            let v_start = values.checked_add(prev).context("字表值越界")?;
            let v_end = values.checked_add(end).context("字表值越界")?;
            let v = data.get(v_start..v_end).context("字表值越界")?;
            prev = end;
            let (cp, id) = match v {
                [0x04, 0x01, a, b, id] => (u16::from_le_bytes([*a, *b]) as u32, *id as u32),
                [0x14, 0x01, a, b, i0, i1] => (
                    u16::from_le_bytes([*a, *b]) as u32,
                    u16::from_le_bytes([*i0, *i1]) as u32,
                ),
                _ => continue,
            };
            if let Some(ch) = char::from_u32(cp) {
                vocab.insert(ch, id);
            }
        }
    }
    if vocab.len() < 1000 {
        bail!("字表只读出 {} 个字", vocab.len());
    }
    Ok(vocab)
}

// ---- 最小的 TFLite（FlatBuffers）读取：只取 float32 常量张量的名字、形状和数据 ----

struct Fb<'a> {
    d: &'a [u8],
}

impl<'a> Fb<'a> {
    fn u32(&self, at: usize) -> Result<u32> {
        u32_at(self.d, at)
    }
    /// 表的第 field 个字段的位置（没有这个字段返回 None）。
    fn field(&self, table: usize, field: usize) -> Result<Option<usize>> {
        let soff = self.u32(table)? as i32;
        let vt_i64 = i64::try_from(table)
            .ok()
            .and_then(|t| t.checked_sub(i64::from(soff)))
            .context("FlatBuffers vtable 越界")?;
        let vt = usize::try_from(vt_i64).context("FlatBuffers vtable 越界")?;
        let vt_len = u16_at(self.d, vt)? as usize;
        let slot = field
            .checked_mul(2)
            .and_then(|v| v.checked_add(4))
            .context("FlatBuffers 字段溢出")?;
        if slot.checked_add(2).is_none_or(|end| end > vt_len) {
            return Ok(None);
        }
        let off = u16_at(self.d, vt.checked_add(slot).context("越界")?)? as usize;
        if off == 0 {
            return Ok(None);
        }
        let pos = table.checked_add(off).context("FlatBuffers 字段越界")?;
        if pos >= self.d.len() {
            bail!("FlatBuffers 字段越界");
        }
        Ok(Some(pos))
    }
    fn deref(&self, at: usize) -> Result<usize> {
        let target = at
            .checked_add(self.u32(at)? as usize)
            .context("FlatBuffers 指针溢出")?;
        if target >= self.d.len() {
            bail!("FlatBuffers 指针越界");
        }
        Ok(target)
    }
    fn table_field(&self, table: usize, field: usize) -> Result<Option<usize>> {
        match self.field(table, field)? {
            Some(at) => Ok(Some(self.deref(at)?)),
            None => Ok(None),
        }
    }
    /// 向量：(元素起点, 长度)。
    fn vector(&self, table: usize, field: usize) -> Result<Option<(usize, usize)>> {
        match self.table_field(table, field)? {
            Some(v) => {
                let start = v.checked_add(4).context("FlatBuffers 向量溢出")?;
                let len = self.u32(v)? as usize;
                if start > self.d.len() {
                    bail!("FlatBuffers 向量越界");
                }
                Ok(Some((start, len)))
            }
            None => Ok(None),
        }
    }
}

#[allow(clippy::type_complexity)]
fn read_tflite_tensors(d: &[u8]) -> Result<HashMap<String, (Vec<usize>, Vec<f32>)>> {
    let fb = Fb { d };
    let root = fb.deref(0)?;
    let (subgraphs, n_sub) = fb.vector(root, 2)?.context("没有 subgraphs")?;
    let (buffers, n_buf) = fb.vector(root, 4)?.context("没有 buffers")?;
    if n_sub == 0 {
        bail!("subgraphs 为空");
    }
    n_sub
        .checked_mul(4)
        .and_then(|b| subgraphs.checked_add(b))
        .filter(|&e| e <= d.len())
        .context("subgraphs 越界")?;
    n_buf
        .checked_mul(4)
        .and_then(|b| buffers.checked_add(b))
        .filter(|&e| e <= d.len())
        .context("buffers 越界")?;
    let sub = fb.deref(subgraphs)?;
    let (tensors, n_t) = fb.vector(sub, 0)?.context("没有 tensors")?;
    n_t.checked_mul(4)
        .and_then(|b| tensors.checked_add(b))
        .filter(|&e| e <= d.len())
        .context("tensors 越界")?;
    let mut out = HashMap::new();
    for i in 0..n_t {
        let t = fb.deref(tensors + 4 * i)?;
        // Tensor: shape(0) type(1) buffer(2) name(3)
        let ty = match fb.field(t, 1)? {
            Some(at) => *d.get(at).context("越界")?,
            None => 0,
        };
        if ty != 0 {
            continue; // 只要 FLOAT32
        }
        let buf_idx = match fb.field(t, 2)? {
            Some(at) => fb.u32(at)? as usize,
            None => 0,
        };
        if buf_idx == 0 || buf_idx >= n_buf {
            continue;
        }
        let buffer = fb.deref(buffers + 4 * buf_idx)?;
        let Some((data_at, len)) = fb.vector(buffer, 0)? else {
            continue;
        };
        if len == 0 || len % 4 != 0 {
            continue;
        }
        let name = match fb.table_field(t, 3)? {
            Some(s) => {
                let n = fb.u32(s)? as usize;
                let s_start = s.checked_add(4).context("越界")?;
                let s_end = s_start.checked_add(n).context("越界")?;
                String::from_utf8_lossy(d.get(s_start..s_end).context("越界")?).into_owned()
            }
            None => continue,
        };
        let shape = match fb.vector(t, 0)? {
            Some((at, n)) => {
                n.checked_mul(4)
                    .and_then(|b| at.checked_add(b))
                    .filter(|&e| e <= d.len())
                    .context("shape 越界")?;
                (0..n)
                    .map(|j| fb.u32(at + 4 * j).map(|v| v as usize))
                    .collect::<Result<Vec<_>>>()?
            }
            None => Vec::new(),
        };
        let data_end = data_at.checked_add(len).context("张量数据越界")?;
        let bytes = d.get(data_at..data_end).context("张量数据越界")?;
        let values: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        out.insert(name, (shape, values));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f32_to_f16(v: f32) -> u16 {
        // 测试里只用到 [-1, 1] 的规格化小数，截断就够
        let bits = v.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        if v == 0.0 {
            return sign;
        }
        let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        sign | ((exp as u16) << 10) | ((bits >> 13) & 0x3ff) as u16
    }

    #[test]
    fn half_precision() {
        for v in [0.0f32, 1.0, -2.5, 0.000_061_035_156, 65504.0, 0.333_251_95] {
            assert_eq!(f16_to_f32(f32_to_f16(v)), v, "{v}");
        }
        assert_eq!(f16_to_f32(0x0001), 5.960_464_5e-8); // 最小的非规格化数
        assert!(f16_to_f32(0x7c00).is_infinite());
    }

    /// 随机权重的 WTNN 文件：字表只有「你」「好」「我」「说」。
    fn random_wtnn() -> Vec<u8> {
        let vocab_size = 1100usize;
        let mut blob = Vec::new();
        blob.extend_from_slice(b"WTNN");
        blob.extend_from_slice(&1u32.to_le_bytes());
        let meta = "wowtype-data: nnlm.bin 2026.1.1.0 test\n{\"name\":\"wowtype-nnlm\"}".as_bytes();
        blob.extend_from_slice(&(meta.len() as u32).to_le_bytes());
        blob.extend_from_slice(meta);
        for v in [vocab_size as u32, 4] {
            blob.extend_from_slice(&v.to_le_bytes());
        }
        for (cp, id) in [('你' as u32, 3u32), ('好' as u32, 4), ('我' as u32, 5), ('说' as u32, 6)] {
            blob.extend_from_slice(&cp.to_le_bytes());
            blob.extend_from_slice(&id.to_le_bytes());
        }
        let per_layer = 4 * D + 3 * D * D + 3 * D + D * D + D + 2 * FF * D + FF + D;
        let total = vocab_size * D + MAX_POS * D + LAYERS * per_layer + 2 * D;
        let mut seed = 7u32;
        for _ in 0..total {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let v = ((seed >> 8) % 2001) as f32 / 1000.0 - 1.0;
            blob.extend_from_slice(&f32_to_f16(v * 0.05).to_le_bytes());
        }
        blob
    }

    /// 造一个随机权重的 WTNN 文件：能读、打分是有限数、字表和说明都读出来；截断了要报错。
    #[test]
    fn reads_wtnn() {
        let vocab_size = 1100usize;
        let blob = random_wtnn();
        let model = Nnlm::from_bytes(&blob).expect("读得出来");
        assert_eq!(model.vocab_size(), vocab_size);
        assert_eq!(model.token('你'), 3);
        assert_eq!(model.token('他'), UNK);
        assert!(model.meta().unwrap().starts_with("wowtype-data: nnlm.bin 2026.1.1.0"));
        assert!(crate::datamark::scan(&blob).is_some_and(|m| m.version == "2026.1.1.0"));
        let s = model.score(&model.context_tokens("我说"), "你好");
        assert!(s.is_finite() && s < 0.0, "{s}");
        assert!(Nnlm::from_bytes(&blob[..blob.len() / 2]).is_err());
        let mut bad = blob.clone();
        bad[4] = 9;
        assert!(Nnlm::from_bytes(&bad).is_err());
    }

    /// 几行一起算的点积和一行一行算的一位不差（长度不是 8 的倍数时也是）。
    #[test]
    fn dot_rows_matches_dot() {
        let mut seed = 11u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((seed >> 8) % 20001) as f32 / 1000.0 - 10.0
        };
        for n in [1usize, 7, 8, 13, 64, 256, 1027] {
            let block: Vec<f32> = (0..n * ROWS).map(|_| next()).collect();
            let x: Vec<f32> = (0..n).map(|_| next()).collect();
            let got = dot_rows(&block, &x);
            for (j, v) in got.iter().enumerate() {
                assert_eq!(v.to_bits(), dot(&block[j * n..(j + 1) * n], &x).to_bits(), "n={n} row {j}");
            }
        }
    }

    /// 几句一起打分（同一层的前向放在一起算）和一句一句地打分、每次都从空缓存算，结果一位不差（#227）。
    #[test]
    fn scoring_together_matches_one_by_one() {
        let blob = random_wtnn();
        let texts = ["你好", "你好我说", "我说你好好", "说", "你我", "好好说说你我"];
        let alone: Vec<f64> = texts
            .iter()
            .map(|t| {
                let model = Nnlm::from_bytes(&blob).unwrap();
                model.score(&model.context_tokens("我说"), t)
            })
            .collect();
        let model = Nnlm::from_bytes(&blob).unwrap();
        let ctx = model.context_tokens("我说");
        let together = model.score_many(&ctx, &texts);
        assert_eq!(
            together.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            alone.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
        // 缓存里已经有一部分前缀时也一样
        let again = model.score_many(&ctx, &["你好我说你", "说说"]);
        let fresh = Nnlm::from_bytes(&blob).unwrap();
        assert_eq!(again[0].to_bits(), fresh.score(&ctx, "你好我说你").to_bits());
        assert_eq!(again[1].to_bits(), fresh.score(&ctx, "说说").to_bits());
        assert_eq!(model.score_many(&ctx, &[]), Vec::<f64>::new());
        assert_eq!(model.score_many(&ctx, &[""]), vec![0.0]);
    }

    /// 本机有模型文件时才跑（模型不随仓库分发）。WOWTYPE_NNLM 可指定路径。
    fn model() -> Option<Nnlm> {
        let path = std::env::var("WOWTYPE_NNLM").ok().or_else(|| {
            let home = std::env::var("HOME").ok()?;
            Some(format!(
                "{home}/.local/share/wowtype/wetype/nlrgpt2_nnlm.bin"
            ))
        })?;
        if !Path::new(&path).exists() {
            eprintln!("没有 {path}，跳过");
            return None;
        }
        Some(Nnlm::load(path).expect("加载模型"))
    }

    #[test]
    fn matches_reference_scores() {
        let Some(m) = model() else { return };
        assert_eq!(m.vocab_size(), 5594);
        assert_eq!(m.token('，'), 4);
        assert_eq!(m.token('的'), 5);
        // 数值来自 TFLite 官方运行时（LiteRT）
        let bos = [BOS];
        let a = m.score(&bos, "我今天很开心");
        assert!((a + 15.28).abs() < 0.05, "{a}");
        let b = m.score(&bos, "我今天很开薪");
        assert!(b < a - 15.0, "{b}");
        assert!(m.score(&bos, "我在家里") > m.score(&bos, "我再家里") + 5.0);
        let ctx = m.context_tokens("今天天气");
        let top: String = m.top_next(&ctx, 3).into_iter().map(|(c, _)| c).collect();
        assert!(top.contains('好'), "{top}");
    }

    #[test]
    fn cache_gives_same_result() {
        let Some(m) = model() else { return };
        let ctx = m.context_tokens("我们明天");
        let first = m.score(&ctx, "一起去吃饭");
        let again = m.score(&ctx, "一起去吃饭");
        assert_eq!(first, again);
        m.cache.lock().unwrap().states.clear();
        let fresh = m.score(&ctx, "一起去吃饭");
        assert!((first - fresh).abs() < 1e-4);
    }

    #[test]
    fn context_tokens_preserves_cross_line_and_anchors_cache() {
        let model = Nnlm::from_bytes(&random_wtnn()).unwrap();
        let multi = model.context_tokens("我说\n你好");
        assert!(multi.len() >= 5, "should keep tokens across newline: {multi:?}");
        // 超长文本按 32 字块对齐截断，连续新增 1..20 字时前缀起点保持稳定
        let base: String = "我说你好".repeat(25); // 100 chars > 96
        let t1 = model.context_tokens(&base);
        let t2 = model.context_tokens(&format!("{base}你"));
        assert!(t1.len() <= MAX_CONTEXT + 1);
        assert!(t2.len() <= MAX_CONTEXT + 1);
        assert_eq!(t1[..], t2[..t1.len()], "prefix should stay anchored for KV cache hit");
    }

    #[test]
    fn score_many_with_right_matches_separate_scores() {
        let model = Nnlm::from_bytes(&random_wtnn()).unwrap();
        let prefix = model.context_tokens("我说");
        let right = model.right_context_tokens("你好\n忽略", 6);
        assert_eq!(right.len(), 2);
        let combined = model.score_many_with_right(&prefix, &["你", "我"], &right, 0.7);
        for (i, cand) in ["你", "我"].iter().enumerate() {
            let left_s = model.score(&prefix, cand);
            let mut full_prefix = prefix.clone();
            full_prefix.extend(cand.chars().map(|c| model.token(c)));
            let right_s = model.score(&full_prefix, "你好");
            let expected = left_s + 0.7 * right_s;
            assert!(
                (combined[i] - expected).abs() < 1e-4,
                "cand={cand}: got {} expected {}",
                combined[i],
                expected
            );
        }
    }

    #[test]
    fn top_next_many_matches_top_next() {
        let blob = random_wtnn();
        let m_batch = Nnlm::from_bytes(&blob).unwrap();
        let p1 = m_batch.context_tokens("我说");
        let p2 = m_batch.context_tokens("你好");
        let p3 = m_batch.context_tokens("我说你");
        let batched = m_batch.top_next_many(&[&p1, &p2, &p3], 4);
        let warm = m_batch.top_next_many(&[&p1, &p2, &p3], 4);
        assert_eq!(batched, warm);
        for (i, p) in [&p1, &p2, &p3].iter().enumerate() {
            let m_single = Nnlm::from_bytes(&blob).unwrap();
            let single = m_single.top_next(p, 4);
            assert_eq!(batched[i], single);
        }
    }

    #[test]
    fn rejects_corrupted_wtnn_and_non_finite_layer_weights() {
        let blob = random_wtnn();
        // 1. 末尾 lnf_b 放 NaN -> 拒绝
        let mut bad_lnf_b = blob.clone();
        let len = bad_lnf_b.len();
        bad_lnf_b[len - 2..len].copy_from_slice(&0x7e00u16.to_le_bytes()); // f16 NaN
        assert!(Nnlm::from_bytes(&bad_lnf_b).is_err());

        // 2. 中间层权重放 +Inf -> 拒绝
        let mut bad_layer = blob.clone();
        let mid = (len / 2) & !1;
        bad_layer[mid..mid + 2].copy_from_slice(&0x7c00u16.to_le_bytes()); // f16 +Inf
        assert!(Nnlm::from_bytes(&bad_layer).is_err());

        // 3. meta_len 溢出（u32::MAX）-> 不 panic，返回 Err
        let mut bad_meta = blob[..32].to_vec();
        bad_meta[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Nnlm::from_bytes(&bad_meta).is_err());

        // 4. 畸形 TFLite 头（tfl_len = u32::MAX）-> 不 panic，返回 Err
        let mut bad_tfl = vec![0u8; 32];
        bad_tfl[0] = 1;
        bad_tfl[1..5].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Nnlm::from_bytes(&bad_tfl).is_err());
    }

    #[test]
    fn concurrent_scoring_matches_single_threaded() {
        let blob = random_wtnn();
        let expected_model = Nnlm::from_bytes(&blob).unwrap();
        let ctx = expected_model.context_tokens("我说");
        let expected = expected_model.score_many(&ctx, &["你好", "你好我说", "说说"]);

        let shared = Arc::new(Nnlm::from_bytes(&blob).unwrap());
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let m = Arc::clone(&shared);
                let c = ctx.clone();
                std::thread::spawn(move || m.score_many(&c, &["你好", "你好我说", "说说"]))
            })
            .collect();
        for h in handles {
            let got = h.join().unwrap();
            assert_eq!(
                got.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
            );
        }
    }
}
