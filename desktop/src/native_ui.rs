/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::ai_client::{
    build_effective_ai_system_prompt, builtin_asr_presets, builtin_llm_presets, find_ai_action,
    pull_ai_profile_from_cloud, push_ai_profile_to_cloud, resolve_api_key_for_apply,
    stream_chat_completion, test_asr_endpoint, test_llm_endpoint, StyleBucket,
};
use crate::config::{data_dir, is_valid_device_id, models_dir};
use crate::failover::EndpointFailover;
use crate::models::{
    apply_grammar_and_deploy, asr_models, delete_model, detect_active_grammar_language,
    download_model, find_model_by_id, grammar_models, is_model_installed,
};
use crate::platform;
use crate::state::{AppState, ModelDownloadProgress};
use crate::sync_clipboard::{now_ms, CachedAttachment, PullOutcome, SyncClipboardClient};
use crate::transfer::TransferEngine;
use crate::weasel_config::{
    default_rime_user_dir, detect_rime_status, find_theme, load_weasel_config, save_weasel_config,
    trigger_weasel_deploy, WeaselAppearanceConfig,
};
use crate::webdav::WebDavClient;
use slint::{CloseRequestResponse, Color, ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

slint::include_modules!();

thread_local! {
    static ACTIVE_WINDOW: RefCell<Option<(MainWindow, Timer)>> = const { RefCell::new(None) };
}

fn parse_rgb_color(hex: &str) -> Color {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        ) {
            return Color::from_rgb_u8(r, g, b);
        }
    }
    Color::from_rgb_u8(255, 255, 255)
}

fn apply_theme_preview(ui: &MainWindow, scheme_id: &str) {
    let spec = find_theme(scheme_id);
    ui.set_w_scheme(spec.id.into());
    ui.set_pv_back(parse_rgb_color(spec.back_rgb));
    ui.set_pv_border(parse_rgb_color(spec.border_rgb));
    ui.set_pv_text(parse_rgb_color(spec.text_rgb));
    ui.set_pv_hi_back(parse_rgb_color(spec.hilited_back_rgb));
    ui.set_pv_hi_text(parse_rgb_color(spec.hilited_text_rgb));
    ui.set_pv_comment(parse_rgb_color(spec.comment_rgb));
}

fn fmt_size(b: i64) -> String {
    if b < 0 {
        return "未知大小".to_string();
    }
    if b < 1024 {
        return format!("{b} B");
    }
    if b < 1_048_576 {
        return format!("{:.1} KB", b as f64 / 1024.0);
    }
    format!("{:.2} MB", b as f64 / 1_048_576.0)
}

fn sync_snapshot_to_ui(ui: &MainWindow, state: &AppState) {
    let snap = state.snapshot();
    ui.set_self_info(
        format!(
            "本机节点：{} ({})",
            snap.self_node.display_name, snap.self_node.node_id
        )
        .into(),
    );
    ui.set_paused(snap.paused);
    ui.set_sc_healthy(snap.sc_healthy);
    ui.set_webdav_healthy(snap.webdav_healthy);
    ui.set_sse_connected(snap.sse_connected);
    ui.set_sc_status_text(snap.sc_status.into());
    ui.set_rime_status_text(snap.rime_status.into());
    ui.set_sc_cache_text(
        match &snap.cached_attachment {
            Some(c) => format!("最新缓存：{}（{}）", c.file_name, fmt_size(c.size as i64)),
            None => "暂无附件缓存".to_string(),
        }
        .into(),
    );
    if let Some(p) = &snap.pending_large {
        ui.set_has_pending_large(true);
        ui.set_pending_large_text(
            format!("远端大文件：{}（{}）", p.data_name, fmt_size(p.size as i64)).into(),
        );
    } else {
        ui.set_has_pending_large(false);
        ui.set_pending_large_text("".into());
    }

    let rime_dir = default_rime_user_dir();
    let deployer = state.config.read().unwrap().weasel_deployer_path.clone();
    let env_st = detect_rime_status(&rime_dir, &deployer);
    ui.set_rime_env_summary(
        format!(
            "Rime 目录：{}（{}） · 雾凇词库：{} · 小狼毫部署器：{}",
            env_st.rime_dir.display(),
            if env_st.rime_dir_exists { "存在" } else { "未找到" },
            if env_st.has_rime_ice { "已安装" } else { "未检测到" },
            if env_st.has_weasel_deployer { "就绪" } else { "未检测到" }
        )
        .into(),
    );

    let mut node_opts: Vec<NodeOption> = snap
        .nodes
        .iter()
        .map(|n| NodeOption {
            node_id: n.node_id.clone().into(),
            label: format!("{} ({})", n.display_name, n.node_id).into(),
        })
        .collect();
    node_opts.push(NodeOption {
        node_id: "__shared__".into(),
        label: "公共中转目录".into(),
    });
    let cur_idx = ui.get_selected_node_index();
    if cur_idx < 0 || (cur_idx as usize) >= node_opts.len() {
        ui.set_selected_node_index(0);
    }
    ui.set_nodes(ModelRc::new(VecModel::from(node_opts)));

    let queued = if snap.queued_send_files.is_empty() {
        String::new()
    } else {
        snap.queued_send_files.join("，")
    };
    ui.set_queued_files_text(queued.into());

    let incoming: Vec<IncomingItem> = snap
        .incoming
        .iter()
        .map(|f| IncomingItem {
            bucket_label: if f.bucket == "inbox" { "发给本机" } else { "公共中转" }.into(),
            name: f.name.clone().into(),
            size_text: fmt_size(f.size).into(),
            remote_path: f.remote_path.clone().into(),
        })
        .collect();
    ui.set_incoming_files(ModelRc::new(VecModel::from(incoming)));

    let start = snap.logs.len().saturating_sub(80);
    ui.set_logs_text(snap.logs[start..].join("\n").into());

    // 桌面 2 期：语音、模型与 AI 实时状态
    ui.set_voice_recording(state.voice_recording.load(Ordering::Relaxed));
    ui.set_voice_status_text(state.voice_status.read().unwrap().clone().into());
    ui.set_ai_busy(state.ai_busy.load(Ordering::Relaxed));
    ui.set_ai_status_text(state.ai_status.read().unwrap().clone().into());

    let cfg = state.config.read().unwrap().clone();
    let active_gram = detect_active_grammar_language(&rime_dir);
    let gram_label = active_gram.as_deref().unwrap_or("未启用");
    let mode_label = if cfg.asr_mode == "offline" { "离线" } else { "在线" };
    ui.set_model_env_summary(
        format!(
            "万象语法：{gram_label} · 语音模式：{mode_label} · 语音热键：{} · AI 热键：{}",
            cfg.voice_hotkey, cfg.ai_hotkey
        )
        .into(),
    );

    if let Some(dp) = state.download_progress.read().unwrap().clone() {
        ui.set_dl_active(true);
        let ratio = if dp.total_bytes > 0 {
            (dp.downloaded_bytes as f32 / dp.total_bytes as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ui.set_dl_ratio(ratio);
        ui.set_dl_text(
            format!(
                "{}：{}（{} / {}）",
                dp.model_name,
                dp.stage,
                fmt_size(dp.downloaded_bytes as i64),
                fmt_size(dp.total_bytes as i64)
            )
            .into(),
        );
    } else {
        ui.set_dl_active(false);
        ui.set_dl_ratio(0.0);
        ui.set_dl_text("".into());
    }
}

fn refresh_model_cards(ui: &MainWindow, state: &AppState) {
    let rime_dir = default_rime_user_dir();
    let mroot = models_dir();
    let active_gram = detect_active_grammar_language(&rime_dir);
    let active_asr = state.config.read().unwrap().offline_asr_model_id.clone();

    let gram_cards: Vec<ModelCardItem> = grammar_models()
        .into_iter()
        .map(|m| {
            let installed = is_model_installed(m, &rime_dir, &mroot);
            let active = active_gram.as_deref().is_some()
                && active_gram.as_deref() == m.grammar_language;
            ModelCardItem {
                id: m.id.into(),
                name: m.display_name.into(),
                badge: m.short_badge.into(),
                description: m.description.into(),
                size_label: format!("约 {} MB", m.approx_size_mb).into(),
                installed,
                active,
            }
        })
        .collect();
    ui.set_grammar_models(ModelRc::new(VecModel::from(gram_cards)));

    let asr_cards: Vec<ModelCardItem> = asr_models()
        .into_iter()
        .map(|m| {
            let installed = is_model_installed(m, &rime_dir, &mroot);
            let active = installed && active_asr == m.id;
            ModelCardItem {
                id: m.id.into(),
                name: m.display_name.into(),
                badge: m.short_badge.into(),
                description: m.description.into(),
                size_label: format!("约 {} MB", m.approx_size_mb).into(),
                installed,
                active,
            }
        })
        .collect();
    ui.set_offline_asr_models(ModelRc::new(VecModel::from(asr_cards)));
}

fn load_config_to_ui(ui: &MainWindow, state: &AppState) {
    let cfg = state.config.read().unwrap().clone();
    ui.set_cfg_server_primary(cfg.server_primary_url.into());
    ui.set_cfg_server_backup(cfg.server_backup_url.into());
    ui.set_cfg_server_user(cfg.server_username.into());
    ui.set_cfg_server_pass("".into());
    ui.set_cfg_use_separate(cfg.use_separate_endpoints);
    ui.set_cfg_sc_primary(cfg.sc_primary_url.into());
    ui.set_cfg_sc_backup(cfg.sc_backup_url.into());
    ui.set_cfg_sc_user(cfg.sc_username.into());
    ui.set_cfg_sc_pass("".into());
    ui.set_cfg_rime_primary(cfg.rime_primary_url.into());
    ui.set_cfg_rime_backup(cfg.rime_backup_url.into());
    ui.set_cfg_rime_user(cfg.rime_username.into());
    ui.set_cfg_rime_pass("".into());
    ui.set_cfg_display_name(cfg.display_name.into());
    ui.set_cfg_device_id(cfg.device_id.into());
    ui.set_cfg_rime_interval(cfg.rime_sync_interval_min.to_string().into());
    ui.set_cfg_downloads_dir(cfg.downloads_dir.into());
    ui.set_cfg_sc_enabled(cfg.sc_enabled);
    ui.set_cfg_rime_enabled(cfg.rime_enabled);

    let rime_dir = default_rime_user_dir();
    let wcfg = load_weasel_config(&rime_dir);
    apply_theme_preview(ui, &wcfg.color_scheme);
    ui.set_w_horizontal(wcfg.horizontal);
    ui.set_w_font_face(wcfg.font_face.into());
    ui.set_w_font_point(wcfg.font_point);
    ui.set_w_corner_radius(wcfg.corner_radius);
    ui.set_w_round_corner(wcfg.round_corner);
    ui.set_w_border_width(wcfg.border_width);
    ui.set_w_page_size(wcfg.page_size);
    ui.set_w_shift_mode(wcfg.shift_switch_mode.into());

    // 桌面 2 期配置回填
    ui.set_cfg_mirror_prefix(cfg.model_mirror_prefix.into());
    ui.set_cfg_voice_hotkey(cfg.voice_hotkey.into());
    ui.set_cfg_ai_hotkey(cfg.ai_hotkey.into());
    ui.set_cfg_asr_mode(cfg.asr_mode.into());
    ui.set_cfg_asr_primary(cfg.asr_primary_url.into());
    ui.set_cfg_asr_backup(cfg.asr_backup_url.into());
    ui.set_cfg_asr_key("".into());
    ui.set_cfg_asr_model(cfg.asr_model.into());
    ui.set_cfg_asr_lang(cfg.asr_language.into());
    ui.set_cfg_offline_cli_path(cfg.offline_asr_cli_path.into());
    ui.set_cfg_llm_polish(cfg.llm_post_process_enabled);
    ui.set_cfg_llm_primary(cfg.llm_primary_url.into());
    ui.set_cfg_llm_backup(cfg.llm_backup_url.into());
    ui.set_cfg_llm_key("".into());
    ui.set_cfg_llm_model(cfg.llm_model.into());
    ui.set_cfg_style_work(cfg.style_profile_work.into());
    ui.set_cfg_style_casual(cfg.style_profile_casual.into());
    ui.set_ai_input_text(state.ai_input_text.read().unwrap().clone().into());
    ui.set_ai_output_text(state.ai_output_text.read().unwrap().clone().into());
    refresh_model_cards(ui, state);
}

fn post_toast(msg: impl Into<String>) {
    let text = msg.into();
    let _ = slint::invoke_from_event_loop(move || {
        ACTIVE_WINDOW.with(|slot| {
            if let Some((ui, _)) = slot.borrow().as_ref() {
                ui.set_toast_message(text.into());
            }
        });
    });
}

fn selected_target_node(ui: &MainWindow) -> Option<String> {
    let idx = ui.get_selected_node_index();
    let model = ui.get_nodes();
    if idx < 0 || (idx as usize) >= model.row_count() {
        return None;
    }
    let id = model.row_data(idx as usize)?.node_id.to_string();
    if id == "__shared__" {
        None
    } else {
        Some(id)
    }
}

pub fn request_open_window(state: Arc<AppState>, target_tab: Option<i32>) {
    let _ = slint::invoke_from_event_loop(move || {
        open_or_focus_window(state, target_tab, false);
    });
}

pub fn request_open_window_with_ai_refresh(state: Arc<AppState>) {
    let _ = slint::invoke_from_event_loop(move || {
        open_or_focus_window(state, Some(3), true);
    });
}

fn open_or_focus_window(state: Arc<AppState>, target_tab: Option<i32>, refresh_ai_input: bool) {
    let already_open = ACTIVE_WINDOW.with(|slot| {
        if let Some((ui, _)) = slot.borrow().as_ref() {
            if let Some(tab) = target_tab {
                ui.set_active_tab(tab);
            }
            if refresh_ai_input {
                let txt = state.ai_input_text.read().unwrap().clone();
                ui.set_ai_input_text(txt.into());
            }
            let _ = ui.show();
            sync_snapshot_to_ui(ui, &state);
            refresh_model_cards(ui, &state);
            true
        } else {
            false
        }
    });
    if already_open {
        return;
    }

    let Ok(ui) = MainWindow::new() else {
        state.log("创建原生 Slint 窗口失败");
        return;
    };

    if let Some(tab) = target_tab {
        ui.set_active_tab(tab);
    }
    load_config_to_ui(&ui, &state);
    sync_snapshot_to_ui(&ui, &state);

    // 点击窗口 X 时销毁窗口释放 GPU/UI 内存，后台托盘继续运行
    ui.window().on_close_requested(|| {
        ACTIVE_WINDOW.with(|slot| {
            *slot.borrow_mut() = None;
        });
        CloseRequestResponse::HideWindow
    });

    // 概览与快捷回调
    {
        let st = state.clone();
        ui.on_toggle_pause(move || {
            let prev = st.paused.fetch_xor(true, Ordering::Relaxed);
            let msg = if prev { "已恢复自动同步" } else { "已暂停自动同步" };
            st.log(msg);
            post_toast(msg);
        });
    }
    {
        let st = state.clone();
        ui.on_sync_rime_now(move || {
            let st2 = st.clone();
            post_toast("正在同步 Rime 词库…");
            thread::spawn(move || {
                crate::trigger_rime_sync(&st2);
                let msg = st2.rime_status.read().unwrap().clone();
                post_toast(msg);
            });
        });
    }
    {
        let st = state.clone();
        ui.on_pull_clipboard_now(move || {
            let st2 = st.clone();
            post_toast("正在拉取远端剪贴板…");
            thread::spawn(move || {
                let _ = crate::poll_sc_once(&st2, true);
                let msg = st2.sc_status.read().unwrap().clone();
                post_toast(msg);
            });
        });
    }
    {
        let st = state.clone();
        ui.on_pull_large_now(move || {
            let st2 = st.clone();
            post_toast("正在按需下载远端大文件…");
            thread::spawn(move || {
                let ep = st2.sc_endpoint();
                let max_b = st2.config.read().unwrap().sc_auto_sync_max_bytes;
                let cache_dir = st2.sc_cache_dir();
                let skip = std::collections::HashSet::new();
                match SyncClipboardClient::new(ep, max_b)
                    .and_then(|c| c.pull(None, true, &cache_dir, &skip, true))
                {
                    Ok(PullOutcome::Attachment { payload, local_file, hash, .. }) => {
                        st2.mark_pulled_hash(&hash);
                        let name = local_file
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("file.bin")
                            .to_string();
                        let size = fs::metadata(&local_file).map(|m| m.len()).unwrap_or(payload.size);
                        let dl = PathBuf::from(&st2.config.read().unwrap().downloads_dir);
                        let _ = fs::create_dir_all(&dl);
                        let _ = fs::copy(&local_file, dl.join(&name));
                        *st2.pending_large.write().unwrap() = None;
                        *st2.cached_attachment.write().unwrap() = Some(CachedAttachment {
                            file_name: name.clone(),
                            local_path: local_file.to_string_lossy().to_string(),
                            size,
                            is_image: payload.is_image(),
                            hash,
                            updated_at_ms: now_ms(),
                        });
                        post_toast(format!("已下载大文件：{name}"));
                    }
                    Ok(_) => post_toast("远端暂无待下载大文件"),
                    Err(e) => post_toast(format!("下载失败：{e}")),
                }
            });
        });
    }
    {
        let st = state.clone();
        ui.on_open_downloads(move || {
            let dl = PathBuf::from(&st.config.read().unwrap().downloads_dir);
            platform::open_folder(&dl);
        });
    }
    ui.on_open_rime_dir(move || {
        platform::open_folder(&default_rime_user_dir());
    });
    ui.on_open_data_dir(move || {
        platform::open_folder(&data_dir());
    });

    // 外观与输入（小狼毫）回调
    {
        let ui_weak = ui.as_weak();
        ui.on_select_theme(move |scheme: SharedString| {
            if let Some(u) = ui_weak.upgrade() {
                apply_theme_preview(&u, scheme.as_str());
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_save_and_deploy_weasel(move || {
            let Some(u) = ui_weak.upgrade() else { return };
            let wcfg = WeaselAppearanceConfig {
                color_scheme: u.get_w_scheme().to_string(),
                horizontal: u.get_w_horizontal(),
                font_face: u.get_w_font_face().to_string(),
                font_point: u.get_w_font_point(),
                corner_radius: u.get_w_corner_radius(),
                round_corner: u.get_w_round_corner(),
                border_width: u.get_w_border_width(),
                page_size: u.get_w_page_size(),
                shift_switch_mode: u.get_w_shift_mode().to_string(),
            };
            let deployer = st.config.read().unwrap().weasel_deployer_path.clone();
            let st2 = st.clone();
            u.set_w_status("正在保存并重新部署小狼毫…".into());
            thread::spawn(move || {
                let rime_dir = default_rime_user_dir();
                let res = save_weasel_config(&rime_dir, &wcfg).and_then(|()| {
                    if !deployer.trim().is_empty() && Path::new(deployer.trim()).is_file() {
                        trigger_weasel_deploy(&deployer)
                    } else {
                        Ok(())
                    }
                });
                let msg = match res {
                    Ok(()) => {
                        st2.log("小狼毫外观与输入配置已保存并触发部署");
                        "已保存配置并完成小狼毫部署（原配置已自动备份为 .bak）".to_string()
                    }
                    Err(e) => {
                        st2.log(format!("保存小狼毫配置失败：{e}"));
                        format!("失败：{e}")
                    }
                };
                let msg_clone = msg.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    ACTIVE_WINDOW.with(|slot| {
                        if let Some((u, _)) = slot.borrow().as_ref() {
                            u.set_w_status(msg_clone.into());
                        }
                    });
                });
                post_toast(msg);
            });
        });
    }

    // 文件互传回调
    {
        let st = state.clone();
        ui.on_refresh_nodes(move || {
            let st2 = st.clone();
            thread::spawn(move || {
                let ep = st2.webdav_endpoint();
                let cfg = st2.config.read().unwrap().clone();
                let _ = TransferEngine::announce_self_node(&ep, &cfg.device_id, &cfg.display_name);
                match TransferEngine::discover_nodes(&ep, &cfg.device_id) {
                    Ok(nodes) => {
                        st2.webdav_healthy.store(true, Ordering::Relaxed);
                        let n = nodes.len();
                        *st2.nodes.write().unwrap() = nodes;
                        post_toast(format!("已刷新节点（发现 {n} 台设备）"));
                    }
                    Err(e) => post_toast(format!("刷新节点失败：{e}")),
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_pick_and_send_files(move || {
            let target = ui_weak.upgrade().and_then(|u| selected_target_node(&u));
            let st2 = st.clone();
            thread::spawn(move || {
                let paths = platform::pick_files_dialog();
                if paths.is_empty() {
                    return;
                }
                let ep = st2.webdav_endpoint();
                post_toast(format!("正在发送 {} 个文件…", paths.len()));
                let mut sent = 0usize;
                for p in paths {
                    let pb = PathBuf::from(&p);
                    let name = pb
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file.bin")
                        .to_string();
                    if let Err(e) = TransferEngine::send_file_to_target(&ep, &pb, &name, target.as_deref()) {
                        post_toast(format!("发送失败：{e}"));
                        return;
                    }
                    sent += 1;
                }
                st2.log(format!("已通过原生窗口发送 {sent} 个文件"));
                post_toast(format!("已发送 {sent} 个文件"));
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_send_queued_files(move || {
            let target = ui_weak.upgrade().and_then(|u| selected_target_node(&u));
            let st2 = st.clone();
            thread::spawn(move || {
                let paths = {
                    let mut q = st2.queued_send_files.lock().unwrap();
                    std::mem::take(&mut *q)
                };
                if paths.is_empty() {
                    return;
                }
                let ep = st2.webdav_endpoint();
                let mut sent = 0usize;
                for p in paths {
                    let pb = Path::new(&p);
                    let name = pb
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file.bin")
                        .to_string();
                    if let Err(e) = TransferEngine::send_file_to_target(&ep, pb, &name, target.as_deref()) {
                        post_toast(format!("发送待发队列失败：{e}"));
                        return;
                    }
                    sent += 1;
                }
                post_toast(format!("已发送待发队列 {sent} 个文件"));
            });
        });
    }
    {
        let st = state.clone();
        ui.on_refresh_inbox(move || {
            let st2 = st.clone();
            thread::spawn(move || {
                let ep = st2.webdav_endpoint();
                let self_id = st2.config.read().unwrap().device_id.clone();
                match TransferEngine::list_incoming(&ep, &self_id) {
                    Ok(list) => {
                        let n = list.len();
                        *st2.incoming.write().unwrap() = list;
                        post_toast(format!("收件箱已刷新（{n} 个文件）"));
                    }
                    Err(e) => post_toast(format!("刷新收件箱失败：{e}")),
                }
            });
        });
    }
    {
        let st = state.clone();
        ui.on_download_incoming(move |remote_path: SharedString| {
            let st2 = st.clone();
            let rp = remote_path.to_string();
            post_toast("正在下载文件…");
            thread::spawn(move || {
                let ep = st2.webdav_endpoint();
                let dl = PathBuf::from(&st2.config.read().unwrap().downloads_dir);
                match TransferEngine::download_remote_file(&ep, &rp, &dl) {
                    Ok((saved, _bytes)) => {
                        let name = saved.file_name().and_then(|s| s.to_str()).unwrap_or("文件");
                        post_toast(format!("已下载到接收目录：{name}"));
                    }
                    Err(e) => post_toast(format!("下载失败：{e}")),
                }
            });
        });
    }
    {
        let st = state.clone();
        ui.on_delete_incoming(move |remote_path: SharedString| {
            let st2 = st.clone();
            let rp = remote_path.to_string();
            thread::spawn(move || {
                let ep = st2.webdav_endpoint();
                match TransferEngine::delete_remote_file(&ep, &rp) {
                    Ok(()) => {
                        let self_id = st2.config.read().unwrap().device_id.clone();
                        if let Ok(list) = TransferEngine::list_incoming(&ep, &self_id) {
                            *st2.incoming.write().unwrap() = list;
                        }
                        post_toast("已删除远端文件");
                    }
                    Err(e) => post_toast(format!("删除失败：{e}")),
                }
            });
        });
    }

    // 同步设置回调
    {
        let st = state.clone();
        ui.on_test_server(move || {
            let st2 = st.clone();
            post_toast("正在测试服务器连接…");
            thread::spawn(move || {
                let ep = st2.unified_endpoint();
                if !ep.is_configured() {
                    post_toast("请先填写同步服务器主地址并保存");
                    return;
                }
                let failover = EndpointFailover::new(ep.clone());
                let Ok(client) = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(8))
                    .build()
                else {
                    post_toast("初始化 HTTP 客户端失败");
                    return;
                };
                let res = failover.execute(
                    |base_url| {
                        let url = format!("{}/api/v1/health", base_url.trim_end_matches('/'));
                        let mut rb = client.get(&url);
                        if let Some(auth) = ep.basic_auth_header() {
                            rb = rb.header("Authorization", auth);
                        }
                        rb.send().map_err(|e| crate::failover::SyncError::Retryable(e.to_string()))
                    },
                    |resp, endpoint, used_backup| {
                        let code = resp.status().as_u16();
                        match code {
                            200 => {
                                let route = if used_backup { "备用地址" } else { "主地址" };
                                Ok(Some(format!("连接成功（{route}：{endpoint}，统一同步服务）")))
                            }
                            401 | 403 => Err(crate::failover::SyncError::NonRetryable(format!(
                                "认证失败（HTTP {code}）"
                            ))),
                            404 | 405 => Ok(None),
                            _ => Err(crate::failover::SyncError::Retryable(format!("HTTP {code}"))),
                        }
                    },
                );
                match res {
                    Ok(att) => {
                        if let Some(msg) = att.value {
                            st2.sc_healthy.store(true, Ordering::Relaxed);
                            st2.webdav_healthy.store(true, Ordering::Relaxed);
                            post_toast(msg);
                        } else {
                            let dav = WebDavClient::new(ep).and_then(|c| c.test_connection());
                            match dav {
                                Ok(m) => post_toast(format!("兼容模式连通（WebDAV HTTP {}）", m.http_code)),
                                Err(e) => post_toast(format!("连接失败：{e}")),
                            }
                        }
                    }
                    Err(e) => post_toast(format!("连接失败：{e}")),
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_save_sync_config(move || {
            let Some(u) = ui_weak.upgrade() else { return };
            let mut cfg = st.config.write().unwrap();
            cfg.server_primary_url = u.get_cfg_server_primary().trim().to_string();
            cfg.server_backup_url = u.get_cfg_server_backup().trim().to_string();
            cfg.server_username = u.get_cfg_server_user().trim().to_string();
            let sp = u.get_cfg_server_pass().to_string();
            if !sp.is_empty() {
                cfg.server_password = sp;
            }
            cfg.use_separate_endpoints = u.get_cfg_use_separate();
            cfg.sc_primary_url = u.get_cfg_sc_primary().trim().to_string();
            cfg.sc_backup_url = u.get_cfg_sc_backup().trim().to_string();
            cfg.sc_username = u.get_cfg_sc_user().trim().to_string();
            let scp = u.get_cfg_sc_pass().to_string();
            if !scp.is_empty() {
                cfg.sc_password = scp;
            }
            cfg.rime_primary_url = u.get_cfg_rime_primary().trim().to_string();
            cfg.rime_backup_url = u.get_cfg_rime_backup().trim().to_string();
            cfg.rime_username = u.get_cfg_rime_user().trim().to_string();
            let rp = u.get_cfg_rime_pass().to_string();
            if !rp.is_empty() {
                cfg.rime_password = rp;
            }
            cfg.display_name = u.get_cfg_display_name().trim().to_string();
            let dev_id = u.get_cfg_device_id().trim().to_string();
            if is_valid_device_id(&dev_id) {
                cfg.device_id = dev_id;
            }
            if let Ok(mins) = u.get_cfg_rime_interval().trim().parse::<u64>() {
                cfg.rime_sync_interval_min = mins;
            }
            cfg.downloads_dir = u.get_cfg_downloads_dir().trim().to_string();
            cfg.sc_enabled = u.get_cfg_sc_enabled();
            cfg.rime_enabled = u.get_cfg_rime_enabled();
            cfg.resolve_defaults();
            let res = cfg.save_atomic(&st.config_path);
            drop(cfg);
            match res {
                Ok(()) => {
                    u.set_cfg_server_pass("".into());
                    u.set_cfg_sc_pass("".into());
                    u.set_cfg_rime_pass("".into());
                    st.log("已通过原生设置窗口保存配置");
                    post_toast("配置已保存");
                }
                Err(e) => post_toast(format!("保存失败：{e}")),
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_refresh_logs(move || {
            if let Some(u) = ui_weak.upgrade() {
                sync_snapshot_to_ui(&u, &st);
            }
        });
    }

    // 桌面 2 期：语音、模型管理与 AI 助手回调
    {
        let st = state.clone();
        ui.on_toggle_voice_recording(move || {
            crate::handle_voice_hotkey(st.clone());
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_download_model(move |model_id: SharedString| {
            let Some(spec) = find_model_by_id(model_id.as_str()) else {
                post_toast("未找到对应模型规格");
                return;
            };
            if st.download_progress.read().unwrap().is_some() {
                post_toast("已有下载任务正在进行");
                return;
            }
            let mirror = ui_weak
                .upgrade()
                .map(|u| u.get_cfg_mirror_prefix().trim().to_string())
                .unwrap_or_default();
            {
                let mut cfg = st.config.write().unwrap();
                cfg.model_mirror_prefix = mirror.clone();
                let _ = cfg.save_atomic(&st.config_path);
            }
            st.download_cancel.store(false, Ordering::Relaxed);
            *st.download_progress.write().unwrap() = Some(ModelDownloadProgress {
                model_id: spec.id.to_string(),
                model_name: spec.display_name.to_string(),
                downloaded_bytes: 0,
                total_bytes: (spec.approx_size_mb as u64) * 1024 * 1024,
                stage: "准备下载…".to_string(),
            });
            let st2 = st.clone();
            thread::spawn(move || {
                let rime_dir = default_rime_user_dir();
                let mroot = models_dir();
                let res = download_model(
                    spec,
                    &mirror,
                    &rime_dir,
                    &mroot,
                    &st2.download_cancel,
                    |dl, total, stage| {
                        *st2.download_progress.write().unwrap() = Some(ModelDownloadProgress {
                            model_id: spec.id.to_string(),
                            model_name: spec.display_name.to_string(),
                            downloaded_bytes: dl,
                            total_bytes: total,
                            stage: stage.to_string(),
                        });
                    },
                );
                *st2.download_progress.write().unwrap() = None;
                match res {
                    Ok(_) => {
                        st2.log(format!("模型下载完成：{}", spec.display_name));
                        post_toast(format!("已下载：{}", spec.display_name));
                    }
                    Err(e) => {
                        st2.log(format!("模型下载失败（{}）：{e}", spec.display_name));
                        post_toast(format!("下载失败：{e}"));
                    }
                }
                let st3 = st2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    ACTIVE_WINDOW.with(|slot| {
                        if let Some((u, _)) = slot.borrow().as_ref() {
                            refresh_model_cards(u, &st3);
                        }
                    });
                });
            });
        });
    }
    {
        let st = state.clone();
        ui.on_cancel_model_download(move || {
            st.download_cancel.store(true, Ordering::Relaxed);
            post_toast("正在取消下载…");
        });
    }
    {
        let st = state.clone();
        ui.on_activate_grammar(move |model_id: SharedString| {
            let Some(spec) = find_model_by_id(model_id.as_str()) else {
                return;
            };
            let Some(lang) = spec.grammar_language else {
                return;
            };
            let st2 = st.clone();
            post_toast("正在写入万象语法配置并重新部署小狼毫…");
            thread::spawn(move || {
                let rime_dir = default_rime_user_dir();
                let deployer = st2.config.read().unwrap().weasel_deployer_path.clone();
                match apply_grammar_and_deploy(&rime_dir, &deployer, Some(lang)) {
                    Ok(()) => {
                        {
                            let mut cfg = st2.config.write().unwrap();
                            cfg.active_grammar_id = spec.id.to_string();
                            let _ = cfg.save_atomic(&st2.config_path);
                        }
                        st2.log(format!("已启用万象语法模型：{lang}"));
                        post_toast(format!("已启用 {} 并完成部署", spec.display_name));
                    }
                    Err(e) => post_toast(format!("启用语法模型失败：{e}")),
                }
                let st3 = st2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    ACTIVE_WINDOW.with(|slot| {
                        if let Some((u, _)) = slot.borrow().as_ref() {
                            refresh_model_cards(u, &st3);
                        }
                    });
                });
            });
        });
    }
    {
        let st = state.clone();
        ui.on_disable_grammar(move || {
            let st2 = st.clone();
            post_toast("正在停用万象语法并重新部署…");
            thread::spawn(move || {
                let rime_dir = default_rime_user_dir();
                let deployer = st2.config.read().unwrap().weasel_deployer_path.clone();
                match apply_grammar_and_deploy(&rime_dir, &deployer, None) {
                    Ok(()) => {
                        {
                            let mut cfg = st2.config.write().unwrap();
                            cfg.active_grammar_id.clear();
                            let _ = cfg.save_atomic(&st2.config_path);
                        }
                        st2.log("已停用万象语法模型");
                        post_toast("已停用万象语法并完成部署");
                    }
                    Err(e) => post_toast(format!("停用失败：{e}")),
                }
                let st3 = st2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    ACTIVE_WINDOW.with(|slot| {
                        if let Some((u, _)) = slot.borrow().as_ref() {
                            refresh_model_cards(u, &st3);
                        }
                    });
                });
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_select_offline_asr(move |model_id: SharedString| {
            {
                let mut cfg = st.config.write().unwrap();
                cfg.offline_asr_model_id = model_id.to_string();
                let _ = cfg.save_atomic(&st.config_path);
            }
            if let Some(u) = ui_weak.upgrade() {
                refresh_model_cards(&u, &st);
            }
            post_toast("已设为当前离线语音模型");
        });
    }
    {
        let st = state.clone();
        ui.on_delete_model(move |model_id: SharedString| {
            let Some(spec) = find_model_by_id(model_id.as_str()) else {
                return;
            };
            let st2 = st.clone();
            thread::spawn(move || {
                let rime_dir = default_rime_user_dir();
                let deployer = st2.config.read().unwrap().weasel_deployer_path.clone();
                let mroot = models_dir();
                match delete_model(spec, &rime_dir, &deployer, &mroot) {
                    Ok(()) => {
                        {
                            let mut cfg = st2.config.write().unwrap();
                            if cfg.active_grammar_id == spec.id {
                                cfg.active_grammar_id.clear();
                            }
                            if cfg.offline_asr_model_id == spec.id {
                                cfg.offline_asr_model_id.clear();
                            }
                            let _ = cfg.save_atomic(&st2.config_path);
                        }
                        st2.log(format!("已删除模型：{}", spec.display_name));
                        post_toast(format!("已删除：{}", spec.display_name));
                    }
                    Err(e) => post_toast(format!("删除失败：{e}")),
                }
                let st3 = st2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    ACTIVE_WINDOW.with(|slot| {
                        if let Some((u, _)) = slot.borrow().as_ref() {
                            refresh_model_cards(u, &st3);
                        }
                    });
                });
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_apply_asr_preset(move |preset_id: SharedString| {
            let Some(u) = ui_weak.upgrade() else { return };
            let presets = builtin_asr_presets();
            let Some(preset) = presets.iter().find(|p| p.id == preset_id.as_str()) else {
                return;
            };
            let cur_url = u.get_cfg_asr_primary().to_string();
            let cur_key = st.config.read().unwrap().asr_api_key.clone();
            let resolved_key = resolve_api_key_for_apply(preset, &cur_url, &cur_key);
            u.set_cfg_asr_primary(preset.primary_url.clone().into());
            u.set_cfg_asr_backup(preset.backup_url.clone().into());
            u.set_cfg_asr_model(preset.model.clone().into());
            u.set_cfg_asr_lang(preset.language.clone().into());
            u.set_cfg_asr_key("".into());
            if resolved_key.is_empty() {
                post_toast(format!("已套用 {}，请补充 API Key 并点击保存生效", preset.name));
            } else {
                post_toast(format!("已套用 {}，点击保存生效", preset.name));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_apply_llm_preset(move |preset_id: SharedString| {
            let Some(u) = ui_weak.upgrade() else { return };
            let presets = builtin_llm_presets();
            let Some(preset) = presets.iter().find(|p| p.id == preset_id.as_str()) else {
                return;
            };
            let cur_url = u.get_cfg_llm_primary().to_string();
            let cur_key = st.config.read().unwrap().llm_api_key.clone();
            let resolved_key = resolve_api_key_for_apply(preset, &cur_url, &cur_key);
            u.set_cfg_llm_primary(preset.primary_url.clone().into());
            u.set_cfg_llm_backup(preset.backup_url.clone().into());
            u.set_cfg_llm_model(preset.model.clone().into());
            u.set_cfg_llm_key("".into());
            if resolved_key.is_empty() {
                post_toast(format!("已套用 {}，请补充 API Key 并点击保存生效", preset.name));
            } else {
                post_toast(format!("已套用 {}，点击保存生效", preset.name));
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_save_model_config(move || {
            let Some(u) = ui_weak.upgrade() else { return };
            let (vh, ah, res) = {
                let mut cfg = st.config.write().unwrap();
                cfg.model_mirror_prefix = u.get_cfg_mirror_prefix().trim().to_string();
                cfg.voice_hotkey = u.get_cfg_voice_hotkey().trim().to_string();
                cfg.ai_hotkey = u.get_cfg_ai_hotkey().trim().to_string();
                cfg.asr_mode = u.get_cfg_asr_mode().trim().to_string();
                let old_asr_host = crate::ai_client::extract_host(&cfg.asr_primary_url);
                cfg.asr_primary_url = u.get_cfg_asr_primary().trim().to_string();
                let new_asr_host = crate::ai_client::extract_host(&cfg.asr_primary_url);
                cfg.asr_backup_url = u.get_cfg_asr_backup().trim().to_string();
                let ak = u.get_cfg_asr_key().trim().to_string();
                if !ak.is_empty() {
                    cfg.asr_api_key = ak;
                } else if !old_asr_host.is_empty() && old_asr_host != new_asr_host {
                    cfg.asr_api_key.clear();
                }
                cfg.asr_model = u.get_cfg_asr_model().trim().to_string();
                cfg.asr_language = u.get_cfg_asr_lang().trim().to_string();
                cfg.offline_asr_cli_path = u.get_cfg_offline_cli_path().trim().to_string();
                cfg.llm_post_process_enabled = u.get_cfg_llm_polish();
                let old_llm_host = crate::ai_client::extract_host(&cfg.llm_primary_url);
                cfg.llm_primary_url = u.get_cfg_llm_primary().trim().to_string();
                let new_llm_host = crate::ai_client::extract_host(&cfg.llm_primary_url);
                cfg.llm_backup_url = u.get_cfg_llm_backup().trim().to_string();
                let lk = u.get_cfg_llm_key().trim().to_string();
                if !lk.is_empty() {
                    cfg.llm_api_key = lk;
                } else if !old_llm_host.is_empty() && old_llm_host != new_llm_host {
                    cfg.llm_api_key.clear();
                }
                cfg.llm_model = u.get_cfg_llm_model().trim().to_string();
                cfg.resolve_defaults();
                let r = cfg.save_atomic(&st.config_path);
                (cfg.voice_hotkey.clone(), cfg.ai_hotkey.clone(), r)
            };
            match res {
                Ok(()) => {
                    u.set_cfg_asr_key("".into());
                    u.set_cfg_llm_key("".into());
                    platform::reload_hotkeys(&vh, &ah);
                    st.log("已保存模型与热键配置");
                    post_toast("模型与热键配置已保存");
                }
                Err(e) => post_toast(format!("保存失败：{e}")),
            }
        });
    }
    {
        let st = state.clone();
        ui.on_test_asr_endpoint(move || {
            let cfg = st.config.read().unwrap().clone();
            post_toast("正在测试 ASR 端点…");
            thread::spawn(move || match test_asr_endpoint(&cfg) {
                Ok(msg) => post_toast(msg),
                Err(e) => post_toast(format!("ASR 测试失败：{e}")),
            });
        });
    }
    {
        let st = state.clone();
        ui.on_test_llm_endpoint(move || {
            let cfg = st.config.read().unwrap().clone();
            post_toast("正在测试 LLM 端点…");
            thread::spawn(move || match test_llm_endpoint(&cfg) {
                Ok(msg) => post_toast(msg),
                Err(e) => post_toast(format!("LLM 测试失败：{e}")),
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_push_ai_profile_cloud(move || {
            let include_keys = ui_weak
                .upgrade()
                .map(|u| u.get_cfg_cloud_include_keys())
                .unwrap_or(false);
            let ep = st.webdav_endpoint();
            let cfg = st.config.read().unwrap().clone();
            post_toast("正在推送 AI 配置到云端…");
            thread::spawn(move || match push_ai_profile_to_cloud(&ep, &cfg, include_keys) {
                Ok(()) => post_toast(if include_keys {
                    "已推送 AI 配置到云端（含 API Key）"
                } else {
                    "已推送 AI 配置到云端（已自动剥离 API Key）"
                }),
                Err(e) => post_toast(format!("推送失败：{e}")),
            });
        });
    }
    {
        let st = state.clone();
        ui.on_pull_ai_profile_cloud(move || {
            let st2 = st.clone();
            post_toast("正在从云端拉取 AI 配置…");
            thread::spawn(move || {
                let ep = st2.webdav_endpoint();
                match pull_ai_profile_from_cloud(&ep) {
                    Ok(profile) => {
                        {
                            let mut cfg = st2.config.write().unwrap();
                            if !profile.online_presets.is_empty() {
                                cfg.online_presets_json =
                                    crate::ai_client::encode_custom_presets(&profile.online_presets);
                            }
                            if !profile.custom_ai_actions_json.trim().is_empty() {
                                cfg.custom_ai_actions_json = profile.custom_ai_actions_json;
                            }
                            if !profile.style_profile_work.trim().is_empty() {
                                cfg.style_profile_work = profile.style_profile_work;
                            }
                            if !profile.style_profile_casual.trim().is_empty() {
                                cfg.style_profile_casual = profile.style_profile_casual;
                            }
                            if !profile.llm_system_prompt.trim().is_empty() {
                                cfg.llm_system_prompt = profile.llm_system_prompt;
                            }
                            if !profile.model_mirror_prefix.trim().is_empty() {
                                cfg.model_mirror_prefix = profile.model_mirror_prefix;
                            }
                            let _ = cfg.save_atomic(&st2.config_path);
                        }
                        let st3 = st2.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            ACTIVE_WINDOW.with(|slot| {
                                if let Some((u, _)) = slot.borrow().as_ref() {
                                    load_config_to_ui(u, &st3);
                                }
                            });
                        });
                        post_toast("已从云端拉取并应用 AI 配置");
                    }
                    Err(e) => post_toast(format!("拉取失败：{e}")),
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_run_ai_action(move |action_id: SharedString| {
            let Some(u) = ui_weak.upgrade() else { return };
            if st.ai_busy.load(Ordering::Relaxed) {
                return;
            }
            let input = u.get_ai_input_text().to_string();
            if input.trim().is_empty() {
                post_toast("请先输入或划词带入要处理的文本");
                return;
            }
            let Some(action) = find_ai_action(action_id.as_str()) else {
                return;
            };
            let bucket = match u.get_ai_style_bucket().as_str() {
                "work" => StyleBucket::Work,
                "casual" => StyleBucket::Casual,
                _ => StyleBucket::Auto,
            };
            let cfg = st.config.read().unwrap().clone();
            let sys_prompt = build_effective_ai_system_prompt(
                action,
                bucket,
                &input,
                &cfg.style_profile_work,
                &cfg.style_profile_casual,
            );
            *st.ai_input_text.write().unwrap() = input.clone();
            *st.ai_output_text.write().unwrap() = String::new();
            *st.ai_status.write().unwrap() = format!("正在执行「{}」…", action.label);
            st.ai_cancel.store(false, Ordering::Relaxed);
            st.ai_busy.store(true, Ordering::Relaxed);
            u.set_ai_output_text("".into());
            u.set_ai_busy(true);

            let st2 = st.clone();
            thread::spawn(move || {
                let res = stream_chat_completion(
                    &cfg,
                    &sys_prompt,
                    &input,
                    &st2.ai_cancel,
                    |acc| {
                        *st2.ai_output_text.write().unwrap() = acc.to_string();
                        let chunk_copy = acc.to_string();
                        let _ = slint::invoke_from_event_loop(move || {
                            ACTIVE_WINDOW.with(|slot| {
                                if let Some((w, _)) = slot.borrow().as_ref() {
                                    w.set_ai_output_text(chunk_copy.into());
                                }
                            });
                        });
                    },
                );
                st2.ai_busy.store(false, Ordering::Relaxed);
                match res {
                    Ok(final_out) => {
                        *st2.ai_output_text.write().unwrap() = final_out.clone();
                        *st2.ai_status.write().unwrap() = if st2.ai_cancel.load(Ordering::Relaxed) {
                            "已停止生成（已保留部分输出）".to_string()
                        } else {
                            format!("已完成「{}」", action.label)
                        };
                        let _ = slint::invoke_from_event_loop(move || {
                            ACTIVE_WINDOW.with(|slot| {
                                if let Some((w, _)) = slot.borrow().as_ref() {
                                    w.set_ai_output_text(final_out.into());
                                    w.set_ai_busy(false);
                                }
                            });
                        });
                    }
                    Err(e) => {
                        *st2.ai_status.write().unwrap() = format!("失败：{e}");
                        post_toast(format!("AI 处理失败：{e}"));
                        let _ = slint::invoke_from_event_loop(move || {
                            ACTIVE_WINDOW.with(|slot| {
                                if let Some((w, _)) = slot.borrow().as_ref() {
                                    w.set_ai_busy(false);
                                }
                            });
                        });
                    }
                }
            });
        });
    }
    {
        let st = state.clone();
        ui.on_stop_ai_stream(move || {
            st.ai_cancel.store(true, Ordering::Relaxed);
            *st.ai_status.write().unwrap() = "已停止生成".to_string();
        });
    }
    {
        let ui_weak = ui.as_weak();
        ui.on_copy_ai_output(move || {
            let Some(u) = ui_weak.upgrade() else { return };
            let txt = u.get_ai_output_text().to_string();
            if txt.trim().is_empty() {
                post_toast("暂无可复制的输出");
                return;
            }
            if platform::write_clipboard_text(&txt) {
                post_toast("已复制到剪贴板");
            } else {
                post_toast("复制失败");
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_paste_ai_output(move || {
            let Some(u) = ui_weak.upgrade() else { return };
            let txt = u.get_ai_output_text().to_string();
            if txt.trim().is_empty() {
                post_toast("暂无可粘贴的输出");
                return;
            }
            let hwnd = st.last_foreground_hwnd.load(Ordering::Relaxed);
            let st2 = st.clone();
            thread::spawn(move || {
                if platform::paste_text_to_window(&st2, hwnd, &txt) {
                    post_toast("已粘贴回原窗口");
                } else {
                    post_toast("粘贴失败，结果已写入剪贴板");
                }
            });
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_clear_ai_pane(move || {
            *st.ai_input_text.write().unwrap() = String::new();
            *st.ai_output_text.write().unwrap() = String::new();
            *st.ai_status.write().unwrap() = "就绪".to_string();
            if let Some(u) = ui_weak.upgrade() {
                u.set_ai_input_text("".into());
                u.set_ai_output_text("".into());
            }
        });
    }
    {
        let ui_weak = ui.as_weak();
        let st = state.clone();
        ui.on_save_style_profiles(move || {
            let Some(u) = ui_weak.upgrade() else { return };
            let mut cfg = st.config.write().unwrap();
            cfg.style_profile_work = u.get_cfg_style_work().trim().to_string();
            cfg.style_profile_casual = u.get_cfg_style_casual().trim().to_string();
            let res = cfg.save_atomic(&st.config_path);
            drop(cfg);
            match res {
                Ok(()) => post_toast("个人风格画像已保存"),
                Err(e) => post_toast(format!("保存失败：{e}")),
            }
        });
    }

    // 1 秒周期刷新实时状态
    let timer = Timer::default();
    let ui_weak = ui.as_weak();
    let st_timer = state.clone();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        if let Some(u) = ui_weak.upgrade() {
            sync_snapshot_to_ui(&u, &st_timer);
        }
    });

    let _ = ui.show();
    ACTIVE_WINDOW.with(|slot| {
        *slot.borrow_mut() = Some((ui, timer));
    });
}
