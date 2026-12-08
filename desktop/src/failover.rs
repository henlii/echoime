/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::blocking::Response;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct EndpointConfig {
    pub primary_url: String,
    pub backup_url: Option<String>,
    pub username: String,
    pub password: String,
}

impl EndpointConfig {
    pub fn new(primary: &str, backup: &str, username: &str, password: &str) -> Self {
        let p = primary.trim().trim_end_matches('/').to_string();
        let b = backup.trim().trim_end_matches('/').to_string();
        let backup_opt = if !b.is_empty() && b != p { Some(b) } else { None };
        Self {
            primary_url: p,
            backup_url: backup_opt,
            username: username.to_string(),
            password: password.to_string(),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.primary_url.is_empty()
    }

    pub fn basic_auth_header(&self) -> Option<String> {
        if !self.username.trim().is_empty() {
            let raw = format!("{}:{}", self.username, self.password);
            return Some(format!("Basic {}", STANDARD.encode(raw.as_bytes())));
        }
        let token = self.password.trim();
        if !token.is_empty() {
            return Some(format!("Bearer {token}"));
        }
        None
    }
}

#[derive(Debug)]
pub enum SyncError {
    NonRetryable(String),
    Retryable(String),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::NonRetryable(m) | SyncError::Retryable(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for SyncError {}

#[derive(Debug)]
pub struct AttemptResult<T> {
    pub value: T,
    pub endpoint_url: String,
    pub used_backup: bool,
}

pub struct EndpointFailover {
    config: EndpointConfig,
    sticky_duration: Duration,
    prefer_backup_until: Mutex<Option<Instant>>,
}

impl EndpointFailover {
    pub fn new(config: EndpointConfig) -> Self {
        Self {
            config,
            sticky_duration: Duration::from_secs(60),
            prefer_backup_until: Mutex::new(None),
        }
    }

    pub fn config(&self) -> &EndpointConfig {
        &self.config
    }

    fn ordered_candidates(&self) -> Result<Vec<(String, bool)>, SyncError> {
        if self.config.primary_url.is_empty() {
            return Err(SyncError::NonRetryable("未配置主服务器地址".to_string()));
        }
        let Some(backup) = &self.config.backup_url else {
            return Ok(vec![(self.config.primary_url.clone(), false)]);
        };
        let prefer_backup = self
            .prefer_backup_until
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|until| Instant::now() < until)
            .unwrap_or(false);
        if prefer_backup {
            Ok(vec![
                (backup.clone(), true),
                (self.config.primary_url.clone(), false),
            ])
        } else {
            Ok(vec![
                (self.config.primary_url.clone(), false),
                (backup.clone(), true),
            ])
        }
    }

    pub fn execute<T, ReqFn, HandleFn>(
        &self,
        mut request_fn: ReqFn,
        mut handle_fn: HandleFn,
    ) -> Result<AttemptResult<T>, SyncError>
    where
        ReqFn: FnMut(&str) -> Result<Response, SyncError>,
        HandleFn: FnMut(Response, &str, bool) -> Result<T, SyncError>,
    {
        let candidates = self.ordered_candidates()?;
        let mut last_err: Option<SyncError> = None;

        for (idx, (url, is_backup)) in candidates.iter().enumerate() {
            let has_next = idx + 1 < candidates.len();
            match request_fn(url) {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if (500..=599).contains(&status) && has_next {
                        last_err = Some(SyncError::Retryable(format!(
                            "服务端返回 HTTP {status}（{url}）"
                        )));
                        continue;
                    }
                    match handle_fn(resp, url, *is_backup) {
                        Ok(val) => {
                            if !(500..=599).contains(&status) {
                                self.record_success(*is_backup);
                            }
                            return Ok(AttemptResult {
                                value: val,
                                endpoint_url: url.clone(),
                                used_backup: *is_backup,
                            });
                        }
                        Err(e @ SyncError::NonRetryable(_)) => return Err(e),
                        Err(e @ SyncError::Retryable(_)) => {
                            last_err = Some(e);
                            if !has_next {
                                return Err(last_err.unwrap());
                            }
                        }
                    }
                }
                Err(e @ SyncError::NonRetryable(_)) => return Err(e),
                Err(e @ SyncError::Retryable(_)) => {
                    last_err = Some(e);
                    if !has_next {
                        return Err(last_err.unwrap());
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| SyncError::Retryable("所有配置端点均不可达".to_string())))
    }

    fn record_success(&self, used_backup: bool) {
        if let Ok(mut guard) = self.prefer_backup_until.lock() {
            *guard = if used_backup {
                Some(Instant::now() + self.sticky_duration)
            } else {
                None
            };
        }
    }

    pub fn is_preferring_backup(&self) -> bool {
        self.prefer_backup_until
            .lock()
            .ok()
            .and_then(|g| *g)
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }
}
