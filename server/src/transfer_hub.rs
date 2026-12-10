/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::events::now_ms;
use crate::AppState;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use bytes::Bytes;
use futures_util::stream::{Stream, StreamExt};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

pub const MAX_TRANSFER_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_SIGNAL_BODY_BYTES: usize = 512 * 1024;
pub const MAX_META_B64_BYTES: usize = 24 * 1024;
pub const MAX_ACTIVE_RELAYS: usize = 32;
pub const RELAY_RENDEZVOUS_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlinePeerInfo {
    pub node_id: String,
    pub display_name: String,
    pub platform: String,
    pub app: String,
    #[serde(default)]
    pub direct_endpoints: Vec<String>,
    #[serde(default)]
    pub direct_token: String,
    pub connected_at_ms: u64,
    pub protocol_version: u32,
}

#[derive(Debug, Clone)]
struct TransferSseMsg {
    event: &'static str,
    data: String,
}

struct PeerSession {
    session_id: String,
    info: OnlinePeerInfo,
    tx: mpsc::Sender<TransferSseMsg>,
}

struct PendingRelay {
    to_node_key: String,
    content_length: u64,
    receiver_ready: Mutex<Option<oneshot::Sender<()>>>,
    body_rx: Mutex<Option<mpsc::Receiver<Result<Bytes, std::io::Error>>>>,
}

pub struct TransferHub {
    peers: RwLock<HashMap<String, PeerSession>>,
    relays: RwLock<HashMap<String, Arc<PendingRelay>>>,
}

impl Default for TransferHub {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferHub {
    pub fn new() -> Self {
        Self {
            peers: RwLock::new(HashMap::new()),
            relays: RwLock::new(HashMap::new()),
        }
    }

    pub fn list_peers_excluding(&self, exclude_node_id: Option<&str>) -> Vec<OnlinePeerInfo> {
        let exclude_key = exclude_node_id
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let guard = self.peers.read().unwrap();
        let mut out: Vec<OnlinePeerInfo> = guard
            .iter()
            .filter(|(k, _)| exclude_key.as_deref() != Some(k.as_str()))
            .map(|(_, s)| s.info.clone())
            .collect();
        out.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.node_id.to_lowercase().cmp(&b.node_id.to_lowercase()))
        });
        out
    }

    fn broadcast_peers(&self) {
        let snapshot: Vec<(String, OnlinePeerInfo, mpsc::Sender<TransferSseMsg>)> = {
            let guard = self.peers.read().unwrap();
            guard
                .iter()
                .map(|(k, s)| (k.clone(), s.info.clone(), s.tx.clone()))
                .collect()
        };
        for (self_key, _, tx) in &snapshot {
            let mut others: Vec<OnlinePeerInfo> = snapshot
                .iter()
                .filter(|(k, _, _)| k != self_key)
                .map(|(_, info, _)| info.clone())
                .collect();
            others.sort_by(|a, b| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
                    .then_with(|| a.node_id.to_lowercase().cmp(&b.node_id.to_lowercase()))
            });
            if let Ok(data) = serde_json::to_string(&others) {
                let _ = tx.try_send(TransferSseMsg {
                    event: "peers",
                    data,
                });
            }
        }
    }

    fn get_peer_tx(&self, node_id: &str) -> Option<mpsc::Sender<TransferSseMsg>> {
        let key = node_id.trim().to_ascii_lowercase();
        let guard = self.peers.read().unwrap();
        guard.get(&key).map(|s| s.tx.clone())
    }

    fn remove_if_session_matches(&self, node_key: &str, session_id: &str) -> bool {
        let removed = {
            let mut guard = self.peers.write().unwrap();
            match guard.get(node_key) {
                Some(existing) if existing.session_id == session_id => {
                    guard.remove(node_key);
                    true
                }
                _ => false,
            }
        };
        if removed {
            self.broadcast_peers();
        }
        removed
    }
}

struct PeerStreamGuard {
    hub: Arc<TransferHub>,
    node_key: String,
    session_id: String,
}

impl Drop for PeerStreamGuard {
    fn drop(&mut self) {
        self.hub
            .remove_if_session_matches(&self.node_key, &self.session_id);
    }
}

struct RelayCleanupGuard {
    hub: Arc<TransferHub>,
    stream_id: String,
}

impl Drop for RelayCleanupGuard {
    fn drop(&mut self) {
        let mut guard = self.hub.relays.write().unwrap();
        guard.remove(&self.stream_id);
    }
}

pub fn is_valid_node_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return false;
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.eq_ignore_ascii_case("echoime-transfer")
        || trimmed == "__shared__"
    {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn sanitize_field(raw: &str, max_chars: usize, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let truncated: String = cleaned.chars().take(max_chars).collect();
    if truncated.is_empty() {
        fallback.to_string()
    } else {
        truncated
    }
}

fn sanitize_endpoints(raw: Option<&str>) -> Vec<String> {
    let Some(s) = raw else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in s.split(',') {
        let ep = part.trim().trim_end_matches('/');
        if ep.is_empty() || ep.len() > 256 {
            continue;
        }
        if ep.starts_with("http://") || ep.starts_with("https://") {
            let owned = ep.to_string();
            if !out.contains(&owned) {
                out.push(owned);
                if out.len() >= 16 {
                    break;
                }
            }
        }
    }
    out
}

fn random_hex_16() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamQuery {
    pub node_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub direct_endpoints: Option<String>,
    #[serde(default)]
    pub direct_token: Option<String>,
}

pub async fn transfer_stream_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<StreamQuery>,
) -> Response {
    let node_id = q.node_id.trim().to_string();
    if !is_valid_node_id(&node_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "无效的 nodeId" })),
        )
            .into_response();
    }
    let node_key = node_id.to_ascii_lowercase();
    let session_id = random_hex_16();
    let info = OnlinePeerInfo {
        node_id: node_id.clone(),
        display_name: sanitize_field(q.display_name.as_deref().unwrap_or(&node_id), 48, &node_id),
        platform: sanitize_field(q.platform.as_deref().unwrap_or("unknown"), 24, "unknown"),
        app: sanitize_field(q.app.as_deref().unwrap_or("EchoIME"), 32, "EchoIME"),
        direct_endpoints: sanitize_endpoints(q.direct_endpoints.as_deref()),
        direct_token: q
            .direct_token
            .unwrap_or_default()
            .trim()
            .chars()
            .take(128)
            .collect(),
        connected_at_ms: now_ms(),
        protocol_version: 2,
    };

    let (tx, rx) = mpsc::channel::<TransferSseMsg>(64);
    {
        let mut guard = state.transfer_hub.peers.write().unwrap();
        guard.insert(
            node_key.clone(),
            PeerSession {
                session_id: session_id.clone(),
                info,
                tx,
            },
        );
    }
    state.transfer_hub.broadcast_peers();

    let guard = PeerStreamGuard {
        hub: state.transfer_hub.clone(),
        node_key,
        session_id,
    };
    let stream = build_peer_sse_stream(rx, state.shutdown.clone(), guard);
    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(20))
                .text("keepalive"),
        )
        .into_response()
}

fn build_peer_sse_stream(
    rx: mpsc::Receiver<TransferSseMsg>,
    shutdown: watch::Receiver<bool>,
    guard: PeerStreamGuard,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold(
        (rx, shutdown, false, guard),
        |(mut rx, mut shutdown, mut shutdown_closed, guard)| async move {
            loop {
                if *shutdown.borrow() {
                    return None;
                }
                if shutdown_closed {
                    let msg = rx.recv().await?;
                    let ev = Event::default().event(msg.event).data(msg.data);
                    return Some((Ok(ev), (rx, shutdown, shutdown_closed, guard)));
                }
                tokio::select! {
                    res = shutdown.changed() => {
                        match res {
                            Ok(()) => {
                                if *shutdown.borrow() {
                                    return None;
                                }
                            }
                            Err(_) => {
                                shutdown_closed = true;
                            }
                        }
                    }
                    msg = rx.recv() => {
                        let msg = msg?;
                        let ev = Event::default().event(msg.event).data(msg.data);
                        return Some((Ok(ev), (rx, shutdown, shutdown_closed, guard)));
                    }
                }
            }
        },
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeersQuery {
    #[serde(default)]
    pub exclude: Option<String>,
}

pub async fn transfer_peers_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<PeersQuery>,
) -> impl IntoResponse {
    let peers = state
        .transfer_hub
        .list_peers_excluding(q.exclude.as_deref());
    (StatusCode::OK, Json(json!({ "ok": true, "peers": peers })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePeerRequest {
    pub node_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub direct_endpoints: Option<Vec<String>>,
    #[serde(default)]
    pub direct_token: Option<String>,
}

pub async fn transfer_update_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdatePeerRequest>,
) -> impl IntoResponse {
    if !is_valid_node_id(&req.node_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "无效的 nodeId" })),
        );
    }
    let key = req.node_id.trim().to_ascii_lowercase();
    let updated = {
        let mut guard = state.transfer_hub.peers.write().unwrap();
        if let Some(session) = guard.get_mut(&key) {
            if let Some(ref name) = req.display_name {
                session.info.display_name = sanitize_field(name, 48, &session.info.node_id);
            }
            if let Some(ref eps) = req.direct_endpoints {
                let joined = eps.join(",");
                session.info.direct_endpoints = sanitize_endpoints(Some(&joined));
            }
            if let Some(ref tok) = req.direct_token {
                session.info.direct_token = tok.trim().chars().take(128).collect();
            }
            true
        } else {
            false
        }
    };
    if updated {
        state.transfer_hub.broadcast_peers();
        (StatusCode::OK, Json(json!({ "ok": true })))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "节点当前未在线" })),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferSignalRequest {
    pub from_node_id: String,
    #[serde(default)]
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

pub async fn transfer_signal_handler(
    State(state): State<Arc<AppState>>,
    body: Body,
) -> impl IntoResponse {
    let raw = match axum::body::to_bytes(body, MAX_SIGNAL_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "ok": false, "error": "信令消息过大" })),
            );
        }
    };
    let mut req: TransferSignalRequest = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "ok": false, "error": "信令 JSON 格式错误" })),
            );
        }
    };
    if !is_valid_node_id(&req.from_node_id) || !is_valid_node_id(&req.to_node_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "无效的节点 ID" })),
        );
    }
    if req.from_node_id.eq_ignore_ascii_case(&req.to_node_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "不能给自己发送消息" })),
        );
    }
    if req.timestamp_ms == 0 {
        req.timestamp_ms = now_ms();
    }
    let Some(tx) = state.transfer_hub.get_peer_tx(&req.to_node_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "对端未在线" })),
        );
    };
    let Ok(data) = serde_json::to_string(&req) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "序列化失败" })),
        );
    };
    match tokio::time::timeout(
        Duration::from_secs(3),
        tx.send(TransferSseMsg {
            event: "signal",
            data,
        }),
    )
    .await
    {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Ok(Err(_)) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "对端已断开" })),
        ),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": "对端接收繁忙" })),
        ),
    }
}

pub async fn transfer_relay_send_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let from_id = headers
        .get("x-echo-from")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    let to_id = headers
        .get("x-echo-to")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();
    let meta_b64 = headers
        .get("x-echo-meta")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string();

    if !is_valid_node_id(&from_id) || !is_valid_node_id(&to_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "缺少或无效的节点 ID" })),
        )
            .into_response();
    }
    if from_id.eq_ignore_ascii_case(&to_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "不能给自己发送文件" })),
        )
            .into_response();
    }
    if meta_b64.is_empty() || meta_b64.len() > MAX_META_B64_BYTES {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "无效的文件元数据" })),
        )
            .into_response();
    }
    let Ok(meta_bytes) = STANDARD.decode(&meta_b64) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "文件元数据 Base64 编码错误" })),
        )
            .into_response();
    };
    let Ok(meta_val) = serde_json::from_slice::<serde_json::Value>(&meta_bytes) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "文件元数据 JSON 错误" })),
        )
            .into_response();
    };
    let from_display_name = meta_val
        .get("fromDisplayName")
        .and_then(|v| v.as_str())
        .unwrap_or(&from_id)
        .to_string();

    let Some(declared_len) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
    else {
        return (
            StatusCode::LENGTH_REQUIRED,
            Json(json!({ "ok": false, "error": "缺少 Content-Length" })),
        )
            .into_response();
    };
    if declared_len > MAX_TRANSFER_FILE_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "ok": false, "error": "单个文件不能超过 256 MB" })),
        )
            .into_response();
    }

    let Some(peer_tx) = state.transfer_hub.get_peer_tx(&to_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "对端未在线" })),
        )
            .into_response();
    };

    let stream_id = random_hex_16();
    let (ready_tx, ready_rx) = oneshot::channel::<()>();
    let (body_tx, body_rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    let pending = Arc::new(PendingRelay {
        to_node_key: to_id.to_ascii_lowercase(),
        content_length: declared_len,
        receiver_ready: Mutex::new(Some(ready_tx)),
        body_rx: Mutex::new(Some(body_rx)),
    });

    {
        let mut guard = state.transfer_hub.relays.write().unwrap();
        if guard.len() >= MAX_ACTIVE_RELAYS {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "ok": false, "error": "当前中转通道繁忙，请稍后重试" })),
            )
                .into_response();
        }
        guard.insert(stream_id.clone(), pending);
    }
    let _cleanup = RelayCleanupGuard {
        hub: state.transfer_hub.clone(),
        stream_id: stream_id.clone(),
    };

    let offer_json = json!({
        "streamId": stream_id,
        "fromNodeId": from_id,
        "fromDisplayName": from_display_name,
        "metaB64": meta_b64,
        "contentLength": declared_len,
    })
    .to_string();

    if tokio::time::timeout(
        Duration::from_secs(3),
        peer_tx.send(TransferSseMsg {
            event: "relay_offer",
            data: offer_json,
        }),
    )
    .await
    .map(|r| r.is_err())
    .unwrap_or(true)
    {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "对端已断开" })),
        )
            .into_response();
    }

    match tokio::time::timeout(RELAY_RENDEZVOUS_TIMEOUT, ready_rx).await {
        Ok(Ok(())) => {}
        _ => {
            return (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({ "ok": false, "error": "对端未及时接收连接" })),
            )
                .into_response();
        }
    }

    let mut data_stream = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk_res) = data_stream.next().await {
        match chunk_res {
            Ok(chunk) => {
                if chunk.is_empty() {
                    continue;
                }
                total = total.saturating_add(chunk.len() as u64);
                if total > declared_len || total > MAX_TRANSFER_FILE_BYTES {
                    let _ = body_tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "payload exceeded content-length",
                        )))
                        .await;
                    return (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        Json(json!({ "ok": false, "error": "上传内容超过声明大小" })),
                    )
                        .into_response();
                }
                if body_tx.send(Ok(chunk)).await.is_err() {
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "ok": false, "error": "对端已断开接收" })),
                    )
                        .into_response();
                }
            }
            Err(e) => {
                let _ = body_tx
                    .send(Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        e.to_string(),
                    )))
                    .await;
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "ok": false, "error": "上传流中断" })),
                )
                    .into_response();
            }
        }
    }

    if total != declared_len {
        let _ = body_tx
            .send(Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated upload",
            )))
            .await;
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "上传内容不完整" })),
        )
            .into_response();
    }

    drop(body_tx);
    (StatusCode::OK, Json(json!({ "ok": true, "bytes": total }))).into_response()
}

pub async fn transfer_relay_recv_handler(
    State(state): State<Arc<AppState>>,
    Path(stream_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let relay = {
        let guard = state.transfer_hub.relays.read().unwrap();
        guard.get(&stream_id).cloned()
    };
    let Some(relay) = relay else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "中转会话不存在或已失效" })),
        )
            .into_response();
    };

    if let Some(node_hdr) = headers.get("x-echo-node-id").and_then(|v| v.to_str().ok()) {
        if !node_hdr.trim().eq_ignore_ascii_case(&relay.to_node_key) {
            return (
                StatusCode::FORBIDDEN,
                Json(json!({ "ok": false, "error": "无权接收该中转会话" })),
            )
                .into_response();
        }
    }

    let body_rx = relay.body_rx.lock().unwrap().take();
    let ready_tx = relay.receiver_ready.lock().unwrap().take();
    let (Some(body_rx), Some(ready_tx)) = (body_rx, ready_tx) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "中转会话已被接收" })),
        )
            .into_response();
    };

    let _ = ready_tx.send(());

    let stream = futures_util::stream::unfold(body_rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = StatusCode::OK;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(len_val) = HeaderValue::from_str(&relay.content_length.to_string()) {
        resp.headers_mut().insert(header::CONTENT_LENGTH, len_val);
    }
    resp
}
