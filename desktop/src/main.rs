/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#![recursion_limit = "256"]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai_client;
mod candidate_window;
mod clipboard_history;
mod config;
mod custom_phrases;
mod d2d_layered;
mod dict_packs;
mod direct_transfer;
mod failover;
mod hash;
mod ime_server;
mod models;
mod overlay_popups;
mod rime_sync;
mod settings_bridge;
mod state;
mod sync_clipboard;
mod transfer;
mod transfer_chat;
mod transfer_hub;
mod updater;
mod voice_bilingual;
mod weasel_config;
mod webdav;
mod webview_window;

#[cfg(windows)]
#[path = "win_platform.rs"]
mod platform;
#[cfg(not(windows))]
#[path = "platform_stub.rs"]
mod platform;

use crate::clipboard_history::{make_text_preview, ClipboardEntryKind, ClipboardHistoryItem};
use crate::config::{default_config_path, AppConfig};
use crate::hash::{hash_file, hash_text};
use crate::overlay_popups::{
    ClipboardPopupSnapshot, MiniAiSnapshot, ModernMenuItem, ModernMenuSnapshot, OverlayAction,
    VoiceWavePhase,
};
use crate::platform::{ClipboardContent, TrayAction};
use crate::rime_sync::sync_rime_webdav;
use crate::state::AppState;
use crate::sync_clipboard::{now_ms, CachedAttachment, PullOutcome, SyncClipboardClient};
use crate::transfer::TransferEngine;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut config_path = default_config_path();
    let mut sync_rime_once = false;
    let mut open_ui_on_start = false;
    let mut after_update = false;
    let mut activate_ime_on_start = false;
    let mut apply_staged_update = false;
    let mut send_files: Vec<String> = Vec::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--apply-staged-update" => {
                apply_staged_update = true;
                i += 1;
            }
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
            "--after-update" => {
                after_update = true;
                i += 1;
            }
            "--activate-ime" => {
                activate_ime_on_start = true;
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

    let mut cfg = AppConfig::load_or_default(&config_path);

    if apply_staged_update {
        updater::run_apply_staged_update_mode(&config_path);
        return;
    }

    if sync_rime_once {
        let ep = cfg.effective_webdav_endpoint();
        match sync_rime_webdav(
            &ep,
            &cfg.device_id,
            Path::new(&cfg.rime_sync_dir),
            true,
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

    // Single-instance check (Win32 WM_COPYDATA forwarding, zero local TCP ports)
    let _single_guard = {
        let mut guard = platform::acquire_single_instance();
        if guard.is_none() && (after_update || activate_ime_on_start) {
            for _ in 0..15 {
                thread::sleep(Duration::from_millis(200));
                guard = platform::acquire_single_instance();
                if guard.is_some() {
                    break;
                }
            }
        }
        match guard {
            Some(g) => g,
            None => {
                let _ = platform::forward_to_running_instance(&send_files);
                return;
            }
        }
    };

    // 仅由主常驻实例与本机 HKCU 注册表同步右键菜单，避免临时副进程/更新进程覆盖可执行路径
    let reg_ctx_menu = platform::is_explorer_context_menu_enabled();
    if cfg.explorer_context_menu_enabled {
        let _ = platform::set_explorer_context_menu_enabled(true);
    } else if reg_ctx_menu {
        cfg.explorer_context_menu_enabled = true;
        let _ = cfg.save_atomic(&config_path);
    }

    let state = AppState::new(config_path, cfg);
    let has_queued = !send_files.is_empty();
    if has_queued {
        *state.queued_send_files.lock().unwrap() = send_files;
        open_ui_on_start = true;
    }
    state.log("EchoIME Companion 启动");

    // 4. Tray & clipboard action channel + Phase 3 Direct2D modern overlay popups
    let (action_tx, action_rx) = std::sync::mpsc::channel::<TrayAction>();
    let (ov_tx, ov_rx) = std::sync::mpsc::channel::<OverlayAction>();
    {
        let theme_id = state.config.read().unwrap().ime_theme_id.clone();
        overlay_popups::start_overlay_popups_thread(theme_id, ov_tx);
        let st = state.clone();
        let atx = action_tx.clone();
        thread::spawn(move || handle_overlay_actions(st, atx, ov_rx));
    }

    // 0. 后台静默启动内置纯 Rust WowType 拼音引擎与 TSF 命名管道服务
    {
        let st = state.clone();
        let tx = action_tx.clone();
        thread::spawn(move || {
            let rime_dir = echoime_core::rime_bootstrap::default_echoime_rime_dir();
            for msg in models::heal_misplaced_downloads(&rime_dir, &config::models_dir()) {
                st.log(format!("启动自愈：{msg}"));
            }
            // 一次性迁移：切换至 WowType 纯 Rust 引擎后，恢复默认开启原生拼写纠错
            {
                let need_migrate = !st.config.read().unwrap().wowtype_correction_migrated_v1;
                if need_migrate {
                    if weasel_config::enable_wowtype_correction_once(&rime_dir) {
                        st.log("启动迁移：已为内置 WowType 引擎恢复默认开启拼写纠错");
                    }
                    let mut cfg_w = st.config.write().unwrap();
                    cfg_w.wowtype_correction_migrated_v1 = true;
                    let _ = cfg_w.save_atomic(&st.config_path);
                }
            }
            if let Some(ime_handle) = ime_server::try_start_builtin_ime(&st, tx) {
                *st.builtin_ime.write().unwrap() = Some(ime_handle);
                dict_packs::ensure_bundled_seed_packs(&st);
                if activate_ime_on_start {
                    // 给命名管道监听线程短暂时间完成首次 CreateNamedPipeW，再切换系统输入法
                    thread::sleep(Duration::from_millis(120));
                    match platform::activate_tsf_ime_profile() {
                        Ok(true) => st.log("安装/更新完成：已自动切换回 EchoIME 输入法"),
                        Ok(false) => {}
                        Err(e) => st.log(format!("安装/更新完成：自动切换回 EchoIME 失败（{e}）")),
                    }
                }
            }
        });
    }

    // 1. SyncClipboard background poller
    {
        let st = state.clone();
        thread::spawn(move || sc_poll_loop(st));
    }

    // 2. 启动本机直连文件传输服务（标准库 TcpListener，支持局域网/尾网直连与实时提醒）
    {
        let st = state.clone();
        let cfg_init = st.config.read().unwrap().clone();
        let dl_dir = std::path::PathBuf::from(&cfg_init.downloads_dir);
        let st_cb = st.clone();
        match direct_transfer::start_direct_server(
            cfg_init.device_id.clone(),
            cfg_init.display_name.clone(),
            dl_dir,
            st.shutdown.clone(),
            move |ev| match ev {
                direct_transfer::DirectIncomingEvent::PeerConnected(payload) => {
                    let now = crate::sync_clipboard::now_ms();
                    {
                        let mut ps = st_cb.peer_states.write().unwrap();
                        ps.insert(
                            payload.from_node_id.clone(),
                            transfer_chat::PeerConnectionState {
                                connected: true,
                                transport: "direct".to_string(),
                                active_endpoint: payload
                                    .from_endpoints
                                    .first()
                                    .cloned()
                                    .unwrap_or_default(),
                                last_connected_ms: now,
                            },
                        );
                    }
                    let sys_msg = transfer_chat::TransferChatMessage {
                        id: format!("sys_conn_{}_{}", payload.from_node_id, now),
                        peer_node_id: payload.from_node_id.clone(),
                        sender_node_id: payload.from_node_id.clone(),
                        sender_name: payload.from_display_name.clone(),
                        direction: "system".to_string(),
                        kind: "system".to_string(),
                        text: format!("{} 已建立直连，可开始互传", payload.from_display_name),
                        file_name: String::new(),
                        file_size: 0,
                        mime_type: String::new(),
                        local_path: String::new(),
                        remote_path: String::new(),
                        transport: "direct".to_string(),
                        status: "received".to_string(),
                        timestamp_ms: now,
                    };
                    if let Ok(mut chat) = st_cb.transfer_chat.lock() {
                        chat.append_message(sys_msg, false);
                    }
                    platform::show_balloon(
                        "EchoIME 文件传输已连接",
                        &format!("{} 已与本机建立直连", payload.from_display_name),
                    );
                    st_cb.log(format!("直连握手成功：{}", payload.from_display_name));
                    settings_bridge::push_snapshot(&st_cb);
                }
                direct_transfer::DirectIncomingEvent::MessageReceived(msg) => {
                    let title = format!("收到来自 {} 的消息", msg.sender_name);
                    let body = if msg.kind == "text" {
                        msg.text.chars().take(60).collect::<String>()
                    } else if msg.kind == "image" {
                        format!("图片：{}", msg.file_name)
                    } else {
                        format!("文件：{}", msg.file_name)
                    };
                    let mark_unread = !webview_window::is_transfer_open();
                    if let Ok(mut chat) = st_cb.transfer_chat.lock() {
                        chat.append_message(msg, mark_unread);
                    }
                    platform::show_balloon(&title, &body);
                    settings_bridge::push_snapshot(&st_cb);
                }
            },
        ) {
            Ok(info) => {
                st.log(format!(
                    "直连文件传输服务已启动（端口 {}，{} 个局域网/尾网地址）",
                    info.port,
                    info.endpoints.len()
                ));
                *st.direct_server.write().unwrap() = Some(info);
            }
            Err(e) => st.log(format!("直连文件传输服务启动失败：{e}")),
        }
    }

    // 2b. 文件传输实时在线与零落盘流式中转通道（SSE 长连接）
    {
        let st = state.clone();
        thread::spawn(move || transfer_hub::transfer_hub_loop(st));
    }

    // 3. Periodic Rime WebDAV sync
    {
        let st = state.clone();
        thread::spawn(move || webdav_and_rime_loop(st));
    }

    // 3b. Unified SSE real-time push listener (clipboard & transfer)
    {
        let st = state.clone();
        thread::spawn(move || sse_event_loop(st));
    }

    // 4b. Tray & clipboard action handler thread
    {
        let st = state.clone();
        thread::spawn(move || handle_tray_actions(st, action_rx));
    }

    // 5. Run Win32 tray & clipboard message loop on dedicated OS thread
    {
        let st = state.clone();
        thread::spawn(move || platform::run_tray_and_clipboard_loop(st, action_tx));
    }

    // 5b. 自动更新后台检查线程（延迟 30s + 24h 节流，启动时恢复缓存并清理旧安装包）
    {
        let mut cfg_w = state.config.write().unwrap();
        if let Some(ref cached) = cfg_w.cached_update {
            let skipped = !cfg_w.skipped_update_version.trim().is_empty()
                && cfg_w
                    .skipped_update_version
                    .trim()
                    .trim_start_matches(['v', 'V'])
                    .eq_ignore_ascii_case(cached.version.trim().trim_start_matches(['v', 'V']));
            if !skipped && updater::is_newer_version(&cached.version, updater::current_app_version()) {
                *state.available_update.write().unwrap() = Some(cached.clone());
                *state.update_status.write().unwrap() = format!("发现新版本 v{}", cached.version);
            } else {
                cfg_w.cached_update = None;
                let _ = cfg_w.save_atomic(&state.config_path);
            }
        }
    }
    if after_update {
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(2));
            platform::show_balloon(
                &format!("EchoIME 已更新至 v{}", updater::current_app_version()),
                "已自动完成升级并恢复输入法服务",
            );
        });
    }
    {
        let st = state.clone();
        thread::spawn(move || auto_update_loop(st));
    }

    let need_onboarding = !state.config.read().unwrap().onboarding_completed;
    let st_ready = state.clone();
    webview_window::run_main_ui_loop(state.clone(), move || {
        if has_queued {
            webview_window::request_open_transfer(st_ready.clone(), None);
        } else if need_onboarding {
            webview_window::request_open_wizard(st_ready.clone());
        } else if open_ui_on_start {
            webview_window::request_open_settings(st_ready.clone(), Some("appearance".into()), None);
        }
    });

    state.shutdown.store(true, Ordering::Relaxed);
    overlay_popups::shutdown_overlay_popups();
    candidate_window::shutdown_ime_ui();
    platform::request_tray_quit();
    state.log("EchoIME Companion 已退出");
}

fn auto_update_loop(state: Arc<AppState>) {
    updater::cleanup_obsolete_installers();
    for _ in 0..15 {
        if state.shutdown.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_secs(1));
    }
    let mut last_auto_attempt_ver = String::new();
    let mut last_auto_attempt_ms: u64 = 0;

    loop {
        if state.shutdown.load(Ordering::Relaxed) {
            return;
        }
        let cfg = state.config.read().unwrap().clone();
        if cfg.offline_privacy_mode {
            for _ in 0..60 {
                if state.shutdown.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_secs(1));
            }
            continue;
        }
        let now = now_ms();
        if dict_packs::should_auto_check_now(&cfg) {
            let st_dict = state.clone();
            thread::spawn(move || {
                let _ = dict_packs::sync_dict_packs(&st_dict, false);
            });
        }
        let due = cfg.last_update_check_ms == 0
            || now.saturating_sub(cfg.last_update_check_ms) >= updater::UPDATE_CHECK_INTERVAL_MS;
        if due {
            if let Ok(found) = updater::check_for_update(&cfg, false) {
                let mut cfg_w = state.config.write().unwrap();
                cfg_w.last_update_check_ms = now_ms();
                if let Some(ref upd) = found {
                    let ver = upd.version.clone();
                    let should_notify = cfg_w.last_notified_update_version != ver;
                    if should_notify {
                        cfg_w.last_notified_update_version = ver.clone();
                    }
                    cfg_w.cached_update = Some(upd.clone());
                    let _ = cfg_w.save_atomic(&state.config_path);
                    let auto_update = cfg_w.auto_update;
                    let mirror = cfg_w.model_mirror_prefix.clone();
                    drop(cfg_w);

                    *state.available_update.write().unwrap() = Some(upd.clone());
                    *state.update_status.write().unwrap() = format!("发现新版本 v{ver}");
                    settings_bridge::push_snapshot(&state);

                    let attempt_backoff_ok = last_auto_attempt_ver != ver
                        || now_ms().saturating_sub(last_auto_attempt_ms) >= 30 * 60 * 1000;
                    if auto_update && attempt_backoff_ok {
                        let can_start = {
                            let mut dl = state.update_download_progress.write().unwrap();
                            if dl.is_none() {
                                *dl = Some(updater::UpdateDownloadProgress {
                                    version: ver.clone(),
                                    downloaded_bytes: 0,
                                    total_bytes: upd.size,
                                    stage: "后台自动下载中…".to_string(),
                                });
                                true
                            } else {
                                false
                            }
                        };
                        if can_start {
                            last_auto_attempt_ver = ver.clone();
                            last_auto_attempt_ms = now_ms();
                            state.update_cancel.store(false, Ordering::Relaxed);
                            let dl_res = updater::download_and_verify_installer(
                                upd,
                                &mirror,
                                &state.update_cancel,
                                |p| {
                                    *state.update_download_progress.write().unwrap() = Some(p);
                                },
                            );
                            *state.update_download_progress.write().unwrap() = None;
                            match dl_res {
                                Ok(exe_path) => {
                                    // 等待用户空闲（10 秒内无打字且不在组词），避免中断输入
                                    loop {
                                        if state.shutdown.load(Ordering::Relaxed)
                                            || !state.config.read().unwrap().auto_update
                                        {
                                            break;
                                        }
                                        let busy = state
                                            .builtin_ime
                                            .read()
                                            .unwrap()
                                            .as_ref()
                                            .map(|h| h.is_user_actively_typing(10_000))
                                            .unwrap_or(false);
                                        if !busy {
                                            break;
                                        }
                                        thread::sleep(Duration::from_secs(2));
                                    }
                                    if !state.shutdown.load(Ordering::Relaxed)
                                        && state.config.read().unwrap().auto_update
                                    {
                                        match updater::try_trigger_silent_update_task(
                                            upd, &exe_path,
                                        ) {
                                            Ok(()) => {
                                                state.log(format!(
                                                    "已触发后台免弹窗静默升级 v{ver}"
                                                ));
                                            }
                                            Err(_) => {
                                                *state.update_status.write().unwrap() = format!(
                                                    "v{ver} 已下载就绪，点击立即安装"
                                                );
                                                settings_bridge::push_snapshot(&state);
                                                if should_notify {
                                                    platform::show_balloon(
                                                        &format!("EchoIME v{ver} 已下载就绪"),
                                                        "打开设置中心「关于与更新」点击即可安装，升级后后续将免弹窗自动更新",
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                                Err(e) => {
                                    state.log(format!("后台自动下载更新失败：{e}"));
                                }
                            }
                        }
                    } else if should_notify {
                        platform::show_balloon(
                            &format!("EchoIME 发现新版本 v{ver}"),
                            "打开设置中心「关于与更新」即可一键升级",
                        );
                    }
                } else {
                    cfg_w.cached_update = None;
                    let _ = cfg_w.save_atomic(&state.config_path);
                    drop(cfg_w);
                    *state.available_update.write().unwrap() = None;
                    settings_bridge::push_snapshot(&state);
                }
            }
        }
        for _ in 0..60 {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
}

fn handle_tray_actions(state: Arc<AppState>, rx: std::sync::mpsc::Receiver<TrayAction>) {
    while let Ok(action) = rx.recv() {
        match action {
            TrayAction::OpenUi => {
                webview_window::request_open_settings(state.clone(), None, None);
            }
            TrayAction::OpenDownloads => {
                let dl = PathBuf::from(&state.config.read().unwrap().downloads_dir);
                platform::open_folder(&dl);
            }
            TrayAction::TogglePause => {
                let prev = state.paused.fetch_xor(true, Ordering::Relaxed);
                state.log(if prev { "已恢复自动同步" } else { "已暂停自动同步" });
            }
            TrayAction::ToggleFloatingBar => {
                let next = {
                    let mut cfg = state.config.write().unwrap();
                    cfg.ime_show_floating_bar = !cfg.ime_show_floating_bar;
                    let _ = cfg.save_atomic(&state.config_path);
                    cfg.ime_show_floating_bar
                };
                candidate_window::update_preferences(ime_server::prefs_from_state(&state));
                state.log(if next { "已显示悬浮状态栏" } else { "已隐藏悬浮状态栏" });
            }
            TrayAction::ShowContextMenu { x, y, anchor_rect } => {
                show_unified_context_menu(&state, x, y, anchor_rect);
            }
            TrayAction::SyncRime => {
                let st = state.clone();
                thread::spawn(move || trigger_rime_sync(&st, true));
            }
            TrayAction::PullClipboard => {
                let st = state.clone();
                thread::spawn(move || {
                    let _ = poll_sc_once(&st, true);
                });
            }
            TrayAction::ClipboardChanged => {
                if state.is_clipboard_suppressed() {
                    continue;
                }
                let cfg = state.config.read().unwrap().clone();
                let max_b = cfg.sc_auto_sync_max_bytes;
                let Some(content) = platform::read_clipboard_content(max_b) else {
                    continue;
                };
                // 无论是否开启云端同步，始终收录本地剪贴板历史（去重并按时间倒序）
                record_local_clipboard_history(&state, &content);

                if state.paused.load(Ordering::Relaxed) || !cfg.sc_enabled || !cfg.sc_auto_push {
                    continue;
                }
                let ep = state.sc_endpoint();
                if !ep.is_configured() {
                    continue;
                }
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
                let (ax, ay) = overlay_popups::current_anchor_point();
                let st = state.clone();
                thread::spawn(move || {
                    if let Some(selected) = platform::capture_selected_text(&st) {
                        *st.ai_input_text.write().unwrap() = selected;
                    }
                    let preview = make_text_preview(&st.ai_input_text.read().unwrap());
                    *st.ai_output_text.write().unwrap() = String::new();
                    *st.ai_status.write().unwrap() = String::new();
                    overlay_popups::show_mini_ai(MiniAiSnapshot {
                        anchor_x: ax,
                        anchor_y: ay,
                        input_preview: preview,
                        active_action_id: String::new(),
                        status_text: String::new(),
                        output_text: String::new(),
                        is_busy: false,
                        is_error: false,
                    });
                });
            }
            TrayAction::ClipboardHotkey => {
                let hwnd = platform::get_foreground_window();
                state.last_foreground_hwnd.store(hwnd, Ordering::Relaxed);
                let (ax, ay) = overlay_popups::current_anchor_point();
                let items = state
                    .clipboard_history
                    .lock()
                    .map(|s| s.items_sorted())
                    .unwrap_or_default();
                overlay_popups::show_clipboard_popup(ClipboardPopupSnapshot {
                    anchor_x: ax,
                    anchor_y: ay,
                    items,
                });
            }
            TrayAction::ExternalOpenOrSend(paths) => {
                if !paths.is_empty() {
                    if let Ok(mut q) = state.queued_send_files.lock() {
                        for p in paths {
                            if !q.contains(&p) {
                                q.push(p);
                            }
                        }
                    }
                    settings_bridge::push_snapshot(&state);
                    webview_window::request_open_transfer(state.clone(), None);
                } else {
                    webview_window::request_open_settings(state.clone(), None, None);
                }
            }
            TrayAction::Exit => {
                state.shutdown.store(true, Ordering::Relaxed);
                overlay_popups::shutdown_overlay_popups();
                candidate_window::shutdown_ime_ui();
                platform::request_tray_quit();
                webview_window::request_quit_main_loop();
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
                candidate_window::set_voice_recording(true);
                overlay_popups::update_voice_overlay(VoiceWavePhase::Recording);
                *state.voice_status.write().unwrap() = "正在录音…再按热键结束".to_string();
                state.log("开始全局语音录音");
            }
            Err(e) => {
                *state.voice_status.write().unwrap() = format!("录音启动失败：{e}");
                overlay_popups::update_voice_overlay(VoiceWavePhase::Error(format!(
                    "录音失败：{e}"
                )));
                state.log(format!("语音录音启动失败：{e}"));
            }
        }
        return;
    }

    state.voice_recording.store(false, Ordering::Relaxed);
    candidate_window::set_voice_recording(false);
    overlay_popups::update_voice_overlay(VoiceWavePhase::Transcribing);
    *state.voice_status.write().unwrap() = "正在识别语音…".to_string();
    let target_hwnd = state.last_foreground_hwnd.load(Ordering::Relaxed);
    thread::spawn(move || {
        let wav = match platform::stop_audio_recording() {
            Ok(w) => w,
            Err(e) => {
                *state.voice_status.write().unwrap() = format!("停止录音失败：{e}");
                overlay_popups::update_voice_overlay(VoiceWavePhase::Error(e));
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
                let polished_or_raw = if cfg.llm_post_process_enabled {
                    *state.voice_status.write().unwrap() = "正在 AI 润色…".to_string();
                    overlay_popups::update_voice_overlay(VoiceWavePhase::Polishing);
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
                let user_english = voice_bilingual::load_default_user_english_words(40);
                let final_text = voice_bilingual::post_process_voice_text(
                    &polished_or_raw,
                    &user_english,
                    cfg.ime_auto_space_cn_en,
                );
                let ok = platform::paste_text_to_window(&state, target_hwnd, &final_text);
                let preview: String = final_text.chars().take(28).collect();
                if ok {
                    *state.voice_status.write().unwrap() = format!("已上屏：{preview}");
                    overlay_popups::update_voice_overlay(VoiceWavePhase::Done(format!(
                        "已上屏：{preview}"
                    )));
                    state.log(format!("语音上屏成功（{} 字符）", final_text.chars().count()));
                } else {
                    *state.voice_status.write().unwrap() = format!("识别完成（已复制）：{preview}");
                    overlay_popups::update_voice_overlay(VoiceWavePhase::Done(format!(
                        "已复制：{preview}"
                    )));
                }
            }
            Err(e) => {
                *state.voice_status.write().unwrap() = format!("识别失败：{e}");
                overlay_popups::update_voice_overlay(VoiceWavePhase::Error(format!(
                    "识别失败：{e}"
                )));
                state.log(format!("语音识别失败：{e}"));
            }
        }
    });
}

fn record_local_clipboard_history(state: &AppState, content: &ClipboardContent) {
    let ts = now_ms();
    match content {
        ClipboardContent::Text { text, .. } => {
            if text.trim().is_empty() {
                return;
            }
            let h = hash_text(text);
            state.record_clipboard_item(ClipboardHistoryItem {
                id: h,
                kind: ClipboardEntryKind::Text,
                preview: make_text_preview(text),
                text: text.clone(),
                file_name: String::new(),
                byte_size: text.len() as u64,
                timestamp_ms: ts,
                pinned: false,
            });
        }
        ClipboardContent::PngImage(png_bytes) => {
            use sha2::{Digest, Sha256};
            let mut hasher = Sha256::new();
            hasher.update(png_bytes);
            let h = format!("{:x}", hasher.finalize());
            let cache_dir = state.clipboard_history_images_dir();
            let _ = fs::create_dir_all(&cache_dir);
            let file_name = format!("clip_{}.png", &h[..h.len().min(12)]);
            let saved = cache_dir.join(&file_name);
            if !saved.is_file() {
                let _ = crate::config::write_bytes_atomic(&saved, png_bytes);
            }
            state.record_clipboard_item(ClipboardHistoryItem {
                id: h,
                kind: ClipboardEntryKind::Image,
                preview: format!("{file_name} ({} KB)", (png_bytes.len() / 1024).max(1)),
                text: saved.to_string_lossy().to_string(),
                file_name,
                byte_size: png_bytes.len() as u64,
                timestamp_ms: ts,
                pinned: false,
            });
        }
        ClipboardContent::SingleFile(path) => {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_string();
            let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let h = hash_file(&name, path).unwrap_or_else(|_| hash_text(&path.to_string_lossy()));
            state.record_clipboard_item(ClipboardHistoryItem {
                id: h,
                kind: ClipboardEntryKind::File,
                preview: format!("{name} ({} KB)", (size / 1024).max(1)),
                text: path.to_string_lossy().to_string(),
                file_name: name,
                byte_size: size,
                timestamp_ms: ts,
                pinned: false,
            });
        }
    }
}

fn show_unified_context_menu(
    state: &AppState,
    x: i32,
    y: i32,
    anchor_rect: Option<(i32, i32, i32, i32)>,
) {
    let cfg = state.config.read().unwrap().clone();
    let paused = state.paused.load(Ordering::Relaxed);
    let builtin = state.builtin_ime.read().unwrap().clone();
    let subtitle = match &builtin {
        Some(h) => {
            if h.current_ascii_mode() {
                "独立引擎 · 英文模式"
            } else {
                "独立引擎 · 中文模式"
            }
        }
        None => "伴侣模式运行中",
    };
    let mut items = Vec::new();
    if builtin.is_some() {
        items.push(ModernMenuItem::item("toggle_ascii", "切换中 / 英输入", "Shift"));
        items.push(ModernMenuItem::item("toggle_simp", "切换简 / 繁体", ""));
    }
    items.push(ModernMenuItem::checkable(
        "toggle_bar",
        "显示悬浮状态栏",
        cfg.ime_show_floating_bar,
    ));
    items.push(ModernMenuItem::checkable(
        "toggle_horiz",
        "候选窗横排显示",
        cfg.ime_horizontal,
    ));
    items.push(ModernMenuItem::item("open_ui", "打开 EchoIME 设置中心", ""));
    if let Some(ref upd) = *state.available_update.read().unwrap() {
        items.push(ModernMenuItem::item(
            "open_update",
            &format!("● 发现新版本 v{}", upd.version),
            "升级",
        ));
    }
    items.push(ModernMenuItem::separator());
    items.push(ModernMenuItem::item(
        "voice",
        "语音输入",
        &cfg.voice_hotkey.to_uppercase(),
    ));
    items.push(ModernMenuItem::item(
        "ai",
        "AI 快捷助手",
        &cfg.ai_hotkey.to_uppercase(),
    ));
    items.push(ModernMenuItem::item(
        "clipboard",
        "剪贴板历史",
        &cfg.clipboard_hotkey.to_uppercase(),
    ));
    items.push(ModernMenuItem::item(
        "open_transfer",
        "文件传输助手",
        "",
    ));
    items.push(ModernMenuItem::separator());
    items.push(ModernMenuItem::item("sync_rime", "立即同步词库", ""));
    items.push(ModernMenuItem::item("pull_sc", "立即拉取剪贴板", ""));
    items.push(ModernMenuItem::item("downloads", "打开接收目录", ""));
    items.push(ModernMenuItem::checkable("toggle_pause", "暂停自动同步", paused));

    overlay_popups::show_modern_menu(ModernMenuSnapshot {
        anchor_x: x,
        anchor_y: y,
        anchor_rect,
        title: "EchoIME 输入法".into(),
        subtitle: subtitle.into(),
        items,
    });
}

fn handle_overlay_actions(
    state: Arc<AppState>,
    action_tx: std::sync::mpsc::Sender<TrayAction>,
    rx: std::sync::mpsc::Receiver<OverlayAction>,
) {
    let ai_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut active_ai_cancel: Option<Arc<std::sync::atomic::AtomicBool>> = None;

    while let Ok(act) = rx.recv() {
        match act {
            OverlayAction::MenuClicked { id } => match id.as_str() {
                "open_ui" => {
                    let _ = action_tx.send(TrayAction::OpenUi);
                }
                "open_update" => {
                    webview_window::request_open_settings(
                        state.clone(),
                        Some("about".into()),
                        None,
                    );
                }
                "toggle_bar" => {
                    let _ = action_tx.send(TrayAction::ToggleFloatingBar);
                }
                "toggle_horiz" => {
                    {
                        let mut cfg = state.config.write().unwrap();
                        cfg.ime_horizontal = !cfg.ime_horizontal;
                        let _ = cfg.save_atomic(&state.config_path);
                    }
                    candidate_window::update_preferences(ime_server::prefs_from_state(&state));
                }
                "toggle_ascii" => {
                    if let Some(ref handle) = *state.builtin_ime.read().unwrap() {
                        handle.toggle_ascii_mode();
                    }
                }
                "toggle_simp" => {
                    if let Some(ref handle) = *state.builtin_ime.read().unwrap() {
                        handle.toggle_simplification();
                    }
                }
                "voice" => {
                    let _ = action_tx.send(TrayAction::VoiceHotkey);
                }
                "ai" => {
                    let _ = action_tx.send(TrayAction::AiHotkey);
                }
                "clipboard" => {
                    let _ = action_tx.send(TrayAction::ClipboardHotkey);
                }
                "open_transfer" => {
                    webview_window::request_open_transfer(state.clone(), None);
                }
                "sync_rime" => {
                    let _ = action_tx.send(TrayAction::SyncRime);
                }
                "pull_sc" => {
                    let _ = action_tx.send(TrayAction::PullClipboard);
                }
                "downloads" => {
                    let _ = action_tx.send(TrayAction::OpenDownloads);
                }
                "toggle_pause" => {
                    let _ = action_tx.send(TrayAction::TogglePause);
                }
                "exit" => {
                    let _ = action_tx.send(TrayAction::Exit);
                }
                _ => {}
            },
            OverlayAction::VoiceStopAndTranscribe => {
                if state.voice_recording.load(Ordering::Relaxed) {
                    let _ = action_tx.send(TrayAction::VoiceHotkey);
                }
            }
            OverlayAction::VoiceCancel => {
                if state.voice_recording.swap(false, Ordering::Relaxed) {
                    candidate_window::set_voice_recording(false);
                    overlay_popups::update_voice_overlay(VoiceWavePhase::Hidden);
                    *state.voice_status.write().unwrap() = "已取消录音".to_string();
                    thread::spawn(|| platform::cancel_audio_recording());
                }
            }
            OverlayAction::MiniAiRunAction { action_id } => {
                if let Some(prev) = active_ai_cancel.take() {
                    prev.store(true, Ordering::Relaxed);
                }
                let my_gen = ai_gen.fetch_add(1, Ordering::SeqCst) + 1;
                let input = state.ai_input_text.read().unwrap().clone();
                let preview = make_text_preview(&input);
                if input.trim().is_empty() {
                    overlay_popups::update_mini_ai(MiniAiSnapshot {
                        anchor_x: 0,
                        anchor_y: 0,
                        input_preview: String::new(),
                        active_action_id: action_id,
                        status_text: "请先选中一段文本，或点击右上角「完整面板」手动输入".into(),
                        output_text: String::new(),
                        is_busy: false,
                        is_error: true,
                    });
                    continue;
                }
                let Some(spec) = ai_client::find_ai_action(&action_id) else {
                    continue;
                };
                let my_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                active_ai_cancel = Some(my_cancel.clone());
                overlay_popups::update_mini_ai(MiniAiSnapshot {
                    anchor_x: 0,
                    anchor_y: 0,
                    input_preview: preview.clone(),
                    active_action_id: action_id.clone(),
                    status_text: format!("正在执行「{}」…", spec.label),
                    output_text: String::new(),
                    is_busy: true,
                    is_error: false,
                });
                let st = state.clone();
                let gen_ref = ai_gen.clone();
                thread::spawn(move || {
                    let cfg = st.config.read().unwrap().clone();
                    let sys_prompt = ai_client::build_effective_ai_system_prompt(
                        spec,
                        ai_client::StyleBucket::Auto,
                        &input,
                        &cfg.style_profile_work,
                        &cfg.style_profile_casual,
                    );
                    let mut last_push = Instant::now() - Duration::from_secs(1);
                    let res = ai_client::stream_chat_completion(
                        &cfg,
                        &sys_prompt,
                        &input,
                        &my_cancel,
                        |acc| {
                            if gen_ref.load(Ordering::SeqCst) != my_gen {
                                return;
                            }
                            if last_push.elapsed() >= Duration::from_millis(80) {
                                last_push = Instant::now();
                                *st.ai_output_text.write().unwrap() = acc.to_string();
                                overlay_popups::update_mini_ai(MiniAiSnapshot {
                                    anchor_x: 0,
                                    anchor_y: 0,
                                    input_preview: preview.clone(),
                                    active_action_id: action_id.clone(),
                                    status_text: format!("正在生成「{}」…", spec.label),
                                    output_text: acc.to_string(),
                                    is_busy: true,
                                    is_error: false,
                                });
                            }
                        },
                    );
                    if gen_ref.load(Ordering::SeqCst) != my_gen {
                        return;
                    }
                    match res {
                        Ok(final_txt) => {
                            *st.ai_output_text.write().unwrap() = final_txt.clone();
                            *st.ai_status.write().unwrap() = format!("{}完成", spec.label);
                            overlay_popups::update_mini_ai(MiniAiSnapshot {
                                anchor_x: 0,
                                anchor_y: 0,
                                input_preview: preview,
                                active_action_id: action_id,
                                status_text: format!("{}完成", spec.label),
                                output_text: final_txt,
                                is_busy: false,
                                is_error: false,
                            });
                        }
                        Err(e) => {
                            *st.ai_status.write().unwrap() = format!("失败：{e}");
                            overlay_popups::update_mini_ai(MiniAiSnapshot {
                                anchor_x: 0,
                                anchor_y: 0,
                                input_preview: preview,
                                active_action_id: action_id,
                                status_text: e,
                                output_text: st.ai_output_text.read().unwrap().clone(),
                                is_busy: false,
                                is_error: true,
                            });
                        }
                    }
                });
            }
            OverlayAction::MiniAiStop => {
                if let Some(prev) = active_ai_cancel.take() {
                    prev.store(true, Ordering::Relaxed);
                }
            }
            OverlayAction::MiniAiClosed => {
                ai_gen.fetch_add(1, Ordering::SeqCst);
                if let Some(prev) = active_ai_cancel.take() {
                    prev.store(true, Ordering::Relaxed);
                }
            }
            OverlayAction::MiniAiPaste => {
                let text = state.ai_output_text.read().unwrap().clone();
                let hwnd = state.last_foreground_hwnd.load(Ordering::Relaxed);
                let st = state.clone();
                thread::spawn(move || {
                    let _ = platform::paste_text_to_window(&st, hwnd, &text);
                });
            }
            OverlayAction::MiniAiCopy => {
                let text = state.ai_output_text.read().unwrap().clone();
                if !text.is_empty() {
                    state.suppress_clipboard_for(Duration::from_secs(2));
                    let _ = platform::write_clipboard_text(&text);
                }
            }
            OverlayAction::MiniAiOpenFullPanel => {
                webview_window::request_open_ai_panel(state.clone());
            }
            OverlayAction::ClipboardPaste { id } => {
                let item = state.clipboard_history.lock().ok().and_then(|s| s.find(&id));
                if let Some(it) = item {
                    let hwnd = state.last_foreground_hwnd.load(Ordering::Relaxed);
                    let st = state.clone();
                    thread::spawn(move || match it.kind {
                        ClipboardEntryKind::Text => {
                            let _ = platform::paste_text_to_window(&st, hwnd, &it.text);
                        }
                        ClipboardEntryKind::Image => {
                            let _ = platform::paste_image_file_to_window(&st, hwnd, Path::new(&it.text));
                        }
                        ClipboardEntryKind::File => {
                            let _ = platform::paste_text_to_window(&st, hwnd, &it.text);
                        }
                    });
                }
            }
            OverlayAction::ClipboardTogglePin { id } => {
                let items = if let Ok(mut store) = state.clipboard_history.lock() {
                    store.toggle_pin(&id);
                    let _ = store.save_atomic(&state.clipboard_history_path());
                    store.items_sorted()
                } else {
                    Vec::new()
                };
                overlay_popups::update_clipboard_popup(items);
            }
            OverlayAction::ClipboardDelete { id } => {
                let items = if let Ok(mut store) = state.clipboard_history.lock() {
                    store.remove(&id);
                    let _ = store.save_atomic(&state.clipboard_history_path());
                    store.items_sorted()
                } else {
                    Vec::new()
                };
                overlay_popups::update_clipboard_popup(items);
            }
            OverlayAction::ClipboardClearUnpinned => {
                let items = if let Ok(mut store) = state.clipboard_history.lock() {
                    store.clear_unpinned();
                    let _ = store.save_atomic(&state.clipboard_history_path());
                    store.items_sorted()
                } else {
                    Vec::new()
                };
                overlay_popups::update_clipboard_popup(items);
            }
        }
    }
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
    let Some(client) = state.get_or_create_sc_client(&ep, max_b) else {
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
        ClipboardContent::Text { text, html } => {
            let (clean_text, clean_html) =
                sync_clipboard::prepare_rich_text(&text, &html, max_b as usize);
            if clean_text.is_empty() {
                return;
            }
            let h = hash::hash_rich_text(&clean_text, &clean_html);
            if state.should_skip_push_hash(&h) {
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
                    client.push_text_with_html(&clean_text, &clean_html)
                },
            );
            if let Some(Ok(pushed)) = res {
                state.sc_healthy.store(true, Ordering::Relaxed);
                state.mark_pushed_hash_with_etag(&pushed.hash, pushed.etag.as_deref());
                let tag = if clean_html.is_empty() { "文本" } else { "富文本" };
                *state.sc_status.write().unwrap() =
                    format!("已推送{tag}（{} 字符）", clean_text.chars().count());
            } else if let Some(Err(e)) = res {
                state.sc_healthy.store(false, Ordering::Relaxed);
                *state.sc_status.write().unwrap() = format!("推送失败：{e}");
                state.log(format!("剪贴板推送失败：{e}"));
            }
        }
        ClipboardContent::PngImage(png_bytes) => {
            let (name, h) = crate::hash::deterministic_png_attachment_name_and_hash(&png_bytes);
            if state.should_skip_push_hash(&h) {
                return;
            }
            static PUSH_TMP_SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let upload_dir = state.sc_upload_tmp_dir();
            let _ = fs::create_dir_all(&upload_dir);
            let seq = PUSH_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = upload_dir.join(format!(
                ".push_{}_{}_{}.png",
                std::process::id(),
                seq,
                now_ms()
            ));
            if fs::write(&tmp, &png_bytes).is_ok() {
                let res = execute_push_with_retry(
                    PUSH_RETRY_DELAYS_MS,
                    should_abort,
                    wait_interruptible,
                    |_| client.push_file(&name, &tmp, true),
                );
                if let Some(Ok(pushed)) = res {
                    state.sc_healthy.store(true, Ordering::Relaxed);
                    state.mark_pushed_hash_with_etag(&pushed.hash, pushed.etag.as_deref());
                    *state.sc_status.write().unwrap() = format!("已推送截图（{} B）", png_bytes.len());
                } else if let Some(Err(e)) = res {
                    state.sc_healthy.store(false, Ordering::Relaxed);
                    state.log(format!("剪贴板截图推送失败：{e}"));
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
                if !state.should_skip_push_hash(&h) {
                    let res = execute_push_with_retry(
                        PUSH_RETRY_DELAYS_MS,
                        should_abort,
                        wait_interruptible,
                        |_| client.push_file(&name, &path, is_img),
                    );
                    if let Some(Ok(pushed)) = res {
                        state.sc_healthy.store(true, Ordering::Relaxed);
                        state.mark_pushed_hash_with_etag(&pushed.hash, pushed.etag.as_deref());
                        *state.sc_status.write().unwrap() = format!("已推送文件：{name}");
                    } else if let Some(Err(e)) = res {
                        state.sc_healthy.store(false, Ordering::Relaxed);
                        state.log(format!("剪贴板文件推送失败（{name}）：{e}"));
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
    let Some(client) = state.get_or_create_sc_client(&ep, cfg.sc_auto_sync_max_bytes) else {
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
                PullOutcome::Text { text, html, hash, etag, .. } => {
                    state.loop_guard.lock().unwrap().last_etag = etag;
                    if force || !state.should_skip_apply_pulled_hash(&hash) {
                        state.mark_pulled_hash(&hash);
                        platform::write_clipboard_rich_text(&text, &html);
                        state.record_clipboard_item(ClipboardHistoryItem {
                            id: hash_text(&text),
                            kind: ClipboardEntryKind::Text,
                            preview: make_text_preview(&text),
                            text: text.clone(),
                            file_name: String::new(),
                            byte_size: text.len() as u64,
                            timestamp_ms: now_ms(),
                            pinned: false,
                        });
                        let tag = if html.is_empty() { "文本" } else { "富文本" };
                        *state.sc_status.write().unwrap() =
                            format!("已同步{tag}（{} 字符）", text.chars().count());
                    }
                }
                PullOutcome::Attachment { payload, local_file, hash, etag, .. } => {
                    state.loop_guard.lock().unwrap().last_etag = etag;
                    if !force && state.should_skip_apply_pulled_hash(&hash) {
                        return true;
                    }
                    state.mark_pulled_hash(&hash);
                    if payload.is_image() {
                        if let Some(echo_hash) = platform::write_clipboard_image_file(&local_file) {
                            state.mark_local_clipboard_echo_hash(&echo_hash);
                        }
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
        Err(e) => {
            let was_healthy = state.sc_healthy.swap(false, Ordering::Relaxed);
            if was_healthy {
                state.log(format!("剪贴板拉取失败：{e}"));
            }
            false
        }
    }
}

fn sc_poll_loop(state: Arc<AppState>) {
    let mut backoff_sec = 0u64;
    while !state.shutdown.load(Ordering::Relaxed) {
        let configured_sec = state.config.read().unwrap().sc_poll_interval_sec.max(2);
        // 仅在 SSE 40 秒内真实收到过帧时降频，避免反代缓冲造成“假连上 SSE 却 30 秒才轮询”
        let base_sec = if state.is_sse_fresh() {
            configured_sec.max(25)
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

fn should_skip_sse_clipboard_event(state: &AppState, data: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    let remote_etag = v.get("etag").and_then(|x| x.as_str()).filter(|s| !s.is_empty());
    let remote_hash = v
        .get("hash")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase());
    let g = state.loop_guard.lock().unwrap();
    if let (Some(re), Some(le)) = (remote_etag, g.last_etag.as_deref()) {
        // 服务端 ETag 基于完整 JSON 字节计算：ETag 不同即说明载荷（含 html）已变，不得仅凭纯文本 hash 跳过
        return re == le;
    }
    if let Some(ref rh) = remote_hash {
        if g.last_remote_hash.as_deref() == Some(rh.as_str())
            || g.last_pulled_hash.as_deref() == Some(rh.as_str())
        {
            return true;
        }
    }
    false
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

        let mut candidates = Vec::with_capacity(2);
        if state.prefer_backup_for_sc() {
            if let Some(ref b) = ep.backup_url {
                candidates.push(b.clone());
            }
            candidates.push(ep.primary_url.clone());
        } else {
            candidates.push(ep.primary_url.clone());
            if let Some(ref b) = ep.backup_url {
                candidates.push(b.clone());
            }
        }
        // SSE 长连接不设固定总超时，依赖 TCP keepalive 与服务端 15 秒心跳保活
        let Ok(client) = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .tcp_keepalive(Some(Duration::from_secs(20)))
            .tcp_nodelay(true)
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
                            if !line.is_empty() {
                                state.mark_sse_frame();
                            }
                            if let Some(ev) = line.strip_prefix("event:") {
                                current_event = ev.trim().to_string();
                            } else if let Some(data) = line.strip_prefix("data:") {
                                let data = data.trim();
                                if current_event == "clipboard" && !state.paused.load(Ordering::Relaxed) {
                                    if !should_skip_sse_clipboard_event(&state, data) {
                                        state.sc_pull_pending.store(true, Ordering::SeqCst);
                                        if state
                                            .sc_pull_in_flight
                                            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                                            .is_ok()
                                        {
                                            let st = state.clone();
                                            thread::spawn(move || loop {
                                                st.sc_pull_pending.store(false, Ordering::SeqCst);
                                                let _ = poll_sc_once(&st, false);
                                                if !st.sc_pull_pending.load(Ordering::SeqCst) {
                                                    st.sc_pull_in_flight.store(false, Ordering::SeqCst);
                                                    if st.sc_pull_pending.load(Ordering::SeqCst)
                                                        && st
                                                            .sc_pull_in_flight
                                                            .compare_exchange(
                                                                false,
                                                                true,
                                                                Ordering::SeqCst,
                                                                Ordering::SeqCst,
                                                            )
                                                            .is_ok()
                                                    {
                                                        continue;
                                                    }
                                                    break;
                                                }
                                            });
                                        }
                                    }
                                } else if current_event == "transfer" && !state.paused.load(Ordering::Relaxed) {
                                    static INBOX_PULL_IN_FLIGHT: std::sync::atomic::AtomicBool =
                                        std::sync::atomic::AtomicBool::new(false);
                                    static INBOX_PULL_PENDING: std::sync::atomic::AtomicBool =
                                        std::sync::atomic::AtomicBool::new(false);
                                    INBOX_PULL_PENDING.store(true, Ordering::SeqCst);
                                    if INBOX_PULL_IN_FLIGHT
                                        .compare_exchange(
                                            false,
                                            true,
                                            Ordering::SeqCst,
                                            Ordering::SeqCst,
                                        )
                                        .is_ok()
                                    {
                                        let st = state.clone();
                                        thread::spawn(move || loop {
                                            INBOX_PULL_PENDING.store(false, Ordering::SeqCst);
                                            let self_id =
                                                st.config.read().unwrap().device_id.clone();
                                            let dav_ep = st.webdav_endpoint();
                                            if dav_ep.is_configured() {
                                                if let Ok(list) =
                                                    TransferEngine::list_incoming(&dav_ep, &self_id)
                                                {
                                                    let mut seen =
                                                        st.notified_inbox_paths.lock().unwrap();
                                                    for item in &list {
                                                        if item.bucket == "inbox"
                                                            && !seen.contains(&item.remote_path)
                                                        {
                                                            seen.insert(item.remote_path.clone());
                                                            platform::show_balloon(
                                                                "EchoIME 收到新文件",
                                                                &format!(
                                                                    "{}（点击托盘打开接收）",
                                                                    item.name
                                                                ),
                                                            );
                                                            st.log(format!(
                                                                "收到发给本机的新文件：{}",
                                                                item.name
                                                            ));
                                                        }
                                                    }
                                                    *st.incoming.write().unwrap() = list;
                                                }
                                            }
                                            if !INBOX_PULL_PENDING.load(Ordering::SeqCst) {
                                                INBOX_PULL_IN_FLIGHT
                                                    .store(false, Ordering::SeqCst);
                                                if INBOX_PULL_PENDING.load(Ordering::SeqCst)
                                                    && INBOX_PULL_IN_FLIGHT
                                                        .compare_exchange(
                                                            false,
                                                            true,
                                                            Ordering::SeqCst,
                                                            Ordering::SeqCst,
                                                        )
                                                        .is_ok()
                                                {
                                                    continue;
                                                }
                                                break;
                                            }
                                        });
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

pub(crate) fn trigger_rime_sync(state: &Arc<AppState>, force_weasel_sync: bool) {
    let _guard = state.rime_sync_lock.lock().unwrap();
    let cfg = state.config.read().unwrap().clone();
    if !cfg.rime_enabled {
        return;
    }
    let ep = state.webdav_endpoint();
    if !ep.is_configured() {
        return;
    }
    let builtin_ime = state.builtin_ime.read().unwrap().clone();
    let sync_result = if let Some(ref handle) = builtin_ime {
        let hook = || handle.sync_user_data_silent();
        rime_sync::sync_rime_webdav_with_hook(
            &ep,
            &cfg.device_id,
            handle.sync_dir(),
            force_weasel_sync,
            Some(&hook),
        )
    } else {
        sync_rime_webdav(
            &ep,
            &cfg.device_id,
            Path::new(&cfg.rime_sync_dir),
            force_weasel_sync,
        )
    };
    match sync_result {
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
    let mut last_rime_sync = Instant::now() - Duration::from_secs(7200);

    while !state.shutdown.load(Ordering::Relaxed) {
        let cfg = state.config.read().unwrap().clone();
        let ep = state.webdav_endpoint();

        if !state.paused.load(Ordering::Relaxed) && ep.is_configured() {
            // Periodic Rime sync (defer while user is actively typing)
            let rime_interval = Duration::from_secs(cfg.rime_sync_interval_min.max(5) * 60);
            if cfg.rime_enabled && last_rime_sync.elapsed() >= rime_interval {
                let busy_typing = state
                    .builtin_ime
                    .read()
                    .unwrap()
                    .as_ref()
                    .map(|h| h.is_user_actively_typing(5_000))
                    .unwrap_or(false);
                if !busy_typing {
                    trigger_rime_sync(&state, false);
                    last_rime_sync = Instant::now();
                }
            }
        }

        let sleep_sec = cfg.inbox_poll_interval_sec.max(15);
        for _ in 0..sleep_sec {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }
}
