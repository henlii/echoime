/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_AUTO_SYNC_MAX_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_TRANSFER_FILE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_MANUAL_DOWNLOAD_BYTES: u64 = MAX_TRANSFER_FILE_BYTES;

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
    pub rime_sync_dir: String,

    #[serde(default = "default_inbox_poll_sec")]
    pub inbox_poll_interval_sec: u64,
    #[serde(default)]
    pub downloads_dir: String,

    // 桌面 2 期：全局热键、在线/离线 ASR、LLM 与万象语法
    #[serde(default = "default_voice_hotkey")]
    pub voice_hotkey: String,
    #[serde(default = "default_ai_hotkey")]
    pub ai_hotkey: String,
    #[serde(default = "default_clipboard_hotkey")]
    pub clipboard_hotkey: String,

    #[serde(default = "default_asr_mode")]
    pub asr_mode: String,
    #[serde(default)]
    pub asr_primary_url: String,
    #[serde(default)]
    pub asr_backup_url: String,
    #[serde(default)]
    pub asr_api_key: String,
    #[serde(default)]
    pub asr_model: String,
    #[serde(default = "default_asr_language")]
    pub asr_language: String,
    #[serde(default)]
    pub asr_prompt: String,
    #[serde(default = "default_ai_timeout_sec")]
    pub asr_timeout_sec: u64,
    #[serde(default)]
    pub offline_asr_model_id: String,
    #[serde(default)]
    pub offline_asr_cli_path: String,

    #[serde(default)]
    pub llm_post_process_enabled: bool,
    #[serde(default)]
    pub llm_primary_url: String,
    #[serde(default)]
    pub llm_backup_url: String,
    #[serde(default)]
    pub llm_api_key: String,
    #[serde(default)]
    pub llm_model: String,
    #[serde(default = "default_llm_system_prompt")]
    pub llm_system_prompt: String,
    #[serde(default = "default_ai_timeout_sec")]
    pub llm_timeout_sec: u64,
    #[serde(default)]
    pub style_profile_work: String,
    #[serde(default)]
    pub style_profile_casual: String,
    #[serde(default)]
    pub custom_ai_actions_json: String,
    #[serde(default)]
    pub online_presets_json: String,
    #[serde(default)]
    pub active_asr_preset_id: String,
    #[serde(default)]
    pub active_llm_preset_id: String,
    #[serde(default)]
    pub model_providers: Vec<crate::ai_client::ModelProviderConfig>,
    #[serde(default)]
    pub active_llm_provider_id: String,
    #[serde(default)]
    pub active_asr_provider_id: String,
    #[serde(default)]
    pub configured_models: Vec<crate::ai_client::ConfiguredModel>,
    #[serde(default)]
    pub selected_llm_model_id: String,
    #[serde(default)]
    pub selected_asr_model_id: String,
    #[serde(default)]
    pub selected_voice_polish_model_id: String,

    #[serde(default)]
    pub model_mirror_prefix: String,
    #[serde(default)]
    pub active_grammar_id: String,

    // 桌面独立输入法 2 期：微信风候选窗、光标旁中/英胶囊与悬浮迷你状态栏
    #[serde(default = "default_ime_theme_id")]
    pub ime_theme_id: String,
    #[serde(default = "default_true")]
    pub ime_horizontal: bool,
    #[serde(default = "default_ime_font_size")]
    pub ime_font_size: u32,
    #[serde(default = "default_true")]
    pub ime_show_floating_bar: bool,
    #[serde(default = "default_true")]
    pub ime_show_mode_pill: bool,
    #[serde(default = "default_neg_one")]
    pub ime_floating_bar_x: i32,
    #[serde(default = "default_neg_one")]
    pub ime_floating_bar_y: i32,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default = "default_true")]
    pub ime_emoji_enabled: bool,
    #[serde(default)]
    pub ime_auto_space_cn_en: bool,
    #[serde(default = "default_true")]
    pub ime_auto_convert_symbol: bool,
    #[serde(default = "default_true")]
    pub ime_auto_pair_punct: bool,
    #[serde(default = "default_true")]
    pub ime_remember_app_mode: bool,
    #[serde(default)]
    pub offline_privacy_mode: bool,
    #[serde(default)]
    pub correction_default_migrated_v2: bool,
    #[serde(default)]
    pub wowtype_correction_migrated_v1: bool,
    #[serde(default)]
    pub asr_bilingual_migrated_v1: bool,
    #[serde(default)]
    pub custom_phrases: Vec<crate::custom_phrases::CustomPhrase>,

    // 自动更新设置（每 10 分钟固定检查，开关仅控制是否自动更新）
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default)]
    pub update_manifest_url: String,
    #[serde(default)]
    pub skipped_update_version: String,
    #[serde(default)]
    pub last_update_check_ms: u64,
    #[serde(default)]
    pub last_notified_update_version: String,
    #[serde(default)]
    pub cached_update: Option<crate::updater::AvailableUpdate>,

    // 分类词库与自动更新设置
    #[serde(default = "default_true")]
    pub dict_auto_update: bool,
    #[serde(default)]
    pub dict_manifest_url: String,
    #[serde(default = "default_enabled_dict_packs")]
    pub enabled_dict_packs: Vec<String>,
    #[serde(default = "default_enabled_dict_packs")]
    pub known_dict_pack_ids: Vec<String>,
    #[serde(default)]
    pub last_dict_check_ms: u64,
    // 资源管理器文件右键菜单「使用回响输入法传输」
    #[serde(default)]
    pub explorer_context_menu_enabled: bool,
}

fn default_enabled_dict_packs() -> Vec<String> {
    vec!["daily_chat".to_string(), "hotwords".to_string()]
}

fn default_true() -> bool {
    true
}
fn default_sc_poll_sec() -> u64 {
    2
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
fn default_voice_hotkey() -> String {
    "alt+v".to_string()
}
fn default_ai_hotkey() -> String {
    "alt+q".to_string()
}
fn default_clipboard_hotkey() -> String {
    "alt+c".to_string()
}
fn default_asr_mode() -> String {
    "online".to_string()
}
fn default_asr_language() -> String {
    String::new()
}
fn default_ai_timeout_sec() -> u64 {
    25
}
fn default_ime_theme_id() -> String {
    "auto".to_string()
}
fn default_ime_font_size() -> u32 {
    16
}
fn default_neg_one() -> i32 {
    -1
}
const LEGACY_LLM_SYSTEM_PROMPT: &str =
    "你是中文语音输入润色助手。修正同音错字、去除口语停顿与重复词、补全恰当标点，严格保持原意不变，只输出最终文本，不要解释。";

pub fn default_llm_system_prompt() -> String {
    "你是中英混说语音输入润色助手。修正同音错字、去除口语停顿与重复词、补全恰当标点，严格保持原意不变；保留中英混说原貌，不要把英文翻译成中文，将明显被误听成中文谐音的常见英文术语还原为标准英文大小写（如多克→Docker、艾皮艾→API），只输出最终文本，不要解释。".to_string()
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
            rime_sync_dir: String::new(),
            inbox_poll_interval_sec: default_inbox_poll_sec(),
            downloads_dir: String::new(),
            voice_hotkey: default_voice_hotkey(),
            ai_hotkey: default_ai_hotkey(),
            clipboard_hotkey: default_clipboard_hotkey(),
            asr_mode: default_asr_mode(),
            asr_primary_url: String::new(),
            asr_backup_url: String::new(),
            asr_api_key: String::new(),
            asr_model: String::new(),
            asr_language: default_asr_language(),
            asr_prompt: String::new(),
            asr_timeout_sec: default_ai_timeout_sec(),
            offline_asr_model_id: String::new(),
            offline_asr_cli_path: String::new(),
            llm_post_process_enabled: false,
            llm_primary_url: String::new(),
            llm_backup_url: String::new(),
            llm_api_key: String::new(),
            llm_model: String::new(),
            llm_system_prompt: default_llm_system_prompt(),
            llm_timeout_sec: default_ai_timeout_sec(),
            style_profile_work: String::new(),
            style_profile_casual: String::new(),
            custom_ai_actions_json: String::new(),
            online_presets_json: String::new(),
            active_asr_preset_id: String::new(),
            active_llm_preset_id: String::new(),
            model_providers: Vec::new(),
            active_llm_provider_id: String::new(),
            active_asr_provider_id: String::new(),
            configured_models: Vec::new(),
            selected_llm_model_id: String::new(),
            selected_asr_model_id: String::new(),
            selected_voice_polish_model_id: String::new(),
            model_mirror_prefix: String::new(),
            active_grammar_id: String::new(),
            ime_theme_id: default_ime_theme_id(),
            ime_horizontal: true,
            ime_font_size: default_ime_font_size(),
            ime_show_floating_bar: true,
            ime_show_mode_pill: true,
            ime_floating_bar_x: -1,
            ime_floating_bar_y: -1,
            onboarding_completed: false,
            ime_emoji_enabled: true,
            ime_auto_space_cn_en: false,
            ime_auto_convert_symbol: true,
            ime_auto_pair_punct: true,
            ime_remember_app_mode: true,
            offline_privacy_mode: false,
            correction_default_migrated_v2: false,
            wowtype_correction_migrated_v1: false,
            asr_bilingual_migrated_v1: true,
            custom_phrases: Vec::new(),
            auto_update: true,
            update_manifest_url: String::new(),
            skipped_update_version: String::new(),
            last_update_check_ms: 0,
            last_notified_update_version: String::new(),
            cached_update: None,
            dict_auto_update: true,
            dict_manifest_url: String::new(),
            enabled_dict_packs: default_enabled_dict_packs(),
            known_dict_pack_ids: default_enabled_dict_packs(),
            last_dict_check_ms: 0,
            explorer_context_menu_enabled: false,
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
        crate::ai_client::migrate_configured_models(self);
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
        if self.downloads_dir.trim().is_empty() {
            self.downloads_dir = default_downloads_dir().to_string_lossy().to_string();
        }
        self.asr_timeout_sec = self.asr_timeout_sec.clamp(5, 120);
        self.llm_timeout_sec = self.llm_timeout_sec.clamp(5, 120);
        self.asr_mode = match self.asr_mode.trim().to_ascii_lowercase().as_str() {
            "offline" => "offline".to_string(),
            _ => "online".to_string(),
        };
        let vh = self.voice_hotkey.trim().to_ascii_lowercase();
        self.voice_hotkey = match vh.as_str() {
            "alt+v" | "ctrl+shift+v" | "f9" | "off" => vh,
            _ => default_voice_hotkey(),
        };
        let ah = self.ai_hotkey.trim().to_ascii_lowercase();
        self.ai_hotkey = match ah.as_str() {
            "alt+q" | "ctrl+shift+a" | "f10" | "off" => ah,
            _ => default_ai_hotkey(),
        };
        let ch = self.clipboard_hotkey.trim().to_ascii_lowercase();
        self.clipboard_hotkey = match ch.as_str() {
            "alt+c" | "ctrl+shift+h" | "f8" | "off" => ch,
            _ => default_clipboard_hotkey(),
        };
        if self.llm_system_prompt.trim().is_empty() {
            self.llm_system_prompt = default_llm_system_prompt();
        }
        if !self.asr_bilingual_migrated_v1 {
            if self.asr_language.trim().eq_ignore_ascii_case("zh") {
                self.asr_language.clear();
            }
            if self.llm_system_prompt.trim() == LEGACY_LLM_SYSTEM_PROMPT {
                self.llm_system_prompt = default_llm_system_prompt();
            }
            for m in &mut self.configured_models {
                if m.language.trim().eq_ignore_ascii_case("zh") {
                    m.language.clear();
                }
            }
            for p in &mut self.model_providers {
                if p.language.trim().eq_ignore_ascii_case("zh") {
                    p.language.clear();
                }
            }
            self.asr_bilingual_migrated_v1 = true;
        }
        self.ime_font_size = self.ime_font_size.clamp(13, 24);
        let theme = self.ime_theme_id.trim().to_ascii_lowercase();
        self.ime_theme_id = match theme.as_str() {
            "auto" | "echo_auto" | "echo_light" | "echo_dark" | "echo_wechat"
            | "echo_wechat_dark" | "echo_wechat_auto" => theme,
            _ => default_ime_theme_id(),
        };
    }

    pub fn load_or_default(path: &Path) -> Self {
        let mut cfg = match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<AppConfig>(&raw) {
                Ok(parsed) => parsed,
                Err(e) => {
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let fname = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("config.json");
                    let backup = path.with_file_name(format!("{fname}.corrupt.{ts}"));
                    let backup_ok = fs::rename(path, &backup).is_ok()
                        || fs::copy(path, &backup).is_ok();
                    let msg = if backup_ok {
                        format!(
                            "配置文件 {} 解析失败（{e}），已备份至 {} 并恢复默认配置",
                            path.display(),
                            backup.display()
                        )
                    } else {
                        format!(
                            "配置文件 {} 解析失败（{e}），备份失败，已恢复默认配置",
                            path.display()
                        )
                    };
                    eprintln!("[EchoIME] {msg}");
                    let log_path = data_dir().join("echoime.log");
                    if let Some(parent) = log_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if let Ok(mut f) = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&log_path)
                    {
                        use std::io::Write as _;
                        let _ = writeln!(f, "[startup] {msg}");
                    }
                    AppConfig::default()
                }
            },
            Err(_) => AppConfig::default(),
        };
        cfg.resolve_defaults();
        cfg
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        let body = serde_json::to_string_pretty(self).map_err(|e| format!("序列化配置失败：{e}"))?;
        write_bytes_atomic(path, body.as_bytes())
    }
}

static ATOMIC_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 生成同目录下的唯一临时文件路径（含进程 ID 与原子递增序号，避免多线程/多实例冲突）。
pub fn unique_temp_path(dest: &Path, tag: &str) -> PathBuf {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let fname = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let pid = std::process::id();
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    parent.join(format!(".{fname}.{tag}.{pid}.{seq}.tmp"))
}

/// 原子替换目标文件（绝不先 `remove_file(dest)`，避免落盘中途崩溃导致原文件丢失）。
pub fn atomic_rename_replace(src: &Path, dest: &Path) -> std::io::Result<()> {
    match fs::rename(src, dest) {
        Ok(()) => Ok(()),
        Err(err) => {
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStrExt;
                use windows_sys::Win32::Storage::FileSystem::{
                    MoveFileExW, MOVEFILE_REPLACE_EXISTING,
                };
                let src_w: Vec<u16> = src
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let dest_w: Vec<u16> = dest
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let ok = unsafe {
                    MoveFileExW(src_w.as_ptr(), dest_w.as_ptr(), MOVEFILE_REPLACE_EXISTING)
                };
                if ok != 0 {
                    return Ok(());
                }
                let _ = err;
                Err(std::io::Error::last_os_error())
            }
            #[cfg(not(windows))]
            {
                Err(err)
            }
        }
    }
}

/// 写入唯一临时文件并原子替换目标路径。
pub fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    let tmp = unique_temp_path(path, "write");
    let write_res = (|| -> std::io::Result<()> {
        use std::io::Write as _;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.flush()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入临时文件失败：{e}"));
    }
    if let Err(e) = atomic_rename_replace(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("原子替换文件失败：{e}"));
    }
    Ok(())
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

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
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

    #[test]
    fn legacy_config_json_loads_phase2_ime_defaults() {
        let mut cfg: AppConfig = serde_json::from_str(r#"{"deviceId":"pc-test-01"}"#).unwrap();
        cfg.resolve_defaults();
        assert_eq!(cfg.ime_theme_id, "auto");
        assert!(cfg.ime_horizontal);
        assert_eq!(cfg.ime_font_size, 16);
        assert!(cfg.ime_show_floating_bar);
        assert!(cfg.ime_show_mode_pill);
        assert_eq!(cfg.ime_floating_bar_x, -1);
        assert_eq!(cfg.ime_floating_bar_y, -1);
        assert_eq!(cfg.clipboard_hotkey, "alt+c");
        assert!(!cfg.onboarding_completed);
        assert!(cfg.auto_update);
        assert!(cfg.update_manifest_url.is_empty());
    }
}
