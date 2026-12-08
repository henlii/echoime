/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::{is_valid_device_id, MAX_MANUAL_DOWNLOAD_BYTES};
use crate::rime_sync::sync_rime_webdav;
use crate::state::AppState;
use crate::sync_clipboard::{now_ms, sanitize_attachment_name, CachedAttachment, PullOutcome, SyncClipboardClient};
use crate::transfer::TransferEngine;
use crate::webdav::WebDavClient;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const INDEX_HTML: &str = include_str!("../ui/index.html");

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SafeConfigView {
    server_primary_url: String,
    server_backup_url: String,
    server_username: String,
    server_has_password: bool,
    use_separate_endpoints: bool,

    sc_enabled: bool,
    sc_primary_url: String,
    sc_backup_url: String,
    sc_username: String,
    sc_has_password: bool,
    sc_auto_push: bool,
    sc_poll_interval_sec: u64,
    sc_download_files: bool,
    sc_auto_sync_max_bytes: u64,

    rime_enabled: bool,
    rime_primary_url: String,
    rime_backup_url: String,
    rime_username: String,
    rime_has_password: bool,
    device_id: String,
    display_name: String,
    rime_sync_interval_min: u64,
    weasel_deployer_path: String,
    rime_sync_dir: String,
    inbox_poll_interval_sec: u64,
    downloads_dir: String,
    ui_port: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigPatch {
    server_primary_url: Option<String>,
    server_backup_url: Option<String>,
    server_username: Option<String>,
    server_password: Option<String>,
    use_separate_endpoints: Option<bool>,

    sc_enabled: Option<bool>,
    sc_primary_url: Option<String>,
    sc_backup_url: Option<String>,
    sc_username: Option<String>,
    sc_password: Option<String>,
    sc_auto_push: Option<bool>,
    sc_poll_interval_sec: Option<u64>,
    sc_download_files: Option<bool>,

    rime_enabled: Option<bool>,
    rime_primary_url: Option<String>,
    rime_backup_url: Option<String>,
    rime_username: Option<String>,
    rime_password: Option<String>,
    device_id: Option<String>,
    display_name: Option<String>,
    rime_sync_interval_min: Option<u64>,
    weasel_deployer_path: Option<String>,
    rime_sync_dir: Option<String>,
    inbox_poll_interval_sec: Option<u64>,
    downloads_dir: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PathPayload {
    remote_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendLocalPayload {
    paths: Vec<String>,
    target_node_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueueSendPayload {
    paths: Vec<String>,
}

pub fn start_web_ui_server(state: Arc<AppState>) {
    let port = state.config.read().unwrap().ui_port;
    let addr = format!("127.0.0.1:{port}");
    let server = match Server::http(&addr) {
        Ok(s) => s,
        Err(e) => {
            state.log(format!("本地管理服务绑定 {addr} 失败：{e}"));
            return;
        }
    };
    state.log(format!("本地管理面板已监听 http://{addr}/"));

    for req in server.incoming_requests() {
        if state.shutdown.load(Ordering::Relaxed) {
            break;
        }
        let st = state.clone();
        std::thread::spawn(move || handle_request(st, req));
    }
}

fn is_loopback_origin(val: &str, expected_port: u16) -> bool {
    let Ok(u) = url::Url::parse(val.trim()) else {
        return false;
    };
    if u.scheme() != "http" {
        return false;
    }
    let host_ok = matches!(u.host_str(), Some("127.0.0.1") | Some("localhost"));
    host_ok && u.port_or_known_default() == Some(expected_port)
}

fn has_valid_auth(req: &Request, expected_token: &str) -> bool {
    for h in req.headers() {
        let field = h.field.as_str().as_str();
        if field.eq_ignore_ascii_case("x-echoime-token") && h.value.as_str().trim() == expected_token {
            return true;
        }
        if field.eq_ignore_ascii_case("cookie") {
            for part in h.value.as_str().split(';') {
                if let Some(val) = part.trim().strip_prefix("echoime_token=") {
                    if val.trim() == expected_token {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn check_origin(req: &Request, expected_port: u16) -> bool {
    for h in req.headers() {
        let field = h.field.as_str().as_str();
        if field.eq_ignore_ascii_case("origin") && !is_loopback_origin(h.value.as_str(), expected_port) {
            return false;
        }
    }
    true
}

fn json_resp(code: u16, body: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let mut resp = Response::from_data(bytes).with_status_code(StatusCode(code));
    if let Ok(h) = Header::from_bytes("Content-Type", "application/json; charset=utf-8") {
        resp.add_header(h);
    }
    if let Ok(h) = Header::from_bytes("Cache-Control", "no-store") {
        resp.add_header(h);
    }
    resp
}

fn handle_request(state: Arc<AppState>, mut req: Request) {
    let ui_port = state.config.read().unwrap().ui_port;
    if !check_origin(&req, ui_port) {
        let _ = req.respond(json_resp(403, serde_json::json!({"error": "Forbidden origin"})));
        return;
    }

    let full_url = req.url().to_string();
    let (path, query) = full_url.split_once('?').unwrap_or((&full_url, ""));

    // Serve root HTML (validate ?token=... or existing cookie)
    if req.method() == &Method::Get && (path == "/" || path == "/index.html") {
        let query_token = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("token="))
            .unwrap_or("");
        let authorized = query_token == state.session_token || has_valid_auth(&req, &state.session_token);
        if !authorized {
            let _ = req.respond(
                Response::from_string("EchoIME Companion: 请从系统托盘或开始菜单打开管理面板。")
                    .with_status_code(StatusCode(401)),
            );
            return;
        }
        let mut resp = Response::from_string(INDEX_HTML);
        if let Ok(h) = Header::from_bytes("Content-Type", "text/html; charset=utf-8") {
            resp.add_header(h);
        }
        if let Ok(h) = Header::from_bytes(
            "Set-Cookie",
            format!(
                "echoime_token={}; HttpOnly; SameSite=Strict; Path=/",
                state.session_token
            ),
        ) {
            resp.add_header(h);
        }
        let _ = req.respond(resp);
        return;
    }

    // All /api/* require valid auth token
    if !has_valid_auth(&req, &state.session_token) {
        let _ = req.respond(json_resp(401, serde_json::json!({"error": "Unauthorized"})));
        return;
    }

    match (req.method(), path) {
        (&Method::Get, "/api/status") => {
            let snap = state.snapshot();
            let _ = req.respond(json_resp(200, serde_json::to_value(snap).unwrap_or_default()));
        }
        (&Method::Get, "/api/config") => {
            let cfg = state.config.read().unwrap().clone();
            let view = SafeConfigView {
                server_primary_url: cfg.server_primary_url,
                server_backup_url: cfg.server_backup_url,
                server_username: cfg.server_username,
                server_has_password: !cfg.server_password.is_empty(),
                use_separate_endpoints: cfg.use_separate_endpoints,
                sc_enabled: cfg.sc_enabled,
                sc_primary_url: cfg.sc_primary_url,
                sc_backup_url: cfg.sc_backup_url,
                sc_username: cfg.sc_username,
                sc_has_password: !cfg.sc_password.is_empty(),
                sc_auto_push: cfg.sc_auto_push,
                sc_poll_interval_sec: cfg.sc_poll_interval_sec,
                sc_download_files: cfg.sc_download_files,
                sc_auto_sync_max_bytes: cfg.sc_auto_sync_max_bytes,
                rime_enabled: cfg.rime_enabled,
                rime_primary_url: cfg.rime_primary_url,
                rime_backup_url: cfg.rime_backup_url,
                rime_username: cfg.rime_username,
                rime_has_password: !cfg.rime_password.is_empty(),
                device_id: cfg.device_id,
                display_name: cfg.display_name,
                rime_sync_interval_min: cfg.rime_sync_interval_min,
                weasel_deployer_path: cfg.weasel_deployer_path,
                rime_sync_dir: cfg.rime_sync_dir,
                inbox_poll_interval_sec: cfg.inbox_poll_interval_sec,
                downloads_dir: cfg.downloads_dir,
                ui_port: cfg.ui_port,
            };
            let _ = req.respond(json_resp(200, serde_json::to_value(view).unwrap_or_default()));
        }
        (&Method::Put, "/api/config") => {
            let mut body = String::new();
            let _ = req.as_reader().take(256 * 1024).read_to_string(&mut body);
            match serde_json::from_str::<ConfigPatch>(&body) {
                Ok(patch) => {
                    let mut cfg = state.config.write().unwrap();
                    if let Some(v) = patch.server_primary_url { cfg.server_primary_url = v.trim().to_string(); }
                    if let Some(v) = patch.server_backup_url { cfg.server_backup_url = v.trim().to_string(); }
                    if let Some(v) = patch.server_username { cfg.server_username = v.trim().to_string(); }
                    if let Some(v) = patch.server_password {
                        if !v.is_empty() { cfg.server_password = v; }
                    }
                    if let Some(v) = patch.use_separate_endpoints { cfg.use_separate_endpoints = v; }
                    if let Some(v) = patch.sc_enabled { cfg.sc_enabled = v; }
                    if let Some(v) = patch.sc_primary_url { cfg.sc_primary_url = v.trim().to_string(); }
                    if let Some(v) = patch.sc_backup_url { cfg.sc_backup_url = v.trim().to_string(); }
                    if let Some(v) = patch.sc_username { cfg.sc_username = v.trim().to_string(); }
                    if let Some(v) = patch.sc_password {
                        if !v.is_empty() { cfg.sc_password = v; }
                    }
                    if let Some(v) = patch.sc_auto_push { cfg.sc_auto_push = v; }
                    if let Some(v) = patch.sc_poll_interval_sec { cfg.sc_poll_interval_sec = v; }
                    if let Some(v) = patch.sc_download_files { cfg.sc_download_files = v; }

                    if let Some(v) = patch.rime_enabled { cfg.rime_enabled = v; }
                    if let Some(v) = patch.rime_primary_url { cfg.rime_primary_url = v.trim().to_string(); }
                    if let Some(v) = patch.rime_backup_url { cfg.rime_backup_url = v.trim().to_string(); }
                    if let Some(v) = patch.rime_username { cfg.rime_username = v.trim().to_string(); }
                    if let Some(v) = patch.rime_password {
                        if !v.is_empty() { cfg.rime_password = v; }
                    }
                    if let Some(v) = patch.device_id {
                        if is_valid_device_id(&v) {
                            cfg.device_id = v.trim().to_string();
                        }
                    }
                    if let Some(v) = patch.display_name { cfg.display_name = v.trim().to_string(); }
                    if let Some(v) = patch.rime_sync_interval_min { cfg.rime_sync_interval_min = v; }
                    if let Some(v) = patch.weasel_deployer_path { cfg.weasel_deployer_path = v.trim().to_string(); }
                    if let Some(v) = patch.rime_sync_dir { cfg.rime_sync_dir = v.trim().to_string(); }
                    if let Some(v) = patch.inbox_poll_interval_sec { cfg.inbox_poll_interval_sec = v; }
                    if let Some(v) = patch.downloads_dir { cfg.downloads_dir = v.trim().to_string(); }
                    cfg.resolve_defaults();
                    match cfg.save_atomic(&state.config_path) {
                        Ok(()) => {
                            state.log("配置已保存");
                            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true})));
                        }
                        Err(e) => {
                            let _ = req.respond(json_resp(500, serde_json::json!({"error": e})));
                        }
                    }
                }
                Err(e) => {
                    let _ = req.respond(json_resp(400, serde_json::json!({"error": format!("配置格式无效：{e}")})));
                }
            }
        }
        (&Method::Post, "/api/server/test") => {
            let ep = state.unified_endpoint();
            if !ep.is_configured() {
                let _ = req.respond(json_resp(400, serde_json::json!({"error": "请先配置同步服务器主地址"})));
                return;
            }
            let failover = crate::failover::EndpointFailover::new(ep.clone());
            let client = reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(8))
                .build();
            let health_res = client.ok().map(|c| {
                failover.execute(
                    |base_url| {
                        let url = format!("{}/api/v1/health", base_url.trim_end_matches('/'));
                        let mut rb = c.get(&url);
                        if let Some(auth) = ep.basic_auth_header() {
                            rb = rb.header("Authorization", auth);
                        }
                        rb.send().map_err(|e| crate::failover::SyncError::Retryable(e.to_string()))
                    },
                    |resp, endpoint, used_backup| {
                        let code = resp.status().as_u16();
                        match code {
                            200 => {
                                let body = resp.text().unwrap_or_default();
                                let has_sse = body.contains("\"sse\"");
                                let route = if used_backup { "备用地址" } else { "主地址" };
                                let detail = if has_sse { "统一同步服务，支持实时推送" } else { "统一同步服务" };
                                Ok(Some(format!("连接成功（{route}：{endpoint}，{detail}）")))
                            }
                            401 | 403 => Err(crate::failover::SyncError::NonRetryable(format!(
                                "认证失败（HTTP {code}），请检查账号密码或令牌"
                            ))),
                            404 | 405 => Ok(None),
                            400..=499 => Err(crate::failover::SyncError::NonRetryable(format!(
                                "服务端拒绝请求（HTTP {code}）"
                            ))),
                            _ => Err(crate::failover::SyncError::Retryable(format!("HTTP {code}"))),
                        }
                    },
                )
            });
            match health_res {
                Some(Ok(att)) => {
                    if let Some(msg) = att.value {
                        state.sc_healthy.store(true, Ordering::Relaxed);
                        state.webdav_healthy.store(true, Ordering::Relaxed);
                        *state.sc_status.write().unwrap() = msg.clone();
                        *state.rime_status.write().unwrap() = msg.clone();
                        let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                    } else {
                        // 兼容第三方服务端回退测试
                        let max_b = state.config.read().unwrap().sc_auto_sync_max_bytes;
                        let sc_ok = SyncClipboardClient::new(ep.clone(), max_b)
                            .and_then(|c| c.test_connection());
                        let dav_ok = WebDavClient::new(ep).and_then(|c| c.test_connection());
                        let mut parts = Vec::new();
                        if let Ok((_, _, c)) = &sc_ok {
                            state.sc_healthy.store(true, Ordering::Relaxed);
                            parts.push(format!("剪贴板 HTTP {c}"));
                        }
                        if let Ok(m) = &dav_ok {
                            state.webdav_healthy.store(true, Ordering::Relaxed);
                            parts.push(format!("WebDAV HTTP {}", m.http_code));
                        }
                        if !parts.is_empty() {
                            let msg = format!("连接成功（兼容模式：{}）", parts.join(" / "));
                            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                        } else {
                            let err = sc_ok.err().or_else(|| dav_ok.err())
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "连接失败".to_string());
                            let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("连接失败：{err}")})));
                        }
                    }
                }
                Some(Err(e)) => {
                    state.sc_healthy.store(false, Ordering::Relaxed);
                    state.webdav_healthy.store(false, Ordering::Relaxed);
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("连接失败：{e}")})));
                }
                None => {
                    let _ = req.respond(json_resp(500, serde_json::json!({"error": "初始化 HTTP 客户端失败"})));
                }
            }
        }
        (&Method::Post, "/api/sc/test") => {
            let ep = state.sc_endpoint();
            let max_b = state.config.read().unwrap().sc_auto_sync_max_bytes;
            match SyncClipboardClient::new(ep, max_b).and_then(|c| c.test_connection()) {
                Ok((endpoint, used_backup, code)) => {
                    state.sc_healthy.store(true, Ordering::Relaxed);
                    let route = if used_backup { "备用地址" } else { "主地址" };
                    let msg = format!("连接成功（{route}：{endpoint}，HTTP {code}）");
                    *state.sc_status.write().unwrap() = msg.clone();
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                }
                Err(e) => {
                    state.sc_healthy.store(false, Ordering::Relaxed);
                    let msg = format!("连接失败：{e}");
                    *state.sc_status.write().unwrap() = msg.clone();
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": msg})));
                }
            }
        }
        (&Method::Post, "/api/sc/pull") | (&Method::Post, "/api/sc/pull-large") => {
            let allow_large = path == "/api/sc/pull-large";
            let ep = state.sc_endpoint();
            let max_b = state.config.read().unwrap().sc_auto_sync_max_bytes;
            let cache_dir = state.sc_cache_dir();
            let skip = std::collections::HashSet::new();
            match SyncClipboardClient::new(ep, max_b)
                .and_then(|c| c.pull(None, true, &cache_dir, &skip, allow_large))
            {
                Ok(outcome) => {
                    state.sc_healthy.store(true, Ordering::Relaxed);
                    let msg = match outcome {
                        PullOutcome::NotModified { .. } => "剪贴板无新内容".to_string(),
                        PullOutcome::Empty { .. } => "远端剪贴板为空".to_string(),
                        PullOutcome::Text { text, hash, .. } => {
                            state.mark_pulled_hash(&hash);
                            crate::platform::write_clipboard_text(&text);
                            format!("已拉取文本（{} 字符）", text.chars().count())
                        }
                        PullOutcome::Attachment { payload, local_file, hash, .. } => {
                            state.mark_pulled_hash(&hash);
                            if payload.is_image() {
                                crate::platform::write_clipboard_image_file(&local_file);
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
                            if allow_large {
                                *state.pending_large.write().unwrap() = None;
                                // Copy large file to Downloads\EchoIME as well
                                let dl = PathBuf::from(&state.config.read().unwrap().downloads_dir);
                                let _ = fs::create_dir_all(&dl);
                                let _ = fs::copy(&local_file, dl.join(&name));
                            }
                            format!("已拉取附件：{name}（{size} B）")
                        }
                        PullOutcome::SkippedOversize { pending, .. } => {
                            let msg = format!("远端文件 {} 超过 10 MB，已静默跳过", pending.data_name);
                            *state.pending_large.write().unwrap() = Some(pending);
                            msg
                        }
                        PullOutcome::SkippedByHash { .. } => "已是最新内容".to_string(),
                    };
                    *state.sc_status.write().unwrap() = msg.clone();
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                }
                Err(e) => {
                    let msg = format!("拉取失败：{e}");
                    *state.sc_status.write().unwrap() = msg.clone();
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": msg})));
                }
            }
        }
        (&Method::Post, "/api/rime/test") => {
            let ep = state.webdav_endpoint();
            match WebDavClient::new(ep).and_then(|c| c.test_connection()) {
                Ok(meta) => {
                    state.webdav_healthy.store(true, Ordering::Relaxed);
                    let route = if meta.used_backup { "备用地址" } else { "主地址" };
                    let msg = format!("WebDAV 连接成功（{route}：{}，HTTP {}）", meta.endpoint, meta.http_code);
                    *state.rime_status.write().unwrap() = msg.clone();
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                }
                Err(e) => {
                    state.webdav_healthy.store(false, Ordering::Relaxed);
                    let msg = format!("WebDAV 连接失败：{e}");
                    *state.rime_status.write().unwrap() = msg.clone();
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": msg})));
                }
            }
        }
        (&Method::Post, "/api/rime/sync") => {
            let _guard = state.rime_sync_lock.lock().unwrap();
            let ep = state.webdav_endpoint();
            let cfg = state.config.read().unwrap().clone();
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
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg, "summary": summary})));
                }
                Err(e) => {
                    let msg = format!("词库同步失败：{e}");
                    *state.rime_status.write().unwrap() = msg.clone();
                    state.log(&msg);
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": msg})));
                }
            }
        }
        (&Method::Post, "/api/nodes/refresh") => {
            let ep = state.webdav_endpoint();
            let cfg = state.config.read().unwrap().clone();
            let _ = TransferEngine::announce_self_node(&ep, &cfg.device_id, &cfg.display_name);
            match TransferEngine::discover_nodes(&ep, &cfg.device_id) {
                Ok(nodes) => {
                    state.webdav_healthy.store(true, Ordering::Relaxed);
                    *state.nodes.write().unwrap() = nodes.clone();
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "nodes": nodes})));
                }
                Err(e) => {
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("刷新节点失败：{e}")})));
                }
            }
        }
        (&Method::Post, "/api/inbox/refresh") => {
            let ep = state.webdav_endpoint();
            let self_id = state.config.read().unwrap().device_id.clone();
            match TransferEngine::list_incoming(&ep, &self_id) {
                Ok(list) => {
                    state.webdav_healthy.store(true, Ordering::Relaxed);
                    *state.incoming.write().unwrap() = list.clone();
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "incoming": list})));
                }
                Err(e) => {
                    let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("刷新收件箱失败：{e}")})));
                }
            }
        }
        (&Method::Post, "/api/transfer/upload") => {
            // Raw streaming upload: query ?target=<nodeId|__shared__>&name=<encoded_filename>
            let target = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("target="))
                .unwrap_or("__shared__");
            let raw_name = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("name="))
                .unwrap_or("upload.bin");
            let decoded_name = url::form_urlencoded::parse(format!("n={raw_name}").as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
                .unwrap_or_else(|| "upload.bin".to_string());
            let safe_name = sanitize_attachment_name(&decoded_name);

            let stage_dir = crate::config::data_dir().join("stage");
            let _ = fs::create_dir_all(&stage_dir);
            let tmp_path = stage_dir.join(format!("up_{}.tmp", now_ms()));
            let write_res = (|| -> Result<u64, String> {
                let mut f = File::create(&tmp_path).map_err(|e| e.to_string())?;
                let mut total = 0u64;
                let mut buf = [0u8; 32 * 1024];
                let reader = req.as_reader();
                loop {
                    let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
                    if n == 0 {
                        break;
                    }
                    total += n as u64;
                    if total > MAX_MANUAL_DOWNLOAD_BYTES {
                        return Err("单文件超出 100 MB 上限".to_string());
                    }
                    f.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                }
                f.flush().ok();
                Ok(total)
            })();

            match write_res {
                Ok(bytes) => {
                    let ep = state.webdav_endpoint();
                    let target_opt = if target == "__shared__" || target.is_empty() {
                        None
                    } else {
                        Some(target)
                    };
                    let res = TransferEngine::send_file_to_target(&ep, &tmp_path, &safe_name, target_opt);
                    let _ = fs::remove_file(&tmp_path);
                    match res {
                        Ok((uploaded, _, used_backup)) => {
                            let route = if used_backup { "备用" } else { "主" };
                            let msg = format!("已发送 {uploaded}（{bytes} B，{route}端点）");
                            state.log(&msg);
                            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                        }
                        Err(e) => {
                            let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("发送失败：{e}")})));
                        }
                    }
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp_path);
                    let _ = req.respond(json_resp(400, serde_json::json!({"error": e})));
                }
            }
        }
        (&Method::Post, "/api/transfer/send-local") => {
            let mut body = String::new();
            let _ = req.as_reader().take(128 * 1024).read_to_string(&mut body);
            match serde_json::from_str::<SendLocalPayload>(&body) {
                Ok(payload) => {
                    let ep = state.webdav_endpoint();
                    let target_opt = payload.target_node_id.as_deref();
                    let mut sent = Vec::new();
                    for p_str in &payload.paths {
                        let p = Path::new(p_str);
                        if !p.is_file() {
                            continue;
                        }
                        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("file.bin");
                        match TransferEngine::send_file_to_target(&ep, p, name, target_opt) {
                            Ok((n, _, _)) => sent.push(n),
                            Err(e) => {
                                let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("发送 {name} 失败：{e}")})));
                                return;
                            }
                        }
                    }
                    state.queued_send_files.lock().unwrap().clear();
                    let msg = format!("已发送 {} 个文件", sent.len());
                    state.log(&msg);
                    let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg})));
                }
                Err(e) => {
                    let _ = req.respond(json_resp(400, serde_json::json!({"error": e.to_string()})));
                }
            }
        }
        (&Method::Post, "/api/queue-send") => {
            let mut body = String::new();
            let _ = req.as_reader().take(64 * 1024).read_to_string(&mut body);
            if let Ok(payload) = serde_json::from_str::<QueueSendPayload>(&body) {
                let mut q = state.queued_send_files.lock().unwrap();
                for p in payload.paths {
                    if !q.contains(&p) {
                        q.push(p);
                    }
                }
            }
            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true})));
        }
        (&Method::Post, "/api/transfer/download") => {
            let mut body = String::new();
            let _ = req.as_reader().take(16 * 1024).read_to_string(&mut body);
            match serde_json::from_str::<PathPayload>(&body) {
                Ok(p) => {
                    let ep = state.webdav_endpoint();
                    let dl_dir = PathBuf::from(&state.config.read().unwrap().downloads_dir);
                    match TransferEngine::download_remote_file(&ep, &p.remote_path, &dl_dir) {
                        Ok((dest, bytes)) => {
                            let msg = format!("已下载到 {}（{bytes} B）", dest.display());
                            state.log(&msg);
                            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "message": msg, "path": dest.to_string_lossy()})));
                        }
                        Err(e) => {
                            let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("下载失败：{e}")})));
                        }
                    }
                }
                Err(e) => {
                    let _ = req.respond(json_resp(400, serde_json::json!({"error": e.to_string()})));
                }
            }
        }
        (&Method::Post, "/api/transfer/delete") => {
            let mut body = String::new();
            let _ = req.as_reader().take(16 * 1024).read_to_string(&mut body);
            match serde_json::from_str::<PathPayload>(&body) {
                Ok(p) => {
                    let ep = state.webdav_endpoint();
                    match TransferEngine::delete_remote_file(&ep, &p.remote_path) {
                        Ok(()) => {
                            state.log(format!("已删除远端文件 {}", p.remote_path));
                            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true})));
                        }
                        Err(e) => {
                            let _ = req.respond(json_resp(502, serde_json::json!({"error": format!("删除失败：{e}")})));
                        }
                    }
                }
                Err(e) => {
                    let _ = req.respond(json_resp(400, serde_json::json!({"error": e.to_string()})));
                }
            }
        }
        (&Method::Post, "/api/open-ui") => {
            crate::native_ui::request_open_window(state.clone(), false);
            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true})));
        }
        (&Method::Post, "/api/open-downloads") => {
            let dl_dir = PathBuf::from(&state.config.read().unwrap().downloads_dir);
            crate::platform::open_folder(&dl_dir);
            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true})));
        }
        (&Method::Post, "/api/toggle-pause") => {
            let prev = state.paused.fetch_xor(true, Ordering::Relaxed);
            let _ = req.respond(json_resp(200, serde_json::json!({"ok": true, "paused": !prev})));
        }
        _ => {
            let _ = req.respond(json_resp(404, serde_json::json!({"error": "Not Found"})));
        }
    }
}
