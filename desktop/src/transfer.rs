/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::{is_valid_device_id, MAX_MANUAL_DOWNLOAD_BYTES};
use crate::failover::{EndpointConfig, SyncError};
use crate::sync_clipboard::{now_ms, sanitize_attachment_name};
use crate::webdav::{WebDavClient, WebDavEntry};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const WEBDAV_TRANSFER_DIR: &str = "echoime-transfer";
pub const NODES_SUBDIR: &str = "echoime-transfer/_nodes";
pub const INBOX_ROOT_SUBDIR: &str = "echoime-transfer/inbox";
pub const SHARED_SUBDIR: &str = "echoime-transfer/shared";
const MAX_NODE_JSON_BYTES: u64 = 64 * 1024;
const MAX_DISCOVERED_NODE_FILES: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncNetworkNode {
    pub node_id: String,
    pub display_name: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    #[serde(default = "default_app")]
    pub app: String,
    #[serde(default)]
    pub last_seen_ms: u64,
    #[serde(default)]
    pub discovered_from_rime: bool,
}

fn default_platform() -> String {
    "unknown".to_string()
}
fn default_app() -> String {
    "EchoIME".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTransferFile {
    pub name: String,
    pub bucket: String, // "inbox" | "shared"
    pub remote_path: String,
    pub size: i64,
    pub last_modified: Option<String>,
}

pub struct TransferEngine;

impl TransferEngine {
    pub fn announce_self_node(
        config: &EndpointConfig,
        self_id: &str,
        display_name: &str,
    ) -> Result<SyncNetworkNode, SyncError> {
        if !is_valid_device_id(self_id) {
            return Err(SyncError::NonRetryable("本机设备 ID 无效".to_string()));
        }
        let client = WebDavClient::new(config.clone())?;
        let inbox_self = format!("{INBOX_ROOT_SUBDIR}/{self_id}");
        for dir in [WEBDAV_TRANSFER_DIR, NODES_SUBDIR, INBOX_ROOT_SUBDIR, &inbox_self] {
            let _ = client.mkcol(dir);
        }
        let node = SyncNetworkNode {
            node_id: self_id.to_string(),
            display_name: sanitize_ui_field(display_name, 48, self_id),
            platform: if cfg!(windows) { "windows" } else { "linux" }.to_string(),
            app: "EchoIME Companion".to_string(),
            last_seen_ms: now_ms(),
            discovered_from_rime: false,
        };
        let bytes = serde_json::to_vec(&node)
            .map_err(|e| SyncError::NonRetryable(format!("序列化节点信息失败：{e}")))?;
        client.put_bytes(&format!("{NODES_SUBDIR}/{self_id}.json"), &bytes, "application/json; charset=utf-8")?;
        Ok(node)
    }

    pub fn discover_nodes(
        config: &EndpointConfig,
        self_id: &str,
    ) -> Result<Vec<SyncNetworkNode>, SyncError> {
        let client = WebDavClient::new(config.clone())?;
        let mut registered = Vec::new();
        if let Ok(prop) = client.propfind(NODES_SUBDIR, "1") {
            if prop.http_code != 404 {
                for entry in prop
                    .entries
                    .into_iter()
                    .filter(|e| {
                        !e.is_directory
                            && e.name.to_ascii_lowercase().ends_with(".json")
                            && (e.content_length < 0 || e.content_length as u64 <= MAX_NODE_JSON_BYTES)
                    })
                    .take(MAX_DISCOVERED_NODE_FILES)
                {
                    let expected_id = &entry.name[..entry.name.len() - 5];
                    if !is_valid_device_id(expected_id) || expected_id == self_id {
                        continue;
                    }
                    if let Ok(bytes) =
                        client.get_bytes(&format!("{NODES_SUBDIR}/{}", entry.name), MAX_NODE_JSON_BYTES)
                    {
                        if let Ok(parsed) = serde_json::from_slice::<SyncNetworkNode>(&bytes) {
                            if parsed.node_id == expected_id {
                                registered.push(SyncNetworkNode {
                                    node_id: parsed.node_id.clone(),
                                    display_name: sanitize_ui_field(&parsed.display_name, 48, &parsed.node_id),
                                    platform: sanitize_ui_field(&parsed.platform, 24, "unknown"),
                                    app: sanitize_ui_field(&parsed.app, 32, "EchoIME"),
                                    last_seen_ms: parsed.last_seen_ms.min(now_ms() + 5 * 60 * 1000),
                                    discovered_from_rime: false,
                                });
                            }
                        }
                    }
                }
            }
        }

        let rime_root = client
            .propfind("", "1")
            .ok()
            .filter(|r| r.http_code != 404)
            .map(|r| r.entries)
            .unwrap_or_default();

        Ok(merge_discovered_nodes(self_id, registered, rime_root))
    }

    pub fn list_incoming(
        config: &EndpointConfig,
        self_id: &str,
    ) -> Result<Vec<RemoteTransferFile>, SyncError> {
        let client = WebDavClient::new(config.clone())?;
        let mut items = Vec::new();
        let inbox_dir = format!("{INBOX_ROOT_SUBDIR}/{self_id}");
        for (bucket, dir) in [("inbox", inbox_dir.as_str()), ("shared", SHARED_SUBDIR)] {
            if let Ok(prop) = client.propfind(dir, "1") {
                if prop.http_code != 404 {
                    for entry in prop.entries.into_iter().filter(|e| !e.is_directory) {
                        if entry.name.starts_with('.') {
                            continue;
                        }
                        items.push(RemoteTransferFile {
                            remote_path: format!("{dir}/{}", entry.name),
                            name: entry.name,
                            bucket: bucket.to_string(),
                            size: entry.content_length,
                            last_modified: entry.last_modified,
                        });
                    }
                }
            }
        }
        Ok(items)
    }

    pub fn send_file_to_target(
        config: &EndpointConfig,
        local_path: &Path,
        file_name: &str,
        target_node_id: Option<&str>,
    ) -> Result<(String, String, bool), SyncError> {
        let client = WebDavClient::new(config.clone())?;
        let safe_name = sanitize_attachment_name(file_name);
        let target_dir = match target_node_id {
            Some(id) if !id.is_empty() && id != "__shared__" => {
                if !is_valid_device_id(id) {
                    return Err(SyncError::NonRetryable("目标节点 ID 无效".to_string()));
                }
                let _ = client.mkcol(WEBDAV_TRANSFER_DIR);
                let _ = client.mkcol(INBOX_ROOT_SUBDIR);
                let dir = format!("{INBOX_ROOT_SUBDIR}/{id}");
                let _ = client.mkcol(&dir);
                dir
            }
            _ => {
                let _ = client.mkcol(WEBDAV_TRANSFER_DIR);
                let _ = client.mkcol(SHARED_SUBDIR);
                SHARED_SUBDIR.to_string()
            }
        };
        let remote_path = format!("{target_dir}/{safe_name}");
        let meta = client.put_file(&remote_path, local_path)?;
        Ok((safe_name, meta.endpoint, meta.used_backup))
    }

    pub fn download_remote_file(
        config: &EndpointConfig,
        remote_path: &str,
        downloads_dir: &Path,
    ) -> Result<(PathBuf, u64), SyncError> {
        validate_transfer_remote_path(remote_path)?;
        let client = WebDavClient::new(config.clone())?;
        let raw_name = remote_path.rsplit('/').next().unwrap_or("download.bin");
        let safe_name = sanitize_attachment_name(raw_name);
        let dest = unique_dest_path(downloads_dir, &safe_name);
        let (bytes, _) = client.download_to_file(remote_path, &dest, MAX_MANUAL_DOWNLOAD_BYTES)?;
        Ok((dest, bytes))
    }

    pub fn delete_remote_file(config: &EndpointConfig, remote_path: &str) -> Result<(), SyncError> {
        validate_transfer_remote_path(remote_path)?;
        let client = WebDavClient::new(config.clone())?;
        client.delete(remote_path)?;
        Ok(())
    }
}

pub fn validate_transfer_remote_path(path: &str) -> Result<(), SyncError> {
    if !path.starts_with("echoime-transfer/inbox/") && !path.starts_with("echoime-transfer/shared/") {
        return Err(SyncError::NonRetryable("不允许操作 echoime-transfer 之外的路径".to_string()));
    }
    if path.split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        return Err(SyncError::NonRetryable("非法路径段".to_string()));
    }
    Ok(())
}

fn unique_dest_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match file_name.rfind('.') {
        Some(i) if i > 0 => (&file_name[..i], &file_name[i..]),
        _ => (file_name, ""),
    };
    for idx in 1..1000 {
        let p = dir.join(format!("{stem}_{idx}{ext}"));
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!("{stem}_{}{ext}", now_ms()))
}

pub fn merge_discovered_nodes(
    self_id: &str,
    registered: Vec<SyncNetworkNode>,
    rime_root: Vec<WebDavEntry>,
) -> Vec<SyncNetworkNode> {
    let mut by_id: BTreeMap<String, SyncNetworkNode> = BTreeMap::new();
    for node in registered {
        if is_valid_device_id(&node.node_id) && node.node_id != self_id {
            by_id.insert(node.node_id.clone(), node);
        }
    }
    for entry in rime_root {
        if !entry.is_directory {
            continue;
        }
        if entry.name == self_id || !is_valid_device_id(&entry.name) {
            continue;
        }
        by_id.entry(entry.name.clone()).or_insert_with(|| SyncNetworkNode {
            node_id: entry.name.clone(),
            display_name: entry.name.clone(),
            platform: "sync-device".to_string(),
            app: "Rime Sync".to_string(),
            last_seen_ms: 0,
            discovered_from_rime: true,
        });
    }
    let mut list: Vec<SyncNetworkNode> = by_id.into_values().collect();
    list.sort_by(|a, b| {
        b.last_seen_ms
            .cmp(&a.last_seen_ms)
            .then_with(|| a.display_name.to_lowercase().cmp(&b.display_name.to_lowercase()))
    });
    list
}

fn sanitize_ui_field(raw: &str, max_chars: usize, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let truncated: String = cleaned.chars().take(max_chars).collect();
    if truncated.is_empty() {
        fallback.to_string()
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_skips_self_and_transfer_namespace() {
        let reg = vec![SyncNetworkNode {
            node_id: "phone-01".into(),
            display_name: "My Phone".into(),
            platform: "android".into(),
            app: "EchoIME".into(),
            last_seen_ms: 1000,
            discovered_from_rime: false,
        }];
        let rime = vec![
            WebDavEntry {
                name: "echoime-transfer".into(),
                href: "/echoime-transfer/".into(),
                is_directory: true,
                content_length: -1,
                etag: None,
                last_modified: None,
            },
            WebDavEntry {
                name: "pc-win-01".into(),
                href: "/pc-win-01/".into(),
                is_directory: true,
                content_length: -1,
                etag: None,
                last_modified: None,
            },
            WebDavEntry {
                name: "pc-linux-01".into(),
                href: "/pc-linux-01/".into(),
                is_directory: true,
                content_length: -1,
                etag: None,
                last_modified: None,
            },
        ];
        let nodes = merge_discovered_nodes("pc-win-01", reg, rime);
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].node_id, "phone-01");
        assert_eq!(nodes[1].node_id, "pc-linux-01");
        assert!(nodes[1].discovered_from_rime);
    }

    #[test]
    fn remote_path_guard_blocks_traversal() {
        assert!(validate_transfer_remote_path("echoime-transfer/shared/a.txt").is_ok());
        assert!(validate_transfer_remote_path("echoime-transfer/inbox/pc-1/a.txt").is_ok());
        assert!(validate_transfer_remote_path("echoime-transfer/../secret").is_err());
        assert!(validate_transfer_remote_path("pc-1/rime_ice.userdb.txt").is_err());
    }
}
