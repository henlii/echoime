/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::events::{now_ms, ServerEvent};
use crate::webdav::{format_etag, format_http_date, render_propfind_xml, DavPropItem};
use crate::AppState;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use rand::Rng;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::fs;
use tokio::io::AsyncWriteExt;
use tokio_util::io::ReaderStream;

const TEMP_PREFIX: &str = ".echoime-tmp-";

pub fn is_valid_single_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > 255 {
        return false;
    }
    if name == "." || name == ".." || name.starts_with(TEMP_PREFIX) {
        return false;
    }
    !name
        .bytes()
        .any(|b| b == b'/' || b == b'\\' || b == 0 || b < 0x20 || b == 0x7f)
}

fn sha256_etag(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(66);
    hex.push('"');
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.push('"');
    hex
}

fn json_path(state: &AppState) -> PathBuf {
    state.config.clipboard_dir().join("SyncClipboard.json")
}

pub fn extract_referenced_filename(raw_json: &[u8]) -> Option<String> {
    let val: serde_json::Value = serde_json::from_slice(raw_json).ok()?;
    let obj = val.as_object()?;
    for key in ["dataName", "File", "file"] {
        if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
            let trimmed = s.trim();
            if !trimmed.is_empty() && is_valid_single_filename(trimmed) {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub async fn get_clipboard_json(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let path = json_path(&state);
    let bytes = match fs::read(&path).await {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (StatusCode::NOT_FOUND, "Not Found").into_response();
        }
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Read Error").into_response(),
    };
    let etag = sha256_etag(&bytes);
    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        if inm.trim() == etag || inm.trim().trim_start_matches("W/") == etag {
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(header::ETAG, v);
            }
            return resp;
        }
    }
    let mut resp = (StatusCode::OK, bytes).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    resp
}

pub async fn put_clipboard_json(
    State(state): State<Arc<AppState>>,
    body: Body,
) -> Response {
    let max_bytes = state.config.max_clipboard_json_bytes;
    let mut collected: Vec<u8> = Vec::new();
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(data) = chunk else {
            return (StatusCode::BAD_REQUEST, "Body read error").into_response();
        };
        if (collected.len() as u64) + (data.len() as u64) > max_bytes {
            return (StatusCode::PAYLOAD_TOO_LARGE, "Clipboard JSON too large").into_response();
        }
        collected.extend_from_slice(&data);
    }

    let parsed: serde_json::Value = match serde_json::from_slice::<serde_json::Value>(&collected) {
        Ok(v) if v.is_object() => v,
        _ => return (StatusCode::BAD_REQUEST, "Invalid JSON object").into_response(),
    };

    let etag = sha256_etag(&collected);
    let target_path = json_path(&state);
    if let Ok(existing) = fs::read(&target_path).await {
        if sha256_etag(&existing) == etag {
            let mut resp = StatusCode::OK.into_response();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(header::ETAG, v);
            }
            return resp;
        }
    }

    let dir = state.config.clipboard_dir();
    let _ = fs::create_dir_all(&dir).await;
    let tmp_name = format!("{TEMP_PREFIX}sc_{:016x}.json", rand::thread_rng().gen::<u64>());
    let tmp_path = dir.join(tmp_name);

    if fs::write(&tmp_path, &collected).await.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
        return (StatusCode::INTERNAL_SERVER_ERROR, "Write failed").into_response();
    }
    if fs::rename(&tmp_path, &target_path).await.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
        return (StatusCode::INTERNAL_SERVER_ERROR, "Rename failed").into_response();
    }

    let hash = parsed
        .get("hash")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let item_type = parsed
        .get("type")
        .or_else(|| parsed.get("Type"))
        .and_then(|v| v.as_str())
        .unwrap_or("Text")
        .to_string();

    // 先立刻广播 SSE 降低同步延迟，再异步清理孤儿附件文件
    let _ = state.events.send(ServerEvent::Clipboard {
        etag: etag.clone(),
        hash,
        item_type,
        ts: now_ms(),
    });

    let keep_file = extract_referenced_filename(&collected);
    let file_dir = state.config.clipboard_file_dir();
    tokio::spawn(async move {
        cleanup_orphan_clipboard_files(&file_dir, keep_file.as_deref(), Duration::from_secs(60)).await;
    });

    let mut resp = StatusCode::OK.into_response();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    resp
}

pub async fn cleanup_orphan_clipboard_files(
    file_dir: &Path,
    keep_name: Option<&str>,
    grace: Duration,
) {
    let Ok(mut rd) = fs::read_dir(file_dir).await else {
        return;
    };
    let now = SystemTime::now();
    while let Ok(Some(entry)) = rd.next_entry().await {
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(keep) = keep_name {
            if name == keep {
                continue;
            }
        }
        let Ok(meta) = entry.metadata().await else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if let Ok(modified) = meta.modified() {
            if now.duration_since(modified).unwrap_or_default() < grace {
                continue;
            }
        }
        let _ = fs::remove_file(entry.path()).await;
    }
}

pub async fn handle_file_dir(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let file_dir = state.config.clipboard_file_dir();
    match req.method().as_str() {
        "OPTIONS" => {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            resp.headers_mut()
                .insert("DAV", HeaderValue::from_static("1, 2"));
            resp.headers_mut().insert(
                header::ALLOW,
                HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, DELETE, MKCOL, PROPFIND"),
            );
            resp
        }
        "MKCOL" => {
            if file_dir.exists() {
                StatusCode::METHOD_NOT_ALLOWED.into_response()
            } else if fs::create_dir_all(&file_dir).await.is_ok() {
                StatusCode::CREATED.into_response()
            } else {
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
        "PROPFIND" => {
            let depth = req
                .headers()
                .get("Depth")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("1");
            let _ = fs::create_dir_all(&file_dir).await;
            let mut items = Vec::new();
            let dir_meta = fs::metadata(&file_dir).await.ok();
            items.push(DavPropItem {
                href: "/file/".to_string(),
                is_dir: true,
                size: 0,
                modified: dir_meta.and_then(|m| m.modified().ok()),
                etag: None,
            });
            if depth != "0" {
                if let Ok(mut rd) = fs::read_dir(&file_dir).await {
                    while let Ok(Some(entry)) = rd.next_entry().await {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name.starts_with(TEMP_PREFIX) {
                            continue;
                        }
                        if let Ok(meta) = entry.metadata().await {
                            if meta.is_file() {
                                let encoded = percent_encoding::utf8_percent_encode(
                                    &name,
                                    percent_encoding::NON_ALPHANUMERIC,
                                )
                                .to_string();
                                items.push(DavPropItem {
                                    href: format!("/file/{encoded}"),
                                    is_dir: false,
                                    size: meta.len(),
                                    modified: meta.modified().ok(),
                                    etag: Some(format_etag(meta.len(), meta.modified().ok())),
                                });
                            }
                        }
                    }
                }
            }
            let xml = render_propfind_xml(&items);
            let mut resp = (StatusCode::MULTI_STATUS, xml).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/xml; charset=utf-8"),
            );
            resp
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

pub async fn get_or_head_clipboard_file(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    method: axum::http::Method,
) -> Response {
    if !is_valid_single_filename(&name) {
        return (StatusCode::BAD_REQUEST, "Invalid filename").into_response();
    }
    let path = state.config.clipboard_file_dir().join(&name);
    let meta = match fs::metadata(&path).await {
        Ok(m) if m.is_file() => m,
        _ => return (StatusCode::NOT_FOUND, "Not Found").into_response(),
    };
    let len = meta.len();
    let etag = format_etag(len, meta.modified().ok());
    let last_mod = meta.modified().ok().map(format_http_date);

    let mut resp = if method == axum::http::Method::HEAD {
        StatusCode::OK.into_response()
    } else {
        let Ok(file) = fs::File::open(&path).await else {
            return (StatusCode::NOT_FOUND, "Not Found").into_response();
        };
        let stream = ReaderStream::new(file);
        (StatusCode::OK, Body::from_stream(stream)).into_response()
    };
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
        resp.headers_mut().insert(header::CONTENT_LENGTH, v);
    }
    if let Ok(v) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    if let Some(lm) = last_mod {
        if let Ok(v) = HeaderValue::from_str(&lm) {
            resp.headers_mut().insert(header::LAST_MODIFIED, v);
        }
    }
    resp
}

pub async fn put_clipboard_file(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
    body: Body,
) -> Response {
    if !is_valid_single_filename(&name) {
        return (StatusCode::BAD_REQUEST, "Invalid filename").into_response();
    }
    let dir = state.config.clipboard_file_dir();
    if fs::create_dir_all(&dir).await.is_err() {
        return (StatusCode::INTERNAL_SERVER_ERROR, "Create dir failed").into_response();
    }
    let tmp_name = format!("{TEMP_PREFIX}{:016x}", rand::thread_rng().gen::<u64>());
    let tmp_path = dir.join(tmp_name);
    let target_path = dir.join(&name);

    let mut file = match fs::File::create(&tmp_path).await {
        Ok(f) => f,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Create temp failed").into_response(),
    };

    let max_bytes = state.config.max_clipboard_file_bytes;
    let mut written: u64 = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(data) = chunk else {
            let _ = fs::remove_file(&tmp_path).await;
            return (StatusCode::BAD_REQUEST, "Body read error").into_response();
        };
        written = written.saturating_add(data.len() as u64);
        if written > max_bytes {
            let _ = fs::remove_file(&tmp_path).await;
            return (StatusCode::PAYLOAD_TOO_LARGE, "File exceeds limit").into_response();
        }
        if file.write_all(&data).await.is_err() {
            let _ = fs::remove_file(&tmp_path).await;
            return (StatusCode::INTERNAL_SERVER_ERROR, "Write error").into_response();
        }
    }
    if file.flush().await.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
        return (StatusCode::INTERNAL_SERVER_ERROR, "Flush error").into_response();
    }
    drop(file);

    if fs::rename(&tmp_path, &target_path).await.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
        return (StatusCode::INTERNAL_SERVER_ERROR, "Rename error").into_response();
    }
    StatusCode::CREATED.into_response()
}

pub async fn delete_clipboard_file(
    State(state): State<Arc<AppState>>,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if !is_valid_single_filename(&name) {
        return (StatusCode::BAD_REQUEST, "Invalid filename").into_response();
    }
    let path = state.config.clipboard_file_dir().join(&name);
    match fs::remove_file(&path).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
