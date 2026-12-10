/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
pub mod auth;
pub mod cleanup;
pub mod clipboard;
pub mod config;
pub mod events;
pub mod transfer_hub;
pub mod webdav;

use crate::auth::auth_middleware;
use crate::clipboard::{
    delete_clipboard_file, get_clipboard_json, get_or_head_clipboard_file, handle_file_dir,
    put_clipboard_file, put_clipboard_json,
};
use crate::config::ServerConfig;
use crate::events::{sse_handler, ServerEvent};
use crate::transfer_hub::{
    transfer_peers_handler, transfer_relay_recv_handler, transfer_relay_send_handler,
    transfer_signal_handler, transfer_stream_handler, transfer_update_handler, TransferHub,
};
use crate::webdav::dav_fallback;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::IntoResponse;
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

pub struct AppState {
    pub config: ServerConfig,
    pub events: broadcast::Sender<ServerEvent>,
    pub transfer_hub: Arc<TransferHub>,
    pub shutdown: watch::Receiver<bool>,
}

impl AppState {
    pub fn new(config: ServerConfig) -> Arc<Self> {
        let (_tx, rx) = watch::channel(false);
        Self::new_with_shutdown(config, rx)
    }

    pub fn new_with_shutdown(config: ServerConfig, shutdown: watch::Receiver<bool>) -> Arc<Self> {
        let (tx, _) = broadcast::channel(64);
        Arc::new(Self {
            config,
            events: tx,
            transfer_hub: Arc::new(TransferHub::new()),
            shutdown,
        })
    }
}

async fn health_handler(State(_state): State<Arc<AppState>>) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "server": "echoime-sync-server",
            "version": env!("CARGO_PKG_VERSION"),
            "features": ["clipboard", "webdav", "transfer", "transfer_live", "sse"]
        })),
    )
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/events", get(sse_handler))
        .route("/api/v1/transfer/stream", get(transfer_stream_handler))
        .route("/api/v1/transfer/peers", get(transfer_peers_handler))
        .route("/api/v1/transfer/update", post(transfer_update_handler))
        .route("/api/v1/transfer/signal", post(transfer_signal_handler))
        .route("/api/v1/transfer/relay/send", post(transfer_relay_send_handler))
        .route("/api/v1/transfer/relay/recv/{stream_id}", get(transfer_relay_recv_handler))
        .route(
            "/SyncClipboard.json",
            get(get_clipboard_json).put(put_clipboard_json),
        )
        .route("/file", any(handle_file_dir))
        .route("/file/", any(handle_file_dir))
        .route(
            "/file/{name}",
            get(get_or_head_clipboard_file)
                .head(get_or_head_clipboard_file)
                .put(put_clipboard_file)
                .delete(delete_clipboard_file),
        )
        .fallback(dav_fallback)
        .layer(middleware::from_fn_with_state(state.clone(), auth_middleware))
        .with_state(state)
}
