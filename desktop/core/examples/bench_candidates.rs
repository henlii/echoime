/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
//! 本地候选匹配与重排实测基准（连接宿主机真实 librime + rime-ice + chinese-ime-lm 4M）。

use echoime_core::rime_bootstrap::bootstrap_rime_user_dir;
use echoime_core::rime_engine::{EchoRimeEngine, ImeBackend};
use echoime_core::reranker::RerankerModel;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn type_word(engine: &mut EchoRimeEngine, sid: u64, pinyin: &str) -> Vec<String> {
    let _ = engine.clear_composition(sid);
    let mut last_cands = Vec::new();
    for b in pinyin.bytes() {
        let out = engine.process_key(sid, b as i32, 0);
        last_cands = out.context.candidates.into_iter().map(|c| c.text).collect();
    }
    let _ = engine.clear_composition(sid);
    last_cands
}

fn run_suite(
    dll: &Path,
    zip: &Path,
    enable_correction: bool,
    reranker_path: Option<&Path>,
    label: &str,
) {
    let tmp = std::env::temp_dir().join(format!(
        "echoime_bench_{}_{}",
        std::process::id(),
        if enable_correction { "corr_on" } else { "corr_off" }
    ));
    let _ = fs::remove_dir_all(&tmp);
    let user_dir = tmp.join("user");
    let sync_dir = tmp.join("sync");
    let log_dir = tmp.join("log");
    let shared_dir = PathBuf::from("/usr/share/rime-data");

    bootstrap_rime_user_dir(&user_dir, &sync_dir, "bench-node", Some(zip))
        .expect("bootstrap rime-ice failed");

    let custom_yaml = format!(
        "patch:\n  \"translator/enable_correction\": {}\n  \"translator/max_sentences\": 5\n  \"engine/filters/+\":\n    - lua_filter@*echoime_meta\n",
        enable_correction
    );
    fs::write(user_dir.join("rime_ice.custom.yaml"), custom_yaml).unwrap();

    let mut engine =
        EchoRimeEngine::start(dll, &shared_dir, &user_dir, &log_dir).expect("start librime failed");
    if let Some(rp) = reranker_path {
        if rp.is_file() {
            let t0 = Instant::now();
            let model = RerankerModel::load_from_file(rp).expect("load reranker failed");
            println!(
                "[{label}] Loaded chinese-ime-lm 4M in {:.1} ms (license={})",
                t0.elapsed().as_secs_f64() * 1000.0,
                model.license()
            );
            engine.set_reranker_model(Some(model));
        }
    }

    let (sid, _) = engine.create_session("bench").expect("create session");

    let exact_cases = [
        ("jiucuo", "纠错"),
        ("nihao", "你好"),
        ("zhongguo", "中国"),
        ("weixin", "微信"),
        ("shurufa", "输入法"),
        ("wenjian", "文件"),
        ("diannao", "电脑"),
        ("gongzuo", "工作"),
        ("mingtian", "明天"),
        ("pingguo", "苹果"),
        ("women", "我们"),
        ("shenme", "什么"),
        ("zhege", "这个"),
        ("xiexie", "谢谢"),
        ("xiazai", "下载"),
        ("fangan", "方案"),
    ];

    let mut exact_hit = 0usize;
    let mut jiucuo_top = Vec::new();
    let t_exact = Instant::now();
    for (py, expected) in exact_cases {
        let cands = type_word(&mut engine, sid, py);
        if py == "jiucuo" {
            jiucuo_top = cands.iter().take(5).cloned().collect();
        }
        if cands.first().map(|s| s.as_str()) == Some(expected) {
            exact_hit += 1;
        }
    }
    let exact_ms = t_exact.elapsed().as_secs_f64() * 1000.0;

    let typo_cases = [
        ("jiucup", "纠错"),
        ("womwn", "我们"),
        ("shenmr", "什么"),
        ("zhegr", "这个"),
        ("nihoa", "你好"),
        ("pungguo", "苹果"),
        ("xiexiw", "谢谢"),
        ("mingtiam", "明天"),
        ("shurufq", "输入法"),
        ("gongzup", "工作"),
        ("niihao", "你好"),
        ("diannqo", "电脑"),
        ("wenjiah", "文件"),
    ];
    let mut typo_hit = 0usize;
    let t_typo = Instant::now();
    for (py, expected) in typo_cases {
        let cands = type_word(&mut engine, sid, py);
        if cands.first().map(|s| s.as_str()) == Some(expected) {
            typo_hit += 1;
        }
    }
    let typo_ms = t_typo.elapsed().as_secs_f64() * 1000.0;

    println!(
        "[{label}] exact_top1={exact_hit}/{} ({:.1}%, {:.1} ms) | typo_top1={typo_hit}/{} ({:.1}%, {:.1} ms) | jiucuo={:?}",
        exact_cases.len(),
        exact_hit as f64 * 100.0 / exact_cases.len() as f64,
        exact_ms,
        typo_cases.len(),
        typo_hit as f64 * 100.0 / typo_cases.len() as f64,
        typo_ms,
        jiucuo_top
    );

    // 回归验证：简拼 konggej 必须显示「空格键」、get_state 一致、按空格上屏「空格键」
    for (py, expected) in [("konggej", "空格键"), ("shuruf", "输入法"), ("jiucup", "纠错")] {
        let _ = engine.clear_composition(sid);
        let mut shown = String::new();
        for b in py.bytes() {
            let out = engine.process_key(sid, b as i32, 0);
            shown = out.context.candidates.first().map(|c| c.text.clone()).unwrap_or_default();
        }
        let (state_ctx, _) = engine.get_state(sid);
        let state_top = state_ctx.candidates.first().map(|c| c.text.clone()).unwrap_or_default();
        let commit_out = engine.process_key(sid, 0x20, 0);
        let committed = commit_out.commit.unwrap_or_default();
        println!(
            "  [regression] {py}: shown={shown:?} | get_state={state_top:?} | space_commit={committed:?} (expect={expected:?})"
        );
        assert_eq!(shown, state_top, "display and get_state diverged for {py}");
        assert_eq!(shown, committed, "display and Space commit diverged for {py}");
        assert_eq!(committed, expected, "unexpected commit for {py}");
    }

    drop(engine);
    let _ = fs::remove_dir_all(&tmp);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("new");
    let reranker_path = args.get(2).map(PathBuf::from);
    let dll = PathBuf::from("/usr/lib/x86_64-linux-gnu/librime.so.1");
    let zip = PathBuf::from("app/src/main/assets/echoime/rime-ice.zip");
    if !dll.is_file() || !zip.is_file() {
        eprintln!("Missing librime.so.1 or rime-ice.zip");
        std::process::exit(1);
    }

    if mode == "old" {
        run_suite(&dll, &zip, true, None, "old-v0.4.5(enable_correction=true)");
    } else {
        run_suite(
            &dll,
            &zip,
            false,
            reranker_path.as_deref(),
            "new(enable_correction=false + gated_corrector + chinese-ime-lm-4M)",
        );
    }
}
