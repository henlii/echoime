/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::AppState;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use std::sync::Arc;
use subtle::ConstantTimeEq;

fn ct_eq_str(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    ab.len() == bb.len() && bool::from(ab.ct_eq(bb))
}

pub fn verify_authorization(header_value: &str, username: &str, password: &str, token: &str) -> bool {
    let trimmed = header_value.trim();
    if let Some(b64) = trimmed
        .strip_prefix("Basic ")
        .or_else(|| trimmed.strip_prefix("basic "))
    {
        if username.is_empty() || password.is_empty() {
            return false;
        }
        let Ok(decoded) = STANDARD.decode(b64.trim()) else {
            return false;
        };
        let Ok(pair) = std::str::from_utf8(&decoded) else {
            return false;
        };
        let Some((u, p)) = pair.split_once(':') else {
            return false;
        };
        return ct_eq_str(u, username) && ct_eq_str(p, password);
    }

    if let Some(bearer) = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
    {
        let candidate = bearer.trim();
        if candidate.is_empty() {
            return false;
        }
        if !token.is_empty() {
            return ct_eq_str(candidate, token);
        }
        if username.is_empty() && !password.is_empty() {
            return ct_eq_str(candidate, password);
        }
    }

    false
}

pub async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(|h| {
            verify_authorization(
                h,
                &state.config.username,
                &state.config.password,
                &state.config.token,
            )
        })
        .unwrap_or(false);

    if !ok {
        let mut resp = (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Basic realm=\"EchoIME Sync\""),
        );
        return resp;
    }

    next.run(req).await
}
