/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::MAX_MANUAL_DOWNLOAD_BYTES;
use crate::direct_transfer::DirectFileMeta;
use crate::failover::EndpointConfig;
use crate::platform;
use crate::settings_bridge;
use crate::state::AppState;
use crate::sync_clipboard::{now_ms, sanitize_attachment_name};
use crate::transfer::SyncNetworkNode;
use crate::transfer_chat::{guess_mime_and_is_image, PeerConnectionState, TransferChatMessage};
use crate::webview_window;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_CONCURRENT_RELAY_DOWNLOADS: usize = 8;
static ACTIVE_RELAY_DOWNLOADS: AtomicUsize = AtomicUsize::new(0);

fn is_valid_stream_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPeerInfo {
    pub node_id: String,
    pub display_name: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    #[serde(default = "default_app")]
    pub app: String,
    #[serde(default)]
    pub direct_endpoints: Vec<String>,
    #[serde(default)]
    pub direct_token: String,
    #[serde(default)]
    pub connected_at_ms: u64,
    #[serde(default)]
    pub protocol_version: u32,
}

fn default_platform() -> String {
    "unknown".to_string()
}

fn default_app() -> String {
    "EchoIME".to_string()
}

impl HubPeerInfo {
    pub fn into_network_node(self, now: u64) -> SyncNetworkNode {
        SyncNetworkNode {
            node_id: self.node_id,
            display_name: self.display_name,
            platform: self.platform,
            app: self.app,
            last_seen_ms: now,
            discovered_from_rime: false,
            direct_endpoints: self.direct_endpoints,
            direct_token: self.direct_token,
            protocol_version: self.protocol_version.max(2),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSignalRequest {
    pub from_node_id: String,
    pub from_display_name: String,
    #[serde(default)]
    pub from_platform: String,
    #[serde(default)]
    pub from_endpoints: Vec<String>,
    #[serde(default)]
    pub from_token: String,
    pub to_node_id: String,
    pub kind: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubRelayOfferEvent {
    pub stream_id: String,
    pub from_node_id: String,
    #[serde(default)]
    pub from_display_name: String,
    pub meta_b64: String,
    pub content_length: u64,
}

#[derive(Debug, Deserialize)]
struct PeersResponse {
    #[serde(default)]
    peers: Vec<HubPeerInfo>,
}

fn candidate_bases(ep: &EndpointConfig) -> Vec<String> {
    let mut out = Vec::new();
    let p = ep.primary_url.trim().trim_end_matches('/').to_string();
    if !p.is_empty() {
        out.push(p);
    }
    if let Some(ref b) = ep.backup_url {
        let bt = b.trim().trim_end_matches('/').to_string();
        if !bt.is_empty() && !out.contains(&bt) {
            out.push(bt);
        }
    }
    out
}

fn short_client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败：{e}"))
}

fn extract_error_msg(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = v.get("error").and_then(|x| x.as_str()) {
            if !msg.trim().is_empty() {
                return msg.trim().to_string();
            }
        }
    }
    match status {
        401 | 403 => "服务端认证失败，请检查同步账号或令牌".to_string(),
        404 => "对端未在线，或当前同步服务端版本不支持实时传输（请升级 echoime-sync-server）".to_string(),
        _ => format!("服务端返回 HTTP {status}"),
    }
}

pub fn fetch_online_peers(
    ep: &EndpointConfig,
    self_id: &str,
) -> Result<Vec<SyncNetworkNode>, String> {
    if !ep.is_configured() {
        return Err("请先配置 EchoIME 同步服务端".to_string());
    }
    let client = short_client(10)?;
    let auth = ep.basic_auth_header();
    let mut last_err = "无法连接同步服务端".to_string();
    for base in candidate_bases(ep) {
        let Ok(mut url) = url::Url::parse(&format!("{base}/api/v1/transfer/peers")) else {
            continue;
        };
        url.query_pairs_mut().append_pair("exclude", self_id);
        let mut rb = client.get(url);
        if let Some(ref a) = auth {
            rb = rb.header("Authorization", a);
        }
        match rb.send() {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let text = resp.text().unwrap_or_default();
                if status == 200 {
                    let parsed: PeersResponse = serde_json::from_str(&text)
                        .map_err(|e| format!("解析在线设备列表失败：{e}"))?;
                    let now = now_ms();
                    let list = parsed
                        .peers
                        .into_iter()
                        .filter(|p| !p.node_id.eq_ignore_ascii_case(self_id))
                        .map(|p| p.into_network_node(now))
                        .collect();
                    return Ok(list);
                } else if matches!(status, 401 | 403 | 404 | 405) {
                    return Err(extract_error_msg(status, &text));
                } else {
                    last_err = extract_error_msg(status, &text);
                }
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(last_err)
}

pub fn update_live_node(
    ep: &EndpointConfig,
    node_id: &str,
    display_name: &str,
    direct_endpoints: &[String],
    direct_token: &str,
) {
    if !ep.is_configured() {
        return;
    }
    let Ok(client) = short_client(6) else {
        return;
    };
    let auth = ep.basic_auth_header();
    let payload = serde_json::json!({
        "nodeId": node_id,
        "displayName": display_name,
        "directEndpoints": direct_endpoints,
        "directToken": direct_token,
    });
    for base in candidate_bases(ep) {
        let mut rb = client
            .post(format!("{base}/api/v1/transfer/update"))
            .json(&payload);
        if let Some(ref a) = auth {
            rb = rb.header("Authorization", a);
        }
        if let Ok(resp) = rb.send() {
            if resp.status().is_success() || resp.status().as_u16() == 404 {
                break;
            }
        }
    }
}

pub fn send_signal(ep: &EndpointConfig, req: &HubSignalRequest) -> Result<(), String> {
    if !ep.is_configured() {
        return Err("请先配置 EchoIME 同步服务端".to_string());
    }
    let client = short_client(12)?;
    let auth = ep.basic_auth_header();
    let mut last_err = "无法连接同步服务端".to_string();
    for base in candidate_bases(ep) {
        let mut rb = client
            .post(format!("{base}/api/v1/transfer/signal"))
            .json(req);
        if let Some(ref a) = auth {
            rb = rb.header("Authorization", a);
        }
        match rb.send() {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let text = resp.text().unwrap_or_default();
                if (200..300).contains(&status) {
                    return Ok(());
                } else if (400..500).contains(&status) {
                    return Err(extract_error_msg(status, &text));
                } else {
                    last_err = extract_error_msg(status, &text);
                }
            }
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(last_err)
}

pub fn send_file_relay(
    ep: &EndpointConfig,
    from_id: &str,
    to_id: &str,
    local_path: &Path,
    meta: &DirectFileMeta,
) -> Result<(), String> {
    if !ep.is_configured() {
        return Err("请先配置 EchoIME 同步服务端".to_string());
    }
    let size = fs::metadata(local_path)
        .map_err(|e| format!("读取本地文件失败：{e}"))?
        .len();
    if size > MAX_MANUAL_DOWNLOAD_BYTES {
        return Err("单个文件不能超过 256 MB".to_string());
    }
    let meta_json =
        serde_json::to_vec(meta).map_err(|e| format!("序列化文件元数据失败：{e}"))?;
    let meta_b64 = STANDARD.encode(meta_json);
    let client = short_client(300)?;
    let auth = ep.basic_auth_header();
    let mut last_err = "无法连接同步服务端".to_string();
    for base in candidate_bases(ep) {
        let file = File::open(local_path).map_err(|e| format!("打开本地文件失败：{e}"))?;
        let mut rb = client
            .post(format!("{base}/api/v1/transfer/relay/send"))
            .header("X-Echo-From", from_id)
            .header("X-Echo-To", to_id)
            .header("X-Echo-Meta", &meta_b64)
            .header("Content-Length", size.to_string())
            .body(reqwest::blocking::Body::sized(file, size));
        if let Some(ref a) = auth {
            rb = rb.header("Authorization", a);
        }
        match rb.send() {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let text = resp.text().unwrap_or_default();
                if (200..300).contains(&status) {
                    return Ok(());
                } else if (400..500).contains(&status) {
                    return Err(extract_error_msg(status, &text));
                } else {
                    last_err = extract_error_msg(status, &text);
                }
            }
            Err(e) => last_err = format!("中转上传失败：{e}"),
        }
    }
    Err(last_err)
}

fn receive_file_relay(
    base_url: &str,
    auth: Option<&str>,
    self_id: &str,
    offer: &HubRelayOfferEvent,
    downloads_dir: &Path,
) -> Result<TransferChatMessage, String> {
    if !is_valid_stream_id(&offer.stream_id) {
        return Err("非法的实时中转流 ID".to_string());
    }
    if offer.content_length > MAX_MANUAL_DOWNLOAD_BYTES {
        return Err("远端文件超过 256 MB 限制".to_string());
    }
    let meta_bytes = STANDARD
        .decode(offer.meta_b64.trim())
        .map_err(|_| "文件元数据解码失败".to_string())?;
    let meta: DirectFileMeta =
        serde_json::from_slice(&meta_bytes).map_err(|_| "文件元数据解析失败".to_string())?;
    let safe_name = sanitize_attachment_name(&meta.file_name);
    let _ = fs::create_dir_all(downloads_dir);
    let mut target = downloads_dir.join(&safe_name);
    if target.exists() {
        let stem = Path::new(&safe_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        let ext = Path::new(&safe_name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let unique = if ext.is_empty() {
            format!("{stem}_{}", now_ms())
        } else {
            format!("{stem}_{}.{ext}", now_ms())
        };
        target = downloads_dir.join(unique);
    }
    let tmp = crate::config::unique_temp_path(&target, "relay");

    let client = short_client(300)?;
    let mut url = url::Url::parse(base_url.trim_end_matches('/'))
        .map_err(|_| "无效的中转服务地址".to_string())?;
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| "中转服务地址不支持路径段拼接".to_string())?;
        segs.pop_if_empty();
        segs.extend(["api", "v1", "transfer", "relay", "recv", &offer.stream_id]);
    }
    let mut rb = client.get(url).header("X-Echo-Node-Id", self_id);
    if let Some(a) = auth {
        rb = rb.header("Authorization", a);
    }
    let mut resp = rb.send().map_err(|e| format!("拉取中转文件失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("拉取中转文件返回 HTTP {}", resp.status().as_u16()));
    }

    let mut out = File::create(&tmp).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        match resp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n as u64);
                if total > MAX_MANUAL_DOWNLOAD_BYTES {
                    drop(out);
                    let _ = fs::remove_file(&tmp);
                    return Err("中转文件超过 256 MB 上限".to_string());
                }
                if let Err(e) = out.write_all(&buf[..n]) {
                    drop(out);
                    let _ = fs::remove_file(&tmp);
                    return Err(format!("写入文件失败：{e}"));
                }
            }
            Err(e) => {
                drop(out);
                let _ = fs::remove_file(&tmp);
                return Err(format!("读取中转流失败：{e}"));
            }
        }
    }
    let _ = out.flush();
    drop(out);
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存文件失败：{e}")
    })?;

    let (guessed_mime, is_img) = guess_mime_and_is_image(&safe_name);
    let kind = if meta.kind == "image" || is_img {
        "image".to_string()
    } else {
        "file".to_string()
    };
    Ok(TransferChatMessage {
        id: meta.id,
        peer_node_id: meta.from_node_id.clone(),
        sender_node_id: meta.from_node_id,
        sender_name: if meta.from_display_name.is_empty() {
            offer.from_display_name.clone()
        } else {
            meta.from_display_name
        },
        direction: "in".to_string(),
        kind,
        text: String::new(),
        file_name: safe_name,
        file_size: total,
        mime_type: if meta.mime_type.is_empty() {
            guessed_mime
        } else {
            meta.mime_type
        },
        local_path: target.to_string_lossy().to_string(),
        remote_path: String::new(),
        transport: "relay".to_string(),
        status: "received".to_string(),
        timestamp_ms: if meta.timestamp_ms == 0 {
            now_ms()
        } else {
            meta.timestamp_ms
        },
    })
}

fn build_stream_url(
    base: &str,
    node_id: &str,
    display_name: &str,
    direct_endpoints: &[String],
    direct_token: &str,
) -> Option<url::Url> {
    let mut url = url::Url::parse(&format!(
        "{}/api/v1/transfer/stream",
        base.trim_end_matches('/')
    ))
    .ok()?;
    let platform = if cfg!(windows) { "windows" } else { "linux" };
    url.query_pairs_mut()
        .append_pair("nodeId", node_id)
        .append_pair("displayName", display_name)
        .append_pair("platform", platform)
        .append_pair("app", "EchoIME")
        .append_pair("directEndpoints", &direct_endpoints.join(","))
        .append_pair("directToken", direct_token);
    Some(url)
}

pub fn transfer_hub_loop(state: Arc<AppState>) {
    let mut backoff_sec = 2u64;
    while !state.shutdown.load(Ordering::Relaxed) {
        state.transfer_hub_reconnect.store(false, Ordering::Relaxed);
        let ep = state.transfer_hub_endpoint();
        if state.paused.load(Ordering::Relaxed) || !ep.is_configured() {
            thread::sleep(Duration::from_secs(3));
            continue;
        }
        let cfg = state.config.read().unwrap().clone();
        let self_id = cfg.device_id.clone();
        let display_name = cfg.display_name.clone();
        let (d_eps, d_tok) = state
            .direct_server
            .read()
            .unwrap()
            .as_ref()
            .map(|d| (d.endpoints.clone(), d.token.clone()))
            .unwrap_or_default();

        let Ok(client) = Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .tcp_keepalive(Some(Duration::from_secs(20)))
            .build()
        else {
            thread::sleep(Duration::from_secs(5));
            continue;
        };

        let auth = ep.basic_auth_header();
        for base in candidate_bases(&ep) {
            if state.shutdown.load(Ordering::Relaxed) {
                return;
            }
            let Some(url) = build_stream_url(&base, &self_id, &display_name, &d_eps, &d_tok) else {
                continue;
            };
            let mut rb = client.get(url).header("Accept", "text/event-stream");
            if let Some(ref a) = auth {
                rb = rb.header("Authorization", a);
            }
            match rb.send() {
                Ok(resp) if resp.status().as_u16() == 200 => {
                    backoff_sec = 2;
                    let reader = BufReader::new(resp);
                    let mut current_event = String::new();
                    for line in reader.lines() {
                        if state.shutdown.load(Ordering::Relaxed)
                            || state.transfer_hub_reconnect.load(Ordering::Relaxed)
                        {
                            break;
                        }
                        let Ok(line) = line else { break };
                        if let Some(ev) = line.strip_prefix("event:") {
                            current_event = ev.trim().to_string();
                        } else if let Some(data) = line.strip_prefix("data:") {
                            let data = data.trim();
                            match current_event.as_str() {
                                "peers" => {
                                    if let Ok(raw_peers) =
                                        serde_json::from_str::<Vec<HubPeerInfo>>(data)
                                    {
                                        let now = now_ms();
                                        let filtered: Vec<SyncNetworkNode> = raw_peers
                                            .into_iter()
                                            .filter(|p| !p.node_id.eq_ignore_ascii_case(&self_id))
                                            .map(|p| p.into_network_node(now))
                                            .collect();
                                        let online_keys: HashSet<String> = filtered
                                            .iter()
                                            .map(|n| n.node_id.to_ascii_lowercase())
                                            .collect();
                                        *state.nodes.write().unwrap() = filtered;
                                        {
                                            let mut ps = state.peer_states.write().unwrap();
                                            for (k, st_val) in ps.iter_mut() {
                                                if !online_keys.contains(&k.to_ascii_lowercase()) {
                                                    st_val.connected = false;
                                                }
                                            }
                                        }
                                        settings_bridge::push_snapshot(&state);
                                    }
                                }
                                "signal" => {
                                    if let Ok(sig) =
                                        serde_json::from_str::<HubSignalRequest>(data)
                                    {
                                        handle_incoming_signal(&state, sig);
                                    }
                                }
                                "relay_offer" => {
                                    if let Ok(offer) =
                                        serde_json::from_str::<HubRelayOfferEvent>(data)
                                    {
                                        if ACTIVE_RELAY_DOWNLOADS
                                            .fetch_update(
                                                Ordering::AcqRel,
                                                Ordering::Acquire,
                                                |c| {
                                                    if c < MAX_CONCURRENT_RELAY_DOWNLOADS {
                                                        Some(c + 1)
                                                    } else {
                                                        None
                                                    }
                                                },
                                            )
                                            .is_err()
                                        {
                                            state.log("实时中转并发下载数已达上限，已跳过新请求");
                                            continue;
                                        }
                                        struct RelayDownloadGuard;
                                        impl Drop for RelayDownloadGuard {
                                            fn drop(&mut self) {
                                                ACTIVE_RELAY_DOWNLOADS
                                                    .fetch_sub(1, Ordering::AcqRel);
                                            }
                                        }
                                        let guard = RelayDownloadGuard;
                                        let st_c = state.clone();
                                        let base_c = base.clone();
                                        let auth_c = auth.clone();
                                        let self_c = self_id.clone();
                                        let dl_dir = PathBuf::from(
                                            st_c.config.read().unwrap().downloads_dir.clone(),
                                        );
                                        thread::spawn(move || {
                                            let _guard = guard;
                                            match receive_file_relay(
                                                &base_c,
                                                auth_c.as_deref(),
                                                &self_c,
                                                &offer,
                                                &dl_dir,
                                            ) {
                                                Ok(msg) => {
                                                    let title = format!(
                                                        "收到来自 {} 的中转文件",
                                                        msg.sender_name
                                                    );
                                                    let body = format!("文件：{}", msg.file_name);
                                                    let inserted =
                                                        if let Ok(mut chat) =
                                                            st_c.transfer_chat.lock()
                                                        {
                                                            chat.append_message(
                                                                msg,
                                                                !webview_window::is_transfer_open(),
                                                            )
                                                        } else {
                                                            false
                                                        };
                                                    if inserted {
                                                        platform::show_balloon(&title, &body);
                                                        settings_bridge::push_snapshot(&st_c);
                                                    }
                                                }
                                                Err(e) => {
                                                    st_c.log(format!("接收实时中转文件失败：{e}"));
                                                }
                                            }
                                        });
                                    }
                                }
                                _ => {}
                            }
                        } else if line.is_empty() {
                            current_event.clear();
                        }
                    }
                    break;
                }
                Ok(resp) if matches!(resp.status().as_u16(), 401 | 403 | 404 | 405) => {
                    break;
                }
                _ => {}
            }
        }

        if state.transfer_hub_reconnect.load(Ordering::Relaxed) {
            continue;
        }
        for _ in 0..backoff_sec {
            if state.shutdown.load(Ordering::Relaxed)
                || state.transfer_hub_reconnect.load(Ordering::Relaxed)
            {
                break;
            }
            thread::sleep(Duration::from_secs(1));
        }
        backoff_sec = (backoff_sec * 2).min(30);
    }
}

fn handle_incoming_signal(state: &Arc<AppState>, sig: HubSignalRequest) {
    let now = now_ms();
    let sender_name = if sig.from_display_name.is_empty() {
        sig.from_node_id.clone()
    } else {
        sig.from_display_name.clone()
    };
    if sig.kind == "connect" {
        state.peer_states.write().unwrap().insert(
            sig.from_node_id.clone(),
            PeerConnectionState {
                connected: true,
                transport: "relay".to_string(),
                active_endpoint: String::new(),
                last_connected_ms: now,
            },
        );
        let sys_msg = TransferChatMessage {
            id: format!("sys_relay_{}_{}", sig.from_node_id, now),
            peer_node_id: sig.from_node_id.clone(),
            sender_node_id: sig.from_node_id,
            sender_name: sender_name.clone(),
            direction: "system".to_string(),
            kind: "system".to_string(),
            text: format!("{sender_name} 已通过服务端实时中转与本机建立连接"),
            file_name: String::new(),
            file_size: 0,
            mime_type: String::new(),
            local_path: String::new(),
            remote_path: String::new(),
            transport: "relay".to_string(),
            status: "received".to_string(),
            timestamp_ms: now,
        };
        if let Ok(mut chat) = state.transfer_chat.lock() {
            chat.append_message(sys_msg, false);
        }
        platform::show_balloon(
            "EchoIME 文件传输已连接",
            &format!("{sender_name} 已通过实时中转与本机建立连接"),
        );
        settings_bridge::push_snapshot(state);
    } else if sig.kind == "text" {
        let msg_id = if sig.id.is_empty() {
            format!("txt_relay_{now}")
        } else {
            sig.id
        };
        let msg = TransferChatMessage {
            id: msg_id,
            peer_node_id: sig.from_node_id.clone(),
            sender_node_id: sig.from_node_id,
            sender_name: sender_name.clone(),
            direction: "in".to_string(),
            kind: "text".to_string(),
            text: sig.text.clone(),
            file_name: String::new(),
            file_size: 0,
            mime_type: String::new(),
            local_path: String::new(),
            remote_path: String::new(),
            transport: "relay".to_string(),
            status: "received".to_string(),
            timestamp_ms: if sig.timestamp_ms == 0 {
                now
            } else {
                sig.timestamp_ms
            },
        };
        let inserted = if let Ok(mut chat) = state.transfer_chat.lock() {
            chat.append_message(msg, !webview_window::is_transfer_open())
        } else {
            false
        };
        if inserted {
            let preview: String = sig.text.chars().take(60).collect();
            platform::show_balloon(&format!("收到来自 {sender_name} 的消息"), &preview);
            settings_bridge::push_snapshot(state);
        }
    }
}
