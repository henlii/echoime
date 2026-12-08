/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::{data_dir, is_valid_device_id};
use crate::failover::EndpointFailover;
use crate::platform;
use crate::state::AppState;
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

pub fn request_open_window(state: Arc<AppState>, focus_transfer_tab: bool) {
    let _ = slint::invoke_from_event_loop(move || {
        open_or_focus_window(state, focus_transfer_tab);
    });
}

fn open_or_focus_window(state: Arc<AppState>, focus_transfer_tab: bool) {
    let already_open = ACTIVE_WINDOW.with(|slot| {
        if let Some((ui, _)) = slot.borrow().as_ref() {
            if focus_transfer_tab {
                ui.set_active_tab(2);
            }
            let _ = ui.show();
            sync_snapshot_to_ui(ui, &state);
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

    if focus_transfer_tab {
        ui.set_active_tab(2);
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
