/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 桌面设置中心与独立配置向导的 JSON IPC 指令桥（无本地 HTTP 端口）。
 */
use crate::ai_client::{
    build_effective_ai_system_prompt, fetch_provider_models, find_ai_action, mask_api_key,
    merged_model_providers, pull_ai_profile_from_cloud, push_ai_profile_to_cloud,
    stream_chat_completion, test_asr_endpoint, test_llm_endpoint, test_provider_endpoint,
    ModelProviderConfig, StyleBucket,
};
use crate::config::{data_dir, is_valid_device_id, models_dir};
use crate::failover::EndpointFailover;
use crate::models::{
    apply_grammar_and_deploy, asr_models, delete_model,
    download_model, find_model_by_id, is_model_installed,
};
use crate::platform;
use crate::state::{AppState, ModelDownloadProgress};
use crate::sync_clipboard::{now_ms, CachedAttachment, PullOutcome, SyncClipboardClient};
use crate::transfer::TransferEngine;
use crate::updater::{
    check_for_update, current_app_version, download_and_verify_installer, launch_windows_installer,
};
use crate::weasel_config::{
    default_rime_user_dir, detect_rime_status, load_weasel_config, save_weasel_config,
};
use crate::webdav::WebDavClient;
use crate::webview_window::{self, WindowKind};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

static LAST_SETTINGS_SNAPSHOT: OnceLock<Mutex<String>> = OnceLock::new();
static LAST_WIZARD_SNAPSHOT: OnceLock<Mutex<String>> = OnceLock::new();
static LAST_TRANSFER_SNAPSHOT: OnceLock<Mutex<String>> = OnceLock::new();
static DEPLOY_GEN: AtomicU64 = AtomicU64::new(0);

pub fn reset_snapshot_cache(kind: WindowKind) {
    let slot = match kind {
        WindowKind::Settings => LAST_SETTINGS_SNAPSHOT.get_or_init(|| Mutex::new(String::new())),
        WindowKind::Wizard => LAST_WIZARD_SNAPSHOT.get_or_init(|| Mutex::new(String::new())),
        WindowKind::Transfer => LAST_TRANSFER_SNAPSHOT.get_or_init(|| Mutex::new(String::new())),
    };
    if let Ok(mut g) = slot.lock() {
        g.clear();
    }
}

fn active_rime_user_dir(state: &AppState) -> PathBuf {
    if let Some(ref handle) = *state.builtin_ime.read().unwrap() {
        handle.user_dir().clone()
    } else {
        default_rime_user_dir()
    }
}

fn system_dark_now() -> bool {
    #[cfg(windows)]
    {
        crate::d2d_layered::win::is_system_dark_mode()
    }
    #[cfg(not(windows))]
    {
        false
    }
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

pub fn build_snapshot_json(state: &AppState, kind: WindowKind) -> Value {
    let snap = state.snapshot();
    let cfg = state.config.read().unwrap().clone();
    let builtin_ready = state.builtin_ime.read().unwrap().is_some();
    let tsf_registered = platform::is_tsf_ime_registered();
    let rime_dir = active_rime_user_dir(state);
    let wcfg = load_weasel_config(&rime_dir);
    let tok = echoime_core::theme_tokens::resolve_theme(&cfg.ime_theme_id, system_dark_now());

    let rime_env_summary = if builtin_ready {
        format!(
            "内置纯 Rust 引擎（WowType 0.7.18）· 配置目录：{}",
            rime_dir.display(),
        )
    } else {
        let env_st = detect_rime_status(&rime_dir);
        format!(
            "Rime 目录：{}（{}） · 雾凇词库：{}",
            env_st.rime_dir.display(),
            if env_st.rime_dir_exists { "存在" } else { "未找到" },
            if env_st.has_rime_ice { "已安装" } else { "未检测到" }
        )
    };

    let mroot = models_dir();
    let active_asr = cfg.offline_asr_model_id.clone();
    // WowType 已内置 3-gram + 神经语言模型，不再向前端暴露旧版 Rime 语法模型
    let grammar_models_json: Vec<Value> = Vec::new();
    let mut installed_asr_count: usize = 0;
    let offline_asr_json: Vec<Value> = asr_models()
        .into_iter()
        .map(|m| {
            let installed = is_model_installed(m, &rime_dir, &mroot);
            if installed {
                installed_asr_count += 1;
            }
            let active = installed && active_asr == m.id;
            json!({
                "id": m.id,
                "name": m.display_name,
                "badge": m.short_badge,
                "description": m.description,
                "sizeLabel": format!("约 {} MB", m.approx_size_mb),
                "installed": installed,
                "active": active,
            })
        })
        .collect();

    let model_dl = state.download_progress.read().unwrap().clone().map(|dp| {
        let ratio = if dp.total_bytes > 0 {
            (dp.downloaded_bytes as f64 / dp.total_bytes as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        json!({
            "label": dp.model_name,
            "stage": dp.stage,
            "downloadedBytes": dp.downloaded_bytes,
            "totalBytes": dp.total_bytes,
            "ratio": ratio,
        })
    });

    let update_dl = state
        .update_download_progress
        .read()
        .unwrap()
        .clone()
        .map(|dp| {
            let ratio = if dp.total_bytes > 0 {
                (dp.downloaded_bytes as f64 / dp.total_bytes as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            json!({
                "label": format!("v{}", dp.version),
                "stage": dp.stage,
                "downloadedBytes": dp.downloaded_bytes,
                "totalBytes": dp.total_bytes,
                "ratio": ratio,
            })
        });

    let now_for_nodes = now_ms();
    let self_id_for_filter = cfg.device_id.clone();
    let nodes: Vec<Value> = snap
        .nodes
        .iter()
        .filter(|n| !n.node_id.eq_ignore_ascii_case(&self_id_for_filter))
        .map(|n| {
            let online = n.last_seen_ms > 0
                && now_for_nodes.saturating_sub(n.last_seen_ms) <= PEER_ONLINE_WINDOW_MS;
            json!({
                "nodeId": n.node_id,
                "label": format!("{} ({})", n.display_name, n.node_id),
                "online": online,
                "lastSeenMs": n.last_seen_ms,
                "platform": n.platform,
            })
        })
        .collect();

    let incoming: Vec<Value> = snap
        .incoming
        .iter()
        .map(|f| {
            json!({
                "bucketLabel": if f.bucket == "inbox" { "发给本机" } else { "公共中转" },
                "name": f.name,
                "sizeText": fmt_size(f.size),
                "remotePath": f.remote_path,
            })
        })
        .collect();

    let start = snap.logs.len().saturating_sub(100);
    let logs_text = snap.logs[start..].join("\n");
    let mode_label = if cfg.asr_mode == "offline" { "离线" } else { "在线" };
    let available_update = state.available_update.read().unwrap().clone();
    let update_status = state.update_status.read().unwrap().clone();

    let configured_models_json: Vec<Value> = cfg
        .configured_models
        .iter()
        .map(|m| {
            json!({
                "id": m.id,
                "name": m.name,
                "kind": m.kind,
                "providerId": m.provider_id,
                "providerName": m.provider_name,
                "baseUrl": m.base_url,
                "backupUrl": m.backup_url,
                "hasApiKey": !m.api_key.trim().is_empty(),
                "apiKeyMask": mask_api_key(&m.api_key),
                "model": m.model,
                "language": m.language,
                "timeoutSec": m.timeout_sec,
            })
        })
        .collect();
    let provider_templates_json: Vec<Value> = crate::ai_client::builtin_model_providers()
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "baseUrl": p.base_url,
                "llmModels": p.llm_models,
                "asrModels": p.asr_models,
                "supportsAsr": p.supports_asr,
                "note": p.note,
            })
        })
        .collect();
    let providers_full = merged_model_providers(&cfg);
    let providers_json: Vec<Value> = providers_full
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "baseUrl": p.base_url,
                "backupUrl": p.backup_url,
                "hasApiKey": !p.api_key.trim().is_empty(),
                "apiKeyMask": mask_api_key(&p.api_key),
                "llmModels": p.llm_models,
                "asrModels": p.asr_models,
                "supportsLlm": p.supports_llm,
                "supportsAsr": p.supports_asr,
                "language": p.language,
                "timeoutSec": p.timeout_sec,
                "builtIn": p.built_in,
                "note": p.note,
            })
        })
        .collect();
    let active_llm_provider_name = providers_full
        .iter()
        .find(|p| p.id == cfg.active_llm_provider_id)
        .map(|p| p.name.clone())
        .unwrap_or_default();
    let active_asr_provider_name = providers_full
        .iter()
        .find(|p| p.id == cfg.active_asr_provider_id)
        .map(|p| p.name.clone())
        .unwrap_or_default();
    let active_llm_summary = if let Some(m) = cfg
        .configured_models
        .iter()
        .find(|m| m.id == cfg.selected_llm_model_id && m.kind == crate::ai_client::ModelKind::Llm)
    {
        m.name.clone()
    } else if cfg.llm_primary_url.trim().is_empty() {
        "未配置".to_string()
    } else if !active_llm_provider_name.is_empty() {
        format!(
            "{} · {}",
            active_llm_provider_name,
            if cfg.llm_model.trim().is_empty() {
                "默认模型"
            } else {
                cfg.llm_model.trim()
            }
        )
    } else {
        format!(
            "{} · {}",
            cfg.llm_primary_url.trim(),
            if cfg.llm_model.trim().is_empty() {
                "默认模型"
            } else {
                cfg.llm_model.trim()
            }
        )
    };
    let active_asr_summary = if cfg.asr_mode == "offline" {
        if cfg.offline_asr_model_id.trim().is_empty() {
            "离线端侧 · 未选择模型".to_string()
        } else {
            format!("离线端侧 · {}", cfg.offline_asr_model_id.trim())
        }
    } else if cfg.asr_primary_url.trim().is_empty() {
        "在线 API · 未配置".to_string()
    } else if !active_asr_provider_name.is_empty() {
        format!(
            "在线 · {} · {}",
            active_asr_provider_name,
            if cfg.asr_model.trim().is_empty() {
                "whisper-1"
            } else {
                cfg.asr_model.trim()
            }
        )
    } else {
        format!(
            "在线 · {} · {}",
            cfg.asr_primary_url.trim(),
            if cfg.asr_model.trim().is_empty() {
                "whisper-1"
            } else {
                cfg.asr_model.trim()
            }
        )
    };

    let cfg_json = json!({
        "serverPrimaryUrl": cfg.server_primary_url,
        "serverBackupUrl": cfg.server_backup_url,
        "serverUsername": cfg.server_username,
        "serverPassword": "",
        "useSeparateEndpoints": cfg.use_separate_endpoints,
        "scEnabled": cfg.sc_enabled,
        "scPrimaryUrl": cfg.sc_primary_url,
        "scBackupUrl": cfg.sc_backup_url,
        "scUsername": cfg.sc_username,
        "scPassword": "",
        "rimeEnabled": cfg.rime_enabled,
        "rimePrimaryUrl": cfg.rime_primary_url,
        "rimeBackupUrl": cfg.rime_backup_url,
        "rimeUsername": cfg.rime_username,
        "rimePassword": "",
        "deviceId": cfg.device_id,
        "displayName": cfg.display_name,
        "rimeSyncIntervalMin": cfg.rime_sync_interval_min,
        "downloadsDir": cfg.downloads_dir,
        "voiceHotkey": cfg.voice_hotkey,
        "aiHotkey": cfg.ai_hotkey,
        "clipboardHotkey": cfg.clipboard_hotkey,
        "asrMode": cfg.asr_mode,
        "asrPrimaryUrl": cfg.asr_primary_url,
        "asrBackupUrl": cfg.asr_backup_url,
        "asrApiKey": "",
        "asrModel": cfg.asr_model,
        "asrLanguage": cfg.asr_language,
        "offlineAsrModelId": cfg.offline_asr_model_id,
        "offlineAsrCliPath": cfg.offline_asr_cli_path,
        "llmPostProcessEnabled": cfg.llm_post_process_enabled,
        "llmPrimaryUrl": cfg.llm_primary_url,
        "llmBackupUrl": cfg.llm_backup_url,
        "llmApiKey": "",
        "llmModel": cfg.llm_model,
        "styleProfileWork": cfg.style_profile_work,
        "styleProfileCasual": cfg.style_profile_casual,
        "modelMirrorPrefix": cfg.model_mirror_prefix,
        "imeThemeId": cfg.ime_theme_id,
        "imeHorizontal": cfg.ime_horizontal,
        "imeFontSize": cfg.ime_font_size,
        "imeShowFloatingBar": cfg.ime_show_floating_bar,
        "imeShowModePill": cfg.ime_show_mode_pill,
        "onboardingCompleted": cfg.onboarding_completed,
        "imeEmojiEnabled": cfg.ime_emoji_enabled,
        "imeAutoSpaceCnEn": cfg.ime_auto_space_cn_en,
        "imeAutoConvertSymbol": cfg.ime_auto_convert_symbol,
        "imeAutoPairPunct": cfg.ime_auto_pair_punct,
        "imeRememberAppMode": cfg.ime_remember_app_mode,
        "offlinePrivacyMode": cfg.offline_privacy_mode,
        "autoUpdate": cfg.auto_update,
        "updateManifestUrl": cfg.update_manifest_url,
        "skippedUpdateVersion": cfg.skipped_update_version,
        "lastUpdateCheckMs": cfg.last_update_check_ms,
        "dictAutoUpdate": cfg.dict_auto_update,
        "dictManifestUrl": cfg.dict_manifest_url,
        "lastDictCheckMs": cfg.last_dict_check_ms,
        "explorerContextMenuEnabled": if cfg!(windows) {
            crate::platform::is_explorer_context_menu_enabled()
        } else {
            cfg.explorer_context_menu_enabled
        },
        "fontFace": wcfg.font_face,
        "cornerRadius": wcfg.corner_radius,
        "roundCorner": wcfg.round_corner,
        "borderWidth": wcfg.border_width,
        "pageSize": wcfg.page_size,
        "switchKey": wcfg.switch_key,
        "shiftMode": wcfg.shift_switch_mode,
        "pageCommaPeriod": wcfg.page_comma_period,
        "tradToggleHotkey": wcfg.trad_toggle_hotkey,
        "punctToggleHotkey": wcfg.punct_toggle_hotkey,
        "inputSchema": wcfg.input_schema,
        "fuzzyZhChSh": wcfg.fuzzy_zh_ch_sh,
        "fuzzyLN": wcfg.fuzzy_l_n,
        "fuzzyFH": wcfg.fuzzy_f_h,
        "fuzzyRL": wcfg.fuzzy_r_l,
        "fuzzyAnAng": wcfg.fuzzy_an_ang,
        "fuzzyEnEng": wcfg.fuzzy_en_eng,
        "fuzzyInIng": wcfg.fuzzy_in_ing,
        "fuzzyIanIang": wcfg.fuzzy_ian_iang,
        "fuzzyUanUang": wcfg.fuzzy_uan_uang,
        "enableCorrection": wcfg.enable_correction,
    });

    let (raw_sessions, transfer_unread_json, transfer_total_unread) =
        if let Ok(chat) = state.transfer_chat.lock() {
            let mut unread_map = serde_json::Map::new();
            let mut cloned_sessions = Vec::new();
            for (peer_id, list) in chat.all_sessions() {
                cloned_sessions.push((peer_id.clone(), list.clone()));
                unread_map.insert(peer_id.clone(), json!(chat.unread_count(peer_id)));
            }
            (cloned_sessions, Value::Object(unread_map), chat.total_unread())
        } else {
            (Vec::new(), json!({}), 0)
        };
    let transfer_sessions_json = {
        let mut sessions_map = serde_json::Map::new();
        for (peer_id, list) in raw_sessions {
            let items: Vec<Value> = list
                .iter()
                .map(|m| {
                    let preview = if m.kind == "image" && !m.local_path.is_empty() {
                        crate::transfer_chat::build_image_preview_data_url(std::path::Path::new(
                            &m.local_path,
                        ))
                        .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    json!({
                        "id": m.id,
                        "peerNodeId": m.peer_node_id,
                        "senderNodeId": m.sender_node_id,
                        "senderName": m.sender_name,
                        "direction": m.direction,
                        "kind": m.kind,
                        "text": m.text,
                        "fileName": m.file_name,
                        "fileSize": m.file_size,
                        "fileSizeText": fmt_size(m.file_size as i64),
                        "mimeType": m.mime_type,
                        "localPath": m.local_path,
                        "remotePath": m.remote_path,
                        "transport": m.transport,
                        "status": m.status,
                        "timestampMs": m.timestamp_ms,
                        "previewDataUrl": preview,
                    })
                })
                .collect();
            sessions_map.insert(peer_id, Value::Array(items));
        }
        Value::Object(sessions_map)
    };
    let ai_actions_json: Vec<Value> = crate::ai_client::BUILTIN_AI_ACTIONS
        .iter()
        .map(|a| json!({ "id": a.id, "label": a.label }))
        .collect();
    let peer_states_json = serde_json::to_value(state.peer_states.read().unwrap().clone())
        .unwrap_or_else(|_| json!({}));
    let direct_ready = state.direct_server.read().unwrap().is_some();

    json!({
        "appVersion": current_app_version(),
        "windowMode": match kind {
            WindowKind::Wizard => "wizard",
            WindowKind::Settings => "settings",
            WindowKind::Transfer => "transfer",
        },
        "transferSessions": transfer_sessions_json,
        "transferUnread": transfer_unread_json,
        "transferTotalUnread": transfer_total_unread,
        "peerStates": peer_states_json,
        "directReady": direct_ready,
        "darkMode": tok.is_dark,
        "builtinImeReady": builtin_ready,
        "tsfRegistered": tsf_registered,
        "isDefaultIme": platform::is_default_tsf_ime(),
        "selfInfo": format!("本机节点：{} ({})", snap.self_node.display_name, snap.self_node.node_id),
        "paused": snap.paused,
        "scHealthy": snap.sc_healthy,
        "webdavHealthy": snap.webdav_healthy,
        "sseConnected": snap.sse_connected,
        "scStatus": snap.sc_status,
        "rimeStatus": snap.rime_status,
        "scCacheText": match &snap.cached_attachment {
            Some(c) => format!("最新缓存：{}（{}）", c.file_name, fmt_size(c.size as i64)),
            None => "暂无附件缓存".to_string(),
        },
        "hasPendingLarge": snap.pending_large.is_some(),
        "pendingLargeText": snap.pending_large.as_ref().map(|p| format!("远端大文件：{}（{}）", p.data_name, fmt_size(p.size as i64))).unwrap_or_default(),
        "rimeEnvSummary": rime_env_summary,
        "voiceRecording": state.voice_recording.load(Ordering::Relaxed),
        "voiceStatus": state.voice_status.read().unwrap().clone(),
        "modelEnvSummary": format!("已安装 {installed_asr_count} 个离线语音模型 · 语音模式：{mode_label}"),
        "grammarModels": grammar_models_json,
        "offlineAsrModels": offline_asr_json,
        "modelDownload": model_dl,
        "aiInputText": state.ai_input_text.read().unwrap().clone(),
        "aiOutputText": state.ai_output_text.read().unwrap().clone(),
        "aiStatus": state.ai_status.read().unwrap().clone(),
        "aiBusy": state.ai_busy.load(Ordering::Relaxed),
        "aiActions": ai_actions_json,
        "nodes": nodes,
        "queuedFiles": snap.queued_send_files,
        "incomingFiles": incoming,
        "logsText": logs_text,
        "availableUpdate": available_update,
        "updateStatus": update_status,
        "updateDownload": update_dl,
        "dictPacks": crate::dict_packs::list_pack_views(
            &cfg,
            state.dict_downloading_id.read().unwrap().as_deref(),
        ),
        "dictSyncing": state.dict_syncing.load(Ordering::Relaxed),
        "dictStatus": state.dict_status.read().unwrap().clone(),
        "providers": providers_json,
        "customPhrases": cfg.custom_phrases,
        "configuredModels": configured_models_json,
        "providerTemplates": provider_templates_json,
        "selectedLlmModelId": cfg.selected_llm_model_id,
        "selectedAsrModelId": cfg.selected_asr_model_id,
        "selectedVoicePolishModelId": cfg.selected_voice_polish_model_id,
        "activeLlmProviderId": cfg.active_llm_provider_id,
        "activeAsrProviderId": cfg.active_asr_provider_id,
        "activeLlmSummary": active_llm_summary,
        "activeAsrSummary": active_asr_summary,
        "config": cfg_json
    })
}

pub fn push_toast(msg: impl Into<String>) {
    let ev = json!({ "type": "toast", "payload": msg.into() });
    webview_window::push_event_all(&ev.to_string());
}

pub fn push_snapshot(state: &AppState) {
    let (settings_open, wizard_open) = webview_window::open_window_kinds();
    let transfer_open = webview_window::is_transfer_open();
    if !settings_open && !wizard_open && !transfer_open {
        return;
    }
    if settings_open {
        let ev_str = json!({
            "type": "snapshot",
            "payload": build_snapshot_json(state, WindowKind::Settings)
        })
        .to_string();
        let slot = LAST_SETTINGS_SNAPSHOT.get_or_init(|| Mutex::new(String::new()));
        let changed = slot
            .lock()
            .map(|mut prev| {
                if *prev == ev_str {
                    false
                } else {
                    *prev = ev_str.clone();
                    true
                }
            })
            .unwrap_or(true);
        if changed {
            webview_window::push_event_to(WindowKind::Settings, &ev_str);
        }
    }
    if wizard_open {
        let ev_str = json!({
            "type": "snapshot",
            "payload": build_snapshot_json(state, WindowKind::Wizard)
        })
        .to_string();
        let slot = LAST_WIZARD_SNAPSHOT.get_or_init(|| Mutex::new(String::new()));
        let changed = slot
            .lock()
            .map(|mut prev| {
                if *prev == ev_str {
                    false
                } else {
                    *prev = ev_str.clone();
                    true
                }
            })
            .unwrap_or(true);
        if changed {
            webview_window::push_event_to(WindowKind::Wizard, &ev_str);
        }
    }
    if transfer_open {
        let ev_str = json!({
            "type": "snapshot",
            "payload": build_snapshot_json(state, WindowKind::Transfer)
        })
        .to_string();
        let slot = LAST_TRANSFER_SNAPSHOT.get_or_init(|| Mutex::new(String::new()));
        let changed = slot
            .lock()
            .map(|mut prev| {
                if *prev == ev_str {
                    false
                } else {
                    *prev = ev_str.clone();
                    true
                }
            })
            .unwrap_or(true);
        if changed {
            webview_window::push_event_to(WindowKind::Transfer, &ev_str);
        }
    }
}

fn str_field(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(|s| s.to_string())
}

fn bool_field(v: &Value, k: &str) -> Option<bool> {
    v.get(k).and_then(|x| x.as_bool())
}

fn u64_field(v: &Value, k: &str) -> Option<u64> {
    v.get(k).and_then(|x| x.as_u64())
}

pub fn handle_command(
    state: Arc<AppState>,
    kind: WindowKind,
    cmd: &str,
    payload: Value,
) -> Result<Value, String> {
    match cmd {
        "ui_ready" => {
            reset_snapshot_cache(kind);
            Ok(build_snapshot_json(&state, kind))
        }
        "get_snapshot" => Ok(build_snapshot_json(&state, kind)),
        "refresh_status" => {
            push_snapshot(&state);
            let tsf = platform::is_tsf_ime_registered();
            let ime = state.builtin_ime.read().unwrap().is_some();
            push_toast(format!(
                "检测完成：TSF {} · 内置引擎 {}",
                if tsf { "已注册" } else { "未注册" },
                if ime { "已就绪" } else { "初始化中" }
            ));
            Ok(json!({}))
        }
        "open_win_keyboard" => {
            platform::open_system_keyboard_settings();
            Ok(json!({}))
        }
        "set_default_ime" => {
            if !platform::is_tsf_ime_registered() {
                push_toast("系统输入法尚未注册，请重新运行安装包注册后再设默认");
                return Ok(json!({}));
            }
            match platform::activate_tsf_ime_profile() {
                Ok(_) => {
                    state.log("已将 EchoIME 设为 Windows 持久默认输入法");
                    push_snapshot(&state);
                    push_toast("已设为系统默认输入法，重启电脑后保持生效");
                    Ok(json!({}))
                }
                Err(e) => {
                    state.log(format!("设为默认输入法失败：{e}"));
                    Err(e)
                }
            }
        }
        "open_wizard" => {
            webview_window::request_open_wizard(state);
            Ok(json!({}))
        }
        "open_settings_tab" => {
            let tab = str_field(&payload, "tab").unwrap_or_else(|| "appearance".to_string());
            webview_window::request_open_settings(state, Some(tab), None);
            Ok(json!({}))
        }
        "complete_wizard" => {
            {
                let mut cfg = state.config.write().unwrap();
                cfg.onboarding_completed = true;
                cfg.save_atomic(&state.config_path)?;
            }
            webview_window::request_close_wizard();
            if bool_field(&payload, "openSettings").unwrap_or(false) {
                webview_window::request_open_settings(state.clone(), Some("appearance".into()), None);
            }
            push_snapshot(&state);
            Ok(json!({}))
        }
        "toggle_pause" => {
            let prev = state.paused.fetch_xor(true, Ordering::Relaxed);
            let msg = if prev { "已恢复自动同步" } else { "已暂停自动同步" };
            state.log(msg);
            push_toast(msg);
            push_snapshot(&state);
            Ok(json!({}))
        }
        "toggle_voice" => {
            crate::handle_voice_hotkey(state.clone());
            push_snapshot(&state);
            Ok(json!({}))
        }
        "sync_rime_now" => {
            let st = state.clone();
            push_toast("正在同步 Rime 词库…");
            thread::spawn(move || {
                crate::trigger_rime_sync(&st, true);
                let msg = st.rime_status.read().unwrap().clone();
                push_toast(msg);
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "pull_clipboard_now" => {
            let st = state.clone();
            push_toast("正在拉取远端剪贴板…");
            thread::spawn(move || {
                let _ = crate::poll_sc_once(&st, true);
                let msg = st.sc_status.read().unwrap().clone();
                push_toast(msg);
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "open_downloads" => {
            let dl = PathBuf::from(&state.config.read().unwrap().downloads_dir);
            platform::open_folder(&dl);
            Ok(json!({}))
        }
        "open_rime_dir" => {
            platform::open_folder(&active_rime_user_dir(&state));
            Ok(json!({}))
        }
        "open_data_dir" => {
            platform::open_folder(&data_dir());
            Ok(json!({}))
        }
        "save_appearance" => {
            let rime_dir = active_rime_user_dir(&state);
            let old_wcfg = load_weasel_config(&rime_dir);
            let mut wcfg = old_wcfg.clone();
            if let Some(v) = str_field(&payload, "fontFace") {
                if !v.trim().is_empty() {
                    wcfg.font_face = v.trim().to_string();
                }
            }
            if let Some(v) = u64_field(&payload, "pageSize") {
                wcfg.page_size = (v as i32).clamp(3, 9);
            }
            if let Some(v) = str_field(&payload, "switchKey") {
                wcfg.switch_key = v;
            }
            if let Some(v) = str_field(&payload, "shiftMode") {
                wcfg.shift_switch_mode = v;
            }
            if let Some(v) = bool_field(&payload, "pageCommaPeriod") {
                wcfg.page_comma_period = v;
            }
            if let Some(v) = str_field(&payload, "tradToggleHotkey") {
                wcfg.trad_toggle_hotkey = v;
            }
            if let Some(v) = str_field(&payload, "punctToggleHotkey") {
                wcfg.punct_toggle_hotkey = v;
            }
            let (theme_id, horizontal, emoji_enabled, auto_convert_symbol, auto_pair_punct) = {
                let mut cfg = state.config.write().unwrap();
                if let Some(v) = str_field(&payload, "imeThemeId") {
                    cfg.ime_theme_id = v;
                }
                if let Some(v) = bool_field(&payload, "imeHorizontal") {
                    cfg.ime_horizontal = v;
                    wcfg.horizontal = v;
                }
                if let Some(v) = u64_field(&payload, "imeFontSize") {
                    cfg.ime_font_size = (v as u32).clamp(13, 24);
                    wcfg.font_point = cfg.ime_font_size as i32;
                }
                if let Some(v) = bool_field(&payload, "imeShowFloatingBar") {
                    cfg.ime_show_floating_bar = v;
                }
                if let Some(v) = bool_field(&payload, "imeShowModePill") {
                    cfg.ime_show_mode_pill = v;
                }
                cfg.save_atomic(&state.config_path)?;
                (
                    cfg.ime_theme_id.clone(),
                    cfg.ime_horizontal,
                    cfg.ime_emoji_enabled,
                    cfg.ime_auto_convert_symbol,
                    cfg.ime_auto_pair_punct,
                )
            };
            let wcfg_changed = wcfg.font_face != old_wcfg.font_face
                || wcfg.horizontal != old_wcfg.horizontal
                || wcfg.font_point != old_wcfg.font_point
                || wcfg.page_size != old_wcfg.page_size
                || wcfg.switch_key != old_wcfg.switch_key
                || wcfg.shift_switch_mode != old_wcfg.shift_switch_mode
                || wcfg.page_comma_period != old_wcfg.page_comma_period
                || wcfg.trad_toggle_hotkey != old_wcfg.trad_toggle_hotkey
                || wcfg.punct_toggle_hotkey != old_wcfg.punct_toggle_hotkey;
            let need_rime_deploy = wcfg.page_size != old_wcfg.page_size
                || wcfg.switch_key != old_wcfg.switch_key
                || wcfg.shift_switch_mode != old_wcfg.shift_switch_mode
                || wcfg.page_comma_period != old_wcfg.page_comma_period
                || wcfg.trad_toggle_hotkey != old_wcfg.trad_toggle_hotkey
                || wcfg.punct_toggle_hotkey != old_wcfg.punct_toggle_hotkey;
            if wcfg_changed {
                save_weasel_config(&rime_dir, &wcfg)?;
            }
            if let Some(ref handle) = *state.builtin_ime.read().unwrap() {
                handle.apply_weasel_settings(
                    &wcfg,
                    horizontal,
                    emoji_enabled,
                    auto_convert_symbol,
                    auto_pair_punct,
                );
            }
            let _ = need_rime_deploy;
            crate::candidate_window::update_preferences(crate::ime_server::prefs_from_state(&state));
            crate::overlay_popups::update_theme_id(theme_id);
            push_toast("外观设置已保存并立即生效");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "save_input_settings" => {
            let rime_dir = active_rime_user_dir(&state);
            let old_wcfg = load_weasel_config(&rime_dir);
            let mut wcfg = old_wcfg.clone();
            if let Some(v) = str_field(&payload, "inputSchema") {
                wcfg.input_schema = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyZhChSh") {
                wcfg.fuzzy_zh_ch_sh = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyLN") {
                wcfg.fuzzy_l_n = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyFH") {
                wcfg.fuzzy_f_h = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyRL") {
                wcfg.fuzzy_r_l = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyAnAng") {
                wcfg.fuzzy_an_ang = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyEnEng") {
                wcfg.fuzzy_en_eng = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyInIng") {
                wcfg.fuzzy_in_ing = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyIanIang") {
                wcfg.fuzzy_ian_iang = v;
            }
            if let Some(v) = bool_field(&payload, "fuzzyUanUang") {
                wcfg.fuzzy_uan_uang = v;
            }
            if let Some(v) = bool_field(&payload, "enableCorrection") {
                wcfg.enable_correction = v;
            }
            let (
                emoji_on,
                auto_space,
                auto_convert_symbol,
                auto_pair_punct,
                remember_app,
                prev_offline,
                offline_on,
                horizontal,
            ) = {
                let mut cfg = state.config.write().unwrap();
                let prev_offline = cfg.offline_privacy_mode;
                if let Some(v) = bool_field(&payload, "imeEmojiEnabled") {
                    cfg.ime_emoji_enabled = v;
                }
                if let Some(v) = bool_field(&payload, "imeAutoSpaceCnEn") {
                    cfg.ime_auto_space_cn_en = v;
                }
                if let Some(v) = bool_field(&payload, "imeAutoConvertSymbol") {
                    cfg.ime_auto_convert_symbol = v;
                }
                if let Some(v) = bool_field(&payload, "imeAutoPairPunct") {
                    cfg.ime_auto_pair_punct = v;
                }
                if let Some(v) = bool_field(&payload, "imeRememberAppMode") {
                    cfg.ime_remember_app_mode = v;
                }
                if let Some(v) = bool_field(&payload, "offlinePrivacyMode") {
                    cfg.offline_privacy_mode = v;
                }
                cfg.save_atomic(&state.config_path)?;
                (
                    cfg.ime_emoji_enabled,
                    cfg.ime_auto_space_cn_en,
                    cfg.ime_auto_convert_symbol,
                    cfg.ime_auto_pair_punct,
                    cfg.ime_remember_app_mode,
                    prev_offline,
                    cfg.offline_privacy_mode,
                    cfg.ime_horizontal,
                )
            };
            if offline_on {
                state.paused.store(true, Ordering::Relaxed);
            } else if prev_offline {
                state.paused.store(false, Ordering::Relaxed);
                state.transfer_hub_reconnect.store(true, Ordering::Relaxed);
            }
            let need_save_wcfg = wcfg.input_schema != old_wcfg.input_schema
                || wcfg.fuzzy_zh_ch_sh != old_wcfg.fuzzy_zh_ch_sh
                || wcfg.fuzzy_l_n != old_wcfg.fuzzy_l_n
                || wcfg.fuzzy_f_h != old_wcfg.fuzzy_f_h
                || wcfg.fuzzy_r_l != old_wcfg.fuzzy_r_l
                || wcfg.fuzzy_an_ang != old_wcfg.fuzzy_an_ang
                || wcfg.fuzzy_en_eng != old_wcfg.fuzzy_en_eng
                || wcfg.fuzzy_in_ing != old_wcfg.fuzzy_in_ing
                || wcfg.fuzzy_ian_iang != old_wcfg.fuzzy_ian_iang
                || wcfg.fuzzy_uan_uang != old_wcfg.fuzzy_uan_uang
                || wcfg.enable_correction != old_wcfg.enable_correction;
            if need_save_wcfg {
                save_weasel_config(&rime_dir, &wcfg)?;
            }
            if let Some(ref handle) = *state.builtin_ime.read().unwrap() {
                handle.apply_input_behavior(emoji_on, auto_space, remember_app);
                handle.apply_weasel_settings(
                    &wcfg,
                    horizontal,
                    emoji_on,
                    auto_convert_symbol,
                    auto_pair_punct,
                );
            }
            push_toast("输入设置已保存并立即生效");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "save_custom_phrases" => {
            let raw_phrases = payload
                .get("phrases")
                .cloned()
                .unwrap_or_else(|| json!([]));
            let phrases: Vec<crate::custom_phrases::CustomPhrase> =
                serde_json::from_value(raw_phrases)
                    .map_err(|e| format!("解析常用语失败：{e}"))?;
            let rime_dir = active_rime_user_dir(&state);
            {
                let mut cfg = state.config.write().unwrap();
                cfg.custom_phrases = phrases.clone();
                cfg.save_atomic(&state.config_path)?;
            }
            crate::custom_phrases::sync_custom_phrases_to_rime(&rime_dir, &phrases)?;
            if let Some(ref handle) = *state.builtin_ime.read().unwrap() {
                handle.apply_custom_phrases(&phrases);
            }
            push_toast("常用语已保存并立即生效");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "save_model_config" => {
            let (vh, ah, ch) = {
                let mut cfg = state.config.write().unwrap();
                if let Some(v) = str_field(&payload, "voiceHotkey") {
                    cfg.voice_hotkey = v;
                }
                if let Some(v) = str_field(&payload, "aiHotkey") {
                    cfg.ai_hotkey = v;
                }
                if let Some(v) = str_field(&payload, "clipboardHotkey") {
                    cfg.clipboard_hotkey = v;
                }
                if let Some(v) = str_field(&payload, "asrMode") {
                    cfg.asr_mode = v;
                }
                let mut asr_touched = false;
                if let Some(v) = str_field(&payload, "asrPrimaryUrl") {
                    cfg.asr_primary_url = v.trim().to_string();
                    asr_touched = true;
                }
                if let Some(v) = str_field(&payload, "asrBackupUrl") {
                    cfg.asr_backup_url = v.trim().to_string();
                    asr_touched = true;
                }
                if let Some(v) = str_field(&payload, "asrApiKey") {
                    if !v.trim().is_empty() {
                        cfg.asr_api_key = v.trim().to_string();
                        asr_touched = true;
                    }
                }
                if let Some(v) = str_field(&payload, "asrModel") {
                    cfg.asr_model = v.trim().to_string();
                    asr_touched = true;
                }
                if let Some(v) = str_field(&payload, "asrLanguage") {
                    cfg.asr_language = v;
                    asr_touched = true;
                }
                if let Some(v) = str_field(&payload, "offlineAsrModelId") {
                    cfg.offline_asr_model_id = v.trim().to_string();
                }
                if let Some(v) = bool_field(&payload, "llmPostProcessEnabled") {
                    cfg.llm_post_process_enabled = v;
                }
                let mut llm_touched = false;
                if let Some(v) = str_field(&payload, "llmPrimaryUrl") {
                    cfg.llm_primary_url = v.trim().to_string();
                    llm_touched = true;
                }
                if let Some(v) = str_field(&payload, "llmBackupUrl") {
                    cfg.llm_backup_url = v.trim().to_string();
                    llm_touched = true;
                }
                if let Some(v) = str_field(&payload, "llmApiKey") {
                    if !v.trim().is_empty() {
                        cfg.llm_api_key = v.trim().to_string();
                        llm_touched = true;
                    }
                }
                if let Some(v) = str_field(&payload, "llmModel") {
                    cfg.llm_model = v.trim().to_string();
                    llm_touched = true;
                }
                if let Some(v) = str_field(&payload, "modelMirrorPrefix") {
                    cfg.model_mirror_prefix = v.trim().to_string();
                }
                // 将扁平字段同步写回当前选中的 configured_models 条目，避免 resolve_defaults() 立即回滚
                if asr_touched && !cfg.selected_asr_model_id.trim().is_empty() {
                    let sel = cfg.selected_asr_model_id.clone();
                    let base_url = cfg.asr_primary_url.clone();
                    let backup_url = cfg.asr_backup_url.clone();
                    let api_key = cfg.asr_api_key.clone();
                    let model = cfg.asr_model.clone();
                    let language = cfg.asr_language.clone();
                    if let Some(m) = cfg
                        .configured_models
                        .iter_mut()
                        .find(|m| m.id == sel && m.kind == crate::ai_client::ModelKind::Asr)
                    {
                        m.base_url = base_url;
                        m.backup_url = backup_url;
                        m.api_key = api_key;
                        m.model = model;
                        m.language = language;
                    }
                }
                if llm_touched && !cfg.selected_llm_model_id.trim().is_empty() {
                    let sel = cfg.selected_llm_model_id.clone();
                    let base_url = cfg.llm_primary_url.clone();
                    let backup_url = cfg.llm_backup_url.clone();
                    let api_key = cfg.llm_api_key.clone();
                    let model = cfg.llm_model.clone();
                    if let Some(m) = cfg
                        .configured_models
                        .iter_mut()
                        .find(|m| m.id == sel && m.kind == crate::ai_client::ModelKind::Llm)
                    {
                        m.base_url = base_url;
                        m.backup_url = backup_url;
                        m.api_key = api_key;
                        m.model = model;
                    }
                }
                cfg.resolve_defaults();
                cfg.save_atomic(&state.config_path)?;
                (
                    cfg.voice_hotkey.clone(),
                    cfg.ai_hotkey.clone(),
                    cfg.clipboard_hotkey.clone(),
                )
            };
            platform::reload_hotkeys(&vh, &ah, &ch);
            push_toast("语音与模型配置已保存");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "save_provider" => {
            let mut id = str_field(&payload, "id").unwrap_or_default().trim().to_string();
            let name = str_field(&payload, "name").unwrap_or_default().trim().to_string();
            let base_url = str_field(&payload, "baseUrl").unwrap_or_default().trim().to_string();
            let backup_url = str_field(&payload, "backupUrl").unwrap_or_default().trim().to_string();
            let api_key_in = str_field(&payload, "apiKey").unwrap_or_default().trim().to_string();
            let clear_api_key = bool_field(&payload, "clearApiKey").unwrap_or(false);
            let supports_asr = bool_field(&payload, "supportsAsr").unwrap_or(false);
            let language = str_field(&payload, "language")
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let timeout_sec = u64_field(&payload, "timeoutSec").unwrap_or(20).clamp(5, 120);
            let llm_models: Vec<String> = payload
                .get("llmModels")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let asr_models: Vec<String> = payload
                .get("asrModels")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            if base_url.is_empty() {
                return Err("请填写服务商接口地址（Base URL）".to_string());
            }
            if id.is_empty() {
                id = format!("custom_{}", now_ms());
            }
            {
                let mut cfg = state.config.write().unwrap();
                let merged = merged_model_providers(&cfg);
                let prev = merged.iter().find(|p| p.id == id);
                let final_key = if clear_api_key {
                    String::new()
                } else if !api_key_in.is_empty() {
                    api_key_in
                } else {
                    prev.map(|p| p.api_key.clone()).unwrap_or_default()
                };
                let final_name = if !name.is_empty() {
                    name
                } else {
                    prev.map(|p| p.name.clone()).unwrap_or_else(|| id.clone())
                };
                let is_builtin = prev.map(|p| p.built_in).unwrap_or(false);
                let note = prev.map(|p| p.note.clone()).unwrap_or_default();
                let updated = ModelProviderConfig {
                    id: id.clone(),
                    name: final_name,
                    base_url: base_url.clone(),
                    backup_url: backup_url.clone(),
                    api_key: final_key.clone(),
                    llm_models,
                    asr_models,
                    supports_llm: true,
                    supports_asr,
                    language: language.clone(),
                    timeout_sec,
                    built_in: is_builtin,
                    note,
                };
                if let Some(slot) = cfg.model_providers.iter_mut().find(|p| p.id == id) {
                    *slot = updated;
                } else {
                    cfg.model_providers.push(updated);
                }
                if cfg.active_llm_provider_id == id {
                    cfg.llm_primary_url = base_url.clone();
                    cfg.llm_backup_url = backup_url.clone();
                    cfg.llm_api_key = final_key.clone();
                    cfg.llm_timeout_sec = timeout_sec;
                }
                if cfg.active_asr_provider_id == id {
                    cfg.asr_primary_url = base_url;
                    cfg.asr_backup_url = backup_url;
                    cfg.asr_api_key = final_key;
                    cfg.asr_language = language;
                    cfg.asr_timeout_sec = timeout_sec;
                }
                cfg.save_atomic(&state.config_path)?;
            }
            push_toast("服务商配置已保存");
            push_snapshot(&state);
            Ok(json!({ "id": id }))
        }
        "delete_provider" => {
            let id = str_field(&payload, "id").unwrap_or_default().trim().to_string();
            if id.is_empty() {
                return Err("缺少服务商 ID".to_string());
            }
            let is_builtin = crate::ai_client::builtin_model_providers()
                .iter()
                .any(|p| p.id == id);
            {
                let mut cfg = state.config.write().unwrap();
                cfg.model_providers.retain(|p| p.id != id);
                if !is_builtin {
                    if cfg.active_llm_provider_id == id {
                        cfg.active_llm_provider_id.clear();
                    }
                    if cfg.active_asr_provider_id == id {
                        cfg.active_asr_provider_id.clear();
                    }
                }
                cfg.save_atomic(&state.config_path)?;
            }
            push_toast(if is_builtin {
                "已恢复默认服务商模板"
            } else {
                "已删除自定义服务商"
            });
            push_snapshot(&state);
            Ok(json!({}))
        }
        "set_active_provider" => {
            let role = str_field(&payload, "role").unwrap_or_else(|| "llm".to_string());
            let id = str_field(&payload, "providerId").unwrap_or_default().trim().to_string();
            let model = str_field(&payload, "model").unwrap_or_default().trim().to_string();
            let lang_in = str_field(&payload, "language").unwrap_or_default().trim().to_string();
            let base_override = str_field(&payload, "baseUrl").unwrap_or_default().trim().to_string();
            let backup_override = str_field(&payload, "backupUrl").unwrap_or_default().trim().to_string();
            let key_override = str_field(&payload, "apiKey").unwrap_or_default().trim().to_string();
            let clear_key = bool_field(&payload, "clearApiKey").unwrap_or(false);
            if id.is_empty() {
                return Err("请先选择一个服务商".to_string());
            }
            let label = {
                let mut cfg = state.config.write().unwrap();
                let merged = merged_model_providers(&cfg);
                let mut prov = merged
                    .into_iter()
                    .find(|p| p.id == id)
                    .ok_or_else(|| "未找到对应服务商".to_string())?;
                if !base_override.is_empty() {
                    prov.base_url = base_override;
                }
                if payload.get("backupUrl").is_some() {
                    prov.backup_url = backup_override;
                }
                if clear_key {
                    prov.api_key.clear();
                } else if !key_override.is_empty() {
                    prov.api_key = key_override;
                }
                if !lang_in.is_empty() {
                    prov.language = lang_in;
                }
                if role == "asr" {
                    prov.supports_asr = true;
                    if !model.is_empty() && !prov.asr_models.iter().any(|m| m == &model) {
                        prov.asr_models.insert(0, model.clone());
                    }
                    let chosen_model = if !model.is_empty() {
                        model
                    } else {
                        prov.asr_models
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "whisper-1".to_string())
                    };
                    cfg.asr_mode = "online".to_string();
                    cfg.asr_primary_url = prov.base_url.clone();
                    cfg.asr_backup_url = prov.backup_url.clone();
                    cfg.asr_api_key = prov.api_key.clone();
                    cfg.asr_model = chosen_model.clone();
                    cfg.asr_language = prov.language.clone();
                    cfg.asr_timeout_sec = prov.timeout_sec;
                    cfg.active_asr_provider_id = prov.id.clone();
                    if let Some(slot) = cfg.model_providers.iter_mut().find(|p| p.id == prov.id) {
                        *slot = prov.clone();
                    } else {
                        cfg.model_providers.push(prov.clone());
                    }
                    cfg.save_atomic(&state.config_path)?;
                    format!("已设为默认在线语音：{} · {}", prov.name, chosen_model)
                } else {
                    if !model.is_empty() && !prov.llm_models.iter().any(|m| m == &model) {
                        prov.llm_models.insert(0, model.clone());
                    }
                    let chosen_model = if !model.is_empty() {
                        model
                    } else {
                        prov.llm_models.first().cloned().unwrap_or_default()
                    };
                    cfg.llm_primary_url = prov.base_url.clone();
                    cfg.llm_backup_url = prov.backup_url.clone();
                    cfg.llm_api_key = prov.api_key.clone();
                    cfg.llm_model = chosen_model.clone();
                    cfg.llm_timeout_sec = prov.timeout_sec;
                    cfg.active_llm_provider_id = prov.id.clone();
                    if let Some(slot) = cfg.model_providers.iter_mut().find(|p| p.id == prov.id) {
                        *slot = prov.clone();
                    } else {
                        cfg.model_providers.push(prov.clone());
                    }
                    cfg.save_atomic(&state.config_path)?;
                    format!("已设为默认大模型：{} · {}", prov.name, chosen_model)
                }
            };
            push_toast(label);
            push_snapshot(&state);
            Ok(json!({}))
        }
        "test_provider" => {
            let role = str_field(&payload, "role").unwrap_or_else(|| "llm".to_string());
            let id = str_field(&payload, "providerId").unwrap_or_default().trim().to_string();
            let base_override = str_field(&payload, "baseUrl").unwrap_or_default().trim().to_string();
            let backup_override = str_field(&payload, "backupUrl").unwrap_or_default().trim().to_string();
            let key_override = str_field(&payload, "apiKey").unwrap_or_default().trim().to_string();
            let cfg = state.config.read().unwrap().clone();
            let merged = merged_model_providers(&cfg);
            let prov = merged.into_iter().find(|p| p.id == id);
            let base_url = if !base_override.is_empty() {
                base_override
            } else {
                prov.as_ref().map(|p| p.base_url.clone()).unwrap_or_default()
            };
            let backup_url = if !backup_override.is_empty() {
                backup_override
            } else {
                prov.as_ref().map(|p| p.backup_url.clone()).unwrap_or_default()
            };
            let api_key = if !key_override.is_empty() {
                key_override
            } else {
                prov.as_ref().map(|p| p.api_key.clone()).unwrap_or_default()
            };
            let timeout_sec = prov.as_ref().map(|p| p.timeout_sec).unwrap_or(20);
            let is_asr = role == "asr";
            push_toast(if is_asr {
                "正在测试语音接口连通性…"
            } else {
                "正在测试大模型接口连通性…"
            });
            thread::spawn(move || {
                match test_provider_endpoint(&base_url, &backup_url, &api_key, timeout_sec, is_asr) {
                    Ok(m) => push_toast(m),
                    Err(e) => push_toast(format!("连通测试失败：{e}")),
                }
            });
            Ok(json!({}))
        }
        "save_configured_model" => {
            let raw_id = str_field(&payload, "id").unwrap_or_default().trim().to_string();
            let kind_str = str_field(&payload, "kind").unwrap_or_else(|| "llm".into());
            let kind = if kind_str.eq_ignore_ascii_case("asr") {
                crate::ai_client::ModelKind::Asr
            } else {
                crate::ai_client::ModelKind::Llm
            };
            let provider_id = str_field(&payload, "providerId").unwrap_or_default().trim().to_string();
            let provider_name = str_field(&payload, "providerName").unwrap_or_default().trim().to_string();
            let base_url = str_field(&payload, "baseUrl").unwrap_or_default().trim().to_string();
            let backup_url = str_field(&payload, "backupUrl").unwrap_or_default().trim().to_string();
            let api_key_input = str_field(&payload, "apiKey").unwrap_or_default().trim().to_string();
            let clear_key = bool_field(&payload, "clearApiKey").unwrap_or(false);
            let copy_key_from_id = str_field(&payload, "copyKeyFromId").unwrap_or_default().trim().to_string();
            let model = str_field(&payload, "model").unwrap_or_default().trim().to_string();
            let language = str_field(&payload, "language")
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let timeout_sec = u64_field(&payload, "timeoutSec").unwrap_or(20).clamp(5, 120);
            if base_url.is_empty() {
                return Err("请填写 API 接口地址".to_string());
            }
            if model.is_empty() {
                return Err("请填写或选择模型 ID".to_string());
            }
            let raw_name = str_field(&payload, "name").unwrap_or_default().trim().to_string();
            let display_name = if !raw_name.is_empty() {
                raw_name
            } else if !provider_name.is_empty() {
                format!("{provider_name} · {model}")
            } else {
                model.clone()
            };
            let saved_id = {
                let mut cfg = state.config.write().unwrap();
                let id = if raw_id.is_empty() {
                    format!("mdl_{}", now_ms())
                } else {
                    raw_id
                };
                let existing_key = cfg
                    .configured_models
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.api_key.clone())
                    .unwrap_or_default();
                let copied_key = if !copy_key_from_id.is_empty() {
                    cfg.configured_models
                        .iter()
                        .find(|m| m.id == copy_key_from_id)
                        .map(|m| m.api_key.clone())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let final_key = if clear_key {
                    String::new()
                } else if !api_key_input.is_empty() {
                    api_key_input
                } else if !copied_key.is_empty() {
                    copied_key
                } else {
                    existing_key
                };
                let item = crate::ai_client::ConfiguredModel {
                    id: id.clone(),
                    name: display_name,
                    kind,
                    provider_id,
                    provider_name,
                    base_url,
                    backup_url,
                    api_key: final_key,
                    model,
                    language,
                    timeout_sec,
                };
                if let Some(pos) = cfg.configured_models.iter().position(|m| m.id == id) {
                    cfg.configured_models[pos] = item;
                } else {
                    cfg.configured_models.push(item);
                }
                crate::ai_client::sync_flat_fields_from_selection(&mut cfg);
                cfg.save_atomic(&state.config_path)?;
                id
            };
            push_toast("模型配置已保存");
            push_snapshot(&state);
            Ok(json!({ "id": saved_id }))
        }
        "delete_configured_model" => {
            let id = str_field(&payload, "id").unwrap_or_default().trim().to_string();
            if id.is_empty() {
                return Err("缺少模型 ID".to_string());
            }
            {
                let mut cfg = state.config.write().unwrap();
                cfg.configured_models.retain(|m| m.id != id);
                if cfg.selected_llm_model_id == id {
                    cfg.selected_llm_model_id.clear();
                    cfg.llm_primary_url.clear();
                    cfg.llm_backup_url.clear();
                    cfg.llm_api_key.clear();
                    cfg.llm_model.clear();
                }
                if cfg.selected_asr_model_id == id {
                    cfg.selected_asr_model_id.clear();
                    cfg.asr_primary_url.clear();
                    cfg.asr_backup_url.clear();
                    cfg.asr_api_key.clear();
                    cfg.asr_model.clear();
                }
                if cfg.selected_voice_polish_model_id == id {
                    cfg.selected_voice_polish_model_id.clear();
                }
                cfg.save_atomic(&state.config_path)?;
            }
            push_toast("已删除模型配置");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "select_usage_model" => {
            let usage = str_field(&payload, "usage").unwrap_or_default();
            let model_id = str_field(&payload, "modelId").unwrap_or_default().trim().to_string();
            {
                let mut cfg = state.config.write().unwrap();
                match usage.as_str() {
                    "llm" => {
                        cfg.selected_llm_model_id = model_id;
                        if cfg.selected_llm_model_id.is_empty() {
                            cfg.llm_primary_url.clear();
                            cfg.llm_backup_url.clear();
                            cfg.llm_api_key.clear();
                            cfg.llm_model.clear();
                        }
                    }
                    "asr" => {
                        cfg.selected_asr_model_id = model_id;
                        if cfg.selected_asr_model_id.is_empty() {
                            cfg.asr_primary_url.clear();
                            cfg.asr_backup_url.clear();
                            cfg.asr_api_key.clear();
                            cfg.asr_model.clear();
                        } else {
                            cfg.asr_mode = "online".to_string();
                        }
                    }
                    "voice_polish" => {
                        cfg.selected_voice_polish_model_id = model_id;
                    }
                    _ => return Err("未知的模型使用场景".to_string()),
                }
                crate::ai_client::sync_flat_fields_from_selection(&mut cfg);
                cfg.save_atomic(&state.config_path)?;
            }
            push_toast("已更新使用模型");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "test_configured_model" => {
            let id = str_field(&payload, "id").unwrap_or_default().trim().to_string();
            let copy_key_from_id = str_field(&payload, "copyKeyFromId").unwrap_or_default().trim().to_string();
            let kind_str = str_field(&payload, "kind").unwrap_or_else(|| "llm".into());
            let kind = if kind_str.eq_ignore_ascii_case("asr") {
                crate::ai_client::ModelKind::Asr
            } else {
                crate::ai_client::ModelKind::Llm
            };
            let base_url = str_field(&payload, "baseUrl").unwrap_or_default().trim().to_string();
            let backup_url = str_field(&payload, "backupUrl").unwrap_or_default().trim().to_string();
            let key_input = str_field(&payload, "apiKey").unwrap_or_default().trim().to_string();
            let clear_key = bool_field(&payload, "clearApiKey").unwrap_or(false);
            let model = str_field(&payload, "model").unwrap_or_default().trim().to_string();
            let timeout_sec = u64_field(&payload, "timeoutSec").unwrap_or(20).clamp(5, 120);
            if base_url.is_empty() {
                return Err("请先填写 API 接口地址".to_string());
            }
            let api_key = {
                let cfg = state.config.read().unwrap();
                if clear_key {
                    String::new()
                } else if !key_input.is_empty() {
                    key_input
                } else if !copy_key_from_id.is_empty() {
                    cfg.configured_models
                        .iter()
                        .find(|m| m.id == copy_key_from_id)
                        .map(|m| m.api_key.clone())
                        .unwrap_or_default()
                } else {
                    cfg.configured_models
                        .iter()
                        .find(|m| m.id == id)
                        .map(|m| m.api_key.clone())
                        .unwrap_or_default()
                }
            };
            push_toast(if kind == crate::ai_client::ModelKind::Asr {
                "正在测试语音模型连通性…"
            } else {
                "正在测试大模型连通性…"
            });
            thread::spawn(move || {
                match crate::ai_client::test_configured_model_endpoint(
                    kind,
                    &base_url,
                    &backup_url,
                    &api_key,
                    &model,
                    timeout_sec,
                ) {
                    Ok(m) => push_toast(m),
                    Err(e) => push_toast(format!("连通测试失败：{e}")),
                }
            });
            Ok(json!({}))
        }
        "fetch_provider_models" => {
            let request_id = str_field(&payload, "requestId").unwrap_or_default();
            let provider_key = str_field(&payload, "providerKey").unwrap_or_default();
            let id = str_field(&payload, "providerId").unwrap_or_default().trim().to_string();
            let model_id = str_field(&payload, "modelId").unwrap_or_default().trim().to_string();
            let copy_key_from_id = str_field(&payload, "copyKeyFromId").unwrap_or_default().trim().to_string();
            let base_override = str_field(&payload, "baseUrl").unwrap_or_default().trim().to_string();
            let backup_override = str_field(&payload, "backupUrl").unwrap_or_default().trim().to_string();
            let key_override = str_field(&payload, "apiKey").unwrap_or_default().trim().to_string();
            let clear_key = bool_field(&payload, "clearApiKey").unwrap_or(false);
            let timeout_override = u64_field(&payload, "timeoutSec");

            let cfg = state.config.read().unwrap().clone();
            let merged = merged_model_providers(&cfg);
            let prov = merged.into_iter().find(|p| p.id == id);
            let saved_model_key = if !copy_key_from_id.is_empty() {
                cfg.configured_models
                    .iter()
                    .find(|m| m.id == copy_key_from_id)
                    .map(|m| m.api_key.clone())
                    .unwrap_or_default()
            } else if !model_id.is_empty() {
                cfg.configured_models
                    .iter()
                    .find(|m| m.id == model_id)
                    .map(|m| m.api_key.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let base_url = if !base_override.is_empty() {
                base_override
            } else {
                prov.as_ref().map(|p| p.base_url.clone()).unwrap_or_default()
            };
            let backup_url = if !backup_override.is_empty() {
                backup_override
            } else {
                prov.as_ref().map(|p| p.backup_url.clone()).unwrap_or_default()
            };
            let api_key = if clear_key {
                String::new()
            } else if !key_override.is_empty() {
                key_override
            } else if !saved_model_key.is_empty() {
                saved_model_key
            } else {
                prov.as_ref().map(|p| p.api_key.clone()).unwrap_or_default()
            };
            let timeout_sec = timeout_override
                .unwrap_or_else(|| prov.as_ref().map(|p| p.timeout_sec).unwrap_or(20));

            if base_url.trim().is_empty() {
                return Err("请先填写 API 接口地址".to_string());
            }

            thread::spawn(move || {
                match fetch_provider_models(&base_url, &backup_url, &api_key, timeout_sec) {
                    Ok((models, route, ms)) => {
                        let count = models.len();
                        let ev = json!({
                            "type": "provider_models",
                            "payload": {
                                "requestId": request_id,
                                "providerKey": provider_key,
                                "ok": true,
                                "models": models,
                                "route": route,
                                "ms": ms,
                                "error": ""
                            }
                        });
                        webview_window::push_event_to(WindowKind::Settings, &ev.to_string());
                        push_toast(format!("已获取 {count} 个模型（{route}，{ms} ms）"));
                    }
                    Err(e) => {
                        let ev = json!({
                            "type": "provider_models",
                            "payload": {
                                "requestId": request_id,
                                "providerKey": provider_key,
                                "ok": false,
                                "models": [],
                                "route": "",
                                "ms": 0,
                                "error": e
                            }
                        });
                        webview_window::push_event_to(WindowKind::Settings, &ev.to_string());
                        push_toast(format!("获取模型列表失败：{e}"));
                    }
                }
            });
            Ok(json!({ "started": true }))
        }
        "test_asr" => {
            let cfg = state.config.read().unwrap().clone();
            push_toast("正在测试在线语音接口…");
            thread::spawn(move || match test_asr_endpoint(&cfg) {
                Ok(m) => push_toast(m),
                Err(e) => push_toast(format!("语音接口测试失败：{e}")),
            });
            Ok(json!({}))
        }
        "test_llm" => {
            let cfg = state.config.read().unwrap().clone();
            push_toast("正在测试大模型接口…");
            thread::spawn(move || match test_llm_endpoint(&cfg) {
                Ok(m) => push_toast(m),
                Err(e) => push_toast(format!("大模型测试失败：{e}")),
            });
            Ok(json!({}))
        }
        "download_model" => {
            let id = str_field(&payload, "id").unwrap_or_default();
            let Some(spec) = find_model_by_id(&id) else {
                return Err("未找到对应模型".to_string());
            };
            {
                let mut dl = state.download_progress.write().unwrap();
                if dl.is_some() {
                    return Err("已有模型正在下载中".to_string());
                }
                *dl = Some(ModelDownloadProgress {
                    model_id: spec.id.to_string(),
                    model_name: spec.display_name.to_string(),
                    downloaded_bytes: 0,
                    total_bytes: 0,
                    stage: "正在连接…".to_string(),
                });
            }
            state.download_cancel.store(false, Ordering::Relaxed);
            push_snapshot(&state);
            let st = state.clone();
            let rime_dir = active_rime_user_dir(&state);
            let mroot = models_dir();
            let mirror = state.config.read().unwrap().model_mirror_prefix.clone();
            thread::spawn(move || {
                let mut last_push = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(1))
                    .unwrap_or_else(std::time::Instant::now);
                let mut last_stage = String::new();
                let res = download_model(
                    spec,
                    &mirror,
                    &rime_dir,
                    &mroot,
                    &st.download_cancel,
                    |done, total, stage| {
                        let stage_changed = stage != last_stage;
                        if stage_changed {
                            last_stage = stage.to_string();
                        }
                        *st.download_progress.write().unwrap() = Some(ModelDownloadProgress {
                            model_id: spec.id.to_string(),
                            model_name: spec.display_name.to_string(),
                            downloaded_bytes: done,
                            total_bytes: total,
                            stage: stage.to_string(),
                        });
                        if stage_changed
                            || last_push.elapsed() >= std::time::Duration::from_millis(200)
                        {
                            last_push = std::time::Instant::now();
                            push_snapshot(&st);
                        }
                    },
                );
                *st.download_progress.write().unwrap() = None;
                match res {
                    Ok(_) => {
                        st.log(format!("模型下载完成：{}", spec.display_name));
                        if spec.grammar_language.is_some() {
                            match apply_grammar_and_deploy(&rime_dir, spec.grammar_language) {
                                Ok(()) => {
                                    if let Some(ref handle) = *st.builtin_ime.read().unwrap() {
                                        handle.wait_until_idle(1_500, std::time::Duration::from_secs(3));
                                        let _ = handle.deploy_silent();
                                    }
                                    let mut cfg = st.config.write().unwrap();
                                    cfg.active_grammar_id = spec.id.to_string();
                                    let _ = cfg.save_atomic(&st.config_path);
                                    push_toast(format!("下载并已启用：{}", spec.display_name));
                                }
                                Err(e) => {
                                    push_toast(format!("下载完成，但启用失败：{e}"));
                                }
                            }
                        } else {
                            push_toast(format!("下载完成：{}", spec.display_name));
                        }
                    }
                    Err(e) => push_toast(format!("下载失败：{e}")),
                }
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "cancel_model_download" => {
            state.download_cancel.store(true, Ordering::Relaxed);
            push_toast("正在取消下载…");
            Ok(json!({}))
        }
        "activate_model" => {
            let id = str_field(&payload, "id").unwrap_or_default();
            let Some(spec) = find_model_by_id(&id) else {
                return Err("未找到模型".to_string());
            };
            if spec.grammar_language.is_some() {
                let rime_dir = active_rime_user_dir(&state);
                let st = state.clone();
                thread::spawn(move || {
                    let res = apply_grammar_and_deploy(&rime_dir, spec.grammar_language);
                    if res.is_ok() {
                        if let Some(ref handle) = *st.builtin_ime.read().unwrap() {
                            handle.wait_until_idle(1_500, std::time::Duration::from_secs(3));
                            let _ = handle.deploy_silent();
                        }
                        let mut cfg = st.config.write().unwrap();
                        cfg.active_grammar_id = spec.id.to_string();
                        let _ = cfg.save_atomic(&st.config_path);
                        push_toast(format!("已启用：{}", spec.display_name));
                    } else if let Err(e) = res {
                        push_toast(format!("启用失败：{e}"));
                    }
                    push_snapshot(&st);
                });
            } else {
                let mut cfg = state.config.write().unwrap();
                cfg.offline_asr_model_id = spec.id.to_string();
                cfg.asr_mode = "offline".to_string();
                cfg.save_atomic(&state.config_path)?;
                push_toast(format!("已切换离线语音模型：{}", spec.display_name));
                push_snapshot(&state);
            }
            Ok(json!({}))
        }
        "delete_model" => {
            let id = str_field(&payload, "id").unwrap_or_default();
            let Some(spec) = find_model_by_id(&id) else {
                return Err("未找到模型".to_string());
            };
            let rime_dir = active_rime_user_dir(&state);
            let mroot = models_dir();
            delete_model(spec, &rime_dir, &mroot)?;
            if spec.grammar_language.is_some() {
                {
                    let mut cfg = state.config.write().unwrap();
                    if cfg.active_grammar_id == spec.id {
                        cfg.active_grammar_id.clear();
                        let _ = cfg.save_atomic(&state.config_path);
                    }
                }
                let st = state.clone();
                thread::spawn(move || {
                    if let Some(ref handle) = *st.builtin_ime.read().unwrap() {
                        handle.wait_until_idle(1_500, std::time::Duration::from_secs(3));
                        let _ = handle.deploy_silent();
                    }
                });
            }
            push_toast(format!("已删除模型：{}", spec.display_name));
            push_snapshot(&state);
            Ok(json!({}))
        }
        "push_ai_profile" => {
            let include_keys = bool_field(&payload, "includeKeys").unwrap_or(false);
            let cfg = state.config.read().unwrap().clone();
            let ep = state.webdav_endpoint();
            push_toast("正在推送 AI 模型配置到云端…");
            thread::spawn(move || match push_ai_profile_to_cloud(&ep, &cfg, include_keys) {
                Ok(()) => push_toast("已推送 AI 模型配置到云端"),
                Err(e) => push_toast(format!("推送失败：{e}")),
            });
            Ok(json!({}))
        }
        "pull_ai_profile" => {
            let st = state.clone();
            let ep = state.webdav_endpoint();
            push_toast("正在从云端拉取 AI 模型配置…");
            thread::spawn(move || match pull_ai_profile_from_cloud(&ep) {
                Ok(profile) => {
                    let mut cfg = st.config.write().unwrap();
                    cfg.style_profile_work = profile.style_profile_work;
                    cfg.style_profile_casual = profile.style_profile_casual;
                    if !profile.llm_system_prompt.trim().is_empty() {
                        cfg.llm_system_prompt = profile.llm_system_prompt;
                    }
                    if !profile.model_mirror_prefix.trim().is_empty()
                        && is_valid_http_or_https_url(&profile.model_mirror_prefix)
                    {
                        cfg.model_mirror_prefix = profile.model_mirror_prefix.trim().to_string();
                    }
                    for mut incoming in profile.configured_models {
                        if !is_valid_http_or_https_url(&incoming.base_url) {
                            continue;
                        }
                        if !incoming.backup_url.trim().is_empty()
                            && !is_valid_http_or_https_url(&incoming.backup_url)
                        {
                            incoming.backup_url.clear();
                        }
                        if let Some(pos) = cfg.configured_models.iter().position(|m| {
                            m.id == incoming.id
                                || (m.kind == incoming.kind
                                    && m.base_url.eq_ignore_ascii_case(&incoming.base_url)
                                    && m.model == incoming.model)
                        }) {
                            let existing_key = cfg.configured_models[pos].api_key.clone();
                            let mut merged = incoming;
                            if merged.api_key.trim().is_empty() && !existing_key.trim().is_empty() {
                                merged.api_key = existing_key;
                            }
                            cfg.configured_models[pos] = merged;
                        } else {
                            cfg.configured_models.push(incoming);
                        }
                    }
                    crate::ai_client::sync_flat_fields_from_selection(&mut cfg);
                    let _ = cfg.save_atomic(&st.config_path);
                    drop(cfg);
                    push_toast("已从云端拉取 AI 模型配置");
                    push_snapshot(&st);
                }
                Err(e) => push_toast(format!("拉取失败：{e}")),
            });
            Ok(json!({}))
        }
        "run_ai_action" => {
            let action_id = str_field(&payload, "actionId").unwrap_or_default();
            let input_text = str_field(&payload, "inputText").unwrap_or_default();
            let style = str_field(&payload, "styleBucket").unwrap_or_else(|| "auto".to_string());
            if input_text.trim().is_empty() {
                return Err("请先输入或选中需要处理的文本".to_string());
            }
            let Some(spec) = find_ai_action(&action_id) else {
                return Err("未知 AI 动作".to_string());
            };
            if state
                .ai_busy
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err("AI 正在生成中，请先等待完成或点击停止".to_string());
            }
            let my_gen = state.ai_req_gen.fetch_add(1, Ordering::AcqRel) + 1;
            *state.ai_input_text.write().unwrap() = input_text.clone();
            *state.ai_output_text.write().unwrap() = String::new();
            state.ai_cancel.store(false, Ordering::Release);
            *state.ai_status.write().unwrap() = format!("正在执行「{}」…", spec.label);
            push_snapshot(&state);
            let cfg = state.config.read().unwrap().clone();
            let bucket = match style.as_str() {
                "work" => StyleBucket::Work,
                "casual" => StyleBucket::Casual,
                _ => StyleBucket::Auto,
            };
            let sys_prompt = build_effective_ai_system_prompt(
                spec,
                bucket,
                &input_text,
                &cfg.style_profile_work,
                &cfg.style_profile_casual,
            );
            let st = state.clone();
            thread::spawn(move || {
                struct AiBusyGuard {
                    st: Arc<AppState>,
                    req_gen: u64,
                }
                impl Drop for AiBusyGuard {
                    fn drop(&mut self) {
                        if self.st.ai_req_gen.load(Ordering::Acquire) == self.req_gen {
                            self.st.ai_busy.store(false, Ordering::Release);
                        }
                    }
                }
                let _guard = AiBusyGuard {
                    st: st.clone(),
                    req_gen: my_gen,
                };
                let res = stream_chat_completion(
                    &cfg,
                    &sys_prompt,
                    &input_text,
                    &st.ai_cancel,
                    |accumulated| {
                        if st.ai_req_gen.load(Ordering::Acquire) != my_gen {
                            return;
                        }
                        *st.ai_output_text.write().unwrap() = accumulated.to_string();
                        let ev = json!({ "type": "ai_chunk", "payload": accumulated });
                        webview_window::push_event_to(WindowKind::Settings, &ev.to_string());
                    },
                );
                if st.ai_req_gen.load(Ordering::Acquire) == my_gen {
                    st.ai_busy.store(false, Ordering::Release);
                    match res {
                        Ok(final_txt) => {
                            *st.ai_output_text.write().unwrap() = final_txt;
                            *st.ai_status.write().unwrap() = format!("{}完成", spec.label);
                        }
                        Err(e) => {
                            *st.ai_status.write().unwrap() = format!("失败：{e}");
                            push_toast(format!("AI 生成失败：{e}"));
                        }
                    }
                    push_snapshot(&st);
                }
            });
            Ok(json!({}))
        }
        "stop_ai_stream" => {
            state.ai_cancel.store(true, Ordering::Relaxed);
            *state.ai_status.write().unwrap() = "已停止生成".to_string();
            Ok(json!({}))
        }
        "copy_ai_output" => {
            let txt = str_field(&payload, "text").unwrap_or_default();
            if txt.trim().is_empty() {
                return Err("暂无可复制的输出".to_string());
            }
            if platform::write_clipboard_text(&txt) {
                push_toast("已复制到剪贴板");
            }
            Ok(json!({}))
        }
        "paste_ai_output" => {
            let txt = str_field(&payload, "text").unwrap_or_default();
            if txt.trim().is_empty() {
                return Err("暂无可粘贴的输出".to_string());
            }
            let hwnd = state.last_foreground_hwnd.load(Ordering::Relaxed);
            let st = state.clone();
            thread::spawn(move || {
                if platform::paste_text_to_window(&st, hwnd, &txt) {
                    push_toast("已粘贴回原窗口");
                } else {
                    push_toast("粘贴失败，结果已写入剪贴板");
                }
            });
            Ok(json!({}))
        }
        "clear_ai_pane" => {
            *state.ai_input_text.write().unwrap() = String::new();
            *state.ai_output_text.write().unwrap() = String::new();
            *state.ai_status.write().unwrap() = "就绪".to_string();
            Ok(json!({}))
        }
        "save_style_profiles" => {
            let mut cfg = state.config.write().unwrap();
            if let Some(v) = str_field(&payload, "work") {
                cfg.style_profile_work = v.trim().to_string();
            }
            if let Some(v) = str_field(&payload, "casual") {
                cfg.style_profile_casual = v.trim().to_string();
            }
            cfg.save_atomic(&state.config_path)?;
            push_toast("个人风格画像已保存");
            Ok(json!({}))
        }
        "save_sync_config" => {
            {
                let mut cfg = state.config.write().unwrap();
                if let Some(v) = str_field(&payload, "serverPrimaryUrl") {
                    cfg.server_primary_url = v.trim().to_string();
                }
                if let Some(v) = str_field(&payload, "serverBackupUrl") {
                    cfg.server_backup_url = v.trim().to_string();
                }
                if let Some(v) = str_field(&payload, "serverUsername") {
                    cfg.server_username = v.trim().to_string();
                }
                if bool_field(&payload, "clearServerPassword").unwrap_or(false) {
                    cfg.server_password.clear();
                } else if let Some(v) = str_field(&payload, "serverPassword") {
                    if !v.is_empty() {
                        cfg.server_password = v;
                    }
                }
                if bool_field(&payload, "clearScPassword").unwrap_or(false) {
                    cfg.sc_password.clear();
                } else if let Some(v) = str_field(&payload, "scPassword") {
                    if !v.is_empty() {
                        cfg.sc_password = v;
                    }
                }
                if bool_field(&payload, "clearRimePassword").unwrap_or(false) {
                    cfg.rime_password.clear();
                } else if let Some(v) = str_field(&payload, "rimePassword") {
                    if !v.is_empty() {
                        cfg.rime_password = v;
                    }
                }
                if let Some(v) = bool_field(&payload, "scEnabled") {
                    cfg.sc_enabled = v;
                }
                if let Some(v) = bool_field(&payload, "rimeEnabled") {
                    cfg.rime_enabled = v;
                }
                if let Some(v) = str_field(&payload, "displayName") {
                    if !v.trim().is_empty() {
                        cfg.display_name = v.trim().to_string();
                    }
                }
                if let Some(v) = str_field(&payload, "deviceId") {
                    if is_valid_device_id(&v) {
                        cfg.device_id = v.trim().to_string();
                    }
                }
                if let Some(v) = u64_field(&payload, "rimeSyncIntervalMin") {
                    cfg.rime_sync_interval_min = v.clamp(5, 1440);
                }
                if let Some(v) = str_field(&payload, "downloadsDir") {
                    if !v.trim().is_empty() {
                        cfg.downloads_dir = v.trim().to_string();
                    }
                }
                cfg.resolve_defaults();
                cfg.save_atomic(&state.config_path)?;
            }
            state.transfer_hub_reconnect.store(true, Ordering::Relaxed);
            state.log("已通过设置中心保存同步配置");
            push_toast("同步配置已保存");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "test_server" => {
            let ep = state.unified_endpoint();
            if !ep.is_configured() {
                return Err("请先填写统一后端主地址".to_string());
            }
            push_toast("正在测试服务器连通性…");
            thread::spawn(move || {
                let fo = EndpointFailover::new(ep);
                let ok_sc = SyncClipboardClient::new(fo.config().clone(), 1024 * 1024)
                    .and_then(|c| c.test_connection());
                let ok_dav = WebDavClient::new(fo.config().clone())
                    .and_then(|c| c.test_connection());
                match (ok_sc, ok_dav) {
                    (Ok(_), Ok(_)) => push_toast("服务器连通正常（剪贴板与 WebDAV 均可用）"),
                    (Ok(_), Err(e)) => push_toast(format!("剪贴板可用，WebDAV 失败：{e}")),
                    (Err(e), Ok(_)) => push_toast(format!("WebDAV 可用，剪贴板失败：{e}")),
                    (Err(e1), Err(_)) => push_toast(format!("连接失败：{e1}")),
                }
            });
            Ok(json!({}))
        }
        "refresh_inbox" => {
            let st = state.clone();
            let ep = state.webdav_endpoint();
            let self_id = state.config.read().unwrap().device_id.clone();
            thread::spawn(move || {
                if let Ok(nodes) = TransferEngine::discover_nodes(&ep, &self_id) {
                    *st.nodes.write().unwrap() = nodes;
                }
                if let Ok(list) = TransferEngine::list_incoming(&ep, &self_id) {
                    *st.incoming.write().unwrap() = list;
                }
                push_toast("已刷新设备列表与收件箱");
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "refresh_nodes" => {
            let st = state.clone();
            thread::spawn(move || {
                let cfg = st.config.read().unwrap().clone();
                let ep = st.transfer_hub_endpoint();
                if !ep.is_configured() {
                    push_toast("请先在「同步」页配置统一后端地址");
                    return;
                }
                let (d_eps, d_tok) = st
                    .direct_server
                    .read()
                    .unwrap()
                    .as_ref()
                    .map(|d| (d.endpoints.clone(), d.token.clone()))
                    .unwrap_or_default();
                crate::transfer_hub::update_live_node(
                    &ep,
                    &cfg.device_id,
                    &cfg.display_name,
                    &d_eps,
                    &d_tok,
                );
                match crate::transfer_hub::fetch_online_peers(&ep, &cfg.device_id) {
                    Ok(nodes) => {
                        *st.nodes.write().unwrap() = nodes;
                        push_toast("已刷新在线设备列表");
                    }
                    Err(e) => {
                        push_toast(format!("刷新失败：{e}"));
                    }
                }
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "transfer_send_dropped_file" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            let raw_name = str_field(&payload, "fileName").unwrap_or_else(|| "file.bin".to_string());
            let data_url = str_field(&payload, "dataUrl").unwrap_or_default();
            if peer_id.is_empty() || !data_url.contains("base64,") {
                return Err("无效的拖拽文件".to_string());
            }
            if let Err(msg) = ensure_peer_connected(&state, &peer_id) {
                push_toast(&msg);
                return Err(msg);
            }
            let st = state.clone();
            thread::spawn(move || {
                use base64::Engine as _;
                let b64 = data_url.split("base64,").nth(1).unwrap_or("");
                if b64.len() > 44 * 1024 * 1024 {
                    push_toast("拖拽文件超过 32 MB，请点击「选文件」流式发送");
                    return;
                }
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
                    push_toast("解析拖拽文件失败");
                    return;
                };
                if bytes.len() > 32 * 1024 * 1024 {
                    push_toast("拖拽文件超过 32 MB，请点击「选文件」流式发送");
                    return;
                }
                let safe_name = crate::sync_clipboard::sanitize_attachment_name(&raw_name);
                let dl = PathBuf::from(&st.config.read().unwrap().downloads_dir);
                let _ = fs::create_dir_all(&dl);
                let path = dl.join(format!("drop_{}_{}", now_ms(), safe_name));
                if fs::write(&path, bytes).is_ok() {
                    send_paths_to_peer(&st, &peer_id, vec![path.to_string_lossy().to_string()]);
                }
            });
            Ok(json!({}))
        }
        "open_transfer_window" => {
            let peer = str_field(&payload, "peerNodeId").filter(|s| !s.trim().is_empty());
            webview_window::request_open_transfer(state.clone(), peer);
            Ok(json!({}))
        }
        "transfer_mark_read" => {
            if let Some(peer) = str_field(&payload, "peerNodeId") {
                if let Ok(mut chat) = state.transfer_chat.lock() {
                    chat.mark_read(&peer);
                }
                push_snapshot(&state);
            }
            Ok(json!({}))
        }
        "transfer_connect_peer" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            if peer_id.is_empty() {
                return Err("请选择目标设备".to_string());
            }
            let st = state.clone();
            thread::spawn(move || {
                let cfg = st.config.read().unwrap().clone();
                let hub_ep = st.transfer_hub_endpoint();
                if hub_ep.is_configured() {
                    if let Ok(nodes) = crate::transfer_hub::fetch_online_peers(&hub_ep, &cfg.device_id) {
                        *st.nodes.write().unwrap() = nodes;
                    }
                }
                let peer_opt = st
                    .nodes
                    .read()
                    .unwrap()
                    .iter()
                    .find(|n| n.node_id.eq_ignore_ascii_case(&peer_id))
                    .cloned();
                let Some(peer) = peer_opt else {
                    st.peer_states.write().unwrap().insert(
                        peer_id.clone(),
                        crate::transfer_chat::PeerConnectionState {
                            connected: false,
                            transport: "none".to_string(),
                            active_endpoint: String::new(),
                            last_connected_ms: 0,
                        },
                    );
                    push_toast("对方当前未在线，无法建立连接");
                    push_snapshot(&st);
                    return;
                };
                let (d_eps, d_tok) = st
                    .direct_server
                    .read()
                    .unwrap()
                    .as_ref()
                    .map(|d| (d.endpoints.clone(), d.token.clone()))
                    .unwrap_or_default();
                let hello = crate::direct_transfer::DirectConnectPayload {
                    from_node_id: cfg.device_id.clone(),
                    from_display_name: cfg.display_name.clone(),
                    from_platform: if cfg!(windows) { "windows" } else { "linux" }.to_string(),
                    from_endpoints: d_eps.clone(),
                    from_token: d_tok.clone(),
                };
                let now = now_ms();
                match crate::direct_transfer::probe_and_connect_peer(&peer, &hello) {
                    Ok(ep) => {
                        st.peer_states.write().unwrap().insert(
                            peer.node_id.clone(),
                            crate::transfer_chat::PeerConnectionState {
                                connected: true,
                                transport: "direct".to_string(),
                                active_endpoint: ep,
                                last_connected_ms: now,
                            },
                        );
                        let sys = crate::transfer_chat::TransferChatMessage {
                            id: format!("sys_out_{}_{now}", peer.node_id),
                            peer_node_id: peer.node_id.clone(),
                            sender_node_id: cfg.device_id,
                            sender_name: cfg.display_name,
                            direction: "system".to_string(),
                            kind: "system".to_string(),
                            text: format!("已与 {} 建立直连", peer.display_name),
                            file_name: String::new(),
                            file_size: 0,
                            mime_type: String::new(),
                            local_path: String::new(),
                            remote_path: String::new(),
                            transport: "direct".to_string(),
                            status: "sent".to_string(),
                            timestamp_ms: now,
                        };
                        if let Ok(mut chat) = st.transfer_chat.lock() {
                            chat.append_message(sys, false);
                        }
                        push_toast(format!("已直连：{}", peer.display_name));
                    }
                    Err(_) => {
                        let sig = crate::transfer_hub::HubSignalRequest {
                            from_node_id: cfg.device_id.clone(),
                            from_display_name: cfg.display_name.clone(),
                            from_platform: if cfg!(windows) { "windows" } else { "linux" }.to_string(),
                            from_endpoints: d_eps,
                            from_token: d_tok,
                            to_node_id: peer.node_id.clone(),
                            kind: "connect".to_string(),
                            id: format!("hello_{now}"),
                            text: String::new(),
                            timestamp_ms: now,
                        };
                        match crate::transfer_hub::send_signal(&hub_ep, &sig) {
                            Ok(()) => {
                                st.peer_states.write().unwrap().insert(
                                    peer.node_id.clone(),
                                    crate::transfer_chat::PeerConnectionState {
                                        connected: true,
                                        transport: "relay".to_string(),
                                        active_endpoint: String::new(),
                                        last_connected_ms: now,
                                    },
                                );
                                let sys = crate::transfer_chat::TransferChatMessage {
                                    id: format!("sys_relay_{}_{now}", peer.node_id),
                                    peer_node_id: peer.node_id.clone(),
                                    sender_node_id: cfg.device_id,
                                    sender_name: cfg.display_name,
                                    direction: "system".to_string(),
                                    kind: "system".to_string(),
                                    text: format!("直连不可达，已通过服务端实时中转与 {} 建立连接", peer.display_name),
                                    file_name: String::new(),
                                    file_size: 0,
                                    mime_type: String::new(),
                                    local_path: String::new(),
                                    remote_path: String::new(),
                                    transport: "relay".to_string(),
                                    status: "sent".to_string(),
                                    timestamp_ms: now,
                                };
                                if let Ok(mut chat) = st.transfer_chat.lock() {
                                    chat.append_message(sys, false);
                                }
                                push_toast(format!("已通过实时中转连接：{}", peer.display_name));
                            }
                            Err(e) => {
                                st.peer_states.write().unwrap().insert(
                                    peer.node_id.clone(),
                                    crate::transfer_chat::PeerConnectionState {
                                        connected: false,
                                        transport: "none".to_string(),
                                        active_endpoint: String::new(),
                                        last_connected_ms: 0,
                                    },
                                );
                                push_toast(format!("连接 {} 失败：{e}", peer.display_name));
                            }
                        }
                    }
                }
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "transfer_send_text" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            let text = str_field(&payload, "text").unwrap_or_default();
            if peer_id.is_empty() || text.trim().is_empty() {
                return Err("目标设备或消息内容不能为空".to_string());
            }
            if let Err(msg) = ensure_peer_connected(&state, &peer_id) {
                push_toast(&msg);
                return Err(msg);
            }
            let st = state.clone();
            thread::spawn(move || {
                let cfg = st.config.read().unwrap().clone();
                let now = now_ms();
                let msg_id = format!("txt_{now}");
                let msg = crate::transfer_chat::TransferChatMessage {
                    id: msg_id.clone(),
                    peer_node_id: peer_id.clone(),
                    sender_node_id: cfg.device_id.clone(),
                    sender_name: cfg.display_name.clone(),
                    direction: "out".to_string(),
                    kind: "text".to_string(),
                    text: text.trim().to_string(),
                    file_name: String::new(),
                    file_size: 0,
                    mime_type: String::new(),
                    local_path: String::new(),
                    remote_path: String::new(),
                    transport: "direct".to_string(),
                    status: "sending".to_string(),
                    timestamp_ms: now,
                };
                if let Ok(mut chat) = st.transfer_chat.lock() {
                    chat.append_message(msg.clone(), false);
                }
                push_snapshot(&st);

                let peer = st.nodes.read().unwrap().iter().find(|n| n.node_id == peer_id).cloned();
                let active_ep = st.peer_states.read().unwrap().get(&peer_id).map(|s| s.active_endpoint.clone()).unwrap_or_default();
                let mut direct_ok = false;
                if let Some(ref p) = peer {
                    if !p.direct_token.is_empty() {
                        let mut eps = Vec::new();
                        if !active_ep.is_empty() {
                            eps.push(active_ep);
                        }
                        for ep in &p.direct_endpoints {
                            if !ep.is_empty() && !eps.contains(ep) {
                                eps.push(ep.clone());
                            }
                        }
                        for ep in eps {
                            if crate::direct_transfer::send_text_direct(&ep, &p.direct_token, &msg).is_ok() {
                                direct_ok = true;
                                st.peer_states.write().unwrap().insert(
                                    peer_id.clone(),
                                    crate::transfer_chat::PeerConnectionState {
                                        connected: true,
                                        transport: "direct".to_string(),
                                        active_endpoint: ep,
                                        last_connected_ms: now,
                                    },
                                );
                                break;
                            }
                        }
                    }
                }

                if direct_ok {
                    if let Ok(mut chat) = st.transfer_chat.lock() {
                        chat.update_message_status(&peer_id, &msg_id, "sent", Some("direct"));
                    }
                } else {
                    let hub_ep = st.transfer_hub_endpoint();
                    let sig = crate::transfer_hub::HubSignalRequest {
                        from_node_id: cfg.device_id.clone(),
                        from_display_name: cfg.display_name.clone(),
                        from_platform: if cfg!(windows) { "windows" } else { "linux" }.to_string(),
                        from_endpoints: Vec::new(),
                        from_token: String::new(),
                        to_node_id: peer_id.clone(),
                        kind: "text".to_string(),
                        id: msg_id.clone(),
                        text: msg.text.clone(),
                        timestamp_ms: now,
                    };
                    match crate::transfer_hub::send_signal(&hub_ep, &sig) {
                        Ok(()) => {
                            if let Ok(mut chat) = st.transfer_chat.lock() {
                                chat.update_message_status(&peer_id, &msg_id, "sent", Some("relay"));
                            }
                        }
                        Err(e) => {
                            if let Ok(mut chat) = st.transfer_chat.lock() {
                                chat.update_message_status(&peer_id, &msg_id, "failed", None);
                            }
                            push_toast(format!("发送失败：{e}"));
                        }
                    }
                }
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "transfer_pick_files" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            if peer_id.is_empty() {
                return Err("请先选择目标设备".to_string());
            }
            if let Err(msg) = ensure_peer_connected(&state, &peer_id) {
                push_toast(&msg);
                return Err(msg);
            }
            let st = state.clone();
            thread::spawn(move || {
                let files = platform::pick_files_dialog();
                if files.is_empty() {
                    return;
                }
                send_paths_to_peer(&st, &peer_id, files);
            });
            Ok(json!({}))
        }
        "set_explorer_context_menu" => {
            let enabled = bool_field(&payload, "enabled").unwrap_or(false);
            crate::platform::set_explorer_context_menu_enabled(enabled)?;
            {
                let mut cfg = state.config.write().unwrap();
                cfg.explorer_context_menu_enabled = enabled;
                let _ = cfg.save_atomic(&state.config_path);
            }
            push_snapshot(&state);
            push_toast(if enabled {
                "已添加右键菜单「使用回响输入法传输」"
            } else {
                "已移除右键菜单「使用回响输入法传输」"
            });
            Ok(json!({ "enabled": enabled }))
        }
        "transfer_send_files" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            let mut paths: Vec<String> = payload
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let use_queued = paths.is_empty();
            if peer_id.is_empty()
                || (use_queued && state.queued_send_files.lock().unwrap().is_empty())
            {
                return Err("请选择目标设备与文件".to_string());
            }
            if let Err(msg) = ensure_peer_connected(&state, &peer_id) {
                push_toast(&msg);
                return Err(msg);
            }
            if use_queued {
                paths = state.queued_send_files.lock().unwrap().drain(..).collect();
                push_snapshot(&state);
                if paths.is_empty() {
                    return Err("请选择目标设备与文件".to_string());
                }
            }
            let st = state.clone();
            thread::spawn(move || {
                send_paths_to_peer(&st, &peer_id, paths);
            });
            Ok(json!({}))
        }
        "transfer_send_clipboard_image" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            let data_url = str_field(&payload, "dataUrl").unwrap_or_default();
            if peer_id.is_empty() || !data_url.contains("base64,") {
                return Err("无效的剪贴板图片".to_string());
            }
            if let Err(msg) = ensure_peer_connected(&state, &peer_id) {
                push_toast(&msg);
                return Err(msg);
            }
            let st = state.clone();
            thread::spawn(move || {
                use base64::Engine as _;
                let b64 = data_url.split("base64,").nth(1).unwrap_or("");
                if b64.len() > 44 * 1024 * 1024 {
                    push_toast("剪贴板图片超过 32 MB 上限");
                    return;
                }
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
                    push_toast("解析剪贴板图片失败");
                    return;
                };
                if bytes.len() > 32 * 1024 * 1024 {
                    push_toast("剪贴板图片超过 32 MB 上限");
                    return;
                }
                let outbox = st.transfer_outbox_dir();
                let _ = fs::create_dir_all(&outbox);
                prune_old_outbox_files(&outbox);
                let path = outbox.join(format!("paste_{}.png", now_ms()));
                if crate::config::write_bytes_atomic(&path, &bytes).is_ok() {
                    send_paths_to_peer(&st, &peer_id, vec![path.to_string_lossy().to_string()]);
                }
            });
            Ok(json!({}))
        }
        "transfer_open_file" => {
            if let Some(p) = str_field(&payload, "path") {
                let dl_dir = PathBuf::from(&state.config.read().unwrap().downloads_dir);
                let Ok(canon_dl) = fs::canonicalize(&dl_dir) else {
                    push_toast("文件接收目录无效");
                    return Err("文件接收目录无效".to_string());
                };
                let Ok(canon_path) = fs::canonicalize(PathBuf::from(&p)) else {
                    push_toast("本地文件不存在");
                    return Ok(json!({}));
                };
                if !canon_path.starts_with(&canon_dl) {
                    push_toast("安全限制：仅允许打开接收目录内的文件");
                    return Err("仅允许打开文件接收目录内的文件".to_string());
                }
                if !canon_path.is_file() {
                    push_toast("本地文件不存在");
                    return Ok(json!({}));
                }
                if is_dangerous_executable_path(&canon_path) {
                    if let Some(parent) = canon_path.parent() {
                        platform::open_folder(parent);
                    }
                    push_toast("出于安全考虑，可执行或脚本文件不会直接运行，已打开所在目录供手动确认");
                } else {
                    platform::open_folder(&canon_path);
                }
            }
            Ok(json!({}))
        }
        "transfer_reveal_file" => {
            if let Some(p) = str_field(&payload, "path") {
                let path = PathBuf::from(&p);
                if let Some(parent) = path.parent() {
                    platform::open_folder(parent);
                }
            }
            Ok(json!({}))
        }
        "transfer_copy_text" => {
            if let Some(t) = str_field(&payload, "text") {
                let _ = platform::write_clipboard_text(&t);
                push_toast("已复制到剪贴板");
            }
            Ok(json!({}))
        }
        "transfer_delete_message" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            let msg_id = str_field(&payload, "msgId").unwrap_or_default();
            if let Ok(mut chat) = state.transfer_chat.lock() {
                chat.delete_message(&peer_id, &msg_id);
            }
            push_snapshot(&state);
            Ok(json!({}))
        }
        "transfer_clear_session" => {
            let peer_id = str_field(&payload, "peerNodeId").unwrap_or_default();
            if let Ok(mut chat) = state.transfer_chat.lock() {
                chat.clear_session(&peer_id);
            }
            push_snapshot(&state);
            push_toast("已清空当前设备会话记录");
            Ok(json!({}))
        }
        "transfer_clear_queued" => {
            state.queued_send_files.lock().unwrap().clear();
            push_snapshot(&state);
            Ok(json!({}))
        }
        "pick_and_send_files" => {
            let target = str_field(&payload, "targetNode").filter(|s| s != "__shared__");
            let st = state.clone();
            thread::spawn(move || {
                let files = platform::pick_files_dialog();
                if files.is_empty() {
                    return;
                }
                let ep = st.webdav_endpoint();
                let mut ok = 0usize;
                for f in files {
                    let p = std::path::Path::new(&f);
                    let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("file.bin");
                    if TransferEngine::send_file_to_target(&ep, p, fname, target.as_deref()).is_ok() {
                        ok += 1;
                    }
                }
                push_toast(format!("已发送 {ok} 个文件"));
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "send_queued_files" => {
            let target = str_field(&payload, "targetNode").filter(|s| s != "__shared__");
            let files: Vec<String> = state.queued_send_files.lock().unwrap().drain(..).collect();
            let st = state.clone();
            thread::spawn(move || {
                let ep = st.webdav_endpoint();
                let mut ok = 0usize;
                for f in files {
                    let p = std::path::Path::new(&f);
                    let fname = p.file_name().and_then(|s| s.to_str()).unwrap_or("file.bin");
                    if TransferEngine::send_file_to_target(&ep, p, fname, target.as_deref()).is_ok() {
                        ok += 1;
                    }
                }
                push_toast(format!("已发送 {ok} 个队列文件"));
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "download_incoming" => {
            let remote = str_field(&payload, "remotePath").unwrap_or_default();
            let ep = state.webdav_endpoint();
            let dl = PathBuf::from(&state.config.read().unwrap().downloads_dir);
            push_toast("正在下载文件…");
            thread::spawn(move || {
                let _ = fs::create_dir_all(&dl);
                match TransferEngine::download_remote_file(&ep, &remote, &dl) {
                    Ok((dst, _)) => {
                        let name = dst.file_name().and_then(|s| s.to_str()).unwrap_or("file");
                        push_toast(format!("已下载到接收目录：{name}"));
                    }
                    Err(e) => push_toast(format!("下载失败：{e}")),
                }
            });
            Ok(json!({}))
        }
        "delete_incoming" => {
            let remote = str_field(&payload, "remotePath").unwrap_or_default();
            let st = state.clone();
            let ep = state.webdav_endpoint();
            thread::spawn(move || {
                let _ = TransferEngine::delete_remote_file(&ep, &remote);
                let self_id = st.config.read().unwrap().device_id.clone();
                if let Ok(list) = TransferEngine::list_incoming(&ep, &self_id) {
                    *st.incoming.write().unwrap() = list;
                }
                push_toast("已删除远端文件");
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "save_update_config" => {
            {
                let mut cfg = state.config.write().unwrap();
                if let Some(v) = bool_field(&payload, "autoUpdate") {
                    cfg.auto_update = v;
                }
                if let Some(v) = str_field(&payload, "updateManifestUrl") {
                    cfg.update_manifest_url = v.trim().to_string();
                }
                cfg.save_atomic(&state.config_path)?;
            }
            push_toast("更新偏好已保存");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "save_dict_config" => {
            {
                let mut c = state.config.write().unwrap();
                if let Some(v) = bool_field(&payload, "dictAutoUpdate") {
                    c.dict_auto_update = v;
                }
                if let Some(u) = str_field(&payload, "dictManifestUrl") {
                    c.dict_manifest_url = u.trim().to_string();
                }
                c.save_atomic(&state.config_path)?;
            }
            push_toast("分类词库设置已保存");
            push_snapshot(&state);
            Ok(json!({}))
        }
        "refresh_dict_packs" => {
            if state.config.read().unwrap().offline_privacy_mode {
                return Err("已开启单机纯离线模式，已拦截联网检查词库更新".to_string());
            }
            let st = state.clone();
            push_toast("正在检查分类词库更新…");
            thread::spawn(move || {
                match crate::dict_packs::sync_dict_packs(&st, true) {
                    Ok(msg) => push_toast(&msg),
                    Err(e) => push_toast(&format!("分类词库更新失败：{e}")),
                }
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "toggle_dict_pack" => {
            let id = str_field(&payload, "id").unwrap_or_default();
            let enabled = bool_field(&payload, "enabled").unwrap_or(false);
            if id.is_empty() {
                return Err("缺少分类词库 ID".to_string());
            }
            let st = state.clone();
            thread::spawn(move || {
                match crate::dict_packs::toggle_dict_pack(&st, &id, enabled) {
                    Ok(msg) => push_toast(&msg),
                    Err(e) => push_toast(&format!("切换分类词库失败：{e}")),
                }
                push_snapshot(&st);
            });
            push_snapshot(&state);
            Ok(json!({}))
        }
        "check_update_now" => {
            if state.config.read().unwrap().offline_privacy_mode {
                return Err("已开启单机纯离线模式，已拦截联网检查更新".to_string());
            }
            let st = state.clone();
            push_toast("正在检查更新…");
            thread::spawn(move || {
                let cfg = st.config.read().unwrap().clone();
                let mut update_cache_result: Option<Option<crate::updater::AvailableUpdate>> = None;
                let mut clear_skip = false;
                match check_for_update(&cfg, true) {
                    Ok(Some(upd)) => {
                        let ver = upd.version.clone();
                        update_cache_result = Some(Some(upd.clone()));
                        clear_skip = true;
                        *st.available_update.write().unwrap() = Some(upd);
                        *st.update_status.write().unwrap() = format!("发现新版本 v{ver}");
                        push_toast(format!("发现新版本 v{ver}"));
                    }
                    Ok(None) => {
                        update_cache_result = Some(None);
                        *st.available_update.write().unwrap() = None;
                        *st.update_status.write().unwrap() =
                            format!("当前 v{} 已是最新版本", current_app_version());
                        push_toast("当前已是最新版本");
                    }
                    Err(e) => {
                        *st.update_status.write().unwrap() = format!("检查失败：{e}");
                        push_toast(format!("检查更新失败：{e}"));
                    }
                }
                let mut cfg_w = st.config.write().unwrap();
                cfg_w.last_update_check_ms = now_ms();
                if clear_skip {
                    cfg_w.skipped_update_version.clear();
                }
                if let Some(next_cache) = update_cache_result {
                    cfg_w.cached_update = next_cache;
                }
                let _ = cfg_w.save_atomic(&st.config_path);
                drop(cfg_w);
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        "skip_update" => {
            let ver = state
                .available_update
                .read()
                .unwrap()
                .as_ref()
                .map(|u| u.version.clone())
                .unwrap_or_default();
            if !ver.is_empty() {
                {
                    let mut cfg = state.config.write().unwrap();
                    cfg.skipped_update_version = ver.clone();
                    cfg.cached_update = None;
                    let _ = cfg.save_atomic(&state.config_path);
                }
                *state.available_update.write().unwrap() = None;
                *state.update_status.write().unwrap() = format!("已跳过 v{ver}");
                push_toast(format!("已跳过版本 v{ver}"));
                push_snapshot(&state);
            }
            Ok(json!({}))
        }
        "cancel_update_download" => {
            state.update_cancel.store(true, Ordering::Relaxed);
            push_toast("正在取消下载…");
            Ok(json!({}))
        }
        "download_and_install_update" => {
            let Some(upd) = state.available_update.read().unwrap().clone() else {
                return Err("当前暂无可用更新".to_string());
            };
            {
                let mut dl = state.update_download_progress.write().unwrap();
                if dl.is_some() {
                    return Err("更新正在下载中".to_string());
                }
                *dl = Some(crate::updater::UpdateDownloadProgress {
                    version: upd.version.clone(),
                    downloaded_bytes: 0,
                    total_bytes: upd.size,
                    stage: "正在连接下载…".to_string(),
                });
            }
            state.update_cancel.store(false, Ordering::Relaxed);
            push_snapshot(&state);
            let mirror = state.config.read().unwrap().model_mirror_prefix.clone();
            let st = state.clone();
            thread::spawn(move || {
                let mut last_push = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(1))
                    .unwrap_or_else(std::time::Instant::now);
                let mut last_stage = String::new();
                let res = download_and_verify_installer(&upd, &mirror, &st.update_cancel, |p| {
                    let stage_changed = p.stage != last_stage;
                    if stage_changed {
                        last_stage = p.stage.clone();
                    }
                    *st.update_download_progress.write().unwrap() = Some(p);
                    if stage_changed || last_push.elapsed() >= std::time::Duration::from_millis(200)
                    {
                        last_push = std::time::Instant::now();
                        push_snapshot(&st);
                    }
                });
                *st.update_download_progress.write().unwrap() = None;
                push_snapshot(&st);
                match res {
                    Ok(exe_path) => {
                        push_toast("校验通过，正在启动安装程序…");
                        let launch_res = crate::updater::try_trigger_silent_update_task(&upd, &exe_path)
                            .or_else(|_| launch_windows_installer(&exe_path));
                        match launch_res {
                            Ok(()) => {
                                st.log(format!("已启动更新安装程序：{}", exe_path.display()));
                                webview_window::request_quit_main_loop();
                            }
                            Err(e) => {
                                push_toast(format!("启动安装程序失败：{e}"));
                                push_snapshot(&st);
                            }
                        }
                    }
                    Err(e) => {
                        push_toast(format!("更新下载失败：{e}"));
                        push_snapshot(&st);
                    }
                }
            });
            Ok(json!({}))
        }
        "pull_large_now" => {
            let st = state.clone();
            push_toast("正在按需下载远端大文件…");
            thread::spawn(move || {
                let ep = st.sc_endpoint();
                let max_b = st.config.read().unwrap().sc_auto_sync_max_bytes;
                let cache_dir = st.sc_cache_dir();
                let skip = std::collections::HashSet::new();
                match SyncClipboardClient::new(ep, max_b)
                    .and_then(|c| c.pull(None, true, &cache_dir, &skip, true))
                {
                    Ok(PullOutcome::Attachment {
                        payload,
                        local_file,
                        hash,
                        ..
                    }) => {
                        st.mark_pulled_hash(&hash);
                        let name = local_file
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("file.bin")
                            .to_string();
                        let size = fs::metadata(&local_file)
                            .map(|m| m.len())
                            .unwrap_or(payload.size);
                        let dl = PathBuf::from(&st.config.read().unwrap().downloads_dir);
                        let _ = fs::create_dir_all(&dl);
                        let dest = unique_download_path(&dl, &name);
                        let _ = fs::copy(&local_file, &dest);
                        let saved_name = dest
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&name)
                            .to_string();
                        *st.pending_large.write().unwrap() = None;
                        *st.cached_attachment.write().unwrap() = Some(CachedAttachment {
                            file_name: saved_name.clone(),
                            local_path: local_file.to_string_lossy().to_string(),
                            size,
                            is_image: payload.is_image(),
                            hash,
                            updated_at_ms: now_ms(),
                        });
                        push_toast(format!("已下载大文件：{saved_name}"));
                    }
                    Ok(_) => push_toast("远端暂无待下载大文件"),
                    Err(e) => push_toast(format!("下载失败：{e}")),
                }
                push_snapshot(&st);
            });
            Ok(json!({}))
        }
        _ => Err(format!("未知指令：{cmd}")),
    }
}

const PEER_ONLINE_WINDOW_MS: u64 = 10 * 60 * 1000;
const PEER_CONNECTION_TTL_MS: u64 = 30 * 60 * 1000;

fn is_valid_http_or_https_url(raw: &str) -> bool {
    let Ok(u) = url::Url::parse(raw.trim()) else {
        return false;
    };
    matches!(u.scheme(), "http" | "https") && u.host().is_some()
}

fn is_dangerous_executable_path(path: &std::path::Path) -> bool {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "exe"
            | "bat"
            | "cmd"
            | "ps1"
            | "vbs"
            | "js"
            | "jse"
            | "wsf"
            | "msi"
            | "msp"
            | "lnk"
            | "scr"
            | "com"
            | "pif"
            | "hta"
            | "reg"
    )
}

fn unique_download_path(dir: &std::path::Path, file_name: &str) -> PathBuf {
    let safe = crate::sync_clipboard::sanitize_attachment_name(file_name);
    let candidate = dir.join(&safe);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match safe.rfind('.') {
        Some(i) if i > 0 => (&safe[..i], &safe[i..]),
        _ => (safe.as_str(), ""),
    };
    for idx in 1..1000 {
        let p = dir.join(format!("{stem}_{idx}{ext}"));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{stem}_{}{ext}", now_ms()))
}

fn prune_old_outbox_files(dir: &std::path::Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let cutoff = std::time::Duration::from_secs(24 * 60 * 60);
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        if let Ok(meta) = fs::metadata(&p) {
            if let Ok(modified) = meta.modified() {
                if modified.elapsed().map(|d| d > cutoff).unwrap_or(false) {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

fn ensure_peer_connected(
    state: &Arc<AppState>,
    peer_id: &str,
) -> Result<crate::transfer_chat::PeerConnectionState, String> {
    let now = now_ms();
    let st_opt = state.peer_states.read().unwrap().get(peer_id).cloned();
    match st_opt {
        Some(st) if st.connected && now.saturating_sub(st.last_connected_ms) <= PEER_CONNECTION_TTL_MS => {
            Ok(st)
        }
        _ => Err("请先与目标设备建立连接后再发送".to_string()),
    }
}

fn send_paths_to_peer(state: &Arc<AppState>, peer_id: &str, files: Vec<String>) {
    if let Err(msg) = ensure_peer_connected(state, peer_id) {
        push_toast(&msg);
        return;
    }
    let cfg = state.config.read().unwrap().clone();
    let peer = state
        .nodes
        .read()
        .unwrap()
        .iter()
        .find(|n| n.node_id == peer_id)
        .cloned();
    let active_ep = state
        .peer_states
        .read()
        .unwrap()
        .get(peer_id)
        .map(|s| s.active_endpoint.clone())
        .unwrap_or_default();
    let mut sent_ok = 0usize;
    for raw_path in files {
        let p = std::path::Path::new(&raw_path);
        if !p.is_file() {
            continue;
        }
        let fname = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file.bin")
            .to_string();
        let fsize = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if fsize > crate::config::MAX_TRANSFER_FILE_BYTES {
            push_toast(format!("单个文件不能超过 256 MB：{fname}"));
            continue;
        }
        let (mime, is_img) = crate::transfer_chat::guess_mime_and_is_image(&fname);
        let now = now_ms();
        let msg_id = format!("f_{now}_{sent_ok}");
        let msg = crate::transfer_chat::TransferChatMessage {
            id: msg_id.clone(),
            peer_node_id: peer_id.to_string(),
            sender_node_id: cfg.device_id.clone(),
            sender_name: cfg.display_name.clone(),
            direction: "out".to_string(),
            kind: if is_img { "image" } else { "file" }.to_string(),
            text: String::new(),
            file_name: fname.clone(),
            file_size: fsize,
            mime_type: mime.clone(),
            local_path: raw_path.clone(),
            remote_path: String::new(),
            transport: "direct".to_string(),
            status: "sending".to_string(),
            timestamp_ms: now,
        };
        if let Ok(mut chat) = state.transfer_chat.lock() {
            chat.append_message(msg.clone(), false);
        }
        push_snapshot(state);

        let mut direct_ok = false;
        if let Some(ref peer_node) = peer {
            if !peer_node.direct_token.is_empty() {
                let mut eps = Vec::new();
                if !active_ep.is_empty() {
                    eps.push(active_ep.clone());
                }
                for ep in &peer_node.direct_endpoints {
                    if !ep.is_empty() && !eps.contains(ep) {
                        eps.push(ep.clone());
                    }
                }
                let meta = crate::direct_transfer::DirectFileMeta {
                    id: msg_id.clone(),
                    from_node_id: cfg.device_id.clone(),
                    from_display_name: cfg.display_name.clone(),
                    kind: msg.kind.clone(),
                    file_name: fname.clone(),
                    mime_type: mime.clone(),
                    timestamp_ms: now,
                };
                for ep in eps {
                    if crate::direct_transfer::send_file_direct(&ep, &peer_node.direct_token, p, &meta).is_ok() {
                        direct_ok = true;
                        state.peer_states.write().unwrap().insert(
                            peer_id.to_string(),
                            crate::transfer_chat::PeerConnectionState {
                                connected: true,
                                transport: "direct".to_string(),
                                active_endpoint: ep,
                                last_connected_ms: now,
                            },
                        );
                        break;
                    }
                }
            }
        }

        if direct_ok {
            if let Ok(mut chat) = state.transfer_chat.lock() {
                chat.update_message_status(peer_id, &msg_id, "sent", Some("direct"));
            }
            sent_ok += 1;
        } else {
            let hub_ep = state.transfer_hub_endpoint();
            let meta = crate::direct_transfer::DirectFileMeta {
                id: msg_id.clone(),
                from_node_id: cfg.device_id.clone(),
                from_display_name: cfg.display_name.clone(),
                kind: msg.kind.clone(),
                file_name: fname.clone(),
                mime_type: mime.clone(),
                timestamp_ms: now,
            };
            match crate::transfer_hub::send_file_relay(
                &hub_ep,
                &cfg.device_id,
                peer_id,
                p,
                &meta,
            ) {
                Ok(()) => {
                    if let Ok(mut chat) = state.transfer_chat.lock() {
                        chat.update_message_status(peer_id, &msg_id, "sent", Some("relay"));
                    }
                    sent_ok += 1;
                }
                Err(e) => {
                    if let Ok(mut chat) = state.transfer_chat.lock() {
                        chat.update_message_status(peer_id, &msg_id, "failed", None);
                    }
                    push_toast(format!("发送 {fname} 失败：{e}"));
                }
            }
        }
        push_snapshot(state);
    }
    if sent_ok > 0 {
        push_toast(format!("已发送 {sent_ok} 个文件"));
    }
}
