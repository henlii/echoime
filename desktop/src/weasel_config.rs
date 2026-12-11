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
    #[serde(default = "default_switch_key")]
    pub switch_key: String,
    pub shift_switch_mode: String,
    #[serde(default)]
    pub page_comma_period: bool,
    #[serde(default = "default_trad_hotkey")]
    pub trad_toggle_hotkey: String,
    #[serde(default = "default_punct_hotkey")]
    pub punct_toggle_hotkey: String,
    #[serde(default = "default_input_schema")]
    pub input_schema: String,
    #[serde(default)]
    pub fuzzy_zh_ch_sh: bool,
    #[serde(default)]
    pub fuzzy_l_n: bool,
    #[serde(default)]
    pub fuzzy_f_h: bool,
    #[serde(default)]
    pub fuzzy_r_l: bool,
    #[serde(default)]
    pub fuzzy_an_ang: bool,
    #[serde(default)]
    pub fuzzy_en_eng: bool,
    #[serde(default)]
    pub fuzzy_in_ing: bool,
    #[serde(default)]
    pub fuzzy_ian_iang: bool,
    #[serde(default)]
    pub fuzzy_uan_uang: bool,
    #[serde(default = "default_enable_correction")]
    pub enable_correction: bool,
}

fn default_enable_correction() -> bool {
    true
}

fn default_input_schema() -> String {
    "rime_ice".to_string()
}

fn default_switch_key() -> String {
    "shift_l".to_string()
}

fn default_trad_hotkey() -> String {
    "ctrl+shift+f".to_string()
}

fn default_punct_hotkey() -> String {
    "ctrl+period".to_string()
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
            switch_key: default_switch_key(),
            shift_switch_mode: "commit_code".to_string(),
            page_comma_period: false,
            trad_toggle_hotkey: default_trad_hotkey(),
            punct_toggle_hotkey: default_punct_hotkey(),
            input_schema: default_input_schema(),
            fuzzy_zh_ch_sh: false,
            fuzzy_l_n: false,
            fuzzy_f_h: false,
            fuzzy_r_l: false,
            fuzzy_an_ang: false,
            fuzzy_en_eng: false,
            fuzzy_in_ing: false,
            fuzzy_ian_iang: false,
            fuzzy_uan_uang: false,
            enable_correction: default_enable_correction(),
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
        let switch_key = match self.switch_key.as_str() {
            "shift_l" | "shift_r" | "shift_both" | "control_l" | "control_r" | "none" => {
                self.switch_key.clone()
            }
            _ => default_switch_key(),
        };
        let shift = match self.shift_switch_mode.as_str() {
            "commit_code" | "commit_text" | "inline_ascii" | "noop" => {
                self.shift_switch_mode.clone()
            }
            _ => "commit_code".to_string(),
        };
        let trad_toggle_hotkey = match self.trad_toggle_hotkey.as_str() {
            "ctrl+shift+f" | "ctrl+shift+j" | "off" => self.trad_toggle_hotkey.clone(),
            _ => default_trad_hotkey(),
        };
        let punct_toggle_hotkey = match self.punct_toggle_hotkey.as_str() {
            "ctrl+period" | "off" => self.punct_toggle_hotkey.clone(),
            _ => default_punct_hotkey(),
        };
        let input_schema = match self.input_schema.as_str() {
            "rime_ice"
            | "double_pinyin_flypy"
            | "double_pinyin"
            | "double_pinyin_mspy"
            | "double_pinyin_sogou"
            | "double_pinyin_abc"
            | "double_pinyin_jiajia"
            | "double_pinyin_ziguang" => self.input_schema.clone(),
            _ => default_input_schema(),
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
            switch_key,
            shift_switch_mode: shift,
            page_comma_period: self.page_comma_period,
            trad_toggle_hotkey,
            punct_toggle_hotkey,
            input_schema,
            fuzzy_zh_ch_sh: self.fuzzy_zh_ch_sh,
            fuzzy_l_n: self.fuzzy_l_n,
            fuzzy_f_h: self.fuzzy_f_h,
            fuzzy_r_l: self.fuzzy_r_l,
            fuzzy_an_ang: self.fuzzy_an_ang,
            fuzzy_en_eng: self.fuzzy_en_eng,
            fuzzy_in_ing: self.fuzzy_in_ing,
            fuzzy_ian_iang: self.fuzzy_ian_iang,
            fuzzy_uan_uang: self.fuzzy_uan_uang,
            enable_correction: self.enable_correction,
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
    let sl = map_get_str(&d_patch, "ascii_composer/switch_key/Shift_L");
    let sr = map_get_str(&d_patch, "ascii_composer/switch_key/Shift_R");
    let cl = map_get_str(&d_patch, "ascii_composer/switch_key/Control_L");
    let cr = map_get_str(&d_patch, "ascii_composer/switch_key/Control_R");
    fn active_mode(v: &Option<String>) -> Option<&str> {
        v.as_deref().filter(|s| !s.is_empty() && *s != "noop")
    }
    match (active_mode(&sl), active_mode(&sr), active_mode(&cl), active_mode(&cr)) {
        (Some(m), Some(_), _, _) => {
            cfg.switch_key = "shift_both".into();
            cfg.shift_switch_mode = m.into();
        }
        (Some(m), None, _, _) => {
            cfg.switch_key = "shift_l".into();
            cfg.shift_switch_mode = m.into();
        }
        (None, Some(m), _, _) => {
            cfg.switch_key = "shift_r".into();
            cfg.shift_switch_mode = m.into();
        }
        (None, None, Some(m), _) => {
            cfg.switch_key = "control_l".into();
            cfg.shift_switch_mode = m.into();
        }
        (None, None, None, Some(m)) => {
            cfg.switch_key = "control_r".into();
            cfg.shift_switch_mode = m.into();
        }
        (None, None, None, None) => {
            if sl.is_some() || sr.is_some() || cl.is_some() || cr.is_some() {
                cfg.switch_key = "none".into();
            }
        }
    }
    if let Some(Value::Sequence(bindings)) = d_patch.get(Value::String("key_binder/bindings/+".into())) {
        let mut has_comma = false;
        let mut trad = "off".to_string();
        let mut punct = "off".to_string();
        for item in bindings {
            let Some(m) = item.as_mapping() else {
                continue;
            };
            let accept = map_get_str(m, "accept").unwrap_or_default();
            let toggle = map_get_str(m, "toggle").unwrap_or_default();
            let send = map_get_str(m, "send").unwrap_or_default();
            if accept == "comma" && send == "Page_Up" {
                has_comma = true;
            } else if toggle == "traditionalization" {
                if accept.eq_ignore_ascii_case("Control+Shift+F") {
                    trad = "ctrl+shift+f".into();
                } else if accept.eq_ignore_ascii_case("Control+Shift+J") {
                    trad = "ctrl+shift+j".into();
                }
            } else if toggle == "ascii_punct" && accept == "Control+period" {
                punct = "ctrl+period".into();
            }
        }
        cfg.page_comma_period = has_comma;
        cfg.trad_toggle_hotkey = trad;
        cfg.punct_toggle_hotkey = punct;
    }
    if let Some(Value::Sequence(schemas)) = d_patch.get(Value::String("schema_list".into())) {
        if let Some(first) = schemas
            .first()
            .and_then(|v| v.as_mapping())
            .and_then(|m| map_get_str(m, "schema"))
        {
            cfg.input_schema = first;
        }
    }
    let ice_patch = load_patch_map(&rime_dir.join("rime_ice.custom.yaml"));
    if let Some(enabled) = ice_patch
        .get(Value::String("translator/enable_correction".into()))
        .and_then(|v| v.as_bool())
    {
        cfg.enable_correction = enabled;
    }
    if let Some(Value::Sequence(rules)) = ice_patch.get(Value::String("speller/algebra/+".into())) {
        let has_rule = |needle: &str| {
            rules
                .iter()
                .filter_map(|v| v.as_str())
                .any(|s| s == needle)
        };
        cfg.fuzzy_zh_ch_sh = has_rule("derive/^([zcs])h/$1/");
        cfg.fuzzy_l_n = has_rule("derive/^l/n/");
        cfg.fuzzy_f_h = has_rule("derive/^f/h/");
        cfg.fuzzy_r_l = has_rule("derive/^r/l/");
        cfg.fuzzy_an_ang = has_rule("derive/ang$/an/");
        cfg.fuzzy_en_eng = has_rule("derive/eng$/en/");
        cfg.fuzzy_in_ing = has_rule("derive/in$/ing/");
        cfg.fuzzy_ian_iang = has_rule("derive/ian$/iang/");
        cfg.fuzzy_uan_uang = has_rule("derive/uan$/uang/");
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
    let effective_mode = if c.switch_key == "none" {
        "noop"
    } else {
        c.shift_switch_mode.as_str()
    };
    let (sl, sr, cl, cr) = match c.switch_key.as_str() {
        "shift_l" => (effective_mode, "noop", "noop", "noop"),
        "shift_r" => ("noop", effective_mode, "noop", "noop"),
        "shift_both" => (effective_mode, effective_mode, "noop", "noop"),
        "control_l" => ("noop", "noop", effective_mode, "noop"),
        "control_r" => ("noop", "noop", "noop", effective_mode),
        _ => ("noop", "noop", "noop", "noop"),
    };
    d_patch.insert(
        Value::String("ascii_composer/switch_key/Shift_L".into()),
        Value::String(sl.into()),
    );
    d_patch.insert(
        Value::String("ascii_composer/switch_key/Shift_R".into()),
        Value::String(sr.into()),
    );
    d_patch.insert(
        Value::String("ascii_composer/switch_key/Control_L".into()),
        Value::String(cl.into()),
    );
    d_patch.insert(
        Value::String("ascii_composer/switch_key/Control_R".into()),
        Value::String(cr.into()),
    );

    let mut bindings: Vec<Value> = Vec::new();
    let mk_bind = |when: &str, accept: &str, key: &str, val: &str| -> Value {
        let mut m = Mapping::new();
        m.insert(Value::String("when".into()), Value::String(when.into()));
        m.insert(Value::String("accept".into()), Value::String(accept.into()));
        m.insert(Value::String(key.into()), Value::String(val.into()));
        Value::Mapping(m)
    };
    if c.page_comma_period {
        bindings.push(mk_bind("has_menu", "comma", "send", "Page_Up"));
        bindings.push(mk_bind("has_menu", "period", "send", "Page_Down"));
    }
    match c.trad_toggle_hotkey.as_str() {
        "ctrl+shift+f" => {
            bindings.push(mk_bind("always", "Control+Shift+F", "toggle", "traditionalization"));
            bindings.push(mk_bind("always", "Control+Shift+f", "toggle", "traditionalization"));
        }
        "ctrl+shift+j" => {
            bindings.push(mk_bind("always", "Control+Shift+J", "toggle", "traditionalization"));
            bindings.push(mk_bind("always", "Control+Shift+j", "toggle", "traditionalization"));
        }
        _ => {}
    }
    if c.punct_toggle_hotkey == "ctrl+period" {
        bindings.push(mk_bind("always", "Control+period", "toggle", "ascii_punct"));
    }
    if bindings.is_empty() {
        d_patch.remove(Value::String("key_binder/bindings/+".into()));
    } else {
        d_patch.insert(
            Value::String("key_binder/bindings/+".into()),
            Value::Sequence(bindings),
        );
    }
    let mk_schema = |s: &str| -> Value {
        let mut m = Mapping::new();
        m.insert(Value::String("schema".into()), Value::String(s.into()));
        Value::Mapping(m)
    };
    let mut schema_list = vec![mk_schema(&c.input_schema)];
    if c.input_schema != "rime_ice" {
        schema_list.push(mk_schema("rime_ice"));
    }
    d_patch.insert(
        Value::String("schema_list".into()),
        Value::Sequence(schema_list),
    );
    write_patch_yaml_atomic(&default_path, d_patch)?;

    // 模糊音写入 rime_ice.custom.yaml（保留已有 grammar 等配置）
    let ice_path = rime_dir.join("rime_ice.custom.yaml");
    let mut ice_patch = load_patch_map_strict(&ice_path)?;
    let mut fuzzy_rules: Vec<Value> = Vec::new();
    let mut push_pair = |a: &str, b: &str| {
        fuzzy_rules.push(Value::String(a.into()));
        fuzzy_rules.push(Value::String(b.into()));
    };
    if c.fuzzy_zh_ch_sh {
        push_pair("derive/^([zcs])h/$1/", "derive/^([zcs])([^h])/$1h$2/");
    }
    if c.fuzzy_l_n {
        push_pair("derive/^l/n/", "derive/^n/l/");
    }
    if c.fuzzy_f_h {
        push_pair("derive/^f/h/", "derive/^h/f/");
    }
    if c.fuzzy_r_l {
        push_pair("derive/^l/r/", "derive/^r/l/");
    }
    if c.fuzzy_an_ang {
        push_pair("derive/ang$/an/", "derive/an$/ang/");
    }
    if c.fuzzy_en_eng {
        push_pair("derive/eng$/en/", "derive/en$/eng/");
    }
    if c.fuzzy_in_ing {
        push_pair("derive/in$/ing/", "derive/ing$/in/");
    }
    if c.fuzzy_ian_iang {
        push_pair("derive/ian$/iang/", "derive/iang$/ian/");
    }
    if c.fuzzy_uan_uang {
        push_pair("derive/uan$/uang/", "derive/uang$/uan/");
    }
    if fuzzy_rules.is_empty() {
        ice_patch.remove(Value::String("speller/algebra/+".into()));
    } else {
        ice_patch.insert(
            Value::String("speller/algebra/+".into()),
            Value::Sequence(fuzzy_rules.clone()),
        );
    }
    ice_patch.insert(
        Value::String("translator/enable_correction".into()),
        Value::Bool(c.enable_correction),
    );
    write_patch_yaml_atomic(&ice_path, ice_patch.clone())?;

    // 双拼方案同步拼写纠错、模糊音与当前语法模型键，避免切换双拼后丢失优化
    if c.input_schema != "rime_ice" {
        let dp_path = rime_dir.join(format!("{}.custom.yaml", c.input_schema));
        let mut dp_patch = load_patch_map_strict(&dp_path)?;
        dp_patch.insert(
            Value::String("translator/enable_correction".into()),
            Value::Bool(c.enable_correction),
        );
        if fuzzy_rules.is_empty() {
            dp_patch.remove(Value::String("speller/algebra/+".into()));
        } else {
            dp_patch.insert(
                Value::String("speller/algebra/+".into()),
                Value::Sequence(fuzzy_rules),
            );
        }
        const SYNC_KEYS: &[&str] = &[
            "grammar/language",
            "grammar/collocation_max_length",
            "grammar/collocation_min_length",
            "grammar/collocation_penalty",
            "grammar/non_collocation_penalty",
            "grammar/weak_collocation_penalty",
            "grammar/rear_penalty",
            "translator/contextual_suggestions",
            "translator/max_homophones",
            "translator/max_homographs",
        ];
        for key in SYNC_KEYS {
            let k = Value::String((*key).into());
            if let Some(val) = ice_patch.get(&k) {
                dp_patch.insert(k, val.clone());
            } else {
                dp_patch.remove(&k);
            }
        }
        write_patch_yaml_atomic(&dp_path, dp_patch)?;
    }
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

/// 一次性迁移：切换至 WowType 纯 Rust 引擎后，将旧版为规避 librime 邻键干扰而写入的
/// `translator/enable_correction: false` 恢复为 `true`；之后用户仍可在设置页手动关闭。
pub fn enable_wowtype_correction_once(rime_dir: &Path) -> bool {
    let mut changed = false;
    let mut targets = vec![rime_dir.join("rime_ice.custom.yaml")];
    let cur = load_weasel_config(rime_dir);
    if cur.input_schema != "rime_ice" && !cur.input_schema.is_empty() {
        targets.push(rime_dir.join(format!("{}.custom.yaml", cur.input_schema)));
    }
    for path in targets {
        if !path.is_file() {
            continue;
        }
        let Ok(mut map) = load_patch_map_strict(&path) else {
            continue;
        };
        if map_get_bool(&map, "translator/enable_correction") == Some(false) {
            map.insert(
                Value::String("translator/enable_correction".to_string()),
                Value::Bool(true),
            );
            if write_patch_yaml_atomic(&path, map).is_ok() {
                changed = true;
            }
        }
    }
    changed
}

/// 一次性回迁：将 v0.4.5 默认写入的 `translator/enable_correction: true` 调回 `false`，
/// 避免 librime 邻键容错干扰雾凇拼音精确候选排序；之后用户仍可在设置页手动开启。
#[allow(dead_code)]
pub fn disable_legacy_enable_correction_once(rime_dir: &Path) -> bool {
    let mut changed = false;
    let mut targets = vec![rime_dir.join("rime_ice.custom.yaml")];
    let cur = load_weasel_config(rime_dir);
    if cur.input_schema != "rime_ice" && !cur.input_schema.is_empty() {
        targets.push(rime_dir.join(format!("{}.custom.yaml", cur.input_schema)));
    }
    for path in targets {
        if !path.is_file() {
            continue;
        }
        if let Ok(mut map) = load_patch_map_strict(&path) {
            let key = Value::String("translator/enable_correction".into());
            if map.get(&key).and_then(|v| v.as_bool()) == Some(true) {
                map.insert(key, Value::Bool(false));
                if write_patch_yaml_atomic(&path, map).is_ok() {
                    changed = true;
                }
            }
        }
    }
    changed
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
            switch_key: "control_l".into(),
            shift_switch_mode: "inline_ascii".into(),
            page_comma_period: true,
            trad_toggle_hotkey: "ctrl+shift+f".into(),
            punct_toggle_hotkey: "ctrl+period".into(),
            input_schema: "double_pinyin_flypy".into(),
            fuzzy_zh_ch_sh: true,
            fuzzy_l_n: true,
            fuzzy_f_h: false,
            fuzzy_r_l: false,
            fuzzy_an_ang: true,
            fuzzy_en_eng: false,
            fuzzy_in_ing: false,
            fuzzy_ian_iang: false,
            fuzzy_uan_uang: false,
            enable_correction: true,
        };
        save_weasel_config(&dir, &cfg).unwrap();

        assert!(dir.join("default.custom.yaml.bak").is_file());
        assert!(dir.join("double_pinyin_flypy.custom.yaml").is_file());
        let dp_raw = fs::read_to_string(dir.join("double_pinyin_flypy.custom.yaml")).unwrap();
        assert!(dp_raw.contains("translator/enable_correction: true"));
        assert!(dp_raw.contains("speller/algebra/+"));
        let loaded = load_weasel_config(&dir);
        assert_eq!(loaded.color_scheme, "echo_dark");
        assert!(!loaded.horizontal);
        assert_eq!(loaded.font_point, 17);
        assert_eq!(loaded.page_size, 7);
        assert_eq!(loaded.switch_key, "control_l");
        assert_eq!(loaded.shift_switch_mode, "inline_ascii");
        assert!(loaded.page_comma_period);
        assert_eq!(loaded.trad_toggle_hotkey, "ctrl+shift+f");
        assert_eq!(loaded.punct_toggle_hotkey, "ctrl+period");

        let raw_def = fs::read_to_string(&def_path).unwrap();
        assert!(raw_def.contains("rime_ice"), "existing schema_list must be preserved");
        let _ = fs::remove_dir_all(&dir);
    }
}
