/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
pub mod auth;
pub mod cleanup;
pub mod clipboard;
pub mod config;
pub mod events;
pub mod webdav;

use crate::auth::auth_middleware;
use crate::clipboard::{
    delete_clipboard_file, get_clipboard_json, get_or_head_clipboard_file, handle_file_dir,
    put_clipboard_file, put_clipboard_json,
};
use crate::config::ServerConfig;
use crate::events::{sse_handler, ServerEvent};
use crate::webdav::dav_fallback;
use axum::extract::State;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::{Json, Router};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::{broadcast, watch};

pub struct AppState {
    pub config: ServerConfig,
    pub events: broadcast::Sender<ServerEvent>,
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
            "features": ["clipboard", "webdav", "transfer", "sse"]
        })),
    )
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/events", get(sse_handler))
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
