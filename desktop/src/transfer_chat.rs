/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_MESSAGES_PER_PEER: usize = 200;
const MAX_THUMB_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferChatMessage {
    pub id: String,
    pub peer_node_id: String,
    pub sender_node_id: String,
    pub sender_name: String,
    /// "out" | "in" | "system"
    pub direction: String,
    /// "text" | "image" | "file" | "system"
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub file_size: u64,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub local_path: String,
    #[serde(default)]
    pub remote_path: String,
    /// "direct" | "webdav"
    #[serde(default = "default_transport")]
    pub transport: String,
    /// "sending" | "sent" | "received" | "failed"
    #[serde(default = "default_status")]
    pub status: String,
    pub timestamp_ms: u64,
}

fn default_transport() -> String {
    "direct".to_string()
}

fn default_status() -> String {
    "sent".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerConnectionState {
    pub connected: bool,
    /// "direct" | "webdav" | "offline"
    pub transport: String,
    #[serde(default)]
    pub active_endpoint: String,
    #[serde(default)]
    pub last_connected_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTransferChat {
    #[serde(default)]
    sessions: HashMap<String, Vec<TransferChatMessage>>,
    #[serde(default)]
    unread: HashMap<String, usize>,
    #[serde(default)]
    consumed_webdav_ids: HashSet<String>,
}

pub struct TransferChatStore {
    path: PathBuf,
    data: PersistedTransferChat,
}

impl TransferChatStore {
    pub fn load(path: PathBuf) -> Self {
        let data = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<PersistedTransferChat>(&s).ok())
            .unwrap_or_default();
        Self { path, data }
    }

    fn save_atomic(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(json) = serde_json::to_string_pretty(&self.data) else {
            return;
        };
        let tmp = PathBuf::from(format!("{}.tmp", self.path.to_string_lossy()));
        if fs::write(&tmp, json.as_bytes()).is_ok() {
            if self.path.exists() {
                let _ = fs::remove_file(&self.path);
            }
            let _ = fs::rename(&tmp, &self.path);
        }
    }

    pub fn append_message(&mut self, msg: TransferChatMessage, mark_unread: bool) -> bool {
        let peer = msg.peer_node_id.clone();
        let list = self.data.sessions.entry(peer.clone()).or_default();
        if list.iter().any(|m| m.id == msg.id) {
            return false;
        }
        list.push(msg);
        if list.len() > MAX_MESSAGES_PER_PEER {
            let drain_count = list.len() - MAX_MESSAGES_PER_PEER;
            list.drain(0..drain_count);
        }
        if mark_unread {
            *self.data.unread.entry(peer).or_insert(0) += 1;
        }
        self.save_atomic();
        true
    }

    pub fn update_message_status(
        &mut self,
        peer_node_id: &str,
        msg_id: &str,
        status: &str,
        transport: Option<&str>,
    ) {
        if let Some(list) = self.data.sessions.get_mut(peer_node_id) {
            if let Some(m) = list.iter_mut().find(|m| m.id == msg_id) {
                m.status = status.to_string();
                if let Some(tr) = transport {
                    m.transport = tr.to_string();
                }
                self.save_atomic();
            }
        }
    }

    pub fn mark_read(&mut self, peer_node_id: &str) {
        if self.data.unread.remove(peer_node_id).is_some() {
            self.save_atomic();
        }
    }

    pub fn delete_message(&mut self, peer_node_id: &str, msg_id: &str) -> bool {
        let Some(list) = self.data.sessions.get_mut(peer_node_id) else {
            return false;
        };
        let before = list.len();
        list.retain(|m| m.id != msg_id);
        let removed = list.len() != before;
        if removed {
            self.save_atomic();
        }
        removed
    }

    pub fn clear_session(&mut self, peer_node_id: &str) {
        self.data.sessions.remove(peer_node_id);
        self.data.unread.remove(peer_node_id);
        self.save_atomic();
    }

    pub fn messages_for(&self, peer_node_id: &str) -> Vec<TransferChatMessage> {
        self.data
            .sessions
            .get(peer_node_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn all_sessions(&self) -> &HashMap<String, Vec<TransferChatMessage>> {
        &self.data.sessions
    }

    pub fn unread_count(&self, peer_node_id: &str) -> usize {
        self.data.unread.get(peer_node_id).copied().unwrap_or(0)
    }

    pub fn total_unread(&self) -> usize {
        self.data.unread.values().sum()
    }

    pub fn is_webdav_consumed(&self, msg_id: &str) -> bool {
        self.data.consumed_webdav_ids.contains(msg_id)
    }

    pub fn mark_webdav_consumed(&mut self, msg_id: &str) {
        if self.data.consumed_webdav_ids.insert(msg_id.to_string()) {
            if self.data.consumed_webdav_ids.len() > 2000 {
                let keep: HashSet<String> = self
                    .data
                    .consumed_webdav_ids
                    .iter()
                    .take(1000)
                    .cloned()
                    .collect();
                self.data.consumed_webdav_ids = keep;
            }
            self.save_atomic();
        }
    }
}

/// 为本地图片生成轻量缩略图 data URL（限制 64 KB 内，避免大原图撑爆 WebView2）。
pub fn build_image_preview_data_url(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let meta = fs::metadata(path).ok()?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    };
    if meta.len() <= MAX_THUMB_BYTES as u64 {
        let bytes = fs::read(path).ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        return Some(format!("data:{mime};base64,{b64}"));
    }
    #[cfg(windows)]
    {
        let img = image::open(path).ok()?;
        let thumb = img.thumbnail(280, 280);
        let mut buf = std::io::Cursor::new(Vec::new());
        thumb.write_to(&mut buf, image::ImageFormat::Jpeg).ok()?;
        let bytes = buf.into_inner();
        if bytes.len() <= MAX_THUMB_BYTES {
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            return Some(format!("data:image/jpeg;base64,{b64}"));
        }
    }
    None
}

pub fn guess_mime_and_is_image(file_name: &str) -> (String, bool) {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => ("image/png".into(), true),
        "jpg" | "jpeg" => ("image/jpeg".into(), true),
        "webp" => ("image/webp".into(), true),
        "gif" => ("image/gif".into(), true),
        "bmp" => ("image/bmp".into(), true),
        "pdf" => ("application/pdf".into(), false),
        "zip" => ("application/zip".into(), false),
        "txt" | "md" | "log" => ("text/plain".into(), false),
        "json" => ("application/json".into(), false),
        "apk" => ("application/vnd.android.package-archive".into(), false),
        "exe" => ("application/octet-stream".into(), false),
        _ => ("application/octet-stream".into(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_persists_dedups_and_tracks_unread() {
        let p = std::env::temp_dir().join(format!(
            "echoime_transfer_chat_test_{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&p);

        let mut store = TransferChatStore::load(p.clone());
        let msg = TransferChatMessage {
            id: "m1".into(),
            peer_node_id: "phone-1".into(),
            sender_node_id: "phone-1".into(),
            sender_name: "我的手机".into(),
            direction: "in".into(),
            kind: "text".into(),
            text: "你好".into(),
            file_name: String::new(),
            file_size: 0,
            mime_type: String::new(),
            local_path: String::new(),
            remote_path: String::new(),
            transport: "direct".into(),
            status: "received".into(),
            timestamp_ms: 1000,
        };
        assert!(store.append_message(msg.clone(), true));
        assert!(!store.append_message(msg, true));
        assert_eq!(store.unread_count("phone-1"), 1);

        let reloaded = TransferChatStore::load(p.clone());
        assert_eq!(reloaded.messages_for("phone-1").len(), 1);
        assert_eq!(reloaded.unread_count("phone-1"), 1);

        let mut store2 = reloaded;
        store2.mark_read("phone-1");
        assert_eq!(store2.unread_count("phone-1"), 0);
        assert!(store2.delete_message("phone-1", "m1"));
        assert!(store2.messages_for("phone-1").is_empty());

        let _ = fs::remove_file(&p);
    }
}
