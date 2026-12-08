/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::is_valid_device_id;
use crate::failover::{EndpointConfig, SyncError};
use crate::hash::sha256_hex_upper_file;
use crate::webdav::{WebDavClient, WebDavEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

const STATE_FILE_NAME: &str = ".echoime_webdav_state.json";
const MAX_RIME_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct UploadedRecord {
    sha256: String,
    size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DownloadedRecord {
    etag: Option<String>,
    last_modified: Option<String>,
    size: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SyncStateCache {
    uploaded: HashMap<String, UploadedRecord>,
    downloaded: HashMap<String, DownloadedRecord>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RimeSyncSummary {
    pub device_id: String,
    pub uploaded_files: usize,
    pub skipped_uploads: usize,
    pub downloaded_files: usize,
    pub skipped_downloads: usize,
    pub other_device_count: usize,
    pub endpoint: String,
    pub used_backup: bool,
}

impl RimeSyncSummary {
    pub fn to_display_text(&self) -> String {
        let route = if self.used_backup { "备用" } else { "主" };
        format!(
            "成功（{route}端点，设备 {}）：上传 {}（跳过 {}），拉取 {}（跳过 {}，他机 {} 台）",
            self.device_id,
            self.uploaded_files,
            self.skipped_uploads,
            self.downloaded_files,
            self.skipped_downloads,
            self.other_device_count
        )
    }
}

pub fn is_syncable_other_device_dir(entry: &WebDavEntry, self_id: &str) -> bool {
    entry.is_directory
        && entry.name != self_id
        && is_valid_device_id(&entry.name)
        && !entry.name.eq_ignore_ascii_case("echoime-transfer")
}

pub fn run_weasel_sync(deployer_path: &str) -> Result<(), String> {
    let trimmed = deployer_path.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let path = Path::new(trimmed);
    if !path.is_file() {
        return Ok(());
    }
    let mut cmd = Command::new(path);
    cmd.arg("/sync");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let status = cmd
        .status()
        .map_err(|e| format!("启动 WeaselDeployer /sync 失败：{e}"))?;
    if !status.success() {
        return Err(format!("WeaselDeployer /sync 退出码异常：{status}"));
    }
    thread::sleep(Duration::from_millis(1500));
    Ok(())
}

pub fn sync_rime_webdav(
    config: &EndpointConfig,
    self_id: &str,
    sync_root: &Path,
    weasel_deployer_path: &str,
) -> Result<RimeSyncSummary, SyncError> {
    if !is_valid_device_id(self_id) {
        return Err(SyncError::NonRetryable("设备 ID 无效".to_string()));
    }
    fs::create_dir_all(sync_root)
        .map_err(|e| SyncError::NonRetryable(format!("创建 Rime 同步目录失败：{e}")))?;

    // 1. Trigger local Weasel /sync export (log warning on failure without blocking WebDAV sync)
    if let Err(e) = run_weasel_sync(weasel_deployer_path) {
        eprintln!("WeaselDeployer /sync 预导出提示：{e}");
    }

    let client = WebDavClient::new(config.clone())?;
    let state_path = sync_root.join(STATE_FILE_NAME);
    let mut state: SyncStateCache = fs::read_to_string(&state_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut state_dirty = false;

    // 2. MKCOL <selfId>/ and incrementally upload local files
    let mk_meta = client.mkcol(self_id)?;
    let mut last_endpoint = mk_meta.endpoint;
    let mut last_used_backup = mk_meta.used_backup;

    let remote_self: HashMap<String, WebDavEntry> = client
        .propfind(self_id, "1")
        .ok()
        .map(|p| {
            p.entries
                .into_iter()
                .filter(|e| !e.is_directory)
                .map(|e| (e.name.clone(), e))
                .collect()
        })
        .unwrap_or_default();

    let self_dir = sync_root.join(self_id);
    let _ = fs::create_dir_all(&self_dir);
    let mut uploaded_files = 0usize;
    let mut skipped_uploads = 0usize;

    if let Ok(entries) = fs::read_dir(&self_dir) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for file in files {
            let Some(name) = file.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with('.') || name.ends_with(".tmp") || name.contains('/') || name.contains('\\') {
                continue;
            }
            let local_size = fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            let local_sha = sha256_hex_upper_file(&file)
                .map_err(|e| SyncError::NonRetryable(format!("读取本地词库失败：{e}")))?;
            let unchanged = remote_self.get(name).is_some_and(|re| {
                state.uploaded.get(name).is_some_and(|prev| {
                    prev.sha256 == local_sha
                        && prev.size == local_size
                        && (re.content_length < 0 || re.content_length as u64 == local_size)
                })
            });
            if unchanged {
                skipped_uploads += 1;
                continue;
            }
            let meta = client.put_file(&format!("{self_id}/{name}"), &file)?;
            last_endpoint = meta.endpoint;
            last_used_backup = meta.used_backup;
            state.uploaded.insert(
                name.to_string(),
                UploadedRecord {
                    sha256: local_sha,
                    size: local_size,
                },
            );
            state_dirty = true;
            uploaded_files += 1;
        }
    }

    // 3. PROPFIND root and download other devices (explicitly skipping echoime-transfer)
    let root_prop = client.propfind("", "1")?;
    last_endpoint = root_prop.endpoint;
    last_used_backup = root_prop.used_backup;

    let other_dirs: Vec<WebDavEntry> = root_prop
        .entries
        .into_iter()
        .filter(|e| is_syncable_other_device_dir(e, self_id))
        .collect();
    let other_device_count = other_dirs.len();
    let mut downloaded_files = 0usize;
    let mut skipped_downloads = 0usize;

    for dir in other_dirs {
        let Ok(sub_prop) = client.propfind(&dir.name, "1") else {
            continue;
        };
        let local_other_dir = sync_root.join(&dir.name);
        let _ = fs::create_dir_all(&local_other_dir);
        for entry in sub_prop.entries.into_iter().filter(|e| !e.is_directory) {
            if entry.name.starts_with('.') || entry.name.contains('/') || entry.name.contains('\\') {
                continue;
            }
            let cache_key = format!("{}/{}", dir.name, entry.name);
            let local_target = local_other_dir.join(&entry.name);
            let unchanged = local_target.is_file()
                && state.downloaded.get(&cache_key).is_some_and(|prev| {
                    prev.size == entry.content_length
                        && prev.etag == entry.etag
                        && prev.last_modified == entry.last_modified
                });
            if unchanged {
                skipped_downloads += 1;
                continue;
            }
            let (_, meta) = client.download_to_file(&cache_key, &local_target, MAX_RIME_FILE_BYTES)?;
            last_endpoint = meta.endpoint;
            last_used_backup = meta.used_backup;
            state.downloaded.insert(
                cache_key,
                DownloadedRecord {
                    etag: entry.etag,
                    last_modified: entry.last_modified,
                    size: entry.content_length,
                },
            );
            state_dirty = true;
            downloaded_files += 1;
        }
    }

    if state_dirty {
        if let Ok(raw) = serde_json::to_string_pretty(&state) {
            let tmp = sync_root.join(".echoime_webdav_state.json.tmp");
            if fs::write(&tmp, raw.as_bytes()).is_ok() {
                let _ = fs::rename(&tmp, &state_path);
            }
        }
    }

    // 4. If new remote files arrived, merge them into Weasel
    if downloaded_files > 0 {
        if let Err(e) = run_weasel_sync(weasel_deployer_path) {
            eprintln!("WeaselDeployer /sync 合并提示：{e}");
        }
    }

    Ok(RimeSyncSummary {
        device_id: self_id.to_string(),
        uploaded_files,
        skipped_uploads,
        downloaded_files,
        skipped_downloads,
        other_device_count,
        endpoint: last_endpoint,
        used_backup: last_used_backup,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_self_and_echoime_transfer_dir() {
        let mk = |name: &str, is_dir: bool| WebDavEntry {
            name: name.to_string(),
            href: format!("/{name}/"),
            is_directory: is_dir,
            content_length: -1,
            etag: None,
            last_modified: None,
        };
        assert!(!is_syncable_other_device_dir(&mk("echoime-transfer", true), "pc-1"));
        assert!(!is_syncable_other_device_dir(&mk("EchoIME-Transfer", true), "pc-1"));
        assert!(!is_syncable_other_device_dir(&mk("pc-1", true), "pc-1"));
        assert!(!is_syncable_other_device_dir(&mk("file.txt", false), "pc-1"));
        assert!(is_syncable_other_device_dir(&mk("phone-1", true), "pc-1"));
    }
}
