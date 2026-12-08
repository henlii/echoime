/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::AppState;
use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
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

pub async fn sse_handler(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.events.subscribe();
    let shutdown = state.shutdown.clone();
    let stream = async_stream(rx, shutdown);
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(25))
            .text("keepalive"),
    )
}

fn async_stream(
    rx: broadcast::Receiver<ServerEvent>,
    shutdown: watch::Receiver<bool>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures_util::stream::unfold((rx, shutdown), |(mut rx, mut shutdown)| async move {
        if *shutdown.borrow() {
            return None;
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
                            return Some((Ok(item), (rx, shutdown)));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        }
    })
}
