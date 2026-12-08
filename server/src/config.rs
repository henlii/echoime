/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_CLIPBOARD_JSON_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_MAX_CLIPBOARD_FILE_BYTES: u64 = 100 * 1024 * 1024;
pub const DEFAULT_MAX_DAV_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const DEFAULT_TRANSFER_TTL_HOURS: u64 = 168;
pub const DEFAULT_WORKER_THREADS: usize = 2;

#[derive(Debug, Clone, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: Vec<String>,
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub token: String,
    #[serde(default = "default_max_clipboard_json_bytes")]
    pub max_clipboard_json_bytes: u64,
    #[serde(default = "default_max_clipboard_file_bytes")]
    pub max_clipboard_file_bytes: u64,
    #[serde(default = "default_max_dav_file_bytes")]
    pub max_dav_file_bytes: u64,
    #[serde(default = "default_transfer_ttl_hours")]
    pub transfer_ttl_hours: u64,
    #[serde(default = "default_worker_threads")]
    pub worker_threads: usize,
}

fn default_bind() -> Vec<String> {
    vec!["127.0.0.1:5034".to_string()]
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("./data")
}

fn default_max_clipboard_json_bytes() -> u64 {
    DEFAULT_MAX_CLIPBOARD_JSON_BYTES
}

fn default_max_clipboard_file_bytes() -> u64 {
    DEFAULT_MAX_CLIPBOARD_FILE_BYTES
}

fn default_max_dav_file_bytes() -> u64 {
    DEFAULT_MAX_DAV_FILE_BYTES
}

fn default_transfer_ttl_hours() -> u64 {
    DEFAULT_TRANSFER_TTL_HOURS
}

fn default_worker_threads() -> usize {
    DEFAULT_WORKER_THREADS
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            data_dir: default_data_dir(),
            username: String::new(),
            password: String::new(),
            token: String::new(),
            max_clipboard_json_bytes: DEFAULT_MAX_CLIPBOARD_JSON_BYTES,
            max_clipboard_file_bytes: DEFAULT_MAX_CLIPBOARD_FILE_BYTES,
            max_dav_file_bytes: DEFAULT_MAX_DAV_FILE_BYTES,
            transfer_ttl_hours: DEFAULT_TRANSFER_TTL_HOURS,
            worker_threads: DEFAULT_WORKER_THREADS,
        }
    }
}

impl ServerConfig {
    pub fn load(config_path: Option<&Path>) -> Result<Self, String> {
        let mut cfg = if let Some(path) = config_path {
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("读取配置文件 {} 失败：{e}", path.display()))?;
            toml::from_str::<ServerConfig>(&raw)
                .map_err(|e| format!("解析配置文件 {} 失败：{e}", path.display()))?
        } else {
            ServerConfig::default()
        };

        if let Ok(val) = std::env::var("ECHOIME_BIND") {
            let addrs: Vec<String> = val
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !addrs.is_empty() {
                cfg.bind = addrs;
            }
        }
        if let Ok(val) = std::env::var("ECHOIME_DATA_DIR") {
            if !val.trim().is_empty() {
                cfg.data_dir = PathBuf::from(val.trim());
            }
        }
        if let Ok(val) = std::env::var("ECHOIME_USER") {
            cfg.username = val;
        }
        if let Ok(val) = std::env::var("ECHOIME_PASS") {
            cfg.password = val;
        }
        if let Ok(val) = std::env::var("ECHOIME_TOKEN") {
            cfg.token = val;
        }

        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&mut self) -> Result<(), String> {
        self.bind = self
            .bind
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if self.bind.is_empty() {
            return Err("配置错误：bind 不能为空".to_string());
        }
        if self.worker_threads == 0 {
            self.worker_threads = 1;
        } else if self.worker_threads > 16 {
            self.worker_threads = 16;
        }
        let has_basic = !self.username.is_empty() && !self.password.is_empty();
        let has_token = !self.token.is_empty() || (self.username.is_empty() && !self.password.is_empty());
        if !has_basic && !has_token {
            return Err("安全校验失败：必须配置 username+password 或 token，禁止无认证启动".to_string());
        }
        Ok(())
    }

    pub fn clipboard_dir(&self) -> PathBuf {
        self.data_dir.join("clipboard")
    }

    pub fn clipboard_file_dir(&self) -> PathBuf {
        self.clipboard_dir().join("file")
    }

    pub fn dav_dir(&self) -> PathBuf {
        self.data_dir.join("dav")
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        fs::create_dir_all(self.clipboard_file_dir())
            .map_err(|e| format!("创建剪贴板目录失败：{e}"))?;
        fs::create_dir_all(self.dav_dir()).map_err(|e| format!("创建 WebDAV 目录失败：{e}"))?;
        Ok(())
    }
}
