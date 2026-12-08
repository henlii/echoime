/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::{Deserialize, Serialize};
use serde_yaml::{Mapping, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy)]
pub struct WeaselThemeSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub back_rgb: &'static str,
    pub border_rgb: &'static str,
    pub text_rgb: &'static str,
    pub hilited_back_rgb: &'static str,
    pub hilited_text_rgb: &'static str,
    pub comment_rgb: &'static str,
    pub hilited_comment_rgb: &'static str,
}

pub const ECHO_THEMES: &[WeaselThemeSpec] = &[
    WeaselThemeSpec {
        id: "echo_light",
        name: "Echo 钴蓝（浅色）",
        back_rgb: "#FFFFFF",
        border_rgb: "#E5E7EB",
        text_rgb: "#111827",
        hilited_back_rgb: "#2563EB",
        hilited_text_rgb: "#FFFFFF",
        comment_rgb: "#6B7280",
        hilited_comment_rgb: "#DBEAFE",
    },
    WeaselThemeSpec {
        id: "echo_dark",
        name: "Echo 钴蓝（深色）",
        back_rgb: "#1C1F26",
        border_rgb: "#303642",
        text_rgb: "#F3F4F6",
        hilited_back_rgb: "#3B82F6",
        hilited_text_rgb: "#FFFFFF",
        comment_rgb: "#9CA3AF",
        hilited_comment_rgb: "#DBEAFE",
    },
    WeaselThemeSpec {
        id: "echo_wechat",
        name: "Echo 翠绿（浅色）",
        back_rgb: "#FFFFFF",
        border_rgb: "#E5E7EB",
        text_rgb: "#111827",
        hilited_back_rgb: "#07C160",
        hilited_text_rgb: "#FFFFFF",
        comment_rgb: "#6B7280",
        hilited_comment_rgb: "#DCFCE7",
    },
    WeaselThemeSpec {
        id: "echo_wechat_dark",
        name: "Echo 翠绿（深色）",
        back_rgb: "#181A1F",
        border_rgb: "#2E333D",
        text_rgb: "#F3F4F6",
        hilited_back_rgb: "#18C96E",
        hilited_text_rgb: "#0B1F14",
        comment_rgb: "#9CA3AF",
        hilited_comment_rgb: "#064E3B",
    },
];

pub fn find_theme(id: &str) -> &'static WeaselThemeSpec {
    ECHO_THEMES
        .iter()
        .find(|t| t.id == id)
        .unwrap_or(&ECHO_THEMES[0])
}

/// 将 `#RRGGBB` 转换为小狼毫 Weasel 使用的 `0xBBGGRR`（BGR 字节序）。
pub fn rgb_hex_to_weasel_bgr(hex: &str) -> Result<u32, String> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("无效 RGB 颜色：{hex}"));
    }
    let r = u32::from_str_radix(&s[0..2], 16).map_err(|e| e.to_string())?;
    let g = u32::from_str_radix(&s[2..4], 16).map_err(|e| e.to_string())?;
    let b = u32::from_str_radix(&s[4..6], 16).map_err(|e| e.to_string())?;
    Ok((b << 16) | (g << 8) | r)
}

pub fn weasel_bgr_to_rgb_hex(bgr: u32) -> String {
    let r = bgr & 0xFF;
    let g = (bgr >> 8) & 0xFF;
    let b = (bgr >> 16) & 0xFF;
    format!("#{r:02X}{g:02X}{b:02X}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeaselAppearanceConfig {
    pub color_scheme: String,
    pub horizontal: bool,
    pub font_face: String,
    pub font_point: i32,
    pub corner_radius: i32,
    pub round_corner: i32,
    pub border_width: i32,
    pub page_size: i32,
    pub shift_switch_mode: String,
}

impl Default for WeaselAppearanceConfig {
    fn default() -> Self {
        Self {
            color_scheme: "echo_light".to_string(),
            horizontal: true,
            font_face: "Microsoft YaHei UI".to_string(),
            font_point: 15,
            corner_radius: 10,
            round_corner: 6,
            border_width: 1,
            page_size: 5,
            shift_switch_mode: "commit_code".to_string(),
        }
    }
}

impl WeaselAppearanceConfig {
    pub fn clamped(&self) -> Self {
        let scheme = find_theme(&self.color_scheme).id.to_string();
        let font = if self.font_face.trim().is_empty() {
            "Microsoft YaHei UI".to_string()
        } else {
            self.font_face.trim().to_string()
        };
        let shift = match self.shift_switch_mode.as_str() {
            "commit_code" | "inline_ascii" | "noop" => self.shift_switch_mode.clone(),
            _ => "commit_code".to_string(),
        };
        Self {
            color_scheme: scheme,
            horizontal: self.horizontal,
            font_face: font,
            font_point: self.font_point.clamp(12, 24),
            corner_radius: self.corner_radius.clamp(0, 16),
            round_corner: self.round_corner.clamp(0, 12),
            border_width: self.border_width.clamp(0, 3),
            page_size: self.page_size.clamp(3, 9),
            shift_switch_mode: shift,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RimeEnvStatus {
    pub rime_dir: PathBuf,
    pub rime_dir_exists: bool,
    pub has_rime_ice: bool,
    pub has_weasel_deployer: bool,
}

pub fn default_rime_user_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("Rime");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/fcitx5/rime");
    }
    PathBuf::from("Rime")
}

pub fn detect_rime_status(rime_dir: &Path, deployer_path: &str) -> RimeEnvStatus {
    RimeEnvStatus {
        rime_dir: rime_dir.to_path_buf(),
        rime_dir_exists: rime_dir.is_dir(),
        has_rime_ice: rime_dir.join("rime_ice.schema.yaml").is_file(),
        has_weasel_deployer: !deployer_path.trim().is_empty() && Path::new(deployer_path.trim()).is_file(),
    }
}

fn load_patch_map_strict(path: &Path) -> Result<Mapping, String> {
    if !path.exists() {
        return Ok(Mapping::new());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Mapping::new());
    }
    let val = serde_yaml::from_str::<Value>(&raw)
        .map_err(|e| format!("解析 {} 失败（为保护原配置已取消写入）：{e}", path.display()))?;
    match val.get("patch") {
        Some(Value::Mapping(m)) => Ok(m.clone()),
        Some(Value::Null) | None => Ok(Mapping::new()),
        Some(_) => Err(format!("{} 中的 patch 节点不是映射对象，已取消写入", path.display())),
    }
}

fn load_patch_map(path: &Path) -> Mapping {
    load_patch_map_strict(path).unwrap_or_default()
}

fn map_get_str(map: &Mapping, key: &str) -> Option<String> {
    map.get(Value::String(key.to_string()))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn map_get_bool(map: &Mapping, key: &str) -> Option<bool> {
    map.get(Value::String(key.to_string()))
        .and_then(|v| v.as_bool())
}

fn map_get_i32(map: &Mapping, key: &str) -> Option<i32> {
    map.get(Value::String(key.to_string()))
        .and_then(|v| v.as_i64())
        .map(|n| n as i32)
}

pub fn load_weasel_config(rime_dir: &Path) -> WeaselAppearanceConfig {
    let mut cfg = WeaselAppearanceConfig::default();
    let w_patch = load_patch_map(&rime_dir.join("weasel.custom.yaml"));
    if let Some(s) = map_get_str(&w_patch, "style/color_scheme") {
        cfg.color_scheme = s;
    }
    if let Some(b) = map_get_bool(&w_patch, "style/horizontal") {
        cfg.horizontal = b;
    }
    if let Some(s) = map_get_str(&w_patch, "style/font_face") {
        cfg.font_face = s;
    }
    if let Some(n) = map_get_i32(&w_patch, "style/font_point") {
        cfg.font_point = n;
    }
    if let Some(n) = map_get_i32(&w_patch, "style/layout/corner_radius") {
        cfg.corner_radius = n;
    }
    if let Some(n) = map_get_i32(&w_patch, "style/layout/round_corner") {
        cfg.round_corner = n;
    }
    if let Some(n) = map_get_i32(&w_patch, "style/layout/border_width") {
        cfg.border_width = n;
    }

    let d_patch = load_patch_map(&rime_dir.join("default.custom.yaml"));
    if let Some(n) = map_get_i32(&d_patch, "menu/page_size") {
        cfg.page_size = n;
    }
    if let Some(s) = map_get_str(&d_patch, "ascii_composer/switch_key/Shift_L") {
        cfg.shift_switch_mode = s;
    }
    cfg.clamped()
}

fn write_patch_yaml_atomic(path: &Path, patch: Mapping) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 Rime 目录失败：{e}"))?;
    }
    if path.is_file() {
        let bak = PathBuf::from(format!("{}.bak", path.to_string_lossy()));
        let _ = fs::copy(path, &bak);
    }
    let mut root = Mapping::new();
    root.insert(Value::String("patch".to_string()), Value::Mapping(patch));
    let yaml_str =
        serde_yaml::to_string(&Value::Mapping(root)).map_err(|e| format!("序列化 YAML 失败：{e}"))?;
    let tmp = PathBuf::from(format!("{}.tmp", path.to_string_lossy()));
    fs::write(&tmp, yaml_str.as_bytes()).map_err(|e| format!("写入临时配置失败：{e}"))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("替换配置文件失败：{e}"))
}

fn build_scheme_mapping(spec: &WeaselThemeSpec) -> Result<Value, String> {
    let mut m = Mapping::new();
    m.insert(Value::String("name".into()), Value::String(spec.name.into()));
    m.insert(Value::String("author".into()), Value::String("EchoIME".into()));
    m.insert(
        Value::String("back_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.back_rgb)?.into()),
    );
    m.insert(
        Value::String("border_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.border_rgb)?.into()),
    );
    m.insert(
        Value::String("text_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.text_rgb)?.into()),
    );
    m.insert(
        Value::String("candidate_text_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.text_rgb)?.into()),
    );
    m.insert(
        Value::String("label_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.comment_rgb)?.into()),
    );
    m.insert(
        Value::String("comment_text_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.comment_rgb)?.into()),
    );
    m.insert(
        Value::String("hilited_candidate_back_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.hilited_back_rgb)?.into()),
    );
    m.insert(
        Value::String("hilited_candidate_text_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.hilited_text_rgb)?.into()),
    );
    m.insert(
        Value::String("hilited_label_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.hilited_comment_rgb)?.into()),
    );
    m.insert(
        Value::String("hilited_comment_text_color".into()),
        Value::Number(rgb_hex_to_weasel_bgr(spec.hilited_comment_rgb)?.into()),
    );
    Ok(Value::Mapping(m))
}

pub fn save_weasel_config(rime_dir: &Path, cfg: &WeaselAppearanceConfig) -> Result<(), String> {
    let c = cfg.clamped();
    let weasel_path = rime_dir.join("weasel.custom.yaml");
    let mut w_patch = load_patch_map_strict(&weasel_path)?;

    w_patch.insert(
        Value::String("style/color_scheme".into()),
        Value::String(c.color_scheme.clone()),
    );
    w_patch.insert(Value::String("style/horizontal".into()), Value::Bool(c.horizontal));
    w_patch.insert(
        Value::String("style/font_face".into()),
        Value::String(c.font_face.clone()),
    );
    w_patch.insert(
        Value::String("style/font_point".into()),
        Value::Number(c.font_point.into()),
    );
    w_patch.insert(
        Value::String("style/layout/corner_radius".into()),
        Value::Number(c.corner_radius.into()),
    );
    w_patch.insert(
        Value::String("style/layout/round_corner".into()),
        Value::Number(c.round_corner.into()),
    );
    w_patch.insert(
        Value::String("style/layout/border_width".into()),
        Value::Number(c.border_width.into()),
    );
    w_patch.insert(
        Value::String("style/layout/margin_x".into()),
        Value::Number(10.into()),
    );
    w_patch.insert(
        Value::String("style/layout/margin_y".into()),
        Value::Number(8.into()),
    );
    w_patch.insert(
        Value::String("style/layout/candidate_spacing".into()),
        Value::Number(10.into()),
    );
    w_patch.insert(
        Value::String("style/layout/shadow_radius".into()),
        Value::Number(4.into()),
    );

    for spec in ECHO_THEMES {
        w_patch.insert(
            Value::String(format!("preset_color_schemes/{}", spec.id)),
            build_scheme_mapping(spec)?,
        );
    }
    write_patch_yaml_atomic(&weasel_path, w_patch)?;

    let default_path = rime_dir.join("default.custom.yaml");
    let mut d_patch = load_patch_map_strict(&default_path)?;
    d_patch.insert(
        Value::String("menu/page_size".into()),
        Value::Number(c.page_size.into()),
    );
    d_patch.insert(
        Value::String("ascii_composer/switch_key/Shift_L".into()),
        Value::String(c.shift_switch_mode.clone()),
    );
    write_patch_yaml_atomic(&default_path, d_patch)?;
    Ok(())
}

pub fn trigger_weasel_deploy(deployer_path: &str) -> Result<(), String> {
    let trimmed = deployer_path.trim();
    if trimmed.is_empty() || !Path::new(trimmed).is_file() {
        return Err("未找到 WeaselDeployer.exe，请先安装小狼毫或在设置中指定路径".to_string());
    }
    let status = Command::new(trimmed)
        .arg("/deploy")
        .status()
        .map_err(|e| format!("调用小狼毫重新部署失败：{e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("小狼毫重新部署返回非零状态：{status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgr_conversion_roundtrip() {
        let bgr = rgb_hex_to_weasel_bgr("#2563EB").unwrap();
        assert_eq!(bgr, 0xEB6325);
        assert_eq!(weasel_bgr_to_rgb_hex(bgr), "#2563EB");

        let green = rgb_hex_to_weasel_bgr("#07C160").unwrap();
        assert_eq!(green, 0x60C107);
        assert_eq!(weasel_bgr_to_rgb_hex(green), "#07C160");
    }

    #[test]
    fn save_preserves_existing_schema_list_and_creates_backup() {
        let dir = std::env::temp_dir().join(format!(
            "echoime_weasel_test_{}_{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        fs::create_dir_all(&dir).unwrap();
        let def_path = dir.join("default.custom.yaml");
        fs::write(
            &def_path,
            "patch:\n  schema_list:\n    - schema: rime_ice\n  \"menu/page_size\": 5\n",
        )
        .unwrap();

        let cfg = WeaselAppearanceConfig {
            color_scheme: "echo_dark".into(),
            horizontal: false,
            font_face: "Microsoft YaHei UI".into(),
            font_point: 17,
            corner_radius: 12,
            round_corner: 8,
            border_width: 2,
            page_size: 7,
            shift_switch_mode: "inline_ascii".into(),
        };
        save_weasel_config(&dir, &cfg).unwrap();

        assert!(dir.join("default.custom.yaml.bak").is_file());
        let loaded = load_weasel_config(&dir);
        assert_eq!(loaded.color_scheme, "echo_dark");
        assert!(!loaded.horizontal);
        assert_eq!(loaded.font_point, 17);
        assert_eq!(loaded.page_size, 7);
        assert_eq!(loaded.shift_switch_mode, "inline_ascii");

        let raw_def = fs::read_to_string(&def_path).unwrap();
        assert!(raw_def.contains("rime_ice"), "existing schema_list must be preserved");
        let _ = fs::remove_dir_all(&dir);
    }
}
