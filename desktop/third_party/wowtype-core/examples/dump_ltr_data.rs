/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 导出用于训练 GBDT LTR 排序模型的离线特征组（JSONL）。
 * 严格排除 `data/route_a_eval.tsv` 中的全部评测样本，避免训练集与验证集泄漏。
 */
use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wowtype_core::lexicon::MemoryLexicon;
use wowtype_core::lm::BigramLm;
use wowtype_core::rank::LinearRanker;
use wowtype_core::wordlm::WordLm;
use wowtype_core::Engine;

struct QueryCase {
    cat: &'static str,
    context: String,
    input: String,
    expected: String,
}

fn load_eval_exclusions(eval_path: &Path) -> (HashSet<String>, HashSet<String>) {
    let mut inputs = HashSet::new();
    let mut texts = HashSet::new();
    if let Ok(content) = fs::read_to_string(eval_path) {
        for raw in content.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() >= 4 {
                inputs.insert(cols[2].to_ascii_lowercase());
                for t in cols[3].split('|') {
                    if !t.is_empty() {
                        texts.insert(t.to_string());
                    }
                }
            }
        }
    }
    (inputs, texts)
}

fn swap_adjacent(s: &str) -> Option<String> {
    let mut bytes = s.as_bytes().to_vec();
    if bytes.len() < 4 {
        return None;
    }
    let idx = bytes.len() / 2;
    if bytes[idx] == bytes[idx - 1] {
        return None;
    }
    bytes.swap(idx - 1, idx);
    String::from_utf8(bytes).ok()
}

fn main() {
    let out_path = env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/echoime_ltr_train.jsonl"));

    let data_dir = PathBuf::from("desktop/runtime/wowtype-data");
    let eval_path = PathBuf::from("desktop/third_party/wowtype-core/data/route_a_eval.tsv");
    let (excl_inputs, excl_texts) = load_eval_exclusions(&eval_path);

    let lex = Arc::new(MemoryLexicon::from_tsv_path(data_dir.join("lexicon.tsv")).unwrap());
    let lm: Arc<dyn wowtype_core::lm::LanguageModel> = if data_dir.join("words.lm").is_file() {
        Arc::new(WordLm::load(data_dir.join("words.lm")).unwrap())
    } else {
        Arc::new(BigramLm::default())
    };
    let mut cfg = wowtype_core::EngineConfig::default();
    cfg.max_candidates = 16;
    // 导出无 LTR 的基线特征与基础分数，让 GBDT 学习纯残差修正
    let engine = Engine::new(lex, lm)
        .with_config(cfg)
        .with_ranker(Arc::new(LinearRanker::default()));
    if data_dir.join("english.txt").is_file() {
        let _ = engine.load_english(data_dir.join("english.txt"));
    }
    if data_dir.join("nnlm.bin").is_file() {
        let _ = engine.load_nnlm(data_dir.join("nnlm.bin"));
    }
    let colloquial_path = Path::new("scripts/daily-colloquial.tsv");
    if colloquial_path.is_file() {
        let _ = engine.load_extra_dict(colloquial_path);
    }

    let mut cases: Vec<QueryCase> = Vec::new();
    let mut seen_key: HashSet<(String, String)> = HashSet::new();
    let mut push_case = |cat: &'static str, ctx: String, input: String, expected: String| {
        let lower = input.to_ascii_lowercase();
        if lower.len() < 2
            || excl_inputs.contains(&lower)
            || excl_texts.contains(&expected)
            || !seen_key.insert((ctx.clone(), lower.clone()))
        {
            return;
        }
        cases.push(QueryCase {
            cat,
            context: ctx,
            input: lower,
            expected,
        });
    };

    // 1. 从 daily-colloquial.tsv 派生全拼、简拼、混拼、前缀补全与对调纠错样本（严格排除 eval 集）
    if let Ok(content) = fs::read_to_string(colloquial_path) {
        let mut idx = 0usize;
        for raw in content.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() < 2 {
                continue;
            }
            let syls: Vec<&str> = cols[0].split_whitespace().collect();
            let word = cols[1].trim().to_string();
            let chars = word.chars().count();
            if syls.len() != chars || !(2..=7).contains(&chars) {
                continue;
            }
            let full: String = syls.concat();
            let jp: String = syls
                .iter()
                .filter_map(|s| s.bytes().next().map(char::from))
                .collect();

            // 全拼
            if idx % 2 == 0 {
                push_case("full", String::new(), full.clone(), word.clone());
            }
            // 简拼（3~4 字）
            if (3..=4).contains(&chars) && idx % 3 == 0 {
                push_case("jianpin", String::new(), jp.clone(), word.clone());
            }
            // 混拼（前几音节全拼 + 末尾 1~2 音节声母）
            if chars >= 3 && idx % 3 == 1 {
                let split = chars - 1;
                let mut mixed: String = syls[..split].concat();
                if let Some(ch) = syls[split].bytes().next() {
                    mixed.push(ch as char);
                }
                push_case("mixed", String::new(), mixed, word.clone());
            }
            // 前缀补全（去掉末尾 1 字母）
            if full.len() >= 6 && idx % 4 == 0 {
                push_case(
                    "prefix",
                    String::new(),
                    full[..full.len() - 1].to_string(),
                    word.clone(),
                );
            }
            // 两键对调纠错
            if (2..=4).contains(&chars) && idx % 4 == 2 {
                if let Some(swapped) = swap_adjacent(&full) {
                    push_case("typo", String::new(), swapped, word.clone());
                }
            }
            idx += 1;
        }
    }

    // 2. 补充一批公开通用口语整句、上下文消歧与高频双字纠错训练样本（均不在 route_a_eval.tsv 中）
    let extra_full = [
        ("woxianzaijiuchufa", "我现在就出发"),
        ("mingtianzaoshangjian", "明天早上见"),
        ("jintianzhongwuchishenme", "今天中午吃什么"),
        ("zhegebanfazhenbucuo", "这个办法真不错"),
        ("bangwofayixiawenjian", "帮我发一下文件"),
        ("woyijingshoudaole", "我已经收到了"),
        ("dengwohuilaizaishuo", "等我回来再说"),
        ("nikanzheyangxingbuxing", "你看这样行不行"),
        ("womengaihuijiale", "我们该回家了"),
        ("zhegejiagehaikeyiba", "这个价格还可以吧"),
        ("qingbangwoquerenyixia", "请帮我确认一下"),
        ("zhegechengxupaoqilaile", "这个程序跑起来了"),
        ("shoujidianliangbuduole", "手机电量不多了"),
        ("zuotianwanshangshuidehenhao", "昨天晚上睡得很好"),
        ("xiagezhoumoqupaishan", "下个周末去爬山"),
        ("zhegeyoujianxuyaohuifu", "这个邮件需要回复"),
        ("wangluoyoudiankale", "网络有点卡了"),
        ("chongqiyixiashishi", "重启一下试试"),
        ("wobajieguofageini", "我把结果发给你"),
        ("xianzaikeyikaishile", "现在可以开始了"),
        ("zhegedifanghenhaozhao", "这个地方很好找"),
        ("womingtianbuxuyaojiaban", "我明天不需要加班"),
        ("qingwenzenmelianxikefu", "请问怎么联系客服"),
        ("zhegeshezhiyijingbaocunle", "这个设置已经保存了"),
        ("niyoumeiyoukongyikuaiqu", "你有没有空一块去"),
        ("gaishuiyijiaolewanan", "该睡一觉了晚安"),
        ("gangcaimeitingqingchu", "刚才没听清楚"),
        ("buxuyaozhememafan", "不需要这么麻烦"),
        ("zhecihuodonghenchenggong", "这次活动很成功"),
        ("yihouyoujihuizaihezuo", "以后有机会再合作"),
    ];
    for (inp, exp) in extra_full {
        push_case("full", String::new(), inp.into(), exp.into());
    }
    let extra_ctx = [
        ("请帮我", "dakai", "打开"),
        ("把文件", "fasong", "发送"),
        ("今天天气", "bucuo", "不错"),
        ("这个功能", "xuyao", "需要"),
        ("重启电脑", "yihou", "以后"),
        ("明天早上", "qichuang", "起床"),
        ("我们一起", "chifan", "吃饭"),
        ("麻烦你", "bangmang", "帮忙"),
        ("不好意思", "chidao", "迟到"),
        ("先把代码", "tijiao", "提交"),
        ("看一下", "rizhi", "日志"),
        ("手机收到", "duanxin", "短信"),
        ("连接一下", "wangluo", "网络"),
        ("保存这个", "peizhi", "配置"),
        ("测试通过", "yihou", "以后"),
    ];
    for (ctx, inp, exp) in extra_ctx {
        push_case("context", ctx.into(), inp.into(), exp.into());
    }

    let file = fs::File::create(&out_path)
        .unwrap_or_else(|e| panic!("创建输出文件失败 {}: {e}", out_path.display()));
    let mut writer = BufWriter::new(file);
    let mut exported = 0usize;
    let mut baseline_top1 = 0usize;

    for case in &cases {
        engine.set_context(&case.context);
        engine.set_right_context("");
        let cands = engine.input(&case.input);
        let non_raw: Vec<_> = cands
            .into_iter()
            .filter(|c| !c.pinyin.is_empty() && !c.words.is_empty())
            .take(12)
            .collect();
        if non_raw.len() < 2 {
            continue;
        }
        let Some(pos_idx) = non_raw.iter().position(|c| c.text == case.expected) else {
            continue;
        };
        if pos_idx == 0 {
            baseline_top1 += 1;
        }
        let best_s = non_raw
            .iter()
            .map(|c| c.score)
            .fold(f64::NEG_INFINITY, f64::max);
        let items: Vec<serde_json::Value> = non_raw
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let feats: Vec<f32> = c.features.to_vector().to_vec();
                serde_json::json!({
                    "label": if i == pos_idx { 1 } else { 0 },
                    "base_score": (c.score - best_s),
                    "features": feats,
                })
            })
            .collect();
        let row = serde_json::json!({
            "cat": case.cat,
            "input": case.input,
            "items": items,
        });
        writeln!(writer, "{row}").unwrap();
        exported += 1;
    }
    writer.flush().unwrap();
    eprintln!(
        "导出 LTR 训练组: {} / {} (无 LTR 基线 Top-1: {:.1}%) -> {}",
        exported,
        cases.len(),
        100.0 * baseline_top1 as f64 / exported.max(1) as f64,
        out_path.display()
    );
}
