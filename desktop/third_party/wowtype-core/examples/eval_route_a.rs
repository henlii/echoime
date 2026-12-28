/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 路线 A 离线评测工具：对全拼整句、简拼、混拼、纠错、上下文消歧、半句预测以及动态学习回路进行量化打分。
 */
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use wowtype_core::lexicon::MemoryLexicon;
use wowtype_core::lm::BigramLm;
use wowtype_core::wordlm::WordLm;
use wowtype_core::Engine;

#[derive(Default)]
struct CatStat {
    total: usize,
    top1: usize,
    top3: usize,
    top5: usize,
    total_us: u128,
    misses: Vec<String>,
}

fn load_runtime_engine(data_dir: &Path, include_colloquial: bool) -> Engine {
    let lex_path = data_dir.join("lexicon.tsv");
    let lex = Arc::new(
        MemoryLexicon::from_tsv_path(&lex_path)
            .unwrap_or_else(|e| panic!("加载词库失败 {}: {e}", lex_path.display())),
    );
    let lm_path = data_dir.join("words.lm");
    let lm: Arc<dyn wowtype_core::lm::LanguageModel> = if lm_path.is_file() {
        Arc::new(
            WordLm::load(&lm_path)
                .unwrap_or_else(|e| panic!("加载语言模型失败 {}: {e}", lm_path.display())),
        )
    } else {
        Arc::new(BigramLm::default())
    };
    let mut cfg = wowtype_core::EngineConfig::default();
    cfg.max_candidates = 20;
    let engine = Engine::new(lex, lm).with_config(cfg);
    let en_path = data_dir.join("english.txt");
    if en_path.is_file() {
        let _ = engine.load_english(&en_path);
    }
    let nnlm_path = data_dir.join("nnlm.bin");
    if nnlm_path.is_file() {
        let _ = engine.load_nnlm(&nnlm_path);
    }
    if include_colloquial {
        let colloquial = Path::new("scripts/daily-colloquial.tsv");
        if colloquial.is_file() {
            let _ = engine.load_extra_dict(colloquial);
        }
    }
    engine
}

fn eval_learn_cycle(data_dir: &Path) -> (usize, usize, Vec<String>) {
    let mut passed = 0usize;
    let mut total = 0usize;
    let mut details = Vec::new();
    let t0 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1_700_000_000_000)
        .saturating_sub(1_000_000);

    // 1. 简拼选词记忆：输入 xzy 明确选「先这样」（未学前不在前 5），再次打 xzy 应直接排第 1
    {
        total += 1;
        let engine = load_runtime_engine(data_dir, true);
        let cands = engine.input_at("xzy", t0);
        let target = cands.iter().find(|c| c.text == "先这样").cloned();
        let ok = if let Some(c) = target {
            engine.record_selection_with_pinyin_at(&c.text, Some(&c.pinyin), t0);
            let after = engine.input_at("xzy", t0 + 1000);
            let top = after.first().map(|x| x.text.as_str()).unwrap_or("");
            if top == "先这样" {
                true
            } else {
                details.push(format!("FAIL learn.jianpin_pin: xzy -> top1={top}"));
                false
            }
        } else {
            // 即使初次不在前 20，通过显式传入输入键与词也应记住并下次召回置顶
            engine.record_selection_with_pinyin_at("先这样", Some("xian zhe yang"), t0);
            let after = engine.input_at("xzy", t0 + 1000);
            let top = after.first().map(|x| x.text.as_str()).unwrap_or("");
            if top == "先这样" {
                true
            } else {
                details.push(format!("FAIL learn.jianpin_pin: xzy -> top1={top}"));
                false
            }
        };
        if ok {
            passed += 1;
        }
    }

    // 2. 2 次快速入库：自定义 3 字词「星澜阁」两次选词后应进入用户词库并首位命中
    {
        total += 1;
        let engine = load_runtime_engine(data_dir, false);
        engine.record_selection_with_pinyin_at("星澜阁", Some("xing lan ge"), t0);
        engine.record_selection_with_pinyin_at("星澜阁", Some("xing lan ge"), t0 + 2000);
        let after = engine.input_at("xinglange", t0 + 4000);
        let top = after.first().map(|x| x.text.as_str()).unwrap_or("");
        if top == "星澜阁" {
            passed += 1;
        } else {
            details.push(format!("FAIL learn.two_shot_user_word: xinglange -> top1={top}"));
        }
    }

    // 3. 长句自动拆子词：包含新词组合的整句上屏两次后，单独打其中 2-4 字子词能直接出词
    {
        total += 1;
        let engine = load_runtime_engine(data_dir, false);
        // 模拟分次拼出长句「今天去星澜阁吃饭」里带的新词
        let _ = engine.input_at("jintianquxinglangechifan", t0);
        engine.record_selection_with_pinyin_at(
            "今天去星澜阁吃饭",
            Some("jin tian qu xing lan ge chi fan"),
            t0 + 1000,
        );
        engine.record_selection_with_pinyin_at(
            "星澜阁真不错",
            Some("xing lan ge zhen bu cuo"),
            t0 + 2000,
        );
        let after = engine.input_at("xinglange", t0 + 3000);
        let hit = after.iter().take(3).any(|x| x.text == "星澜阁");
        if hit {
            passed += 1;
        } else {
            let tops: Vec<&str> = after.iter().take(3).map(|x| x.text.as_str()).collect();
            details.push(format!("FAIL learn.sentence_subphrase: xinglange -> {tops:?}"));
        }
    }

    // 4. 退格改选持久化纠偏：选错后退格改选另一个同音词，即使超过 90 秒（或重启加载历史）仍优先正确词
    {
        total += 1;
        let engine = load_runtime_engine(data_dir, false);
        let dir = env::temp_dir().join(format!("echoime_eval_corr_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let hist = dir.join("history.tsv");
        let user = dir.join("user.tsv");

        // 先让「实例」有较高热度
        for i in 0..3 {
            engine.record_selection_with_pinyin_at("实例", Some("shi li"), t0 + i * 1000);
        }
        // 上屏「实例」后立刻退格拒绝，并改选「实力」
        engine.record_backspace_rejection_at("shili", "实例", t0 + 5000);
        engine.record_selection_with_pinyin_at("实力", Some("shi li"), t0 + 6000);
        let _ = engine.save_history(&hist);
        let _ = engine.save_user_dict(&user);

        // 模拟重启并在 10 分钟后重打 shili
        let engine2 = load_runtime_engine(data_dir, false);
        let _ = engine2.load_user_dict(&user);
        let _ = engine2.load_history(&hist);
        let after = engine2.input_at("shili", t0 + 600_000);
        let top = after.first().map(|x| x.text.as_str()).unwrap_or("");
        let _ = fs::remove_dir_all(&dir);
        if top == "实力" {
            passed += 1;
        } else {
            details.push(format!("FAIL learn.persistent_correction: shili -> top1={top}"));
        }
    }

    // 5. 忽略回滚降权：某词靠历史排首位后，用户连续跳过选其他词，最终应让位
    {
        total += 1;
        let engine = load_runtime_engine(data_dir, false);
        for i in 0..3 {
            engine.record_selection_with_pinyin_at("实例", Some("shi li"), t0 + i * 1000);
        }
        // 连续 4 次输入 shili 但都不选首位「实例」，而选「实力」
        for i in 0..4 {
            let _ = engine.input_at("shili", t0 + 10_000 + i * 2000);
            engine.record_selection_with_pinyin_at("实力", Some("shi li"), t0 + 11_000 + i * 2000);
        }
        let after = engine.input_at("shili", t0 + 30_000);
        let top = after.first().map(|x| x.text.as_str()).unwrap_or("");
        let rollback = after
            .iter()
            .find(|c| c.text == "实例")
            .map(|c| c.features.user_word_rollback_score)
            .unwrap_or(0.0);
        if top == "实力" && rollback > 0.0 {
            passed += 1;
        } else {
            details.push(format!(
                "FAIL learn.rollback_demote: shili -> top1={top}, 实例 rollback={rollback:.3}"
            ));
        }
    }

    (passed, total, details)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let include_colloquial = args.iter().any(|a| a == "--with-colloquial");
    let verbose = args.iter().any(|a| a == "--verbose");

    let data_dir = PathBuf::from("desktop/runtime/wowtype-data");
    let eval_path = PathBuf::from("desktop/third_party/wowtype-core/data/route_a_eval.tsv");
    let t_load = Instant::now();
    let engine = load_runtime_engine(&data_dir, include_colloquial);
    eprintln!(
        "加载引擎耗时: {:.1} ms (with_colloquial={})",
        t_load.elapsed().as_secs_f64() * 1000.0,
        include_colloquial
    );

    let content = fs::read_to_string(&eval_path)
        .unwrap_or_else(|e| panic!("读取评测集失败 {}: {e}", eval_path.display()));
    let mut stats: BTreeMap<String, CatStat> = BTreeMap::new();

    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 4 {
            continue;
        }
        let cat = cols[0];
        let ctx = cols[1];
        let input = cols[2];
        let expected: Vec<&str> = cols[3].split('|').filter(|s| !s.is_empty()).collect();

        let stat = stats.entry(cat.to_string()).or_default();
        stat.total += 1;

        let t0 = Instant::now();
        let results: Vec<String> = if cat == "predict" {
            let full_before = format!("{ctx}{input}");
            engine.set_context(&full_before);
            engine.associate(&full_before, input, 10)
        } else {
            engine.set_context(ctx);
            engine.set_right_context("");
            engine
                .input(input)
                .into_iter()
                .take(10)
                .map(|c| c.text)
                .collect()
        };
        stat.total_us += t0.elapsed().as_micros();

        let rank = results
            .iter()
            .position(|r| expected.iter().any(|e| r == e));
        match rank {
            Some(0) => {
                stat.top1 += 1;
                stat.top3 += 1;
                stat.top5 += 1;
            }
            Some(i) if i < 3 => {
                stat.top3 += 1;
                stat.top5 += 1;
                if verbose {
                    stat.misses.push(format!(
                        "[top{}] {}|{} -> {:?} (want {:?})",
                        i + 1,
                        ctx,
                        input,
                        &results[..results.len().min(3)],
                        expected
                    ));
                }
            }
            Some(i) if i < 5 => {
                stat.top5 += 1;
                if verbose {
                    stat.misses.push(format!(
                        "[top{}] {}|{} -> {:?} (want {:?})",
                        i + 1,
                        ctx,
                        input,
                        &results[..results.len().min(5)],
                        expected
                    ));
                }
            }
            _ => {
                stat.misses.push(format!(
                    "[MISS] {}|{} -> {:?} (want {:?})",
                    ctx,
                    input,
                    &results[..results.len().min(5)],
                    expected
                ));
            }
        }
    }

    println!("\n=== EchoIME 路线 A 离线评测结果 ===");
    println!(
        "{:<16} {:>6} {:>9} {:>9} {:>9} {:>10}",
        "类别", "样本", "Top-1", "Top-3", "Top-5", "均耗时(ms)"
    );
    let (mut sum_n, mut sum_1, mut sum_3, mut sum_5) = (0usize, 0usize, 0usize, 0usize);
    for (cat, s) in &stats {
        let pct = |x: usize| 100.0 * x as f64 / s.total.max(1) as f64;
        let avg_ms = (s.total_us as f64 / s.total.max(1) as f64) / 1000.0;
        println!(
            "{:<16} {:>6} {:>8.1}% {:>8.1}% {:>8.1}% {:>10.2}",
            cat,
            s.total,
            pct(s.top1),
            pct(s.top3),
            pct(s.top5),
            avg_ms
        );
        if cat != "predict" {
            sum_n += s.total;
            sum_1 += s.top1;
            sum_3 += s.top3;
            sum_5 += s.top5;
        }
    }
    println!(
        "{:<16} {:>6} {:>8.1}% {:>8.1}% {:>8.1}%",
        "INPUT_TOTAL",
        sum_n,
        100.0 * sum_1 as f64 / sum_n.max(1) as f64,
        100.0 * sum_3 as f64 / sum_n.max(1) as f64,
        100.0 * sum_5 as f64 / sum_n.max(1) as f64
    );

    let (lp, lt, ldetails) = eval_learn_cycle(&data_dir);
    println!("\n动态学习与纠偏回路: {}/{}", lp, lt);
    for d in &ldetails {
        println!("  {d}");
    }
    if verbose {
        println!("\n--- 未命中/非首位明细 ---");
        for (cat, s) in &stats {
            if !s.misses.is_empty() {
                println!("[{cat}]");
                for m in &s.misses {
                    println!("  {m}");
                }
            }
        }
    }
}
