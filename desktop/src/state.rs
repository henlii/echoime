/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::clipboard_history::{ClipboardHistoryItem, ClipboardHistoryStore};
use crate::config::{data_dir, AppConfig};
use crate::failover::EndpointConfig;
use crate::sync_clipboard::{CachedAttachment, PendingLargeAttachment, SyncClipboardClient};
use crate::transfer::{RemoteTransferFile, SyncNetworkNode};
use crate::transfer_chat::{PeerConnectionState, TransferChatStore};
use chrono::Local;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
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
    pub last_remote_hash: Option<String>,
    pub local_echo_hash: Option<String>,
    pub last_etag: Option<String>,
    pub skip_hashes: HashSet<String>,
    pub suppress_clipboard_until: Option<Instant>,
}

impl Default for LoopGuard {
    fn default() -> Self {
        Self {
            last_pulled_hash: None,
            last_pulled_at: None,
            last_remote_hash: None,
            local_echo_hash: None,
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
    pub shutdown: Arc<AtomicBool>,

    pub sc_healthy: AtomicBool,
    pub webdav_healthy: AtomicBool,
    pub sse_connected: AtomicBool,
    pub sse_last_frame_ms: AtomicU64,
    pub sc_pull_in_flight: AtomicBool,
    pub sc_pull_pending: AtomicBool,
    pub sc_client: Mutex<Option<((String, Option<String>, String, String, u64), Arc<SyncClipboardClient>)>>,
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
    pub ai_req_gen: AtomicU64,
    pub last_foreground_hwnd: AtomicIsize,

    // 桌面 3 期：内置独立 librime 引擎与命名管道句柄、本地剪贴板历史
    pub builtin_ime: RwLock<Option<crate::ime_server::BuiltinImeHandle>>,
    pub clipboard_history: Mutex<ClipboardHistoryStore>,

    // 自动更新运行时状态
    pub available_update: RwLock<Option<crate::updater::AvailableUpdate>>,
    pub update_status: RwLock<String>,
    pub update_download_progress: RwLock<Option<crate::updater::UpdateDownloadProgress>>,
    pub update_cancel: AtomicBool,

    // 分类词库运行时状态
    pub dict_status: RwLock<String>,
    pub dict_syncing: AtomicBool,
    pub dict_downloading_id: RwLock<Option<String>>,

    // 微信风格直连文件传输助手状态
    pub transfer_chat: Mutex<TransferChatStore>,
    pub direct_server: RwLock<Option<crate::direct_transfer::DirectTransferInfo>>,
    pub peer_states: RwLock<HashMap<String, PeerConnectionState>>,
    pub transfer_hub_reconnect: AtomicBool,
}

impl AppState {
    pub fn new(config_path: PathBuf, config: AppConfig) -> Arc<Self> {
        let initial_paused = config.offline_privacy_mode;
        Arc::new(Self {
            config_path,
            config: RwLock::new(config),
            paused: AtomicBool::new(initial_paused),
            shutdown: Arc::new(AtomicBool::new(false)),
            sc_healthy: AtomicBool::new(false),
            webdav_healthy: AtomicBool::new(false),
            sse_connected: AtomicBool::new(false),
            sse_last_frame_ms: AtomicU64::new(0),
            sc_pull_in_flight: AtomicBool::new(false),
            sc_pull_pending: AtomicBool::new(false),
            sc_client: Mutex::new(None),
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
            ai_req_gen: AtomicU64::new(0),
            last_foreground_hwnd: AtomicIsize::new(0),
            builtin_ime: RwLock::new(None),
            clipboard_history: Mutex::new(ClipboardHistoryStore::load_or_default(
                &data_dir().join("clipboard_history.json"),
            )),
            available_update: RwLock::new(None),
            update_status: RwLock::new("当前已是最新版本".to_string()),
            update_download_progress: RwLock::new(None),
            update_cancel: AtomicBool::new(false),
            dict_status: RwLock::new(String::new()),
            dict_syncing: AtomicBool::new(false),
            dict_downloading_id: RwLock::new(None),
            transfer_chat: Mutex::new(TransferChatStore::load(
                data_dir().join("transfer_chat.json"),
            )),
            direct_server: RwLock::new(None),
            peer_states: RwLock::new(HashMap::new()),
            transfer_hub_reconnect: AtomicBool::new(false),
        })
    }

    pub fn unified_endpoint(&self) -> EndpointConfig {
        self.config.read().unwrap().unified_endpoint()
    }

    pub fn sc_endpoint(&self) -> EndpointConfig {
        self.config.read().unwrap().effective_clipboard_endpoint()
    }

    /// 复用长连接池与主备粘滞状态，避免每次推送/拉取重建 TCP/TLS 连接或反复等主端点超时。
    pub fn get_or_create_sc_client(
        &self,
        ep: &EndpointConfig,
        max_b: u64,
    ) -> Option<Arc<SyncClipboardClient>> {
        let key = (
            ep.primary_url.clone(),
            ep.backup_url.clone(),
            ep.username.clone(),
            ep.password.clone(),
            max_b,
        );
        if let Ok(mut guard) = self.sc_client.lock() {
            if let Some((cached_key, client)) = guard.as_ref() {
                if *cached_key == key {
                    return Some(client.clone());
                }
            }
            let client = Arc::new(SyncClipboardClient::new(ep.clone(), max_b).ok()?);
            *guard = Some((key, client.clone()));
            return Some(client);
        }
        SyncClipboardClient::new(ep.clone(), max_b).ok().map(Arc::new)
    }

    pub fn prefer_backup_for_sc(&self) -> bool {
        self.sc_client
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|(_, c)| c.is_preferring_backup()))
            .unwrap_or(false)
    }

    pub fn mark_sse_frame(&self) {
        self.sse_last_frame_ms
            .store(crate::sync_clipboard::now_ms(), Ordering::Relaxed);
    }

    pub fn is_sse_fresh(&self) -> bool {
        if !self.sse_connected.load(Ordering::Relaxed) {
            return false;
        }
        let last = self.sse_last_frame_ms.load(Ordering::Relaxed);
        if last == 0 {
            return false;
        }
        crate::sync_clipboard::now_ms().saturating_sub(last) <= 40_000
    }

    pub fn webdav_endpoint(&self) -> EndpointConfig {
        self.config.read().unwrap().effective_webdav_endpoint()
    }

    pub fn transfer_hub_endpoint(&self) -> EndpointConfig {
        let cfg = self.config.read().unwrap();
        let unified = cfg.unified_endpoint();
        if unified.is_configured() {
            return unified;
        }
        let dav = cfg.effective_webdav_endpoint();
        if dav.is_configured() {
            return dav;
        }
        cfg.effective_clipboard_endpoint()
    }

    pub fn sc_cache_dir(&self) -> PathBuf {
        data_dir().join("cache").join("syncclipboard")
    }

    pub fn sc_upload_tmp_dir(&self) -> PathBuf {
        data_dir().join("cache").join("syncclipboard_push")
    }

    pub fn clipboard_history_images_dir(&self) -> PathBuf {
        data_dir().join("cache").join("clipboard_history")
    }

    pub fn transfer_outbox_dir(&self) -> PathBuf {
        data_dir().join("cache").join("transfer_outbox")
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

    fn normalize_hash(hash: &str) -> String {
        hash.trim().to_ascii_uppercase()
    }

    pub fn mark_pulled_hash(&self, hash: &str) {
        let norm = Self::normalize_hash(hash);
        if norm.is_empty() {
            return;
        }
        if let Ok(mut g) = self.loop_guard.lock() {
            g.last_pulled_hash = Some(norm.clone());
            g.last_pulled_at = Some(Instant::now());
            g.last_remote_hash = Some(norm.clone());
            g.local_echo_hash = Some(norm.clone());
            g.skip_hashes.insert(norm.clone());
            if g.skip_hashes.len() > 64 {
                g.skip_hashes.clear();
                g.skip_hashes.insert(norm);
            }
            g.suppress_clipboard_until = Some(Instant::now() + Duration::from_secs(3));
        }
    }

    pub fn mark_pushed_hash(&self, hash: &str) {
        self.mark_pushed_hash_with_etag(hash, None);
    }

    pub fn mark_pushed_hash_with_etag(&self, hash: &str, etag: Option<&str>) {
        let norm = Self::normalize_hash(hash);
        if norm.is_empty() {
            return;
        }
        if let Ok(mut g) = self.loop_guard.lock() {
            g.last_remote_hash = Some(norm.clone());
            g.last_pulled_hash = Some(norm.clone());
            g.last_pulled_at = Some(Instant::now());
            g.last_etag = etag
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            if g.local_echo_hash.as_deref() != Some(norm.as_str()) {
                g.local_echo_hash = None;
            }
            g.skip_hashes.insert(norm.clone());
            if g.skip_hashes.len() > 64 {
                g.skip_hashes.clear();
                g.skip_hashes.insert(norm);
            }
        }
    }

    pub fn mark_local_clipboard_echo_hash(&self, hash: &str) {
        let norm = Self::normalize_hash(hash);
        if norm.is_empty() {
            return;
        }
        if let Ok(mut g) = self.loop_guard.lock() {
            g.local_echo_hash = Some(norm);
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
        let norm = Self::normalize_hash(hash);
        if let Ok(g) = self.loop_guard.lock() {
            if let Some(until) = g.suppress_clipboard_until {
                if Instant::now() < until {
                    return true;
                }
            }
            if let (Some(prev), Some(at)) = (&g.last_pulled_hash, g.last_pulled_at) {
                if prev == &norm && at.elapsed() < Duration::from_secs(15) {
                    return true;
                }
            }
        }
        false
    }

    pub fn should_skip_push_hash(&self, hash: &str) -> bool {
        let norm = Self::normalize_hash(hash);
        if norm.is_empty() {
            return true;
        }
        if let Ok(mut g) = self.loop_guard.lock() {
            if let Some(until) = g.suppress_clipboard_until {
                if Instant::now() < until {
                    return true;
                }
            }
            if g.last_remote_hash.as_deref() == Some(norm.as_str()) {
                return true;
            }
            if g.local_echo_hash.as_deref() == Some(norm.as_str()) {
                return true;
            }
            if let (Some(prev), Some(at)) = (&g.last_pulled_hash, g.last_pulled_at) {
                if prev == &norm && at.elapsed() < Duration::from_secs(15) {
                    return true;
                }
            }
            g.local_echo_hash = None;
        }
        false
    }

    pub fn should_skip_apply_pulled_hash(&self, hash: &str) -> bool {
        let norm = Self::normalize_hash(hash);
        if norm.is_empty() {
            return false;
        }
        if let Ok(g) = self.loop_guard.lock() {
            if g.last_remote_hash.as_deref() == Some(norm.as_str()) {
                return true;
            }
            if let (Some(prev), Some(at)) = (&g.last_pulled_hash, g.last_pulled_at) {
                if prev == &norm && at.elapsed() < Duration::from_secs(15) {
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
                direct_endpoints: self
                    .direct_server
                    .read()
                    .unwrap()
                    .as_ref()
                    .map(|d| d.endpoints.clone())
                    .unwrap_or_default(),
                direct_token: self
                    .direct_server
                    .read()
                    .unwrap()
                    .as_ref()
                    .map(|d| d.token.clone())
                    .unwrap_or_default(),
                protocol_version: 2,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> Arc<AppState> {
        let tmp = std::env::temp_dir().join("echoime-state-test-config.json");
        AppState::new(tmp, AppConfig::default())
    }

    #[test]
    fn loop_guard_blocks_unchanged_remote_and_local_echo_hashes() {
        let st = test_state();
        let hash_a = "AAAA1111";
        let hash_b = "BBBB2222";
        let reencoded_img_hash = "CCCC3333";

        // 1. 拉取 A 后，即使超过 15 秒，服务端仍为 A，绝不重复推送
        st.mark_pulled_hash(hash_a);
        {
            let mut g = st.loop_guard.lock().unwrap();
            g.suppress_clipboard_until = None;
            g.last_pulled_at = Some(Instant::now() - Duration::from_secs(60));
        }
        assert!(st.should_skip_push_hash("aaaa1111"));
        assert!(st.should_skip_apply_pulled_hash("aaaa1111"));

        // 2. 重编码图片写入本机剪贴板后，延迟回调命中 local_echo_hash 必须跳过
        st.mark_local_clipboard_echo_hash(reencoded_img_hash);
        assert!(st.should_skip_push_hash("cccc3333"));

        // 3. 用户复制全新内容 B：允许推送，更新 last_remote_hash 为 B
        assert!(!st.should_skip_push_hash(hash_b));
        st.mark_pushed_hash(hash_b);
        assert!(st.should_skip_push_hash(hash_b));
        assert!(st.should_skip_apply_pulled_hash(hash_b));

        // 4. 服务端已切换为 B 后，用户主动再次复制 A 允许重新推送
        assert!(!st.should_skip_push_hash(hash_a));
    }
}
