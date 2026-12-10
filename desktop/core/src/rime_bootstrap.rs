/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// 默认独立 Rime 用户目录（与原版小狼毫 `%APPDATA%\Rime` 完全隔离）。
pub fn default_echoime_rime_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("EchoIME").join("Rime");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/echoime/rime");
    }
    PathBuf::from("EchoIME_Rime")
}

#[derive(Debug, Clone, Default)]
pub struct BootstrapReport {
    pub extracted_rime_ice: bool,
    pub created_default_custom: bool,
    pub created_installation_yaml: bool,
}

/// 引导独立 EchoIME Rime 目录：
/// 1. 若尚未存在 `rime_ice.schema.yaml` 且提供 `rime_ice_zip`，带路径穿越校验安全解压；
/// 2. 若无 `default.custom.yaml`，写入最小雾凇默认配置；
/// 3. 若无 `installation.yaml`，写入独立 `installation_id` 与 `sync_dir`。
pub fn bootstrap_rime_user_dir(
    user_dir: &Path,
    sync_dir: &Path,
    device_id: &str,
    rime_ice_zip: Option<&Path>,
) -> Result<BootstrapReport, String> {
    fs::create_dir_all(user_dir)
        .map_err(|e| format!("创建 EchoIME Rime 用户目录失败：{e}"))?;
    fs::create_dir_all(sync_dir)
        .map_err(|e| format!("创建 EchoIME Rime 同步目录失败：{e}"))?;

    let mut report = BootstrapReport::default();

    if !user_dir.join("rime_ice.schema.yaml").is_file() {
        if let Some(zip_path) = rime_ice_zip {
            if zip_path.is_file() {
                extract_zip_safely(zip_path, user_dir)?;
                report.extracted_rime_ice = true;
            }
        }
    }

    let default_custom = user_dir.join("default.custom.yaml");
    if !default_custom.is_file() {
        let yaml = r#"# EchoIME 默认输入方案配置（自动生成，可自由定制）
patch:
  schema_list:
    - schema: rime_ice
  "menu/page_size": 5
  "ascii_composer/switch_key/Shift_L": commit_code
"#;
        fs::write(&default_custom, yaml.as_bytes())
            .map_err(|e| format!("写入 default.custom.yaml 失败：{e}"))?;
        report.created_default_custom = true;
    }

    let ice_custom = user_dir.join("rime_ice.custom.yaml");
    if !ice_custom.is_file() {
        let yaml = "patch:\n  \"translator/enable_correction\": true\n";
        fs::write(&ice_custom, yaml.as_bytes())
            .map_err(|e| format!("写入 rime_ice.custom.yaml 失败：{e}"))?;
    } else if let Ok(existing) = fs::read_to_string(&ice_custom) {
        if !existing.contains("translator/enable_correction") {
            let mut lines: Vec<String> = existing.lines().map(|l| l.to_string()).collect();
            if let Some(idx) = lines.iter().position(|l| {
                let t = l.trim();
                t == "patch:" || t.starts_with("patch: #") || t.starts_with("patch:#")
            }) {
                lines.insert(idx + 1, "  \"translator/enable_correction\": true".to_string());
            } else {
                lines.push("patch:".to_string());
                lines.push("  \"translator/enable_correction\": true".to_string());
            }
            let updated = format!("{}\n", lines.join("\n").trim_end());
            let _ = fs::write(&ice_custom, updated.as_bytes());
        }
    }

    let installation_yaml = user_dir.join("installation.yaml");
    if !installation_yaml.is_file() {
        let safe_id = if device_id.trim().is_empty() {
            "echoime-desktop"
        } else {
            device_id.trim()
        };
        let sync_dir_str = sync_dir.to_string_lossy().replace('\\', "/");
        let yaml = format!(
            "distribution_code_name: EchoIME\n\
             distribution_name: \"EchoIME\"\n\
             distribution_version: \"0.4.0\"\n\
             installation_id: \"{safe_id}\"\n\
             sync_dir: \"{sync_dir_str}\"\n"
        );
        fs::write(&installation_yaml, yaml.as_bytes())
            .map_err(|e| format!("写入 installation.yaml 失败：{e}"))?;
        report.created_installation_yaml = true;
    }

    Ok(report)
}

pub fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<usize, String> {
    let file = File::open(zip_path)
        .map_err(|e| format!("打开压缩包 {} 失败：{e}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("解析压缩包 {} 失败：{e}", zip_path.display()))?;

    let mut extracted = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("读取压缩条目 #{i} 失败：{e}"))?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err(format!("拒绝非法压缩路径（疑似路径穿越）：{}", entry.name()));
        };
        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("创建目录 {} 失败：{e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建父目录 {} 失败：{e}", parent.display()))?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("创建文件 {} 失败：{e}", out_path.display()))?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("解压文件 {} 失败：{e}", out_path.display()))?;
            extracted += 1;
        }
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn bootstrap_creates_independent_config_and_rejects_zipslip() {
        let base = std::env::temp_dir().join(format!(
            "echoime_bootstrap_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let user_dir = base.join("Rime");
        let sync_dir = user_dir.join("sync");
        let good_zip = base.join("good.zip");
        fs::create_dir_all(&base).unwrap();

        {
            let f = File::create(&good_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("rime_ice.schema.yaml", opts).unwrap();
            zw.write_all(b"schema:\n  schema_id: rime_ice\n").unwrap();
            zw.finish().unwrap();
        }

        let report =
            bootstrap_rime_user_dir(&user_dir, &sync_dir, "pc-echo-01", Some(&good_zip)).unwrap();
        assert!(report.extracted_rime_ice);
        assert!(report.created_default_custom);
        assert!(report.created_installation_yaml);
        assert!(user_dir.join("rime_ice.schema.yaml").is_file());
        assert!(fs::read_to_string(user_dir.join("installation.yaml"))
            .unwrap()
            .contains("pc-echo-01"));

        assert!(fs::read_to_string(user_dir.join("rime_ice.custom.yaml"))
            .unwrap()
            .contains("translator/enable_correction"));

        // 老用户已有 rime_ice.custom.yaml 且无 enable_correction 时自动补齐
        fs::write(
            user_dir.join("rime_ice.custom.yaml"),
            "patch:\n  grammar/language: wanxiang-lts-zh-hans\n",
        )
        .unwrap();
        bootstrap_rime_user_dir(&user_dir, &sync_dir, "pc-echo-01", Some(&good_zip)).unwrap();
        let migrated = fs::read_to_string(user_dir.join("rime_ice.custom.yaml")).unwrap();
        assert!(migrated.contains("grammar/language: wanxiang-lts-zh-hans"));
        assert!(migrated.contains("translator/enable_correction"));

        // 二次引导幂等不重复解压
        let report2 =
            bootstrap_rime_user_dir(&user_dir, &sync_dir, "pc-echo-01", Some(&good_zip)).unwrap();
        assert!(!report2.extracted_rime_ice);
        assert!(!report2.created_default_custom);
        assert!(!report2.created_installation_yaml);

        // ZipSlip 必须被拒绝
        let bad_zip = base.join("evil.zip");
        {
            let f = File::create(&bad_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../escape.txt", opts).unwrap();
            zw.write_all(b"evil").unwrap();
            zw.finish().unwrap();
        }
        assert!(extract_zip_safely(&bad_zip, &user_dir).is_err());

        let _ = fs::remove_dir_all(&base);
    }
}
