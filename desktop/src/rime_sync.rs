/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::is_valid_device_id;
use crate::failover::{EndpointConfig, SyncError};
use crate::hash::{sha256_hex_upper_bytes, sha256_hex_upper_file};
use crate::webdav::{WebDavClient, WebDavEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

const STATE_FILE_NAME: &str = ".echoime_webdav_state.json";
const MAX_RIME_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_WAL_HASH_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CFG_HASH_BYTES: u64 = 1024 * 1024;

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
    #[serde(default)]
    uploaded: HashMap<String, UploadedRecord>,
    #[serde(default)]
    downloaded: HashMap<String, DownloadedRecord>,
    #[serde(default)]
    local_rime_fingerprint: Option<String>,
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
    pub weasel_sync_triggered: bool,
}

impl RimeSyncSummary {
    pub fn to_display_text(&self) -> String {
        let route = if self.used_backup { "备用" } else { "主" };
        if !self.weasel_sync_triggered && self.uploaded_files == 0 && self.downloaded_files == 0 {
            return format!(
                "无变化已跳过（{route}端点，设备 {}；跳过上传 {}，跳过拉取 {}，他机 {} 台）",
                self.device_id,
                self.skipped_uploads,
                self.skipped_downloads,
                self.other_device_count
            );
        }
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

fn contains_rime_user_data(dir: &Path) -> bool {
    if let Some(parent) = dir.parent() {
        let wt = parent.join("wowtype");
        if wt.join("user.tsv").is_file() || wt.join("history.tsv").is_file() {
            return true;
        }
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(|s| s.to_ascii_lowercase()) else {
            continue;
        };
        if path.is_dir() && name.ends_with(".userdb") {
            return true;
        }
        if path.is_file()
            && (name == "installation.yaml"
                || name == "default.custom.yaml"
                || name.ends_with(".custom.yaml")
                || name.ends_with(".dict.yaml"))
        {
            return true;
        }
    }
    false
}

pub(crate) fn resolve_rime_user_dir(sync_root: &Path) -> Option<PathBuf> {
    if let Some(parent) = sync_root.parent() {
        if parent.is_dir() && contains_rime_user_data(parent) {
            return Some(parent.to_path_buf());
        }
    }
    let fallback = crate::weasel_config::default_rime_user_dir();
    if fallback.is_dir() && contains_rime_user_data(&fallback) {
        return Some(fallback);
    }
    None
}

fn file_mtime_ms(meta: &fs::Metadata) -> u128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub(crate) fn compute_local_rime_fingerprint(rime_user_dir: &Path) -> Option<String> {
    let Ok(entries) = fs::read_dir(rime_user_dir) else {
        return None;
    };
    let mut records: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(raw_name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        let lower_name = raw_name.to_ascii_lowercase();
        if path.is_dir() && lower_name.ends_with(".userdb") {
            let Ok(sub_entries) = fs::read_dir(&path) else {
                continue;
            };
            for sub in sub_entries.flatten() {
                let sub_path = sub.path();
                if !sub_path.is_file() {
                    continue;
                }
                let Some(sub_name) = sub.file_name().to_str().map(|s| s.to_ascii_lowercase()) else {
                    continue;
                };
                if sub_name == "lock"
                    || sub_name == "log"
                    || sub_name == "log.old"
                    || sub_name == "current"
                    || sub_name.starts_with("manifest-")
                {
                    continue;
                }
                let Ok(meta) = fs::metadata(&sub_path) else {
                    continue;
                };
                let size = meta.len();
                if sub_name.ends_with(".log") {
                    if size == 0 {
                        continue;
                    }
                    let token = if size <= MAX_WAL_HASH_BYTES {
                        sha256_hex_upper_file(&sub_path)
                            .unwrap_or_else(|_| format!("{}|{}", size, file_mtime_ms(&meta)))
                    } else {
                        format!("{}|{}", size, file_mtime_ms(&meta))
                    };
                    records.push(format!("wal:{lower_name}|{size}|{token}"));
                } else {
                    records.push(format!("sst:{lower_name}/{sub_name}|{size}"));
                }
            }
        } else if path.is_file()
            && (lower_name.ends_with(".custom.yaml")
                || lower_name.ends_with(".dict.yaml")
                || lower_name == "custom_phrase.txt")
        {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let size = meta.len();
            let token = if size <= MAX_CFG_HASH_BYTES {
                sha256_hex_upper_file(&path)
                    .unwrap_or_else(|_| format!("{}|{}", size, file_mtime_ms(&meta)))
            } else {
                format!("{}|{}", size, file_mtime_ms(&meta))
            };
            records.push(format!("cfg:{lower_name}|{size}|{token}"));
        }
    }
    // 同时纳入内置 WowType 引擎的 user.tsv / history.tsv 指纹，确保新增用户词能触发增量同步
    let mut wt_dirs = vec![rime_user_dir.join("wowtype")];
    if let Some(parent) = rime_user_dir.parent() {
        wt_dirs.push(parent.join("wowtype"));
    }
    for wt_dir in wt_dirs {
        for fname in ["user.tsv", "history.tsv"] {
            let p = wt_dir.join(fname);
            if !p.is_file() {
                continue;
            }
            let Ok(meta) = fs::metadata(&p) else {
                continue;
            };
            let size = meta.len();
            let token = if size <= MAX_WAL_HASH_BYTES {
                sha256_hex_upper_file(&p)
                    .unwrap_or_else(|_| format!("{}|{}", size, file_mtime_ms(&meta)))
            } else {
                format!("{}|{}", size, file_mtime_ms(&meta))
            };
            records.push(format!("wt:{fname}|{size}|{token}"));
        }
    }
    if records.is_empty() {
        return None;
    }
    records.sort();
    let joined = records.join("\n");
    Some(sha256_hex_upper_bytes(joined.as_bytes()))
}

pub(crate) fn should_run_weasel_sync(
    force_weasel_sync: bool,
    downloaded_files: usize,
    current_local_fp: Option<&str>,
    previous_local_fp: Option<&str>,
    has_exported_self_files: bool,
) -> bool {
    if force_weasel_sync || downloaded_files > 0 {
        return true;
    }
    match (current_local_fp, previous_local_fp) {
        (Some(cur), Some(prev)) => cur != prev,
        (Some(_), None) => true,
        (None, _) => !has_exported_self_files,
    }
}

pub fn run_weasel_sync(deployer_path: &str) -> Result<bool, String> {
    let trimmed = deployer_path.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    let path = Path::new(trimmed);
    if !path.is_file() {
        return Ok(false);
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
    Ok(true)
}

/// 合并他机同步来的 `custom_phrase.txt` 到本机目标文件（按 `(text, code)` 去重，保留本机表头与已有条目）。
pub fn merge_custom_phrase_file(target: &Path, incoming: &Path) -> Result<bool, String> {
    if !incoming.is_file() {
        return Ok(false);
    }
    let inc_raw = fs::read_to_string(incoming)
        .map_err(|e| format!("读取远端常用语失败：{e}"))?;
    let mut existing_raw = if target.is_file() {
        fs::read_to_string(target).unwrap_or_default()
    } else {
        "# Rime table\n# coding: utf-8\n#@/db_name\tcustom_phrase.txt\n#@/db_type\ttabledb\n# 此行之后不能写注释\n".to_string()
    };
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    for line in existing_raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut parts = t.split('\t');
        if let (Some(text), Some(code)) = (parts.next(), parts.next()) {
            seen.insert((text.trim().to_string(), code.trim().to_string()));
        }
    }
    let mut added = false;
    let mut append_buf = String::new();
    for line in inc_raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let mut parts = t.split('\t');
        let (Some(text), Some(code)) = (parts.next(), parts.next()) else {
            continue;
        };
        let key = (text.trim().to_string(), code.trim().to_string());
        if key.0.is_empty() || key.1.is_empty() || !seen.insert(key) {
            continue;
        }
        append_buf.push_str(t);
        append_buf.push('\n');
        added = true;
    }
    if !added {
        return Ok(false);
    }
    if !existing_raw.ends_with('\n') && !existing_raw.is_empty() {
        existing_raw.push('\n');
    }
    existing_raw.push_str(&append_buf);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 Rime 目录失败：{e}"))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", target.to_string_lossy()));
    fs::write(&tmp, existing_raw.as_bytes()).map_err(|e| format!("写入常用语临时文件失败：{e}"))?;
    if target.exists() {
        let _ = fs::remove_file(target);
    }
    fs::rename(&tmp, target).map_err(|e| format!("替换常用语文件失败：{e}"))?;
    Ok(true)
}

pub fn sync_rime_webdav(
    config: &EndpointConfig,
    self_id: &str,
    sync_root: &Path,
    weasel_deployer_path: &str,
    force_weasel_sync: bool,
) -> Result<RimeSyncSummary, SyncError> {
    sync_rime_webdav_with_hook(
        config,
        self_id,
        sync_root,
        weasel_deployer_path,
        force_weasel_sync,
        None,
    )
}

pub fn sync_rime_webdav_with_hook(
    config: &EndpointConfig,
    self_id: &str,
    sync_root: &Path,
    weasel_deployer_path: &str,
    force_weasel_sync: bool,
    builtin_silent_sync: Option<&dyn Fn() -> Result<(), String>>,
) -> Result<RimeSyncSummary, SyncError> {
    if !is_valid_device_id(self_id) {
        return Err(SyncError::NonRetryable("设备 ID 无效".to_string()));
    }
    fs::create_dir_all(sync_root)
        .map_err(|e| SyncError::NonRetryable(format!("创建 Rime 同步目录失败：{e}")))?;

    let client = WebDavClient::new(config.clone())?;
    let state_path = sync_root.join(STATE_FILE_NAME);
    let mut state: SyncStateCache = fs::read_to_string(&state_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let mut state_dirty = false;

    // 1. 先拉取远端其他设备目录，避免网络不可达或无变化时无故惊动小狼毫
    let root_prop = client.propfind("", "1")?;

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
            let (_, _meta) = client.download_to_file(&cache_key, &local_target, MAX_RIME_FILE_BYTES)?;
            if entry.name.eq_ignore_ascii_case("custom_phrase.txt") {
                if let Some(ref rdir) = resolve_rime_user_dir(sync_root) {
                    let _ = merge_custom_phrase_file(&rdir.join("custom_phrase.txt"), &local_target);
                }
            }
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

    // 2. 仅在本地 Rime 词库/自定义配置有变化、拉到远端新文件、或手动强制同步时，执行最多 1 次 Weasel /sync
    let self_dir = sync_root.join(self_id);
    let _ = fs::create_dir_all(&self_dir);
    let has_exported_self_files = fs::read_dir(&self_dir)
        .ok()
        .map(|it| {
            it.flatten().any(|e| {
                let p = e.path();
                p.is_file()
                    && e.file_name()
                        .to_str()
                        .is_some_and(|n| !n.starts_with('.') && !n.ends_with(".tmp"))
            })
        })
        .unwrap_or(false);
    let rime_user_dir = resolve_rime_user_dir(sync_root);
    let current_local_fp = rime_user_dir
        .as_deref()
        .and_then(compute_local_rime_fingerprint);
    let mut weasel_sync_triggered = false;

    if should_run_weasel_sync(
        force_weasel_sync,
        downloaded_files,
        current_local_fp.as_deref(),
        state.local_rime_fingerprint.as_deref(),
        has_exported_self_files,
    ) {
        let sync_res = if let Some(hook) = builtin_silent_sync {
            hook().map(|_| true)
        } else {
            run_weasel_sync(weasel_deployer_path)
        };
        match sync_res {
            Ok(true) => {
                weasel_sync_triggered = true;
                let post_sync_fp = rime_user_dir
                    .as_deref()
                    .and_then(compute_local_rime_fingerprint);
                if post_sync_fp != state.local_rime_fingerprint {
                    state.local_rime_fingerprint = post_sync_fp;
                    state_dirty = true;
                }
            }
            Ok(false) => {}
            Err(e) => {
                eprintln!("Rime 词库同步提示：{e}");
            }
        }
    }

    // 3. MKCOL <selfId>/ 并增量上传本机导出文件（附带同步 custom_phrase.txt）
    if let Some(ref rdir) = rime_user_dir {
        let local_cp = rdir.join("custom_phrase.txt");
        if local_cp.is_file() {
            let _ = fs::copy(&local_cp, self_dir.join("custom_phrase.txt"));
        }
    }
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

    if state_dirty {
        if let Ok(raw) = serde_json::to_string_pretty(&state) {
            let tmp = sync_root.join(".echoime_webdav_state.json.tmp");
            if fs::write(&tmp, raw.as_bytes()).is_ok() {
                let _ = fs::rename(&tmp, &state_path);
            }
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
        weasel_sync_triggered,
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

    #[test]
    fn local_fingerprint_ignores_leveldb_lock_log_and_empty_wal() {
        let dir = std::env::temp_dir().join(format!(
            "echoime_rime_fp_ignore_{}_{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let userdb = dir.join("rime_ice.userdb");
        fs::create_dir_all(&userdb).unwrap();
        fs::write(userdb.join("000001.ldb"), b"sst-data-v1").unwrap();
        fs::write(userdb.join("LOCK"), b"").unwrap();
        fs::write(userdb.join("LOG"), b"opened db\n").unwrap();
        fs::write(userdb.join("CURRENT"), b"MANIFEST-000001\n").unwrap();
        fs::write(userdb.join("MANIFEST-000001"), b"manifest-1").unwrap();
        fs::write(userdb.join("000002.log"), b"").unwrap();
        fs::write(dir.join("user.yaml"), b"var:\n  option:\n    ascii_mode: false\n").unwrap();

        let fp1 = compute_local_rime_fingerprint(&dir).unwrap();

        // 模拟 WeaselServer 重新打开 LevelDB 轮转空 WAL、写 LOG/MANIFEST 以及切中英文改 user.yaml
        fs::remove_file(userdb.join("000002.log")).unwrap();
        fs::write(userdb.join("000003.log"), b"").unwrap();
        fs::write(userdb.join("LOG"), b"opened db again\nmore lines\n").unwrap();
        fs::write(userdb.join("CURRENT"), b"MANIFEST-000004\n").unwrap();
        fs::write(userdb.join("MANIFEST-000004"), b"manifest-4-changed").unwrap();
        fs::write(dir.join("user.yaml"), b"var:\n  option:\n    ascii_mode: true\n").unwrap();

        let fp2 = compute_local_rime_fingerprint(&dir).unwrap();
        assert_eq!(fp1, fp2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_fingerprint_detects_userdb_wal_sst_and_custom_yaml_changes() {
        let dir = std::env::temp_dir().join(format!(
            "echoime_rime_fp_change_{}_{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let userdb = dir.join("rime_ice.userdb");
        fs::create_dir_all(&userdb).unwrap();
        fs::write(userdb.join("000001.ldb"), b"sst-data-v1").unwrap();
        fs::write(userdb.join("000002.log"), b"").unwrap();

        let fp_base = compute_local_rime_fingerprint(&dir).unwrap();

        // 1. 写入非空 WAL（模拟用户新上屏词条）
        fs::write(userdb.join("000002.log"), b"new-phrase-record").unwrap();
        let fp_wal = compute_local_rime_fingerprint(&dir).unwrap();
        assert_ne!(fp_base, fp_wal);

        // 2. 新增 SST 文件
        fs::write(userdb.join("000003.ldb"), b"sst-data-v2").unwrap();
        let fp_sst = compute_local_rime_fingerprint(&dir).unwrap();
        assert_ne!(fp_wal, fp_sst);

        // 3. 修改自定义配置
        fs::write(dir.join("rime_ice.custom.yaml"), b"patch:\n  menu/page_size: 7\n").unwrap();
        let fp_cfg = compute_local_rime_fingerprint(&dir).unwrap();
        assert_ne!(fp_sst, fp_cfg);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_run_weasel_sync_only_when_changed_or_forced() {
        assert!(!should_run_weasel_sync(false, 0, Some("FP_A"), Some("FP_A"), true));
        assert!(should_run_weasel_sync(false, 0, Some("FP_B"), Some("FP_A"), true));
        assert!(should_run_weasel_sync(false, 1, Some("FP_A"), Some("FP_A"), true));
        assert!(should_run_weasel_sync(true, 0, Some("FP_A"), Some("FP_A"), true));
        assert!(should_run_weasel_sync(false, 0, Some("FP_A"), None, true));
        assert!(!should_run_weasel_sync(false, 0, None, None, true));
        assert!(should_run_weasel_sync(false, 0, None, None, false));
    }
}
