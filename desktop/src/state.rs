/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::clipboard_history::{ClipboardHistoryItem, ClipboardHistoryStore};
use crate::config::{data_dir, AppConfig};
use crate::failover::EndpointConfig;
use crate::sync_clipboard::{CachedAttachment, PendingLargeAttachment};
use crate::transfer::{RemoteTransferFile, SyncNetworkNode};
use chrono::Local;
use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const MAX_LOG_RING: usize = 200;
const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDownloadProgress {
    pub model_id: String,
    pub model_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSnapshot {
    pub paused: bool,
    pub sc_enabled: bool,
    pub sc_healthy: bool,
    pub sc_status: String,
    pub rime_enabled: bool,
    pub webdav_healthy: bool,
    pub sse_connected: bool,
    pub rime_status: String,
    pub self_node: SyncNetworkNode,
    pub nodes: Vec<SyncNetworkNode>,
    pub incoming: Vec<RemoteTransferFile>,
    pub cached_attachment: Option<CachedAttachment>,
    pub pending_large: Option<PendingLargeAttachment>,
    pub queued_send_files: Vec<String>,
    pub downloads_dir: String,
    pub logs: Vec<String>,
}

pub struct LoopGuard {
    pub last_pulled_hash: Option<String>,
    pub last_pulled_at: Option<Instant>,
    pub last_etag: Option<String>,
    pub skip_hashes: HashSet<String>,
    pub suppress_clipboard_until: Option<Instant>,
}

impl Default for LoopGuard {
    fn default() -> Self {
        Self {
            last_pulled_hash: None,
            last_pulled_at: None,
            last_etag: None,
            skip_hashes: HashSet::new(),
            suppress_clipboard_until: None,
        }
    }
}

pub struct AppState {
    pub config_path: PathBuf,
    pub config: RwLock<AppConfig>,
    pub paused: AtomicBool,
    pub shutdown: AtomicBool,

    pub sc_healthy: AtomicBool,
    pub webdav_healthy: AtomicBool,
    pub sse_connected: AtomicBool,
    pub push_seq: AtomicU64,
    pub sc_status: RwLock<String>,
    pub rime_status: RwLock<String>,

    pub nodes: RwLock<Vec<SyncNetworkNode>>,
    pub incoming: RwLock<Vec<RemoteTransferFile>>,
    pub notified_inbox_paths: Mutex<HashSet<String>>,
    pub cached_attachment: RwLock<Option<CachedAttachment>>,
    pub pending_large: RwLock<Option<PendingLargeAttachment>>,
    pub queued_send_files: Mutex<Vec<String>>,
    pub loop_guard: Mutex<LoopGuard>,
    pub logs: Mutex<VecDeque<String>>,
    pub rime_sync_lock: Mutex<()>,

    // 桌面 2 期：语音输入、模型下载与 AI 助手运行时状态
    pub voice_recording: AtomicBool,
    pub voice_status: RwLock<String>,
    pub download_progress: RwLock<Option<ModelDownloadProgress>>,
    pub download_cancel: AtomicBool,
    pub ai_input_text: RwLock<String>,
    pub ai_output_text: RwLock<String>,
    pub ai_status: RwLock<String>,
    pub ai_busy: AtomicBool,
    pub ai_cancel: AtomicBool,
    pub last_foreground_hwnd: AtomicIsize,

    // 桌面 3 期：内置独立 librime 引擎与命名管道句柄、本地剪贴板历史
    pub builtin_ime: RwLock<Option<crate::ime_server::BuiltinImeHandle>>,
    pub clipboard_history: Mutex<ClipboardHistoryStore>,

    // 自动更新运行时状态
    pub available_update: RwLock<Option<crate::updater::AvailableUpdate>>,
    pub update_status: RwLock<String>,
    pub update_download_progress: RwLock<Option<crate::updater::UpdateDownloadProgress>>,
    pub update_cancel: AtomicBool,
}

impl AppState {
    pub fn new(config_path: PathBuf, config: AppConfig) -> Arc<Self> {
        Arc::new(Self {
            config_path,
            config: RwLock::new(config),
            paused: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            sc_healthy: AtomicBool::new(false),
            webdav_healthy: AtomicBool::new(false),
            sse_connected: AtomicBool::new(false),
            push_seq: AtomicU64::new(0),
            sc_status: RwLock::new("等待首次同步".to_string()),
            rime_status: RwLock::new("等待首次同步".to_string()),
            nodes: RwLock::new(Vec::new()),
            incoming: RwLock::new(Vec::new()),
            notified_inbox_paths: Mutex::new(HashSet::new()),
            cached_attachment: RwLock::new(None),
            pending_large: RwLock::new(None),
            queued_send_files: Mutex::new(Vec::new()),
            loop_guard: Mutex::new(LoopGuard::default()),
            logs: Mutex::new(VecDeque::with_capacity(MAX_LOG_RING)),
            rime_sync_lock: Mutex::new(()),
            voice_recording: AtomicBool::new(false),
            voice_status: RwLock::new("空闲".to_string()),
            download_progress: RwLock::new(None),
            download_cancel: AtomicBool::new(false),
            ai_input_text: RwLock::new(String::new()),
            ai_output_text: RwLock::new(String::new()),
            ai_status: RwLock::new("就绪".to_string()),
            ai_busy: AtomicBool::new(false),
            ai_cancel: AtomicBool::new(false),
            last_foreground_hwnd: AtomicIsize::new(0),
            builtin_ime: RwLock::new(None),
            clipboard_history: Mutex::new(ClipboardHistoryStore::load_or_default(
                &data_dir().join("clipboard_history.json"),
            )),
            available_update: RwLock::new(None),
            update_status: RwLock::new("当前已是最新版本".to_string()),
            update_download_progress: RwLock::new(None),
            update_cancel: AtomicBool::new(false),
        })
    }

    pub fn unified_endpoint(&self) -> EndpointConfig {
        self.config.read().unwrap().unified_endpoint()
    }

    pub fn sc_endpoint(&self) -> EndpointConfig {
        self.config.read().unwrap().effective_clipboard_endpoint()
    }

    pub fn webdav_endpoint(&self) -> EndpointConfig {
        self.config.read().unwrap().effective_webdav_endpoint()
    }

    pub fn sc_cache_dir(&self) -> PathBuf {
        data_dir().join("cache").join("syncclipboard")
    }

    pub fn clipboard_history_path(&self) -> PathBuf {
        data_dir().join("clipboard_history.json")
    }

    pub fn record_clipboard_item(&self, item: ClipboardHistoryItem) {
        if let Ok(mut store) = self.clipboard_history.lock() {
            store.record_entry(item);
            let _ = store.save_atomic(&self.clipboard_history_path());
        }
    }

    pub fn log(&self, msg: impl AsRef<str>) {
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
        let line = format!("[{ts}] {}", msg.as_ref());
        if let Ok(mut q) = self.logs.lock() {
            if q.len() >= MAX_LOG_RING {
                q.pop_front();
            }
            q.push_back(line.clone());
        }
        let log_path = data_dir().join("echoime.log");
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(meta) = fs::metadata(&log_path) {
            if meta.len() > MAX_LOG_FILE_BYTES {
                let bak = data_dir().join("echoime.log.1");
                let _ = fs::remove_file(&bak);
                let _ = fs::rename(&log_path, &bak);
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "{line}");
        }
    }

    pub fn mark_pulled_hash(&self, hash: &str) {
        if let Ok(mut g) = self.loop_guard.lock() {
            g.last_pulled_hash = Some(hash.to_string());
            g.last_pulled_at = Some(Instant::now());
            g.skip_hashes.insert(hash.to_string());
            if g.skip_hashes.len() > 64 {
                g.skip_hashes.clear();
                g.skip_hashes.insert(hash.to_string());
            }
            g.suppress_clipboard_until = Some(Instant::now() + Duration::from_secs(3));
        }
    }

    pub fn suppress_clipboard_for(&self, dur: Duration) {
        if let Ok(mut g) = self.loop_guard.lock() {
            let target = Instant::now() + dur;
            g.suppress_clipboard_until = match g.suppress_clipboard_until {
                Some(existing) if existing > target => Some(existing),
                _ => Some(target),
            };
        }
    }

    pub fn is_clipboard_suppressed(&self) -> bool {
        if let Ok(g) = self.loop_guard.lock() {
            if let Some(until) = g.suppress_clipboard_until {
                return Instant::now() < until;
            }
        }
        false
    }

    pub fn is_loop_hash(&self, hash: &str) -> bool {
        if let Ok(g) = self.loop_guard.lock() {
            if let Some(until) = g.suppress_clipboard_until {
                if Instant::now() < until {
                    return true;
                }
            }
            if let (Some(prev), Some(at)) = (&g.last_pulled_hash, g.last_pulled_at) {
                if prev == hash && at.elapsed() < Duration::from_secs(15) {
                    return true;
                }
            }
        }
        false
    }

    pub fn snapshot(&self) -> StatusSnapshot {
        let cfg = self.config.read().unwrap().clone();
        StatusSnapshot {
            paused: self.paused.load(Ordering::Relaxed),
            sc_enabled: cfg.sc_enabled,
            sc_healthy: self.sc_healthy.load(Ordering::Relaxed),
            sc_status: self.sc_status.read().unwrap().clone(),
            rime_enabled: cfg.rime_enabled,
            webdav_healthy: self.webdav_healthy.load(Ordering::Relaxed),
            sse_connected: self.sse_connected.load(Ordering::Relaxed),
            rime_status: self.rime_status.read().unwrap().clone(),
            self_node: SyncNetworkNode {
                node_id: cfg.device_id.clone(),
                display_name: cfg.display_name.clone(),
                platform: if cfg!(windows) { "windows" } else { "linux" }.to_string(),
                app: "EchoIME Companion".to_string(),
                last_seen_ms: crate::sync_clipboard::now_ms(),
                discovered_from_rime: false,
            },
            nodes: self.nodes.read().unwrap().clone(),
            incoming: self.incoming.read().unwrap().clone(),
            cached_attachment: self.cached_attachment.read().unwrap().clone(),
            pending_large: self.pending_large.read().unwrap().clone(),
            queued_send_files: self.queued_send_files.lock().unwrap().clone(),
            downloads_dir: cfg.downloads_dir,
            logs: self.logs.lock().unwrap().iter().cloned().collect(),
        }
    }
}
