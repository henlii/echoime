/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::clipboard::{cleanup_orphan_clipboard_files, extract_referenced_filename};
use crate::config::ServerConfig;
use crate::webdav::TEMP_PREFIX;
use std::path::Path;
use std::time::{Duration, SystemTime};
use tokio::fs;

pub async fn run_cleanup_once(config: &ServerConfig) {
    let now = SystemTime::now();

    // 1. 清理剪贴板孤儿附件（保留当前 SyncClipboard.json 引用的附件与 10 分钟内新文件）
    let sc_json_path = config.clipboard_dir().join("SyncClipboard.json");
    let keep = fs::read(&sc_json_path)
        .await
        .ok()
        .and_then(|b| extract_referenced_filename(&b));
    cleanup_orphan_clipboard_files(
        &config.clipboard_file_dir(),
        keep.as_deref(),
        Duration::from_secs(600),
    )
    .await;

    // 2. 清理 echoime-transfer 中转过期文件与残留临时文件（绝不触碰 Rime 词库目录）
    let transfer_root = config.dav_dir().join("echoime-transfer");
    if !transfer_root.is_dir() {
        return;
    }

    let tmp_ttl = Duration::from_secs(2 * 3600);
    let transfer_ttl = if config.transfer_ttl_hours > 0 {
        Some(Duration::from_secs(config.transfer_ttl_hours * 3600))
    } else {
        None
    };

    sweep_transfer_dir(&transfer_root.join("inbox"), now, transfer_ttl, tmp_ttl).await;
    sweep_transfer_dir(&transfer_root.join("shared"), now, transfer_ttl, tmp_ttl).await;
    sweep_transfer_dir(
        &transfer_root.join("_nodes"),
        now,
        Some(Duration::from_secs(30 * 24 * 3600)),
        tmp_ttl,
    )
    .await;
}

async fn sweep_transfer_dir(
    dir: &Path,
    now: SystemTime,
    normal_ttl: Option<Duration>,
    tmp_ttl: Duration,
) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(mut rd) = fs::read_dir(&cur).await else {
            continue;
        };
        while let Ok(Some(entry)) = rd.next_entry().await {
            let path = entry.path();
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let is_temp = name.starts_with(".stage_") || name.starts_with(TEMP_PREFIX);
            let ttl = if is_temp {
                Some(tmp_ttl)
            } else {
                normal_ttl
            };
            let Some(max_age) = ttl else {
                continue;
            };
            if let Ok(modified) = meta.modified() {
                if now.duration_since(modified).unwrap_or_default() >= max_age {
                    let _ = fs::remove_file(&path).await;
                }
            }
        }
    }
}
