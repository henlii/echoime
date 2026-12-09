/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::{Deserialize, Serialize};

/// 跨平台统一的 EchoIME 视觉主题 Token（供 Direct2D 候选窗/指示器与 Slint 设置中心共享）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeTokens {
    pub id: &'static str,
    pub name: &'static str,
    pub is_dark: bool,
    pub surface_argb: u32,
    pub border_argb: u32,
    pub text_primary_argb: u32,
    pub text_secondary_argb: u32,
    pub accent_argb: u32,
    pub accent_text_argb: u32,
    pub hover_argb: u32,
    pub corner_radius_px: i32,
    pub item_radius_px: i32,
}

pub const ECHO_LIGHT: ThemeTokens = ThemeTokens {
    id: "echo_light",
    name: "Echo 钴蓝（浅色）",
    is_dark: false,
    surface_argb: 0xFFFFFFFF,
    border_argb: 0xFFE5E7EB,
    text_primary_argb: 0xFF111827,
    text_secondary_argb: 0xFF6B7280,
    accent_argb: 0xFF2563EB,
    accent_text_argb: 0xFFFFFFFF,
    hover_argb: 0xFFF3F4F6,
    corner_radius_px: 12,
    item_radius_px: 8,
};

pub const ECHO_DARK: ThemeTokens = ThemeTokens {
    id: "echo_dark",
    name: "Echo 钴蓝（深色）",
    is_dark: true,
    surface_argb: 0xFF1C1F26,
    border_argb: 0xFF303642,
    text_primary_argb: 0xFFF3F4F6,
    text_secondary_argb: 0xFF9CA3AF,
    accent_argb: 0xFF3B82F6,
    accent_text_argb: 0xFFFFFFFF,
    hover_argb: 0xFF2A2F3A,
    corner_radius_px: 12,
    item_radius_px: 8,
};

pub const ECHO_WECHAT: ThemeTokens = ThemeTokens {
    id: "echo_wechat",
    name: "Echo 翠绿（浅色）",
    is_dark: false,
    surface_argb: 0xFFFFFFFF,
    border_argb: 0xFFE5E7EB,
    text_primary_argb: 0xFF111827,
    text_secondary_argb: 0xFF6B7280,
    accent_argb: 0xFF07C160,
    accent_text_argb: 0xFFFFFFFF,
    hover_argb: 0xFFF3F4F6,
    corner_radius_px: 12,
    item_radius_px: 8,
};

pub const ECHO_WECHAT_DARK: ThemeTokens = ThemeTokens {
    id: "echo_wechat_dark",
    name: "Echo 翠绿（深色）",
    is_dark: true,
    surface_argb: 0xFF181A1F,
    border_argb: 0xFF2E333D,
    text_primary_argb: 0xFFF3F4F6,
    text_secondary_argb: 0xFF9CA3AF,
    accent_argb: 0xFF18C96E,
    accent_text_argb: 0xFF0B1F14,
    hover_argb: 0xFF252A33,
    corner_radius_px: 12,
    item_radius_px: 8,
};

impl ThemeTokens {
    /// 卡片主体底色（0xFA 轻微通透，保持清晰对比度）。
    pub fn card_surface_argb(&self) -> u32 {
        (self.surface_argb & 0x00FF_FFFF) | 0xFA00_0000
    }

    /// 预编辑栏与候选区之间的细分割线色。
    pub fn divider_argb(&self) -> u32 {
        if self.is_dark {
            0xFF2B313D
        } else {
            0xFFF1F5F9
        }
    }

    /// 未高亮候选项序号色。
    pub fn index_label_argb(&self) -> u32 {
        if self.is_dark {
            0xFF9CA3AF
        } else {
            0xFF6B7280
        }
    }

    /// 高亮胶囊内的序号色（取高亮文字色并降低 Alpha 至 0xCC）。
    pub fn hi_index_label_argb(&self) -> u32 {
        (self.accent_text_argb & 0x00FF_FFFF) | 0xCC00_0000
    }

    /// 候选词注释色。
    pub fn comment_argb(&self) -> u32 {
        if self.is_dark {
            0xFF6B7280
        } else {
            0xFF9CA3AF
        }
    }

    /// 禁用态翻页箭头色。
    pub fn disabled_argb(&self) -> u32 {
        if self.is_dark {
            0xFF4B5563
        } else {
            0xFFD1D5DB
        }
    }

    /// 语音录音中红色高亮指示色。
    pub fn recording_argb(&self) -> u32 {
        0xFFEF4444
    }
}

pub fn resolve_theme(id: &str, system_dark: bool) -> ThemeTokens {
    match id {
        "echo_light" => ECHO_LIGHT,
        "echo_dark" => ECHO_DARK,
        "echo_wechat" => ECHO_WECHAT,
        "echo_wechat_dark" => ECHO_WECHAT_DARK,
        "echo_wechat_auto" => {
            if system_dark {
                ECHO_WECHAT_DARK
            } else {
                ECHO_WECHAT
            }
        }
        _ => {
            if system_dark {
                ECHO_DARK
            } else {
                ECHO_LIGHT
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_theme_handles_all_presets_and_auto_modes() {
        assert_eq!(resolve_theme("echo_light", true).id, "echo_light");
        assert_eq!(resolve_theme("echo_dark", false).id, "echo_dark");
        assert_eq!(resolve_theme("echo_wechat", true).id, "echo_wechat");
        assert_eq!(resolve_theme("echo_wechat_dark", false).id, "echo_wechat_dark");
        assert_eq!(resolve_theme("echo_wechat_auto", false).id, "echo_wechat");
        assert_eq!(resolve_theme("echo_wechat_auto", true).id, "echo_wechat_dark");
        assert_eq!(resolve_theme("auto", false).id, "echo_light");
        assert_eq!(resolve_theme("auto", true).id, "echo_dark");
        assert_eq!(resolve_theme("echo_auto", true).id, "echo_dark");
        assert_eq!(ECHO_LIGHT.card_surface_argb() >> 24, 0xFA);
        assert_eq!(ECHO_DARK.hi_index_label_argb() >> 24, 0xCC);
    }
}
