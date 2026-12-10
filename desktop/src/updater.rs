/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::{data_dir, AppConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const DEFAULT_UPDATE_MANIFEST_URL: &str =
    "https://github.com/henlii/echoime/releases/latest/download/update-manifest.json";
pub const UPDATE_CHECK_INTERVAL_MS: u64 = 10 * 60 * 1000;
pub const AUTO_UPDATE_TASK_NAME: &str = "EchoIME_AutoUpdate";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedUpdate {
    pub version: String,
    pub sha256: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateManifest {
    #[serde(default)]
    pub published_at: String,
    pub windows: Option<WindowsUpdateArtifact>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsUpdateArtifact {
    pub version: String,
    pub url: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdate {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub notes: String,
    pub published_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadProgress {
    pub version: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: String,
}

pub fn current_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches(['v', 'V']);
    let main = clean.split(['-', '+']).next()?.trim();
    let mut parts = main.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(remote: &str, current: &str) -> bool {
    match (parse_semver_tuple(remote), parse_semver_tuple(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

pub fn apply_mirror(url: &str, mirror_prefix: &str) -> String {
    let trimmed = url.trim();
    let prefix = mirror_prefix.trim().trim_end_matches('/');
    if prefix.is_empty() {
        return trimmed.to_string();
    }
    if trimmed.starts_with("https://github.com/")
        || trimmed.starts_with("https://objects.githubusercontent.com/")
        || trimmed.starts_with("https://raw.githubusercontent.com/")
    {
        format!("{prefix}/{trimmed}")
    } else {
        trimmed.to_string()
    }
}

pub fn candidate_urls(url: &str, mirror_prefix: &str) -> Vec<String> {
    let trimmed = url.trim().to_string();
    let mirrored = apply_mirror(&trimmed, mirror_prefix);
    if !mirrored.is_empty() && mirrored != trimmed {
        vec![mirrored, trimmed]
    } else {
        vec![trimmed]
    }
}

pub fn validate_http_url(url: &str) -> Result<(), String> {
    let u = url.trim();
    if u.starts_with("https://") || u.starts_with("http://") {
        Ok(())
    } else {
        Err("更新地址必须为 http:// 或 https:// 协议".to_string())
    }
}

pub fn effective_manifest_url(cfg: &AppConfig) -> String {
    let custom = cfg.update_manifest_url.trim();
    let base = if custom.is_empty() {
        DEFAULT_UPDATE_MANIFEST_URL
    } else {
        custom
    };
    apply_mirror(base, &cfg.model_mirror_prefix)
}

pub fn updates_dir() -> PathBuf {
    data_dir().join("updates")
}

pub fn check_for_update(cfg: &AppConfig, force: bool) -> Result<Option<AvailableUpdate>, String> {
    let custom = cfg.update_manifest_url.trim();
    let is_custom_url = !custom.is_empty();
    let base = if is_custom_url {
        custom
    } else {
        DEFAULT_UPDATE_MANIFEST_URL
    };
    validate_http_url(base)?;
    let urls = candidate_urls(base, &cfg.model_mirror_prefix);
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .user_agent(format!("EchoIME-Desktop/{}", current_app_version()))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))?;

    let mut last_err = String::new();
    let mut saw_404 = false;
    let mut manifest_opt: Option<UpdateManifest> = None;
    for url in &urls {
        match client
            .get(url)
            .header("Cache-Control", "no-cache")
            .send()
        {
            Ok(resp) if resp.status().is_success() => match resp.json::<UpdateManifest>() {
                Ok(m) => {
                    manifest_opt = Some(m);
                    break;
                }
                Err(e) => {
                    last_err = format!("解析更新清单 JSON 失败：{e}");
                }
            },
            Ok(resp) => {
                let code = resp.status().as_u16();
                if code == 404 {
                    saw_404 = true;
                }
                last_err = format!("更新清单返回状态码 {code}");
            }
            Err(e) => {
                last_err = format!("请求更新清单失败：{e}");
            }
        }
    }
    let manifest = match manifest_opt {
        Some(m) => m,
        None => {
            if saw_404 {
                if !is_custom_url && !force {
                    return Ok(None);
                }
                if !is_custom_url {
                    return Err("尚未发布线上更新版本（GitHub Release 清单暂未上线）".to_string());
                }
                return Err("自定义更新清单地址返回 404，请检查链接".to_string());
            }
            return Err(last_err);
        }
    };
    let Some(win) = manifest.windows else {
        return Ok(None);
    };
    validate_http_url(&win.url)?;
    if !is_newer_version(&win.version, current_app_version()) {
        return Ok(None);
    }
    if !force
        && !cfg.skipped_update_version.trim().is_empty()
        && cfg
            .skipped_update_version
            .trim()
            .trim_start_matches(['v', 'V'])
            .eq_ignore_ascii_case(win.version.trim().trim_start_matches(['v', 'V']))
    {
        return Ok(None);
    }
    Ok(Some(AvailableUpdate {
        version: win.version,
        url: win.url,
        sha256: win.sha256,
        size: win.size,
        notes: win.notes,
        published_at: manifest.published_at,
    }))
}

pub fn download_and_verify_installer<F>(
    update: &AvailableUpdate,
    mirror_prefix: &str,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(UpdateDownloadProgress),
{
    let expected_sha = update.sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("更新清单缺少有效的 SHA-256 校验值，已拒绝下载".to_string());
    }

    let dir = updates_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新缓存目录失败：{e}"))?;
    let safe_ver: String = update
        .version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let final_path = dir.join(format!("EchoIME-Windows-Setup-{safe_ver}.exe"));
    let part_path = dir.join(format!("EchoIME-Windows-Setup-{safe_ver}.exe.part"));

    // 若本地已存在且 SHA-256 一致，直接复用
    if final_path.is_file() {
        if let Ok(existing_sha) = sha256_file(&final_path) {
            if existing_sha == expected_sha {
                on_progress(UpdateDownloadProgress {
                    version: update.version.clone(),
                    downloaded_bytes: update.size,
                    total_bytes: update.size,
                    stage: "校验通过，准备安装".to_string(),
                });
                return Ok(final_path);
            }
        }
    }

    validate_http_url(&update.url)?;
    let dl_urls = candidate_urls(&update.url, mirror_prefix);
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .user_agent(format!("EchoIME-Desktop/{}", current_app_version()))
        .build()
        .map_err(|e| format!("初始化下载客户端失败：{e}"))?;

    let mut last_err = String::new();
    let mut downloaded_ok = false;
    for (idx, dl_url) in dl_urls.iter().enumerate() {
        if cancel_flag.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&part_path);
            return Err("已取消更新下载".to_string());
        }
        if idx > 0 {
            on_progress(UpdateDownloadProgress {
                version: update.version.clone(),
                downloaded_bytes: 0,
                total_bytes: update.size,
                stage: "镜像不可用，正在切换直连下载…".to_string(),
            });
        }
        let mut resp = match client.get(dl_url).send() {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                last_err = format!("下载安装包失败，HTTP {}", r.status().as_u16());
                continue;
            }
            Err(e) => {
                last_err = format!("下载安装包失败：{e}");
                continue;
            }
        };
        let total = resp.content_length().unwrap_or(update.size);
        let mut file = File::create(&part_path).map_err(|e| format!("创建临时安装包失败：{e}"))?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;
        let mut read_failed = false;

        loop {
            if cancel_flag.load(Ordering::Relaxed) {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err("已取消更新下载".to_string());
            }
            match resp.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        drop(file);
                        let _ = fs::remove_file(&part_path);
                        return Err(format!("写入安装包失败：{e}"));
                    }
                    hasher.update(&buf[..n]);
                    downloaded += n as u64;
                    on_progress(UpdateDownloadProgress {
                        version: update.version.clone(),
                        downloaded_bytes: downloaded,
                        total_bytes: total.max(downloaded),
                        stage: "正在下载安装包…".to_string(),
                    });
                }
                Err(e) => {
                    last_err = format!("读取安装包数据失败：{e}");
                    read_failed = true;
                    break;
                }
            }
        }
        if read_failed {
            drop(file);
            let _ = fs::remove_file(&part_path);
            continue;
        }
        file.flush().map_err(|e| format!("刷新安装包失败：{e}"))?;
        drop(file);

        on_progress(UpdateDownloadProgress {
            version: update.version.clone(),
            downloaded_bytes: downloaded,
            total_bytes: total.max(downloaded),
            stage: "正在校验 SHA-256…".to_string(),
        });
        let actual_sha = format!("{:x}", hasher.finalize());
        if actual_sha != expected_sha {
            let _ = fs::remove_file(&part_path);
            last_err = format!(
                "安装包 SHA-256 校验失败（期望 {}…，实际 {}…），已丢弃",
                &expected_sha[..12],
                &actual_sha[..12]
            );
            continue;
        }
        downloaded_ok = true;
        break;
    }

    if !downloaded_ok {
        let _ = fs::remove_file(&part_path);
        return Err(if last_err.is_empty() {
            "下载安装包失败".to_string()
        } else {
            last_err
        });
    }

    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    fs::rename(&part_path, &final_path).map_err(|e| format!("保存安装包失败：{e}"))?;
    Ok(final_path)
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn staged_update_path() -> PathBuf {
    updates_dir().join("staged_update.json")
}

pub fn validate_installer_filename(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || !trimmed.starts_with("EchoIME-Windows-Setup-")
        || !trimmed.ends_with(".exe")
    {
        return Err(format!("非法安装包文件名：{trimmed}"));
    }
    Ok(())
}

pub fn write_staged_update(
    update: &AvailableUpdate,
    installer_path: &Path,
) -> Result<PathBuf, String> {
    let file_name = installer_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "无法解析安装包文件名".to_string())?;
    validate_installer_filename(file_name)?;
    let staged = StagedUpdate {
        version: update.version.clone(),
        sha256: update.sha256.trim().to_ascii_lowercase(),
        file_name: file_name.to_string(),
    };
    let dir = updates_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建更新目录失败：{e}"))?;
    let path = staged_update_path();
    let tmp = dir.join("staged_update.json.tmp");
    let raw = serde_json::to_string_pretty(&staged).map_err(|e| e.to_string())?;
    fs::write(&tmp, raw.as_bytes()).map_err(|e| format!("写入更新元数据失败：{e}"))?;
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp, &path).map_err(|e| format!("保存更新元数据失败：{e}"))?;
    Ok(path)
}

/// 通过安装时注册的高权限按需计划任务触发免 UAC 静默安装。
pub fn try_trigger_silent_update_task(
    update: &AvailableUpdate,
    installer_path: &Path,
) -> Result<(), String> {
    write_staged_update(update, installer_path)?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = Command::new("schtasks.exe")
            .args(["/Run", "/TN", AUTO_UPDATE_TASK_NAME])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("调用计划任务失败：{e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("计划任务未就绪（退出码 {:?}）", out.status.code()))
        }
    }
    #[cfg(not(windows))]
    {
        Err("当前平台不支持 Windows 计划任务静默更新".to_string())
    }
}

/// 由高权限计划任务以 `--apply-staged-update` 唤醒执行：
/// 1. 仅信任硬编码官方 HTTPS 更新清单（忽略用户可写 config.json 中的自定义地址与镜像，防止本地提权）；
/// 2. 先将安装包复制到程序安装目录（仅管理员可写）下的受保护子目录再计算 SHA-256 并启动，消除 TOCTOU 竞态。
pub fn run_apply_staged_update_mode(_config_path: &Path) {
    let staged_path = staged_update_path();
    let Ok(raw) = fs::read_to_string(&staged_path) else {
        return;
    };
    let _ = fs::remove_file(&staged_path);
    let Ok(staged) = serde_json::from_str::<StagedUpdate>(&raw) else {
        return;
    };
    if validate_installer_filename(&staged.file_name).is_err() {
        return;
    }
    if !is_newer_version(&staged.version, current_app_version()) {
        return;
    }
    let src_installer = updates_dir().join(&staged.file_name);
    if !src_installer.is_file() {
        return;
    }
    // 强制仅走硬编码官方 HTTPS 清单，绝不读取用户可写 config 中的 update_manifest_url / model_mirror_prefix
    let official_cfg = AppConfig::default();
    let Ok(Some(live)) = check_for_update(&official_cfg, true) else {
        return;
    };
    let expected_sha = live.sha256.trim().to_ascii_lowercase();
    if live.version.trim() != staged.version.trim()
        || expected_sha.len() != 64
        || expected_sha != staged.sha256.trim().to_ascii_lowercase()
    {
        return;
    }
    // 复制到管理员专属目录（当前可执行文件所在目录的子目录）后再校验与执行，消除 TOCTOU
    let Ok(cur_exe) = std::env::current_exe() else {
        return;
    };
    let Some(app_dir) = cur_exe.parent() else {
        return;
    };
    let protected_dir = app_dir.join("updates_staged");
    if fs::create_dir_all(&protected_dir).is_err() {
        return;
    }
    let protected_installer = protected_dir.join(&staged.file_name);
    if fs::copy(&src_installer, &protected_installer).is_err() {
        let _ = fs::remove_file(&protected_installer);
        return;
    }
    let Ok(actual_sha) = sha256_file(&protected_installer) else {
        let _ = fs::remove_file(&protected_installer);
        return;
    };
    if actual_sha != expected_sha {
        let _ = fs::remove_file(&protected_installer);
        let _ = fs::remove_file(&src_installer);
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Command;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new(&protected_installer)
            .args([
                "/VERYSILENT",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/SUPPRESSMSGBOXES",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

pub fn launch_windows_installer(installer_path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let to_w = |s: &str| -> Vec<u16> {
            OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
        };
        let op = to_w("runas");
        let file = to_w(&installer_path.to_string_lossy());
        let params = to_w("/SILENT /NORESTART /CLOSEAPPLICATIONS /SUPPRESSMSGBOXES");
        let rc = unsafe {
            ShellExecuteW(
                null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                params.as_ptr(),
                null(),
                SW_SHOWNORMAL,
            ) as isize
        };
        if rc == 5 {
            return Err("已取消管理员授权，本次更新未安装".to_string());
        }
        if rc <= 32 {
            return Err(format!("启动安装程序失败（ShellExecute 错误码 {rc}）"));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = installer_path;
        Err("当前平台不支持自动拉起 Windows 安装程序".to_string())
    }
}

pub fn cleanup_obsolete_installers() {
    let dir = updates_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let cur = current_app_version();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.ends_with(".part") {
            let _ = fs::remove_file(&path);
            continue;
        }
        if let Some(rest) = name
            .strip_prefix("EchoIME-Windows-Setup-")
            .and_then(|s| s.strip_suffix(".exe"))
        {
            if !is_newer_version(rest, cur) {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("0.4.1", "0.4.0"));
        assert!(is_newer_version("0.10.0", "0.4.9"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.4.0", "0.4.0"));
        assert!(!is_newer_version("0.3.9", "0.4.0"));
    }

    #[test]
    fn mirror_prefix_applies_only_to_github() {
        assert_eq!(
            apply_mirror("https://github.com/a/b/c.exe", "https://mirror.example.com/"),
            "https://mirror.example.com/https://github.com/a/b/c.exe"
        );
        assert_eq!(
            apply_mirror("https://selfhost.example.com/manifest.json", "https://mirror.example.com"),
            "https://selfhost.example.com/manifest.json"
        );
    }

    #[test]
    fn candidate_urls_falls_back_to_direct() {
        let urls = candidate_urls("https://github.com/a/b/c.exe", "https://mirror.example.com");
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0], "https://mirror.example.com/https://github.com/a/b/c.exe");
        assert_eq!(urls[1], "https://github.com/a/b/c.exe");

        let direct_only = candidate_urls("https://github.com/a/b/c.exe", "");
        assert_eq!(direct_only, vec!["https://github.com/a/b/c.exe"]);
    }

    #[test]
    fn rejects_non_http_update_url() {
        assert!(validate_http_url("https://example.com/a.exe").is_ok());
        assert!(validate_http_url("http://127.0.0.1:8080/m.json").is_ok());
        assert!(validate_http_url("file:///C:/evil.exe").is_err());
    }

    #[test]
    fn update_interval_is_ten_minutes_and_filename_validated() {
        assert_eq!(UPDATE_CHECK_INTERVAL_MS, 10 * 60 * 1000);
        assert!(validate_installer_filename("EchoIME-Windows-Setup-0.4.4.exe").is_ok());
        assert!(validate_installer_filename("../EchoIME-Windows-Setup-0.4.4.exe").is_err());
        assert!(validate_installer_filename("evil.exe").is_err());
        assert!(validate_installer_filename("dir/EchoIME-Windows-Setup-0.4.4.exe").is_err());
    }
}
