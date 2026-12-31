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

fn escape_yaml_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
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

    ensure_echoime_meta_lua(user_dir)?;

    let installation_yaml = user_dir.join("installation.yaml");
    if !installation_yaml.is_file() {
        let safe_id = if device_id.trim().is_empty() {
            "echoime-desktop".to_string()
        } else {
            escape_yaml_double_quoted(device_id.trim())
        };
        let sync_dir_str = escape_yaml_double_quoted(&sync_dir.to_string_lossy().replace('\\', "/"));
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

const ECHOIME_META_LUA: &str = r#"-- EchoIME 候选元数据滤镜（仅在 EchoIME 会话显式开启 `_echoime_meta` 选项时生效）
local M = {}
function M.func(input, env)
  if not env.engine.context:get_option("_echoime_meta") then
    for cand in input:iter() do
      yield(cand)
    end
    return
  end
  local seg = env.engine.context.composition:back()
  local s_start = seg and seg.start or 0
  local s_end = seg and seg._end or 0
  for cand in input:iter() do
    local g = cand:get_genuine()
    local t = (g and g.type) or cand.type or ""
    local ans = (cand.start == s_start and cand._end == s_end) and "1" or "0"
    local dict = (ans == "1" and (t == "phrase" or t == "user_phrase" or t == "table" or t == "user_table")) and "1" or "0"
    cand.comment = (cand.comment or "") .. "\x1f" .. ans .. dict
    yield(cand)
  end
end
return M
"#;

/// 确保 `lua/echoime_meta.lua` 与 `rime_ice.custom.yaml` 中的多整句候选配置就绪。
/// 绝不写入 `translator/enable_correction: true`。
pub fn ensure_echoime_meta_lua(user_dir: &Path) -> Result<(), String> {
    let lua_dir = user_dir.join("lua");
    fs::create_dir_all(&lua_dir)
        .map_err(|e| format!("创建 Rime lua 目录失败：{e}"))?;
    let lua_path = lua_dir.join("echoime_meta.lua");
    let need_write = fs::read_to_string(&lua_path)
        .map(|cur| cur != ECHOIME_META_LUA)
        .unwrap_or(true);
    if need_write {
        fs::write(&lua_path, ECHOIME_META_LUA.as_bytes())
            .map_err(|e| format!("写入 echoime_meta.lua 失败：{e}"))?;
    }

    let ice_custom = user_dir.join("rime_ice.custom.yaml");
    if !ice_custom.is_file() {
        let yaml = "patch:\n  \"translator/max_sentences\": 5\n  \"engine/filters/+\":\n    - lua_filter@*echoime_meta\n";
        fs::write(&ice_custom, yaml.as_bytes())
            .map_err(|e| format!("写入 rime_ice.custom.yaml 失败：{e}"))?;
    } else if let Ok(existing) = fs::read_to_string(&ice_custom) {
        let mut lines: Vec<String> = existing.lines().map(|l| l.to_string()).collect();
        let mut changed = false;
        let find_patch = |ls: &[String]| {
            ls.iter().position(|l| {
                let t = l.trim();
                t == "patch:" || t.starts_with("patch: #") || t.starts_with("patch:#")
            })
        };
        if !existing.contains("translator/max_sentences") {
            if let Some(idx) = find_patch(&lines) {
                lines.insert(idx + 1, "  \"translator/max_sentences\": 5".to_string());
            } else {
                lines.push("patch:".to_string());
                lines.push("  \"translator/max_sentences\": 5".to_string());
            }
            changed = true;
        }
        if !existing.contains("lua_filter@*echoime_meta") {
            if let Some(f_idx) = lines.iter().position(|l| {
                let t = l.trim().trim_start_matches(['"', '\'']);
                t.starts_with("engine/filters/+:") || t.starts_with("engine/filters/+\":") || t.starts_with("engine/filters/+':")
            }) {
                let line = &lines[f_idx];
                if let Some(colon_pos) = line.find(':') {
                    let after_colon = &line[colon_pos + 1..];
                    let trimmed_after = after_colon.trim();
                    if trimmed_after.is_empty() || trimmed_after.starts_with('#') {
                        let base_indent = line.len() - line.trim_start().len();
                        let item_indent = " ".repeat(base_indent + 2);
                        lines.insert(f_idx + 1, format!("{item_indent}- lua_filter@*echoime_meta"));
                        changed = true;
                    } else if let (Some(lb), Some(rb)) =
                        (after_colon.find('['), after_colon.rfind(']'))
                    {
                        if lb < rb {
                            let inner = after_colon[lb + 1..rb].trim();
                            let prefix = &line[..colon_pos + 1 + lb + 1];
                            let suffix = &after_colon[rb..];
                            let new_line = if inner.is_empty() {
                                format!("{prefix}lua_filter@*echoime_meta{suffix}")
                            } else {
                                format!("{prefix}{inner}, lua_filter@*echoime_meta{suffix}")
                            };
                            lines[f_idx] = new_line;
                            changed = true;
                        }
                    }
                    // 若为多行行内数组或非常规标量，跳过写入以避免破坏 YAML 语法
                }
            } else if let Some(idx) = find_patch(&lines) {
                lines.insert(idx + 1, "    - lua_filter@*echoime_meta".to_string());
                lines.insert(idx + 1, "  \"engine/filters/+\":".to_string());
                changed = true;
            } else {
                lines.push("patch:".to_string());
                lines.push("  \"engine/filters/+\":".to_string());
                lines.push("    - lua_filter@*echoime_meta".to_string());
                changed = true;
            }
        }
        if changed {
            let updated = format!("{}\n", lines.join("\n").trim_end());
            let _ = fs::write(&ice_custom, updated.as_bytes());
        }
    }
    Ok(())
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

        // 首次引导不应强制开启 librime 邻键纠错（避免干扰精确候选排序），但应就绪 max_sentences 与 meta 滤镜
        let init_custom = fs::read_to_string(user_dir.join("rime_ice.custom.yaml")).unwrap();
        assert!(!init_custom.contains("translator/enable_correction"));
        assert!(init_custom.contains("translator/max_sentences"));
        assert!(init_custom.contains("lua_filter@*echoime_meta"));
        assert!(user_dir.join("lua/echoime_meta.lua").is_file());

        // 老用户已有 rime_ice.custom.yaml 时保留原样且不被强行注入 enable_correction: true
        fs::write(
            user_dir.join("rime_ice.custom.yaml"),
            "patch:\n  grammar/language: wanxiang-lts-zh-hans\n",
        )
        .unwrap();
        bootstrap_rime_user_dir(&user_dir, &sync_dir, "pc-echo-01", Some(&good_zip)).unwrap();
        let kept = fs::read_to_string(user_dir.join("rime_ice.custom.yaml")).unwrap();
        assert!(kept.contains("grammar/language: wanxiang-lts-zh-hans"));
        assert!(!kept.contains("translator/enable_correction"));
        assert!(kept.contains("translator/max_sentences"));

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
