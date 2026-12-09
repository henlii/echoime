/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 桌面端本地剪贴板历史存储（按时间倒序、同内容去重仅更新时间戳、支持置顶与原子持久化）。
 */
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const MAX_CLIPBOARD_HISTORY: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClipboardEntryKind {
    Text,
    Image,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardHistoryItem {
    pub id: String,
    pub kind: ClipboardEntryKind,
    pub preview: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub byte_size: u64,
    pub timestamp_ms: u64,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardHistoryStore {
    #[serde(default)]
    pub items: Vec<ClipboardHistoryItem>,
}

impl ClipboardHistoryStore {
    pub fn load_or_default(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建剪贴板历史目录失败：{e}"))?;
        }
        let body = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化剪贴板历史失败：{e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, body.as_bytes()).map_err(|e| format!("写入剪贴板临时文件失败：{e}"))?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path).map_err(|e| format!("替换剪贴板历史文件失败：{e}"))
    }

    /// 写入新条目：同哈希不重复入库，保留原置顶状态并刷新时间戳，按时间倒序排列。
    pub fn record_entry(&mut self, incoming: ClipboardHistoryItem) {
        if incoming.id.is_empty() {
            return;
        }
        if let Some(existing) = self.items.iter_mut().find(|it| it.id == incoming.id) {
            existing.timestamp_ms = incoming.timestamp_ms.max(existing.timestamp_ms);
            if !incoming.preview.is_empty() {
                existing.preview = incoming.preview;
            }
            if !incoming.text.is_empty() {
                existing.text = incoming.text;
            }
            if !incoming.file_name.is_empty() {
                existing.file_name = incoming.file_name;
            }
            if incoming.byte_size > 0 {
                existing.byte_size = incoming.byte_size;
            }
        } else {
            self.items.push(incoming);
        }
        self.sort_in_place();
        self.prune_overflow();
    }

    pub fn toggle_pin(&mut self, id: &str) -> bool {
        if let Some(it) = self.items.iter_mut().find(|x| x.id == id) {
            it.pinned = !it.pinned;
            let pinned = it.pinned;
            self.sort_in_place();
            return pinned;
        }
        false
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|x| x.id != id);
        self.items.len() < before
    }

    pub fn clear_unpinned(&mut self) {
        self.items.retain(|x| x.pinned);
    }

    pub fn find(&self, id: &str) -> Option<ClipboardHistoryItem> {
        self.items.iter().find(|x| x.id == id).cloned()
    }

    pub fn items_sorted(&self) -> Vec<ClipboardHistoryItem> {
        let mut out = self.items.clone();
        out.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.timestamp_ms.cmp(&a.timestamp_ms)));
        out
    }

    fn sort_in_place(&mut self) {
        self.items
            .sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| b.timestamp_ms.cmp(&a.timestamp_ms)));
    }

    fn prune_overflow(&mut self) {
        if self.items.len() <= MAX_CLIPBOARD_HISTORY {
            return;
        }
        let mut unpinned_keep = MAX_CLIPBOARD_HISTORY.saturating_sub(
            self.items.iter().filter(|x| x.pinned).count(),
        );
        self.items.retain(|x| {
            if x.pinned {
                true
            } else if unpinned_keep > 0 {
                unpinned_keep -= 1;
                true
            } else {
                false
            }
        });
    }
}

pub fn make_text_preview(text: &str) -> String {
    let mut collapsed = String::new();
    let mut prev_ws = false;
    for ch in text.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(ch);
            prev_ws = false;
        }
        if collapsed.chars().count() >= 120 {
            collapsed.push('…');
            break;
        }
    }
    collapsed
}

pub fn format_relative_time(ts_ms: u64, now_ms: u64) -> String {
    let diff_sec = now_ms.saturating_sub(ts_ms) / 1000;
    if diff_sec < 45 {
        "刚刚".to_string()
    } else if diff_sec < 3600 {
        format!("{} 分钟前", diff_sec / 60)
    } else if diff_sec < 86_400 {
        format!("{} 小时前", diff_sec / 3600)
    } else {
        format!("{} 天前", diff_sec / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_text(id: &str, text: &str, ts: u64) -> ClipboardHistoryItem {
        ClipboardHistoryItem {
            id: id.into(),
            kind: ClipboardEntryKind::Text,
            preview: make_text_preview(text),
            text: text.into(),
            file_name: String::new(),
            byte_size: text.len() as u64,
            timestamp_ms: ts,
            pinned: false,
        }
    }

    #[test]
    fn dedup_updates_timestamp_and_sorts_pinned_first() {
        let mut store = ClipboardHistoryStore::default();
        store.record_entry(mk_text("h1", "hello\n   world", 1000));
        store.record_entry(mk_text("h2", "second", 2000));
        assert_eq!(store.items_sorted()[0].id, "h2");
        assert_eq!(store.items_sorted()[1].preview, "hello world");

        // 重复复制 h1：不重复入库，时间戳更新后排第一
        store.record_entry(mk_text("h1", "hello\n   world", 3000));
        assert_eq!(store.items_sorted().len(), 2);
        assert_eq!(store.items_sorted()[0].id, "h1");
        assert_eq!(store.items_sorted()[0].timestamp_ms, 3000);

        // 置顶 h2 后 h2 排在前面，即使时间更早
        assert!(store.toggle_pin("h2"));
        assert_eq!(store.items_sorted()[0].id, "h2");
        store.clear_unpinned();
        assert_eq!(store.items_sorted().len(), 1);
        assert_eq!(store.items_sorted()[0].id, "h2");
    }

    #[test]
    fn prunes_oldest_unpinned_and_roundtrips_disk() {
        let mut store = ClipboardHistoryStore::default();
        for i in 0..(MAX_CLIPBOARD_HISTORY + 10) {
            store.record_entry(mk_text(&format!("id_{i}"), &format!("v{i}"), i as u64 * 100));
        }
        assert_eq!(store.items_sorted().len(), MAX_CLIPBOARD_HISTORY);
        assert_eq!(
            store.items_sorted()[0].id,
            format!("id_{}", MAX_CLIPBOARD_HISTORY + 9)
        );

        let path = std::env::temp_dir().join(format!("echoime_clip_test_{}.json", std::process::id()));
        store.save_atomic(&path).unwrap();
        let loaded = ClipboardHistoryStore::load_or_default(&path);
        assert_eq!(loaded.items_sorted().len(), MAX_CLIPBOARD_HISTORY);
        let _ = fs::remove_file(&path);
    }
}
