/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_AUTO_SYNC_MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_MANUAL_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
pub const DEFAULT_UI_PORT: u16 = 18533;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default)]
    pub server_primary_url: String,
    #[serde(default)]
    pub server_backup_url: String,
    #[serde(default)]
    pub server_username: String,
    #[serde(default)]
    pub server_password: String,
    #[serde(default)]
    pub use_separate_endpoints: bool,

    #[serde(default)]
    pub sc_enabled: bool,
    #[serde(default)]
    pub sc_primary_url: String,
    #[serde(default)]
    pub sc_backup_url: String,
    #[serde(default)]
    pub sc_username: String,
    #[serde(default)]
    pub sc_password: String,
    #[serde(default = "default_true")]
    pub sc_auto_push: bool,
    #[serde(default = "default_sc_poll_sec")]
    pub sc_poll_interval_sec: u64,
    #[serde(default = "default_true")]
    pub sc_download_files: bool,
    #[serde(default = "default_auto_sync_max")]
    pub sc_auto_sync_max_bytes: u64,

    #[serde(default)]
    pub rime_enabled: bool,
    #[serde(default)]
    pub rime_primary_url: String,
    #[serde(default)]
    pub rime_backup_url: String,
    #[serde(default)]
    pub rime_username: String,
    #[serde(default)]
    pub rime_password: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "default_rime_interval_min")]
    pub rime_sync_interval_min: u64,
    #[serde(default)]
    pub weasel_deployer_path: String,
    #[serde(default)]
    pub rime_sync_dir: String,

    #[serde(default = "default_inbox_poll_sec")]
    pub inbox_poll_interval_sec: u64,
    #[serde(default)]
    pub downloads_dir: String,
    #[serde(default = "default_ui_port")]
    pub ui_port: u16,
}

fn default_true() -> bool {
    true
}
fn default_sc_poll_sec() -> u64 {
    3
}
fn default_auto_sync_max() -> u64 {
    DEFAULT_AUTO_SYNC_MAX_BYTES
}
fn default_rime_interval_min() -> u64 {
    30
}
fn default_inbox_poll_sec() -> u64 {
    15
}
fn default_ui_port() -> u16 {
    DEFAULT_UI_PORT
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_primary_url: String::new(),
            server_backup_url: String::new(),
            server_username: String::new(),
            server_password: String::new(),
            use_separate_endpoints: false,
            sc_enabled: false,
            sc_primary_url: String::new(),
            sc_backup_url: String::new(),
            sc_username: String::new(),
            sc_password: String::new(),
            sc_auto_push: true,
            sc_poll_interval_sec: default_sc_poll_sec(),
            sc_download_files: true,
            sc_auto_sync_max_bytes: DEFAULT_AUTO_SYNC_MAX_BYTES,
            rime_enabled: false,
            rime_primary_url: String::new(),
            rime_backup_url: String::new(),
            rime_username: String::new(),
            rime_password: String::new(),
            device_id: String::new(),
            display_name: String::new(),
            rime_sync_interval_min: default_rime_interval_min(),
            weasel_deployer_path: String::new(),
            rime_sync_dir: String::new(),
            inbox_poll_interval_sec: default_inbox_poll_sec(),
            downloads_dir: String::new(),
            ui_port: DEFAULT_UI_PORT,
        }
    }
}

impl AppConfig {
    pub fn migrate_legacy_endpoints(&mut self) {
        if !self.server_primary_url.trim().is_empty() {
            return;
        }
        let sc_p = self.sc_primary_url.trim().to_string();
        let rime_p = self.rime_primary_url.trim().to_string();
        if sc_p.is_empty() && rime_p.is_empty() {
            return;
        }
        if !sc_p.is_empty() && rime_p.is_empty() {
            self.server_primary_url = sc_p;
            self.server_backup_url = self.sc_backup_url.trim().to_string();
            self.server_username = self.sc_username.clone();
            self.server_password = self.sc_password.clone();
            self.use_separate_endpoints = false;
            return;
        }
        if !rime_p.is_empty() && sc_p.is_empty() {
            self.server_primary_url = rime_p;
            self.server_backup_url = self.rime_backup_url.trim().to_string();
            self.server_username = self.rime_username.clone();
            self.server_password = self.rime_password.clone();
            self.use_separate_endpoints = false;
            return;
        }
        let same_url = sc_p.trim_end_matches('/').eq_ignore_ascii_case(rime_p.trim_end_matches('/'));
        let same_user = self.sc_username.trim() == self.rime_username.trim();
        let same_pass = self.sc_password == self.rime_password;
        self.server_primary_url = rime_p;
        self.server_backup_url = if !self.rime_backup_url.trim().is_empty() {
            self.rime_backup_url.trim().to_string()
        } else {
            self.sc_backup_url.trim().to_string()
        };
        self.server_username = self.rime_username.clone();
        self.server_password = if !self.rime_password.is_empty() {
            self.rime_password.clone()
        } else {
            self.sc_password.clone()
        };
        self.use_separate_endpoints = !(same_url && same_user && same_pass);
    }

    pub fn unified_endpoint(&self) -> crate::failover::EndpointConfig {
        crate::failover::EndpointConfig::new(
            &self.server_primary_url,
            &self.server_backup_url,
            &self.server_username,
            &self.server_password,
        )
    }

    pub fn effective_clipboard_endpoint(&self) -> crate::failover::EndpointConfig {
        if self.use_separate_endpoints && !self.sc_primary_url.trim().is_empty() {
            crate::failover::EndpointConfig::new(
                &self.sc_primary_url,
                &self.sc_backup_url,
                &self.sc_username,
                &self.sc_password,
            )
        } else {
            self.unified_endpoint()
        }
    }

    pub fn effective_webdav_endpoint(&self) -> crate::failover::EndpointConfig {
        if self.use_separate_endpoints && !self.rime_primary_url.trim().is_empty() {
            crate::failover::EndpointConfig::new(
                &self.rime_primary_url,
                &self.rime_backup_url,
                &self.rime_username,
                &self.rime_password,
            )
        } else {
            self.unified_endpoint()
        }
    }

    pub fn resolve_defaults(&mut self) {
        self.migrate_legacy_endpoints();
        if self.sc_poll_interval_sec < 2 {
            self.sc_poll_interval_sec = 2;
        } else if self.sc_poll_interval_sec > 300 {
            self.sc_poll_interval_sec = 300;
        }
        if self.sc_auto_sync_max_bytes == 0 || self.sc_auto_sync_max_bytes > DEFAULT_AUTO_SYNC_MAX_BYTES {
            self.sc_auto_sync_max_bytes = DEFAULT_AUTO_SYNC_MAX_BYTES;
        }
        if self.rime_sync_interval_min < 5 {
            self.rime_sync_interval_min = 5;
        } else if self.rime_sync_interval_min > 1440 {
            self.rime_sync_interval_min = 1440;
        }
        if self.inbox_poll_interval_sec < 5 {
            self.inbox_poll_interval_sec = 5;
        } else if self.inbox_poll_interval_sec > 300 {
            self.inbox_poll_interval_sec = 300;
        }
        if self.ui_port == 0 {
            self.ui_port = DEFAULT_UI_PORT;
        }
        if self.device_id.trim().is_empty() {
            if let Some(id) = read_weasel_installation_id() {
                self.device_id = id;
            }
        }
        if !is_valid_device_id(&self.device_id) {
            self.device_id = "echoime-desktop".to_string();
        }
        if self.display_name.trim().is_empty() {
            self.display_name = self.device_id.clone();
        }
        if self.rime_sync_dir.trim().is_empty() {
            if let Some(dir) = default_rime_sync_dir() {
                self.rime_sync_dir = dir.to_string_lossy().to_string();
            }
        }
        if self.weasel_deployer_path.trim().is_empty() {
            if let Some(p) = detect_weasel_deployer() {
                self.weasel_deployer_path = p.to_string_lossy().to_string();
            }
        }
        if self.downloads_dir.trim().is_empty() {
            self.downloads_dir = default_downloads_dir().to_string_lossy().to_string();
        }
    }

    pub fn load_or_default(path: &Path) -> Self {
        let mut cfg = fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<AppConfig>(&raw).ok())
            .unwrap_or_default();
        cfg.resolve_defaults();
        cfg
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
        }
        let body = serde_json::to_string_pretty(self).map_err(|e| format!("序列化配置失败：{e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, body.as_bytes()).map_err(|e| format!("写入临时配置失败：{e}"))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path).map_err(|e| format!("替换配置文件失败：{e}"))
    }
}

pub fn is_valid_device_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return false;
    }
    if trimmed.eq_ignore_ascii_case("echoime-transfer") {
        return false;
    }
    if trimmed == "." || trimmed == ".." {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local).join("EchoIME");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".config").join("echoime");
    }
    PathBuf::from(".echoime")
}

pub fn default_config_path() -> PathBuf {
    data_dir().join("config.json")
}

pub fn default_downloads_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return PathBuf::from(profile).join("Downloads").join("EchoIME");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("Downloads").join("EchoIME");
    }
    data_dir().join("downloads")
}

fn default_rime_sync_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return Some(PathBuf::from(appdata).join("Rime").join("sync"));
        }
    }
    None
}

fn read_weasel_installation_id() -> Option<String> {
    #[cfg(windows)]
    {
        let appdata = std::env::var("APPDATA").ok()?;
        let path = PathBuf::from(appdata).join("Rime").join("installation.yaml");
        let content = fs::read_to_string(path).ok()?;
        return parse_installation_id(&content);
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub fn parse_installation_id(yaml: &str) -> Option<String> {
    for line in yaml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("installation_id:") {
            let val = rest
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .trim()
                .to_string();
            if is_valid_device_id(&val) {
                return Some(val);
            }
        }
    }
    None
}

fn detect_weasel_deployer() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        for base in [r"C:\Program Files\Rime", r"C:\Program Files (x86)\Rime"] {
            let root = Path::new(base);
            if let Ok(entries) = fs::read_dir(root) {
                let mut candidates: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("WeaselDeployer.exe"))
                    .filter(|p| p.is_file())
                    .collect();
                candidates.sort();
                if let Some(found) = candidates.pop() {
                    return Some(found);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_validation_matches_android() {
        assert!(is_valid_device_id("pc-win-01"));
        assert!(is_valid_device_id("echoime_android.1"));
        assert!(!is_valid_device_id(""));
        assert!(!is_valid_device_id("echoime-transfer"));
        assert!(!is_valid_device_id("EchoIME-Transfer"));
        assert!(!is_valid_device_id("../evil"));
        assert!(!is_valid_device_id("bad/name"));
    }

    #[test]
    fn parses_weasel_installation_yaml() {
        let yaml = r#"
distribution_code_name: Weasel
installation_id: "pc-win-01"
sync_dir: "C:/Users/demo/AppData/Roaming/Rime/sync"
"#;
        assert_eq!(parse_installation_id(yaml).as_deref(), Some("pc-win-01"));
    }
}
