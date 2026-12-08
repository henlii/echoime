/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::events::{now_ms, ServerEvent};
use crate::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use rand::Rng;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;

pub const TEMP_PREFIX: &str = ".echoime-tmp-";

const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'\\');

pub struct DavPropItem {
    pub href: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub etag: Option<String>,
}

pub fn format_http_date(t: SystemTime) -> String {
    let dt: DateTime<Utc> = t.into();
    dt.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

pub fn format_etag(size: u64, modified: Option<SystemTime>) -> String {
    let nanos = modified
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("\"{size:x}-{nanos:x}\"")
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn encode_href(segments: &[String], is_dir: bool) -> String {
    if segments.is_empty() {
        return "/".to_string();
    }
    let mut out = String::new();
    for seg in segments {
        out.push('/');
        out.push_str(&utf8_percent_encode(seg, PATH_SEGMENT_ENCODE_SET).to_string());
    }
    if is_dir {
        out.push('/');
    }
    out
}

pub fn render_propfind_xml(items: &[DavPropItem]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\">\n",
    );
    for item in items {
        xml.push_str("  <D:response>\n");
        xml.push_str("    <D:href>");
        xml.push_str(&xml_escape(&item.href));
        xml.push_str("</D:href>\n");
        xml.push_str("    <D:propstat>\n      <D:prop>\n");
        if item.is_dir {
            xml.push_str("        <D:resourcetype><D:collection/></D:resourcetype>\n");
        } else {
            xml.push_str("        <D:resourcetype/>\n");
            xml.push_str(&format!(
                "        <D:getcontentlength>{}</D:getcontentlength>\n",
                item.size
            ));
        }
        if let Some(m) = item.modified {
            xml.push_str(&format!(
                "        <D:getlastmodified>{}</D:getlastmodified>\n",
                format_http_date(m)
            ));
        }
        if let Some(ref etag) = item.etag {
            xml.push_str(&format!("        <D:getetag>{}</D:getetag>\n", xml_escape(etag)));
        }
        xml.push_str("      </D:prop>\n      <D:status>HTTP/1.1 200 OK</D:status>\n    </D:propstat>\n  </D:response>\n");
    }
    xml.push_str("</D:multistatus>\n");
    xml
}

pub fn sanitize_dav_segments(raw_path: &str) -> Result<Vec<String>, StatusCode> {
    let mut segments = Vec::new();
    for part in raw_path.split('/') {
        if part.is_empty() {
            continue;
        }
        let decoded = percent_decode_str(part)
            .decode_utf8()
            .map_err(|_| StatusCode::BAD_REQUEST)?;
        let seg = decoded.as_ref();
        if seg == "." || seg == ".." || seg.contains('/') || seg.contains('\\') || seg.contains('\0')
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        if seg.starts_with(TEMP_PREFIX) {
            return Err(StatusCode::FORBIDDEN);
        }
        let p = Path::new(seg);
        let mut comps = p.components();
        match (comps.next(), comps.next()) {
            (Some(Component::Normal(_)), None) => segments.push(seg.to_string()),
            _ => return Err(StatusCode::BAD_REQUEST),
        }
    }
    Ok(segments)
}

fn join_within_root(root: &Path, segments: &[String]) -> Result<PathBuf, StatusCode> {
    let canon_root = std::fs::canonicalize(root).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut cur = canon_root.clone();
    for seg in segments {
        cur.push(seg);
        if let Ok(meta) = std::fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(StatusCode::FORBIDDEN);
            }
            let canon = std::fs::canonicalize(&cur).map_err(|_| StatusCode::FORBIDDEN)?;
            if !canon.starts_with(&canon_root) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
    }
    Ok(cur)
}

fn parse_destination_segments(dest_header: &str) -> Result<Vec<String>, StatusCode> {
    let trimmed = dest_header.trim();
    let path_part = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let after_scheme = trimmed
            .split_once("://")
            .map(|(_, r)| r)
            .ok_or(StatusCode::BAD_REQUEST)?;
        match after_scheme.find('/') {
            Some(idx) => &after_scheme[idx..],
            None => "/",
        }
    } else {
        trimmed
    };
    let path_only = path_part.split('?').next().unwrap_or(path_part);
    sanitize_dav_segments(path_only)
}

fn parse_single_range(range_hdr: &str, total_len: u64) -> Option<(u64, u64)> {
    let rest = range_hdr.trim().strip_prefix("bytes=")?;
    if rest.contains(',') || total_len == 0 {
        return None;
    }
    let (start_s, end_s) = rest.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total_len - 1)
    };
    if start > end {
        return None;
    }
    Some((start, end))
}

fn maybe_emit_transfer_event(state: &AppState, segments: &[String]) {
    if segments.len() < 3 || !segments[0].eq_ignore_ascii_case("echoime-transfer") {
        return;
    }
    let file_name = segments.last().cloned().unwrap_or_default();
    if file_name.starts_with(".stage_") || file_name.starts_with(TEMP_PREFIX) {
        return;
    }
    let (bucket, target_node) = if segments.len() >= 4 && segments[1] == "inbox" {
        ("inbox".to_string(), segments[2].clone())
    } else if segments[1] == "shared" {
        ("shared".to_string(), "__shared__".to_string())
    } else {
        return;
    };
    let _ = state.events.send(ServerEvent::Transfer {
        path: segments.join("/"),
        target_node,
        file_name,
        bucket,
        ts: now_ms(),
    });
}

pub async fn dav_fallback(State(state): State<Arc<AppState>>, req: Request) -> Response {
    let method = req.method().as_str().to_string();
    let raw_path = req.uri().path().to_string();
    let segments = match sanitize_dav_segments(&raw_path) {
        Ok(s) => s,
        Err(code) => return code.into_response(),
    };
    let root = state.config.dav_dir();
    let target = match join_within_root(&root, &segments) {
        Ok(p) => p,
        Err(code) => return code.into_response(),
    };

    match method.as_str() {
        "OPTIONS" => {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            resp.headers_mut()
                .insert("DAV", HeaderValue::from_static("1, 2"));
            resp.headers_mut().insert(
                header::ALLOW,
                HeaderValue::from_static(
                    "OPTIONS, GET, HEAD, PUT, DELETE, MKCOL, PROPFIND, PROPPATCH, MOVE, COPY",
                ),
            );
            resp
        }
        "PROPFIND" => handle_propfind(&target, &segments, req.headers()).await,
        "PROPPATCH" => {
            let href = encode_href(&segments, target.is_dir());
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>{}</D:href><D:propstat><D:prop/><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response></D:multistatus>",
                xml_escape(&href)
            );
            let mut resp = (StatusCode::MULTI_STATUS, xml).into_response();
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/xml; charset=utf-8"),
            );
            resp
        }
        "MKCOL" => handle_mkcol(&target, &segments).await,
        "GET" | "HEAD" => handle_get_head(&target, method == "HEAD", req.headers()).await,
        "PUT" => handle_put(&state, &target, &segments, req.into_body()).await,
        "DELETE" => handle_delete(&target, &segments).await,
        "MOVE" | "COPY" => {
            handle_move_or_copy(&root, &target, &segments, method == "MOVE", req.headers()).await
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

async fn handle_propfind(
    target: &Path,
    segments: &[String],
    headers: &axum::http::HeaderMap,
) -> Response {
    let meta = match fs::metadata(target).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    let depth = headers
        .get("Depth")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("1")
        .trim();

    let is_dir = meta.is_dir();
    let mut items = vec![DavPropItem {
        href: encode_href(segments, is_dir),
        is_dir,
        size: if is_dir { 0 } else { meta.len() },
        modified: meta.modified().ok(),
        etag: if is_dir {
            None
        } else {
            Some(format_etag(meta.len(), meta.modified().ok()))
        },
    }];

    if is_dir && depth != "0" {
        if let Ok(mut rd) = fs::read_dir(target).await {
            while let Ok(Some(entry)) = rd.next_entry().await {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with(TEMP_PREFIX) {
                    continue;
                }
                let Ok(m) = entry.metadata().await else {
                    continue;
                };
                if m.file_type().is_symlink() {
                    continue;
                }
                let mut child_segs = segments.to_vec();
                child_segs.push(name);
                let child_is_dir = m.is_dir();
                items.push(DavPropItem {
                    href: encode_href(&child_segs, child_is_dir),
                    is_dir: child_is_dir,
                    size: if child_is_dir { 0 } else { m.len() },
                    modified: m.modified().ok(),
                    etag: if child_is_dir {
                        None
                    } else {
                        Some(format_etag(m.len(), m.modified().ok()))
                    },
                });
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

async fn handle_mkcol(target: &Path, segments: &[String]) -> Response {
    if segments.is_empty() || target.exists() {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if let Some(parent) = target.parent() {
        if !parent.is_dir() {
            return StatusCode::CONFLICT.into_response();
        }
    }
    match fs::create_dir(target).await {
        Ok(()) => StatusCode::CREATED.into_response(),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            StatusCode::METHOD_NOT_ALLOWED.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn handle_get_head(
    target: &Path,
    is_head: bool,
    headers: &axum::http::HeaderMap,
) -> Response {
    let meta = match fs::metadata(target).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    if meta.is_dir() {
        return if is_head {
            StatusCode::OK.into_response()
        } else {
            (StatusCode::OK, "EchoIME WebDAV Directory").into_response()
        };
    }

    let total_len = meta.len();
    let etag = format_etag(total_len, meta.modified().ok());
    let last_mod = meta.modified().ok().map(format_http_date);

    if let Some(inm) = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        if inm.trim() == etag || inm.trim().trim_start_matches("W/") == etag {
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(header::ETAG, v);
            }
            return resp;
        }
    }

    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|r| parse_single_range(r, total_len));

    let (status, content_len, content_range, body) = if let Some((start, end)) = range {
        let len = end - start + 1;
        let cr = format!("bytes {start}-{end}/{total_len}");
        if is_head {
            (StatusCode::PARTIAL_CONTENT, len, Some(cr), Body::empty())
        } else {
            let Ok(mut file) = fs::File::open(target).await else {
                return StatusCode::NOT_FOUND.into_response();
            };
            if file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            let limited = file.take(len);
            let stream = ReaderStream::new(limited);
            (
                StatusCode::PARTIAL_CONTENT,
                len,
                Some(cr),
                Body::from_stream(stream),
            )
        }
    } else if is_head {
        (StatusCode::OK, total_len, None, Body::empty())
    } else {
        let Ok(file) = fs::File::open(target).await else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let stream = ReaderStream::new(file);
        (StatusCode::OK, total_len, None, Body::from_stream(stream))
    };

    let mut resp = (status, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    resp.headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(v) = HeaderValue::from_str(&content_len.to_string()) {
        resp.headers_mut().insert(header::CONTENT_LENGTH, v);
    }
    if let Some(cr) = content_range {
        if let Ok(v) = HeaderValue::from_str(&cr) {
            resp.headers_mut().insert(header::CONTENT_RANGE, v);
        }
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

async fn handle_put(state: &AppState, target: &Path, segments: &[String], body: Body) -> Response {
    if segments.is_empty() || target.is_dir() {
        return StatusCode::CONFLICT.into_response();
    }
    let Some(parent) = target.parent() else {
        return StatusCode::CONFLICT.into_response();
    };
    if !parent.is_dir() {
        return StatusCode::CONFLICT.into_response();
    }
    let existed = target.exists();
    let tmp_name = format!("{TEMP_PREFIX}{:016x}", rand::thread_rng().gen::<u64>());
    let tmp_path = parent.join(tmp_name);

    let mut file = match fs::File::create(&tmp_path).await {
        Ok(f) => f,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };

    let max_bytes = state.config.max_dav_file_bytes;
    let mut written: u64 = 0;
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(data) = chunk else {
            let _ = fs::remove_file(&tmp_path).await;
            return StatusCode::BAD_REQUEST.into_response();
        };
        written = written.saturating_add(data.len() as u64);
        if written > max_bytes {
            let _ = fs::remove_file(&tmp_path).await;
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        }
        if file.write_all(&data).await.is_err() {
            let _ = fs::remove_file(&tmp_path).await;
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    if file.flush().await.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    drop(file);

    if fs::rename(&tmp_path, target).await.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    maybe_emit_transfer_event(state, segments);
    if existed {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::CREATED.into_response()
    }
}

async fn handle_delete(target: &Path, segments: &[String]) -> Response {
    if segments.is_empty() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let meta = match fs::metadata(target).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let res = if meta.is_dir() {
        fs::remove_dir_all(target).await
    } else {
        fs::remove_file(target).await
    };
    match res {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn handle_move_or_copy(
    root: &Path,
    src: &Path,
    src_segments: &[String],
    is_move: bool,
    headers: &axum::http::HeaderMap,
) -> Response {
    if src_segments.is_empty() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !src.exists() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(dest_hdr) = headers.get("Destination").and_then(|v| v.to_str().ok()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let dest_segments = match parse_destination_segments(dest_hdr) {
        Ok(s) if !s.is_empty() => s,
        Ok(_) => return StatusCode::FORBIDDEN.into_response(),
        Err(code) => return code.into_response(),
    };
    let dest = match join_within_root(root, &dest_segments) {
        Ok(p) => p,
        Err(code) => return code.into_response(),
    };
    if src == dest {
        return StatusCode::NO_CONTENT.into_response();
    }
    if !is_move && !src.is_file() {
        return StatusCode::NOT_IMPLEMENTED.into_response();
    }
    if let Some(parent) = dest.parent() {
        if !parent.is_dir() {
            return StatusCode::CONFLICT.into_response();
        }
    }
    let overwrite = headers
        .get("Overwrite")
        .and_then(|v| v.to_str().ok())
        .map(|v| !v.trim().eq_ignore_ascii_case("F"))
        .unwrap_or(true);
    let existed = dest.exists();
    if existed && !overwrite {
        return StatusCode::PRECONDITION_FAILED.into_response();
    }
    if existed {
        let _ = if dest.is_dir() {
            fs::remove_dir_all(&dest).await
        } else {
            fs::remove_file(&dest).await
        };
    }

    let ok = if is_move {
        fs::rename(src, &dest).await.is_ok()
    } else {
        fs::copy(src, &dest).await.is_ok()
    };

    if !ok {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if existed {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::CREATED.into_response()
    }
}
