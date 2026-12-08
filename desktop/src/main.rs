/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai_client;
mod config;
mod failover;
mod hash;
mod models;
mod native_ui;
mod rime_sync;
mod state;
mod sync_clipboard;
mod transfer;
mod weasel_config;
mod web_ui;
mod webdav;

#[cfg(windows)]
#[path = "win_platform.rs"]
mod platform;
#[cfg(not(windows))]
#[path = "platform_stub.rs"]
mod platform;

use crate::config::{data_dir, default_config_path, AppConfig};
use crate::hash::{hash_file, hash_text};
use crate::platform::{ClipboardContent, TrayAction};
use crate::rime_sync::sync_rime_webdav;
use crate::state::AppState;
use crate::sync_clipboard::{now_ms, CachedAttachment, PullOutcome, SyncClipboardClient};
use crate::transfer::TransferEngine;
use rand::RngCore;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn generate_session_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn token_file_path() -> PathBuf {
    data_dir().join("session.token")
}

fn forward_to_running_instance(port: u16, send_files: &[String]) {
    let token = fs::read_to_string(token_file_path()).unwrap_or_default();
    let token = token.trim();
    if token.is_empty() {
        return;
    }
    if let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        if !send_files.is_empty() {
            let _ = client
                .post(format!("http://127.0.0.1:{port}/api/queue-send"))
                .header("X-EchoIME-Token", token)
                .json(&serde_json::json!({ "paths": send_files }))
                .send();
        }
        let _ = client
            .post(format!("http://127.0.0.1:{port}/api/open-ui"))
            .header("X-EchoIME-Token", token)
            .send();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut config_path = default_config_path();
    let mut sync_rime_once = false;
    let mut open_ui_on_start = false;
    let mut open_web_ui_on_start = false;
    let mut send_files: Vec<String> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--config" if i + 1 < args.len() => {
                config_path = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--sync-rime-once" => {
                sync_rime_once = true;
                i += 1;
            }
            "--open-ui" => {
                open_ui_on_start = true;
                i += 1;
            }
            "--web-ui" => {
                open_web_ui_on_start = true;
                i += 1;
            }
            "--send" => {
                i += 1;
                while i < args.len() && !args[i].starts_with("--") {
                    send_files.push(args[i].clone());
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }

    let cfg = AppConfig::load_or_default(&config_path);

    if sync_rime_once {
        let ep = cfg.effective_webdav_endpoint();
        match sync_rime_webdav(
            &ep,
            &cfg.device_id,
            Path::new(&cfg.rime_sync_dir),
            &cfg.weasel_deployer_path,
        ) {
            Ok(s) => {
                println!("{}", s.to_display_text());
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Rime 同步失败：{e}");
                std::process::exit(1);
            }
        }
    }

    // Single-instance check
    let _single_guard = match platform::acquire_single_instance() {
        Some(g) => g,
        None => {
            forward_to_running_instance(cfg.ui_port, &send_files);
            return;
        }
    };

    let token = generate_session_token();
    let _ = fs::create_dir_all(data_dir());
    let _ = fs::write(token_file_path(), &token);

    let state = AppState::new(config_path, cfg, token);
    let has_queued = !send_files.is_empty();
    if has_queued {
        *state.queued_send_files.lock().unwrap() = send_files;
        open_ui_on_start = true;
    }
    state.log("EchoIME Companion 启动");

    // 1. Local Web UI server
    {
        let st = state.clone();
        thread::spawn(move || web_ui::start_web_ui_server(st));
    }

    // 2. SyncClipboard background poller
    {
        let st = state.clone();
        thread::spawn(move || sc_poll_loop(st));
    }

    // 3. WebDAV node heartbeat + inbox watcher + periodic Rime sync
    {
        let st = state.clone();
        thread::spawn(move || webdav_and_rime_loop(st));
    }

    // 3b. Unified SSE real-time push listener (clipboard & transfer)
    {
        let st = state.clone();
        thread::spawn(move || sse_event_loop(st));
    }

    // 4. Tray & clipboard action handler thread
    let (action_tx, action_rx) = std::sync::mpsc::channel::<TrayAction>();
    {
        let st = state.clone();
        thread::spawn(move || handle_tray_actions(st, action_rx));
    }

    if open_web_ui_on_start {
        let port = state.config.read().unwrap().ui_port;
        platform::open_ui_window(port, &state.session_token);
    }

    // 5. Run Win32 tray & clipboard message loop on dedicated OS thread
    {
        let st = state.clone();
        thread::spawn(move || platform::run_tray_and_clipboard_loop(st, action_tx));
    }

    if open_ui_on_start {
        native_ui::request_open_window(state.clone(), if has_queued { Some(4) } else { None });
    }

    // 6. Run native Slint event loop on main thread until quit
    let _ = slint::run_event_loop_until_quit();
    state.shutdown.store(true, Ordering::Relaxed);
    platform::request_tray_quit();
    state.log("EchoIME Companion 已退出");
}

fn handle_tray_actions(state: Arc<AppState>, rx: std::sync::mpsc::Receiver<TrayAction>) {
    while let Ok(action) = rx.recv() {
        match action {
            TrayAction::OpenUi => {
                native_ui::request_open_window(state.clone(), None);
            }
            TrayAction::OpenDownloads => {
                let dl = PathBuf::from(&state.config.read().unwrap().downloads_dir);
                platform::open_folder(&dl);
            }
            TrayAction::TogglePause => {
                let prev = state.paused.fetch_xor(true, Ordering::Relaxed);
                state.log(if prev { "已恢复自动同步" } else { "已暂停自动同步" });
            }
            TrayAction::SyncRime => {
                let st = state.clone();
                thread::spawn(move || trigger_rime_sync(&st));
            }
            TrayAction::PullClipboard => {
                let st = state.clone();
                thread::spawn(move || {
                    let _ = poll_sc_once(&st, true);
                });
            }
            TrayAction::ClipboardChanged => {
                if state.paused.load(Ordering::Relaxed) || state.is_clipboard_suppressed() {
                    continue;
                }
                let cfg = state.config.read().unwrap().clone();
                if !cfg.sc_enabled || !cfg.sc_auto_push {
                    continue;
                }
                let ep = state.sc_endpoint();
                if !ep.is_configured() {
                    continue;
                }
                let max_b = cfg.sc_auto_sync_max_bytes;
                let Some(content) = platform::read_clipboard_content(max_b) else {
                    continue;
                };
                let push_gen = state.push_seq.fetch_add(1, Ordering::Relaxed) + 1;
                let st = state.clone();
                thread::spawn(move || push_local_clipboard(&st, content, max_b, push_gen));
            }
            TrayAction::VoiceHotkey => {
                let st = state.clone();
                handle_voice_hotkey(st);
            }
            TrayAction::AiHotkey => {
                let hwnd = platform::get_foreground_window();
                state.last_foreground_hwnd.store(hwnd, Ordering::Relaxed);
                let st = state.clone();
                thread::spawn(move || {
                    if let Some(selected) = platform::capture_selected_text(&st) {
                        *st.ai_input_text.write().unwrap() = selected;
                    }
                    native_ui::request_open_window_with_ai_refresh(st);
                });
            }
            TrayAction::Exit => {
                state.shutdown.store(true, Ordering::Relaxed);
                platform::request_tray_quit();
                let _ = slint::quit_event_loop();
                break;
            }
        }
    }
}

pub(crate) fn handle_voice_hotkey(state: Arc<AppState>) {
    if !state.voice_recording.load(Ordering::Relaxed) {
        let hwnd = platform::get_foreground_window();
        state.last_foreground_hwnd.store(hwnd, Ordering::Relaxed);
        match platform::start_audio_recording() {
            Ok(()) => {
                state.voice_recording.store(true, Ordering::Relaxed);
                *state.voice_status.write().unwrap() = "正在录音…再按热键结束".to_string();
                platform::show_balloon("EchoIME 语音输入", "开始录音，说完后再按一次热键自动上屏");
                state.log("开始全局语音录音");
            }
            Err(e) => {
                *state.voice_status.write().unwrap() = format!("录音启动失败：{e}");
                platform::show_balloon("EchoIME 语音输入失败", &e);
                state.log(format!("语音录音启动失败：{e}"));
            }
        }
        return;
    }

    state.voice_recording.store(false, Ordering::Relaxed);
    *state.voice_status.write().unwrap() = "正在识别语音…".to_string();
    let target_hwnd = state.last_foreground_hwnd.load(Ordering::Relaxed);
    thread::spawn(move || {
        let wav = match platform::stop_audio_recording() {
            Ok(w) => w,
            Err(e) => {
                *state.voice_status.write().unwrap() = format!("停止录音失败：{e}");
                platform::show_balloon("EchoIME 语音输入", &e);
                return;
            }
        };
        let cfg = state.config.read().unwrap().clone();
        let raw_text = if cfg.asr_mode == "offline" {
            ai_client::transcribe_wav_offline(&cfg, &wav)
        } else {
            ai_client::transcribe_wav_online(&cfg, &wav)
        };
        match raw_text {
            Ok(text) => {
                let final_text = if cfg.llm_post_process_enabled {
                    *state.voice_status.write().unwrap() = "正在 AI 润色…".to_string();
                    match ai_client::polish_voice_transcript(&cfg, &text) {
                        Ok(polished) => polished,
                        Err(e) => {
                            state.log(format!("语音润色失败，已回退原文：{e}"));
                            text
                        }
                    }
                } else {
                    text
                };
                let ok = platform::paste_text_to_window(&state, target_hwnd, &final_text);
                let preview: String = final_text.chars().take(28).collect();
                if ok {
                    *state.voice_status.write().unwrap() = format!("已上屏：{preview}");
                    state.log(format!("语音上屏成功（{} 字符）", final_text.chars().count()));
                } else {
                    *state.voice_status.write().unwrap() = format!("识别完成（已复制）：{preview}");
                    platform::show_balloon("EchoIME 语音识别完成", &preview);
                }
            }
            Err(e) => {
                *state.voice_status.write().unwrap() = format!("识别失败：{e}");
                platform::show_balloon("EchoIME 语音识别失败", &e);
                state.log(format!("语音识别失败：{e}"));
            }
        }
    });
}

const PUSH_RETRY_DELAYS_MS: &[u64] = &[1500, 4000];

fn execute_push_with_retry<T, F, A, W>(
    delays_ms: &[u64],
    should_abort: A,
    mut wait_delay: W,
    mut attempt: F,
) -> Option<Result<T, failover::SyncError>>
where
    F: FnMut(usize) -> Result<T, failover::SyncError>,
    A: Fn() -> bool,
    W: FnMut(u64) -> bool,
{
    let mut last_res: Option<Result<T, failover::SyncError>> = None;
    for idx in 0..=delays_ms.len() {
        if should_abort() {
            return None;
        }
        let res = attempt(idx);
        match &res {
            Ok(_) => return Some(res),
            Err(failover::SyncError::NonRetryable(_)) => return Some(res),
            Err(failover::SyncError::Retryable(_)) => {
                last_res = Some(res);
                if idx >= delays_ms.len() || should_abort() {
                    return last_res;
                }
                if wait_delay(delays_ms[idx]) || should_abort() {
                    return None;
                }
            }
        }
    }
    last_res
}

fn push_local_clipboard(state: &Arc<AppState>, content: ClipboardContent, max_b: u64, push_gen: u64) {
    let ep = state.sc_endpoint();
    let Ok(client) = SyncClipboardClient::new(ep, max_b) else {
        return;
    };
    let should_abort = || {
        state.shutdown.load(Ordering::Relaxed)
            || state.paused.load(Ordering::Relaxed)
            || state.push_seq.load(Ordering::Relaxed) != push_gen
    };
    let wait_interruptible = |ms: u64| -> bool {
        let slices = (ms / 100).max(1);
        for _ in 0..slices {
            if should_abort() {
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
        should_abort()
    };

    match content {
        ClipboardContent::Text(text) => {
            let h = hash_text(&text);
            if state.is_loop_hash(&h) {
                return;
            }
            let res = execute_push_with_retry(
                PUSH_RETRY_DELAYS_MS,
                should_abort,
                wait_interruptible,
                |attempt| {
                    if attempt > 0 {
                        *state.sc_status.write().unwrap() = format!("推送失败，正在自动重试（{attempt}/2）…");
                    }
                    client.push_text(&text)
                },
            );
            if let Some(Ok(pushed)) = res {
                state.sc_healthy.store(true, Ordering::Relaxed);
                state.mark_pulled_hash(&pushed.hash);
                *state.sc_status.write().unwrap() =
                    format!("已推送文本（{} 字符）", text.chars().count());
            } else if let Some(Err(e)) = res {
                state.sc_healthy.store(false, Ordering::Relaxed);
                *state.sc_status.write().unwrap() = format!("推送失败：{e}");
            }
        }
        ClipboardContent::PngImage(png_bytes) => {
            let tmp = state.sc_cache_dir().join(format!(".push_{}.png", now_ms()));
            let _ = fs::create_dir_all(state.sc_cache_dir());
            if fs::write(&tmp, &png_bytes).is_ok() {
                let name = format!("echoime_{}.png", now_ms());
                if let Ok(h) = hash_file(&name, &tmp) {
                    if !state.is_loop_hash(&h) {
                        let res = execute_push_with_retry(
                            PUSH_RETRY_DELAYS_MS,
                            should_abort,
                            wait_interruptible,
                            |_| client.push_file(&name, &tmp, true),
                        );
                        if let Some(Ok(pushed)) = res {
                            state.sc_healthy.store(true, Ordering::Relaxed);
                            state.mark_pulled_hash(&pushed.hash);
                            *state.sc_status.write().unwrap() = format!("已推送截图（{} B）", png_bytes.len());
                        }
                    }
                }
                let _ = fs::remove_file(&tmp);
            }
        }
        ClipboardContent::SingleFile(path) => {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file.bin")
                .to_string();
            let lower = name.to_ascii_lowercase();
            let is_img = lower.ends_with(".png")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".webp")
                || lower.ends_with(".bmp")
                || lower.ends_with(".gif");
            if let Ok(h) = hash_file(&name, &path) {
                if !state.is_loop_hash(&h) {
                    let res = execute_push_with_retry(
                        PUSH_RETRY_DELAYS_MS,
                        should_abort,
                        wait_interruptible,
                        |_| client.push_file(&name, &path, is_img),
                    );
                    if let Some(Ok(pushed)) = res {
                        state.sc_healthy.store(true, Ordering::Relaxed);
                        state.mark_pulled_hash(&pushed.hash);
                        *state.sc_status.write().unwrap() = format!("已推送文件：{name}");
                    }
                }
            }
        }
    }
}

pub(crate) fn poll_sc_once(state: &Arc<AppState>, force: bool) -> bool {
    let cfg = state.config.read().unwrap().clone();
    if !cfg.sc_enabled {
        return true;
    }
    let ep = state.sc_endpoint();
    if !ep.is_configured() {
        return true;
    }
    let (etag, skip) = {
        let g = state.loop_guard.lock().unwrap();
        (if force { None } else { g.last_etag.clone() }, g.skip_hashes.clone())
    };
    let Ok(client) = SyncClipboardClient::new(ep, cfg.sc_auto_sync_max_bytes) else {
        return false;
    };
    match client.pull(
        etag.as_deref(),
        cfg.sc_download_files,
        &state.sc_cache_dir(),
        &skip,
        false,
    ) {
        Ok(outcome) => {
            state.sc_healthy.store(true, Ordering::Relaxed);
            match outcome {
                PullOutcome::NotModified { etag, .. } => {
                    if etag.is_some() {
                        state.loop_guard.lock().unwrap().last_etag = etag;
                    }
                }
                PullOutcome::Empty { .. } => {}
                PullOutcome::Text { text, hash, etag, .. } => {
                    state.loop_guard.lock().unwrap().last_etag = etag;
                    if !state.is_loop_hash(&hash) {
                        state.mark_pulled_hash(&hash);
                        platform::write_clipboard_text(&text);
                        *state.sc_status.write().unwrap() =
                            format!("已同步文本（{} 字符）", text.chars().count());
                    }
                }
                PullOutcome::Attachment { payload, local_file, hash, etag, .. } => {
                    state.loop_guard.lock().unwrap().last_etag = etag;
                    state.mark_pulled_hash(&hash);
                    if payload.is_image() {
                        platform::write_clipboard_image_file(&local_file);
                    }
                    let size = fs::metadata(&local_file).map(|m| m.len()).unwrap_or(payload.size);
                    let name = local_file
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file.bin")
                        .to_string();
                    *state.cached_attachment.write().unwrap() = Some(CachedAttachment {
                        file_name: name.clone(),
                        local_path: local_file.to_string_lossy().to_string(),
                        size,
                        is_image: payload.is_image(),
                        hash,
                        updated_at_ms: now_ms(),
                    });
                    *state.sc_status.write().unwrap() = format!("已同步附件：{name}");
                }
                PullOutcome::SkippedOversize { pending, etag, .. } => {
                    state.loop_guard.lock().unwrap().last_etag = etag;
                    state.loop_guard.lock().unwrap().skip_hashes.insert(pending.hash.clone());
                    *state.pending_large.write().unwrap() = Some(pending);
                }
                PullOutcome::SkippedByHash { etag, .. } => {
                    if etag.is_some() {
                        state.loop_guard.lock().unwrap().last_etag = etag;
                    }
                }
            }
            true
        }
        Err(_) => {
            state.sc_healthy.store(false, Ordering::Relaxed);
            false
        }
    }
}

fn sc_poll_loop(state: Arc<AppState>) {
    let mut backoff_sec = 0u64;
    while !state.shutdown.load(Ordering::Relaxed) {
        let configured_sec = state.config.read().unwrap().sc_poll_interval_sec.max(2);
        let base_sec = if state.sse_connected.load(Ordering::Relaxed) {
            configured_sec.max(30)
        } else {
            configured_sec
        };
        if !state.paused.load(Ordering::Relaxed) {
            if poll_sc_once(&state, false) {
                backoff_sec = 0;
            } else {
                backoff_sec = (backoff_sec * 2).max(5).min(30);
            }
        }
        let sleep_sec = if backoff_sec > 0 { backoff_sec } else { base_sec };
        for _ in 0..sleep_sec {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
}

fn sse_event_loop(state: Arc<AppState>) {
    use std::io::{BufRead, BufReader};
    let mut unsupported_key: Option<(String, Option<String>, String, String)> = None;
    let mut backoff_sec = 2u64;

    while !state.shutdown.load(Ordering::Relaxed) {
        if state.paused.load(Ordering::Relaxed) {
            state.sse_connected.store(false, Ordering::Relaxed);
            thread::sleep(Duration::from_secs(2));
            continue;
        }
        let ep = state.sc_endpoint();
        if !ep.is_configured() {
            state.sse_connected.store(false, Ordering::Relaxed);
            thread::sleep(Duration::from_secs(3));
            continue;
        }
        let cur_key = (
            ep.primary_url.clone(),
            ep.backup_url.clone(),
            ep.username.clone(),
            ep.password.clone(),
        );
        if unsupported_key.as_ref() == Some(&cur_key) {
            thread::sleep(Duration::from_secs(5));
            continue;
        }

        let mut candidates = vec![ep.primary_url.clone()];
        if let Some(ref b) = ep.backup_url {
            candidates.push(b.clone());
        }
        let Ok(client) = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .tcp_keepalive(Some(Duration::from_secs(20)))
            .timeout(Duration::from_secs(300))
            .build()
        else {
            thread::sleep(Duration::from_secs(5));
            continue;
        };

        let mut got_unsupported = false;
        for base in candidates {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            let url = format!("{}/api/v1/events", base.trim_end_matches('/'));
            let mut rb = client.get(&url).header("Accept", "text/event-stream");
            if let Some(auth) = ep.basic_auth_header() {
                rb = rb.header("Authorization", auth);
            }
            match rb.send() {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if status == 200 {
                        state.sse_connected.store(true, Ordering::Relaxed);
                        state.sc_healthy.store(true, Ordering::Relaxed);
                        backoff_sec = 2;
                        let reader = BufReader::new(resp);
                        let mut current_event = String::new();
                        for line in reader.lines() {
                            if state.shutdown.load(Ordering::Relaxed) {
                                state.sse_connected.store(false, Ordering::Relaxed);
                                return;
                            }
                            let Ok(line) = line else { break };
                            if let Some(ev) = line.strip_prefix("event:") {
                                current_event = ev.trim().to_string();
                            } else if let Some(data) = line.strip_prefix("data:") {
                                let data = data.trim();
                                if current_event == "clipboard" && !state.paused.load(Ordering::Relaxed) {
                                    let _ = poll_sc_once(&state, false);
                                } else if current_event == "transfer" && !state.paused.load(Ordering::Relaxed) {
                                    let self_id = state.config.read().unwrap().device_id.clone();
                                    let dav_ep = state.webdav_endpoint();
                                    if dav_ep.is_configured() {
                                        if let Ok(list) = TransferEngine::list_incoming(&dav_ep, &self_id) {
                                            let mut seen = state.notified_inbox_paths.lock().unwrap();
                                            for item in &list {
                                                if item.bucket == "inbox" && !seen.contains(&item.remote_path) {
                                                    seen.insert(item.remote_path.clone());
                                                    platform::show_balloon(
                                                        "EchoIME 收到新文件",
                                                        &format!("{}（点击托盘打开接收）", item.name),
                                                    );
                                                    state.log(format!("收到发给本机的新文件：{}", item.name));
                                                }
                                            }
                                            *state.incoming.write().unwrap() = list;
                                        }
                                    }
                                    let _ = data;
                                }
                            } else if line.is_empty() {
                                current_event.clear();
                            }
                        }
                        state.sse_connected.store(false, Ordering::Relaxed);
                        break;
                    } else if matches!(status, 401 | 403 | 404 | 405) {
                        got_unsupported = true;
                        break;
                    }
                }
                Err(_) => {}
            }
        }
        state.sse_connected.store(false, Ordering::Relaxed);
        if got_unsupported {
            unsupported_key = Some(cur_key);
            continue;
        }
        for _ in 0..backoff_sec {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
        backoff_sec = (backoff_sec * 2).min(30);
    }
}

pub(crate) fn trigger_rime_sync(state: &Arc<AppState>) {
    let _guard = state.rime_sync_lock.lock().unwrap();
    let cfg = state.config.read().unwrap().clone();
    if !cfg.rime_enabled {
        return;
    }
    let ep = state.webdav_endpoint();
    if !ep.is_configured() {
        return;
    }
    match sync_rime_webdav(
        &ep,
        &cfg.device_id,
        Path::new(&cfg.rime_sync_dir),
        &cfg.weasel_deployer_path,
    ) {
        Ok(summary) => {
            state.webdav_healthy.store(true, Ordering::Relaxed);
            let msg = summary.to_display_text();
            *state.rime_status.write().unwrap() = msg.clone();
            state.log(format!("Rime 词库同步：{msg}"));
        }
        Err(e) => {
            state.webdav_healthy.store(false, Ordering::Relaxed);
            let msg = format!("词库同步失败：{e}");
            *state.rime_status.write().unwrap() = msg.clone();
            state.log(msg);
        }
    }
}

fn webdav_and_rime_loop(state: Arc<AppState>) {
    let mut last_announce = Instant::now() - Duration::from_secs(600);
    let mut last_rime_sync = Instant::now() - Duration::from_secs(7200);
    let mut first_inbox_scan = true;

    while !state.shutdown.load(Ordering::Relaxed) {
        let cfg = state.config.read().unwrap().clone();
        let ep = state.webdav_endpoint();

        if !state.paused.load(Ordering::Relaxed) && ep.is_configured() {
            // Announce self node & refresh node list every 4 minutes
            if last_announce.elapsed() >= Duration::from_secs(240) {
                if TransferEngine::announce_self_node(&ep, &cfg.device_id, &cfg.display_name).is_ok() {
                    state.webdav_healthy.store(true, Ordering::Relaxed);
                    last_announce = Instant::now();
                }
                if let Ok(nodes) = TransferEngine::discover_nodes(&ep, &cfg.device_id) {
                    *state.nodes.write().unwrap() = nodes;
                }
            }

            // Poll inbox & shared folder
            if let Ok(list) = TransferEngine::list_incoming(&ep, &cfg.device_id) {
                state.webdav_healthy.store(true, Ordering::Relaxed);
                let mut seen = state.notified_inbox_paths.lock().unwrap();
                for item in &list {
                    if item.bucket == "inbox" && !seen.contains(&item.remote_path) {
                        seen.insert(item.remote_path.clone());
                        if !first_inbox_scan {
                            platform::show_balloon(
                                "EchoIME 收到新文件",
                                &format!("{}（点击托盘打开接收）", item.name),
                            );
                            state.log(format!("收到发给本机的新文件：{}", item.name));
                        }
                    }
                }
                first_inbox_scan = false;
                *state.incoming.write().unwrap() = list;
            }

            // Periodic Rime sync
            let rime_interval = Duration::from_secs(cfg.rime_sync_interval_min.max(5) * 60);
            if cfg.rime_enabled && last_rime_sync.elapsed() >= rime_interval {
                trigger_rime_sync(&state);
                last_rime_sync = Instant::now();
            }
        }

        let sleep_sec = cfg.inbox_poll_interval_sec.max(5);
        for _ in 0..sleep_sec {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
}
