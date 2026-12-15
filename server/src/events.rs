/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::AppState;
use axum::extract::State;
use axum::http::{header, HeaderValue};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures_util::stream::Stream;
use serde::Serialize;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, watch};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ServerEvent {
    Clipboard {
        etag: String,
        hash: String,
        #[serde(rename = "type")]
        item_type: String,
        ts: u64,
    },
    Transfer {
        path: String,
        #[serde(rename = "targetNode")]
        target_node: String,
        #[serde(rename = "fileName")]
        file_name: String,
        bucket: String,
        ts: u64,
    },
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub async fn sse_handler(State(state): State<Arc<AppState>>) -> Response {
    let rx = state.events.subscribe();
    let shutdown = state.shutdown.clone();
    let stream = async_stream(rx, shutdown);
    let mut resp = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    // 明确告知 Nginx 等反向代理禁止缓冲 SSE，避免实时事件被憋在 4KB proxy_buffer 中
    resp.headers_mut()
        .insert("X-Accel-Buffering", HeaderValue::from_static("no"));
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    resp
}

fn async_stream(
    rx: broadcast::Receiver<ServerEvent>,
    shutdown: watch::Receiver<bool>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold((rx, shutdown, false), |(mut rx, mut shutdown, mut sent_hello)| async move {
        if *shutdown.borrow() {
            return None;
        }
        // 建连后立刻发出首帧注释并 flush，客户端可即时确认 SSE 未被反代缓冲
        if !sent_hello {
            sent_hello = true;
            return Some((Ok(Event::default().comment("connected")), (rx, shutdown, sent_hello)));
        }
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        return None;
                    }
                }
                res = rx.recv() => {
                    match res {
                        Ok(ev) => {
                            let event_name = match &ev {
                                ServerEvent::Clipboard { .. } => "clipboard",
                                ServerEvent::Transfer { .. } => "transfer",
                            };
                            let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".to_string());
                            let item = Event::default().event(event_name).data(data);
                            return Some((Ok(item), (rx, shutdown, sent_hello)));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        }
    })
}
