/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 桌面端独立输入法 3 期：四大 Direct2D 现代分层浮窗
 * 1. EchoImeModernMenuWindow      —— 统一托盘与悬浮条圆角自绘右键菜单
 * 2. EchoImeVoiceWaveWindow       —— 语音录音实时 12 柱波形与状态浮窗（不抢焦点）
 * 3. EchoImeMiniAiWindow          —— 光标旁迷你 AI 快捷浮窗（6 动作 + 流式预览 + 一键替换上屏）
 * 4. EchoImeClipboardPopupWindow  —— Alt+C 剪贴板历史浮窗（1-9 速贴、滚轮、置顶/删除/清空）
 */
use crate::clipboard_history::ClipboardHistoryItem;
use std::sync::mpsc::Sender;

#[derive(Debug, Clone)]
pub enum OverlayAction {
    MenuClicked { id: String },
    VoiceStopAndTranscribe,
    VoiceCancel,
    MiniAiRunAction { action_id: String },
    MiniAiStop,
    MiniAiPaste,
    MiniAiCopy,
    MiniAiOpenFullPanel,
    MiniAiClosed,
    ClipboardPaste { id: String },
    ClipboardTogglePin { id: String },
    ClipboardDelete { id: String },
    ClipboardClearUnpinned,
}

#[derive(Debug, Clone)]
pub struct ModernMenuItem {
    pub id: String,
    pub label: String,
    pub shortcut: String,
    pub checked: Option<bool>,
    pub danger: bool,
    pub separator: bool,
}

impl ModernMenuItem {
    pub fn item(id: &str, label: &str, shortcut: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: shortcut.into(),
            checked: None,
            danger: false,
            separator: false,
        }
    }

    pub fn checkable(id: &str, label: &str, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: String::new(),
            checked: Some(checked),
            danger: false,
            separator: false,
        }
    }

    pub fn danger(id: &str, label: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            shortcut: String::new(),
            checked: None,
            danger: true,
            separator: false,
        }
    }

    pub fn separator() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            shortcut: String::new(),
            checked: None,
            danger: false,
            separator: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModernMenuSnapshot {
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub anchor_rect: Option<(i32, i32, i32, i32)>,
    pub title: String,
    pub subtitle: String,
    pub items: Vec<ModernMenuItem>,
}

/// 计算弹出菜单窗口左上角物理像素坐标（已扣除阴影外边距），确保不与 `exclude`（如悬浮条自身）重叠。
pub fn place_menu_avoiding_rect(
    anchor_x: i32,
    anchor_y: i32,
    exclude: Option<(i32, i32, i32, i32)>,
    card_w: i32,
    card_h: i32,
    shadow_pad: i32,
    work: crate::d2d_layered::WorkRect,
    gap: i32,
) -> (i32, i32) {
    let margin = 8;
    let clamp_x = |x: i32| {
        let max_x = (work.right - margin - card_w).max(work.left + margin);
        x.clamp(work.left + margin, max_x)
    };
    let clamp_y = |y: i32| {
        let max_y = (work.bottom - margin - card_h).max(work.top + margin);
        y.clamp(work.top + margin, max_y)
    };

    let (cx, cy) = if let Some((ex_l, ex_t, ex_r, ex_b)) = exclude {
        let above_y = ex_t - gap - card_h;
        let below_y = ex_b + gap;
        if above_y >= work.top + margin {
            (clamp_x(ex_l), above_y)
        } else if below_y + card_h <= work.bottom - margin {
            (clamp_x(ex_l), below_y)
        } else {
            // 悬浮条在屏幕纵向中部且菜单较高，上下都放不下时，放到悬浮条左侧或右侧，彻底避免遮挡
            let side_y = clamp_y(ex_t);
            let right_x = ex_r + gap;
            let left_x = ex_l - gap - card_w;
            if right_x + card_w <= work.right - margin {
                (right_x, side_y)
            } else if left_x >= work.left + margin {
                (left_x, side_y)
            } else {
                let space_right = work.right - ex_r;
                let space_left = ex_l - work.left;
                let fallback_x = if space_right >= space_left {
                    clamp_x(right_x)
                } else {
                    clamp_x(left_x)
                };
                (fallback_x, side_y)
            }
        }
    } else {
        let cx = clamp_x(anchor_x);
        let mut cy = anchor_y - card_h - gap;
        if cy < work.top + margin {
            cy = anchor_y + gap;
        }
        if cy + card_h > work.bottom - margin {
            cy = clamp_y(cy);
        }
        (cx, cy)
    };

    (cx - shadow_pad, cy - shadow_pad)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceWavePhase {
    Hidden,
    Recording,
    Transcribing,
    Polishing,
    Done(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct MiniAiSnapshot {
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub input_preview: String,
    pub active_action_id: String,
    pub status_text: String,
    pub output_text: String,
    pub is_busy: bool,
    pub is_error: bool,
}

#[derive(Debug, Clone)]
pub struct ClipboardPopupSnapshot {
    pub anchor_x: i32,
    pub anchor_y: i32,
    pub items: Vec<ClipboardHistoryItem>,
}

/// 键盘上下键在菜单项中移动，自动跳过分割线。
pub fn step_menu_selection(
    items: &[ModernMenuItem],
    current: Option<usize>,
    down: bool,
) -> Option<usize> {
    let n = items.len();
    if n == 0 || items.iter().all(|it| it.separator) {
        return None;
    }
    let start = match current {
        Some(idx) => {
            if down {
                (idx + 1) % n
            } else {
                (idx + n - 1) % n
            }
        }
        None => {
            if down {
                0
            } else {
                n - 1
            }
        }
    };
    for step in 0..n {
        let idx = if down {
            (start + step) % n
        } else {
            (start + n - step) % n
        };
        if !items[idx].separator {
            return Some(idx);
        }
    }
    None
}

/// 剪贴板列表滚动偏移钳制。
pub fn clamp_scroll_offset(total: usize, visible: usize, offset: usize) -> usize {
    let max_off = total.saturating_sub(visible);
    offset.min(max_off)
}

/// 将屏幕内第 `slot`（0-based，对应按键 1..=9）映射为条目索引。
pub fn visible_slot_to_item_index(total: usize, scroll_offset: usize, slot: usize) -> Option<usize> {
    let idx = scroll_offset.saturating_add(slot);
    if idx < total {
        Some(idx)
    } else {
        None
    }
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use crate::clipboard_history::{format_relative_time, ClipboardEntryKind};
    use crate::d2d_layered::{
        place_popup_near_caret,
        win::{
            create_text_format, detect_fallback_caret, draw_card_with_shadow, draw_echo_logo,
            draw_layout, is_system_dark_mode, make_brush, measure_text, measure_text_ellipsis,
            measure_text_wrapped, monitor_dpi_and_work_area, D2dContext, LayeredSurface,
        },
    };
    use crate::platform;
    use crate::sync_clipboard::now_ms;
    use echoime_core::theme_tokens::{resolve_theme, ThemeTokens};
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::thread;
    use std::time::Instant;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
    use windows::Win32::Graphics::Direct2D::{D2D1_ELLIPSE, D2D1_ROUNDED_RECT};
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_WEIGHT_SEMI_BOLD,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
        LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetCursor, SetForegroundWindow,
        SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST,
        IDC_ARROW, IDC_HAND, MA_NOACTIVATE, MSG, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
        SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_DESTROY, WM_KEYDOWN,
        WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_SETCURSOR,
        WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP,
    };
    use windows_numerics::Vector2;

    const WM_MOUSELEAVE: u32 = 0x02A3;
    const WM_OV_MENU: u32 = WM_APP + 41;
    const WM_OV_VOICE: u32 = WM_APP + 42;
    const WM_OV_AI_SHOW: u32 = WM_APP + 43;
    const WM_OV_AI_UPDATE: u32 = WM_APP + 44;
    const WM_OV_AI_HIDE: u32 = WM_APP + 45;
    const WM_OV_CLIP_SHOW: u32 = WM_APP + 46;
    const WM_OV_CLIP_UPDATE: u32 = WM_APP + 47;
    const WM_OV_CLIP_HIDE: u32 = WM_APP + 48;
    const WM_OV_THEME: u32 = WM_APP + 49;
    const WM_OV_QUIT: u32 = WM_APP + 50;
    const WM_OV_MENU_HIDE: u32 = WM_APP + 51;

    const TIMER_VOICE_TICK: usize = 10;
    const SHADOW_PAD: f32 = 12.0;

    const MINI_AI_CHIPS: [(&str, &str); 6] = [
        ("builtin_polish", "纠错顺句"),
        ("builtin_translate_en", "翻译中英"),
        ("builtin_smart_reply", "AI 帮回"),
        ("builtin_summarize", "提炼要点"),
        ("builtin_formal", "更正式"),
        ("builtin_bullets", "整理成条"),
    ];

    static ACTION_TX: OnceLock<Mutex<Option<Sender<OverlayAction>>>> = OnceLock::new();
    static PENDING_MENU: OnceLock<Mutex<Option<ModernMenuSnapshot>>> = OnceLock::new();
    static PENDING_VOICE: OnceLock<Mutex<Option<VoiceWavePhase>>> = OnceLock::new();
    static PENDING_AI_SHOW: OnceLock<Mutex<Option<(u64, MiniAiSnapshot)>>> = OnceLock::new();
    static PENDING_AI_UPDATE: OnceLock<Mutex<Option<(u64, MiniAiSnapshot)>>> = OnceLock::new();
    static AI_SHOW_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static PENDING_CLIP_SHOW: OnceLock<Mutex<Option<ClipboardPopupSnapshot>>> = OnceLock::new();
    static PENDING_CLIP_ITEMS: OnceLock<Mutex<Option<Vec<ClipboardHistoryItem>>>> = OnceLock::new();
    static PENDING_THEME: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    static HOST_HWND_RAW: AtomicIsize = AtomicIsize::new(0);

    fn action_tx() -> &'static Mutex<Option<Sender<OverlayAction>>> {
        ACTION_TX.get_or_init(|| Mutex::new(None))
    }
    fn pending_menu() -> &'static Mutex<Option<ModernMenuSnapshot>> {
        PENDING_MENU.get_or_init(|| Mutex::new(None))
    }
    fn pending_voice() -> &'static Mutex<Option<VoiceWavePhase>> {
        PENDING_VOICE.get_or_init(|| Mutex::new(None))
    }
    fn pending_ai_show() -> &'static Mutex<Option<(u64, MiniAiSnapshot)>> {
        PENDING_AI_SHOW.get_or_init(|| Mutex::new(None))
    }
    fn pending_ai_update() -> &'static Mutex<Option<(u64, MiniAiSnapshot)>> {
        PENDING_AI_UPDATE.get_or_init(|| Mutex::new(None))
    }
    fn pending_clip_show() -> &'static Mutex<Option<ClipboardPopupSnapshot>> {
        PENDING_CLIP_SHOW.get_or_init(|| Mutex::new(None))
    }
    fn pending_clip_items() -> &'static Mutex<Option<Vec<ClipboardHistoryItem>>> {
        PENDING_CLIP_ITEMS.get_or_init(|| Mutex::new(None))
    }
    fn pending_theme() -> &'static Mutex<Option<String>> {
        PENDING_THEME.get_or_init(|| Mutex::new(None))
    }

    fn send_action(act: OverlayAction) {
        if let Ok(g) = action_tx().lock() {
            if let Some(ref tx) = *g {
                let _ = tx.send(act);
            }
        }
    }

    fn post_host(msg: u32) {
        let raw = HOST_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn pt_in(x: f32, y: f32, r: D2D_RECT_F) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum VoiceBtn {
        None,
        Done,
        Cancel,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum AiHit {
        None,
        Chip(String),
        Close,
        FullPanel,
        Stop,
        Paste,
        Copy,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum ClipHit {
        None,
        Row(usize),
        Pin(usize),
        Delete(usize),
        ClearUnpinned,
    }

    enum OvWinOp {
        ShowTopmost { hwnd: HWND, activate: bool },
        ShowTopmostNoActivate(HWND),
        Hide(HWND),
    }

    fn apply_ov_win_ops(ops: Vec<OvWinOp>) {
        for op in ops {
            unsafe {
                match op {
                    OvWinOp::ShowTopmost { hwnd, activate } => {
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE
                                | SWP_NOSIZE
                                | if activate {
                                    Default::default()
                                } else {
                                    SWP_NOACTIVATE
                                },
                        );
                        if activate {
                            let _ = ShowWindow(hwnd, SW_SHOW);
                            let _ = SetForegroundWindow(hwnd);
                        }
                    }
                    OvWinOp::ShowTopmostNoActivate(hwnd) => {
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    }
                    OvWinOp::Hide(hwnd) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
        }
    }

    struct OverlayState {
        d2d: D2dContext,
        theme_id: String,
        system_dark: bool,

        // 1. 自绘圆角菜单
        menu_hwnd: HWND,
        menu_surf: LayeredSurface,
        menu_snap: Option<ModernMenuSnapshot>,
        menu_scale: f32,
        menu_item_rects: Vec<(usize, D2D_RECT_F)>,
        menu_hover: Option<usize>,
        menu_tracking: bool,

        // 2. 语音波形浮窗
        voice_hwnd: HWND,
        voice_surf: LayeredSurface,
        voice_phase: VoiceWavePhase,
        voice_started_at: Instant,
        voice_phase_at: Instant,
        voice_bars: [f32; 12],
        voice_scale: f32,
        voice_done_rect: D2D_RECT_F,
        voice_cancel_rect: D2D_RECT_F,
        voice_hover: VoiceBtn,
        voice_tracking: bool,

        // 3. 迷你 AI 浮窗
        ai_hwnd: HWND,
        ai_surf: LayeredSurface,
        ai_snap: Option<MiniAiSnapshot>,
        ai_scale: f32,
        ai_hits: Vec<(AiHit, D2D_RECT_F)>,
        ai_hover: AiHit,
        ai_tracking: bool,

        // 4. Alt+C 剪贴板历史浮窗
        clip_hwnd: HWND,
        clip_surf: LayeredSurface,
        clip_snap: Option<ClipboardPopupSnapshot>,
        clip_scroll: usize,
        clip_selected: usize,
        clip_scale: f32,
        clip_hits: Vec<(ClipHit, D2D_RECT_F)>,
        clip_hover: ClipHit,
        clip_tracking: bool,

        // 延迟到释放 RefCell 借用后再执行的 Win32 窗口操作，防止 WM_ACTIVATE 等同步重入导致 RefCell panic
        pending_win_ops: Vec<OvWinOp>,
    }

    thread_local! {
        static OV_STATE: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
    }

    fn with_ov_state<R>(f: impl FnOnce(&mut OverlayState) -> R) -> Option<R> {
        let mut ops = Vec::new();
        let res = OV_STATE.with(|c| {
            if let Ok(mut b) = c.try_borrow_mut() {
                if let Some(ref mut st) = *b {
                    let r = f(st);
                    ops = std::mem::take(&mut st.pending_win_ops);
                    return Some(r);
                }
            }
            None
        });
        apply_ov_win_ops(ops);
        res
    }

    fn with_ov_state_ref<R>(f: impl FnOnce(&OverlayState) -> R) -> Option<R> {
        OV_STATE.with(|c| {
            if let Ok(b) = c.try_borrow() {
                if let Some(ref st) = *b {
                    return Some(f(st));
                }
            }
            None
        })
    }

    impl OverlayState {
        fn theme(&self) -> ThemeTokens {
            resolve_theme(&self.theme_id, self.system_dark)
        }

        fn redraw_visible_overlays(&mut self) {
            if self.menu_snap.is_some() {
                self.render_menu(false);
            }
            if !matches!(self.voice_phase, VoiceWavePhase::Hidden) {
                self.render_voice_wave();
            }
            if self.ai_snap.is_some() {
                self.render_mini_ai(false);
            }
            if self.clip_snap.is_some() {
                self.render_clip(false);
            }
        }

        // =================== 1. 现代自绘右键菜单 ===================
        fn show_menu(&mut self, snap: ModernMenuSnapshot) {
            self.menu_snap = Some(snap);
            self.menu_hover = None;
            self.render_menu(true);
        }

        fn hide_menu(&mut self) {
            self.menu_snap = None;
            self.menu_hover = None;
            self.pending_win_ops.push(OvWinOp::Hide(self.menu_hwnd));
        }

        fn render_menu(&mut self, activate: bool) {
            let Some(snap) = self.menu_snap.clone() else {
                return;
            };
            let theme = self.theme();
            let (dpi, work) = monitor_dpi_and_work_area(snap.anchor_x, snap.anchor_y);
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            self.menu_scale = scale;

            let card_w = 236.0f32;
            let header_h = if snap.title.is_empty() { 0.0 } else { 42.0 };
            let mut y = SHADOW_PAD + 6.0 + header_h;
            self.menu_item_rects.clear();
            for (idx, it) in snap.items.iter().enumerate() {
                if it.separator {
                    y += 9.0;
                } else {
                    let r = D2D_RECT_F {
                        left: SHADOW_PAD + 6.0,
                        top: y,
                        right: SHADOW_PAD + card_w - 6.0,
                        bottom: y + 32.0,
                    };
                    self.menu_item_rects.push((idx, r));
                    y += 32.0;
                }
            }
            let card_h = (y - SHADOW_PAD + 6.0).max(48.0);
            let dip_w = card_w + SHADOW_PAD * 2.0;
            let dip_h = card_h + SHADOW_PAD * 2.0;

            let card_w_px = (card_w * scale).ceil() as i32;
            let card_h_px = (card_h * scale).ceil() as i32;
            let pad_px = (SHADOW_PAD * scale).round() as i32;
            let gap_px = (8.0 * scale).round() as i32;
            let (win_x, win_y) = place_menu_avoiding_rect(
                snap.anchor_x,
                snap.anchor_y,
                snap.anchor_rect,
                card_w_px,
                card_h_px,
                pad_px,
                work,
                gap_px,
            );

            let Some(fmt_title) = create_text_format(&self.d2d.dwrite_factory, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD) else {
                return;
            };
            let Some(fmt_sub) = create_text_format(&self.d2d.dwrite_factory, 11.5, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };
            let Some(fmt_item) = create_text_format(&self.d2d.dwrite_factory, 13.5, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };
            let Some(fmt_key) = create_text_format(&self.d2d.dwrite_factory, 11.5, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };

            let title_m = if !snap.title.is_empty() {
                measure_text_ellipsis(&self.d2d.dwrite_factory, &fmt_title, &snap.title, card_w - 50.0)
            } else {
                None
            };
            let sub_m = if !snap.subtitle.is_empty() {
                measure_text_ellipsis(&self.d2d.dwrite_factory, &fmt_sub, &snap.subtitle, card_w - 50.0)
            } else {
                None
            };

            let hover = self.menu_hover;
            let item_rects = self.menu_item_rects.clone();
            let card_rect = D2D_RECT_F {
                left: SHADOW_PAD,
                top: SHADOW_PAD,
                right: SHADOW_PAD + card_w,
                bottom: SHADOW_PAD + card_h,
            };

            let d2d_factory = self.d2d.d2d_factory.clone();
            let ok = self.menu_surf.render_layered(
                &mut self.d2d,
                self.menu_hwnd,
                win_x,
                win_y,
                dip_w,
                dip_h,
                dpi,
                255,
                |rt, dw| {
                    draw_card_with_shadow(rt, card_rect, 12.0, &theme);

                    // 顶部品牌状态栏
                    if header_h > 0.0 {
                        let lcx = card_rect.left + 20.0;
                        let lcy = card_rect.top + 23.0;
                        draw_echo_logo(rt, &d2d_factory, lcx, lcy, 9.5);
                        if let Some((_, _, ref tl)) = title_m {
                            draw_layout(rt, card_rect.left + 36.0, card_rect.top + 8.0, tl, theme.text_primary_argb);
                        }
                        if let Some((_, _, ref sl)) = sub_m {
                            draw_layout(rt, card_rect.left + 36.0, card_rect.top + 25.0, sl, theme.text_secondary_argb);
                        }
                        if let Some(db) = make_brush(rt, theme.divider_argb()) {
                            let dy = card_rect.top + header_h + 2.0;
                            unsafe {
                                rt.DrawLine(
                                    Vector2 { X: card_rect.left + 10.0, Y: dy },
                                    Vector2 { X: card_rect.right - 10.0, Y: dy },
                                    &db,
                                    1.0,
                                    None,
                                );
                            }
                        }
                    }

                    // 分割线
                    let mut sep_y = SHADOW_PAD + 6.0 + header_h;
                    for it in &snap.items {
                        if it.separator {
                            if let Some(db) = make_brush(rt, theme.divider_argb()) {
                                let ly = sep_y + 4.5;
                                unsafe {
                                    rt.DrawLine(
                                        Vector2 { X: card_rect.left + 12.0, Y: ly },
                                        Vector2 { X: card_rect.right - 12.0, Y: ly },
                                        &db,
                                        1.0,
                                        None,
                                    );
                                }
                            }
                            sep_y += 9.0;
                        } else {
                            sep_y += 32.0;
                        }
                    }

                    // 菜单项
                    for (idx, r) in &item_rects {
                        let it = &snap.items[*idx];
                        let is_hov = hover == Some(*idx);
                        if is_hov {
                            let bg = if it.danger {
                                if theme.is_dark { 0x33EF4444 } else { 0x1AEF4444 }
                            } else {
                                theme.hover_argb
                            };
                            if let Some(b) = make_brush(rt, bg) {
                                let rr = D2D1_ROUNDED_RECT {
                                    rect: *r,
                                    radiusX: 8.0,
                                    radiusY: 8.0,
                                };
                                unsafe {
                                    rt.FillRoundedRectangle(&rr, &b);
                                }
                            }
                        }

                        // 左侧勾选状态点
                        if let Some(checked) = it.checked {
                            let dcx = r.left + 12.0;
                            let dcy = (r.top + r.bottom) * 0.5;
                            let dot_color = if checked {
                                theme.accent_argb
                            } else {
                                theme.disabled_argb()
                            };
                            if let Some(b) = make_brush(rt, dot_color) {
                                let ell = D2D1_ELLIPSE {
                                    point: Vector2 { X: dcx, Y: dcy },
                                    radiusX: if checked { 3.5 } else { 2.5 },
                                    radiusY: if checked { 3.5 } else { 2.5 },
                                };
                                unsafe {
                                    rt.FillEllipse(&ell, &b);
                                }
                            }
                        }

                        let text_color = if it.danger {
                            theme.recording_argb()
                        } else {
                            theme.text_primary_argb
                        };
                        let label_x = r.left + 24.0;
                        let max_lbl_w = (r.right - label_x - if it.shortcut.is_empty() { 10.0 } else { 52.0 }).max(40.0);
                        if let Some((_, th, tl)) = measure_text_ellipsis(dw, &fmt_item, &it.label, max_lbl_w) {
                            draw_layout(rt, label_x, r.top + (32.0 - th) * 0.5, &tl, text_color);
                        }
                        if !it.shortcut.is_empty() {
                            if let Some((kw, kh, kl)) = measure_text(dw, &fmt_key, &it.shortcut) {
                                draw_layout(
                                    rt,
                                    r.right - kw - 10.0,
                                    r.top + (32.0 - kh) * 0.5,
                                    &kl,
                                    theme.text_secondary_argb,
                                );
                            }
                        }
                    }
                },
            );

            if ok {
                self.pending_win_ops.push(OvWinOp::ShowTopmost {
                    hwnd: self.menu_hwnd,
                    activate,
                });
            }
        }

        // =================== 2. 语音实时波形浮窗 ===================
        fn set_voice_phase(&mut self, phase: VoiceWavePhase) {
            let was_recording = matches!(self.voice_phase, VoiceWavePhase::Recording);
            self.voice_phase = phase.clone();
            self.voice_phase_at = Instant::now();
            match phase {
                VoiceWavePhase::Hidden => {
                    unsafe {
                        let _ = KillTimer(Some(self.voice_hwnd), TIMER_VOICE_TICK);
                    }
                    self.pending_win_ops.push(OvWinOp::Hide(self.voice_hwnd));
                }
                VoiceWavePhase::Recording => {
                    if !was_recording {
                        self.voice_started_at = Instant::now();
                        self.voice_bars = [0.15; 12];
                    }
                    self.render_voice_wave();
                    unsafe {
                        let _ = SetTimer(Some(self.voice_hwnd), TIMER_VOICE_TICK, 50, None);
                    }
                }
                VoiceWavePhase::Transcribing
                | VoiceWavePhase::Polishing
                | VoiceWavePhase::Done(_)
                | VoiceWavePhase::Error(_) => {
                    self.render_voice_wave();
                    unsafe {
                        let _ = SetTimer(Some(self.voice_hwnd), TIMER_VOICE_TICK, 80, None);
                    }
                }
            }
        }

        fn tick_voice_wave(&mut self) {
            match &self.voice_phase {
                VoiceWavePhase::Hidden => {
                    unsafe {
                        let _ = KillTimer(Some(self.voice_hwnd), TIMER_VOICE_TICK);
                    }
                    self.pending_win_ops.push(OvWinOp::Hide(self.voice_hwnd));
                }
                VoiceWavePhase::Recording => {
                    let lv = platform::current_voice_level().max(0.08);
                    for i in 0..11 {
                        self.voice_bars[i] = self.voice_bars[i + 1];
                    }
                    self.voice_bars[11] = self.voice_bars[10] * 0.35 + lv * 0.65;
                    self.render_voice_wave();
                }
                VoiceWavePhase::Transcribing | VoiceWavePhase::Polishing => {
                    self.render_voice_wave();
                }
                VoiceWavePhase::Done(_) | VoiceWavePhase::Error(_) => {
                    if self.voice_phase_at.elapsed().as_millis() >= 1500 {
                        self.set_voice_phase(VoiceWavePhase::Hidden);
                    }
                }
            }
        }

        fn render_voice_wave(&mut self) {
            if matches!(self.voice_phase, VoiceWavePhase::Hidden) {
                return;
            }
            let theme = self.theme();
            let anchor = detect_fallback_caret();
            let (ax, ay) = anchor.map(|c| (c.left, c.bottom)).unwrap_or((960, 540));
            let (dpi, work) = monitor_dpi_and_work_area(ax, ay);
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            self.voice_scale = scale;

            let card_w = 276.0f32;
            let card_h = 48.0f32;
            let dip_w = card_w + SHADOW_PAD * 2.0;
            let dip_h = card_h + SHADOW_PAD * 2.0;

            let win_w_px = (dip_w * scale).ceil() as i32;
            let win_h_px = (dip_h * scale).ceil() as i32;
            let win_x = work.left + (work.right - work.left - win_w_px) / 2;
            let win_y = work.bottom - win_h_px - (44.0 * scale).round() as i32;

            self.voice_done_rect = D2D_RECT_F {
                left: SHADOW_PAD + card_w - 80.0,
                top: SHADOW_PAD + 10.0,
                right: SHADOW_PAD + card_w - 36.0,
                bottom: SHADOW_PAD + 38.0,
            };
            self.voice_cancel_rect = D2D_RECT_F {
                left: SHADOW_PAD + card_w - 32.0,
                top: SHADOW_PAD + 11.0,
                right: SHADOW_PAD + card_w - 8.0,
                bottom: SHADOW_PAD + 37.0,
            };

            let Some(fmt_sm) = create_text_format(&self.d2d.dwrite_factory, 12.5, DWRITE_FONT_WEIGHT_MEDIUM) else {
                return;
            };
            let Some(fmt_msg) = create_text_format(&self.d2d.dwrite_factory, 13.0, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };

            let phase = self.voice_phase.clone();
            let bars = self.voice_bars;
            let elapsed_sec = self.voice_started_at.elapsed().as_secs();
            let done_r = self.voice_done_rect;
            let cancel_r = self.voice_cancel_rect;
            let hover = self.voice_hover;
            let tick_idx = (self.voice_phase_at.elapsed().as_millis() / 220) % 3;
            let card_rect = D2D_RECT_F {
                left: SHADOW_PAD,
                top: SHADOW_PAD,
                right: SHADOW_PAD + card_w,
                bottom: SHADOW_PAD + card_h,
            };

            let ok = self.voice_surf.render_layered(
                &mut self.d2d,
                self.voice_hwnd,
                win_x,
                win_y,
                dip_w,
                dip_h,
                dpi,
                255,
                |rt, dw| {
                    draw_card_with_shadow(rt, card_rect, card_h * 0.5, &theme);
                    let cy = card_rect.top + card_h * 0.5;

                    match &phase {
                        VoiceWavePhase::Recording => {
                            // 脉冲红点
                            if let Some(rb) = make_brush(rt, theme.recording_argb()) {
                                let ell = D2D1_ELLIPSE {
                                    point: Vector2 { X: card_rect.left + 20.0, Y: cy },
                                    radiusX: 5.0,
                                    radiusY: 5.0,
                                };
                                unsafe {
                                    rt.FillEllipse(&ell, &rb);
                                }
                            }
                            // 12 根实时波形柱
                            if let Some(ab) = make_brush(rt, theme.accent_argb) {
                                let base_x = card_rect.left + 36.0;
                                for (i, &lv) in bars.iter().enumerate() {
                                    let bh = (3.5 + lv * 21.0).clamp(3.5, 24.0);
                                    let bx = base_x + i as f32 * 8.0;
                                    let rr = D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: bx,
                                            top: cy - bh * 0.5,
                                            right: bx + 4.0,
                                            bottom: cy + bh * 0.5,
                                        },
                                        radiusX: 2.0,
                                        radiusY: 2.0,
                                    };
                                    unsafe {
                                        rt.FillRoundedRectangle(&rr, &ab);
                                    }
                                }
                            }
                            // 计时 00:04
                            let timer_str = format!("{:02}:{:02}", elapsed_sec / 60, elapsed_sec % 60);
                            if let Some((_, th, tl)) = measure_text(dw, &fmt_sm, &timer_str) {
                                draw_layout(rt, card_rect.left + 138.0, cy - th * 0.5, &tl, theme.text_secondary_argb);
                            }
                            // [完成] 胶囊按钮
                            if let Some(b) = make_brush(rt, theme.accent_argb) {
                                let rr = D2D1_ROUNDED_RECT {
                                    rect: done_r,
                                    radiusX: 14.0,
                                    radiusY: 14.0,
                                };
                                unsafe {
                                    rt.FillRoundedRectangle(&rr, &b);
                                }
                            }
                            if let Some((tw, th, tl)) = measure_text(dw, &fmt_sm, "完成") {
                                draw_layout(
                                    rt,
                                    done_r.left + (done_r.right - done_r.left - tw) * 0.5,
                                    done_r.top + (done_r.bottom - done_r.top - th) * 0.5,
                                    &tl,
                                    theme.accent_text_argb,
                                );
                            }
                            // [×] 取消按钮
                            if hover == VoiceBtn::Cancel {
                                if let Some(b) = make_brush(rt, theme.hover_argb) {
                                    let rr = D2D1_ROUNDED_RECT {
                                        rect: cancel_r,
                                        radiusX: 12.0,
                                        radiusY: 12.0,
                                    };
                                    unsafe {
                                        rt.FillRoundedRectangle(&rr, &b);
                                    }
                                }
                            }
                            if let Some((tw, th, tl)) = measure_text(dw, &fmt_msg, "×") {
                                draw_layout(
                                    rt,
                                    cancel_r.left + (cancel_r.right - cancel_r.left - tw) * 0.5,
                                    cancel_r.top + (cancel_r.bottom - cancel_r.top - th) * 0.5 - 1.0,
                                    &tl,
                                    theme.text_secondary_argb,
                                );
                            }
                        }
                        VoiceWavePhase::Transcribing | VoiceWavePhase::Polishing => {
                            for i in 0..3u128 {
                                let c = if i == tick_idx {
                                    theme.accent_argb
                                } else {
                                    theme.disabled_argb()
                                };
                                if let Some(b) = make_brush(rt, c) {
                                    let ell = D2D1_ELLIPSE {
                                        point: Vector2 {
                                            X: card_rect.left + 26.0 + i as f32 * 10.0,
                                            Y: cy,
                                        },
                                        radiusX: 3.5,
                                        radiusY: 3.5,
                                    };
                                    unsafe {
                                        rt.FillEllipse(&ell, &b);
                                    }
                                }
                            }
                            let txt = if matches!(phase, VoiceWavePhase::Polishing) {
                                "正在 AI 润色…"
                            } else {
                                "正在识别语音…"
                            };
                            if let Some((_, th, tl)) = measure_text(dw, &fmt_msg, txt) {
                                draw_layout(rt, card_rect.left + 64.0, cy - th * 0.5, &tl, theme.text_primary_argb);
                            }
                        }
                        VoiceWavePhase::Done(msg) | VoiceWavePhase::Error(msg) => {
                            let is_err = matches!(phase, VoiceWavePhase::Error(_));
                            let dot_c = if is_err { theme.recording_argb() } else { 0xFF10B981 };
                            if let Some(b) = make_brush(rt, dot_c) {
                                let ell = D2D1_ELLIPSE {
                                    point: Vector2 { X: card_rect.left + 22.0, Y: cy },
                                    radiusX: 4.5,
                                    radiusY: 4.5,
                                };
                                unsafe {
                                    rt.FillEllipse(&ell, &b);
                                }
                            }
                            if let Some((_, th, tl)) = measure_text_ellipsis(dw, &fmt_msg, msg, card_w - 50.0) {
                                draw_layout(rt, card_rect.left + 36.0, cy - th * 0.5, &tl, theme.text_primary_argb);
                            }
                        }
                        VoiceWavePhase::Hidden => {}
                    }
                },
            );

            if ok {
                self.pending_win_ops
                    .push(OvWinOp::ShowTopmostNoActivate(self.voice_hwnd));
            }
        }

        // =================== 3. 光标旁迷你 AI 浮窗 ===================
        fn show_mini_ai(&mut self, snap: MiniAiSnapshot, activate: bool) {
            self.ai_snap = Some(snap);
            if activate {
                self.ai_hover = AiHit::None;
            }
            self.render_mini_ai(activate);
        }

        fn hide_mini_ai(&mut self, notify_closed: bool) {
            if self.ai_snap.take().is_some() {
                self.pending_win_ops.push(OvWinOp::Hide(self.ai_hwnd));
                if notify_closed {
                    send_action(OverlayAction::MiniAiClosed);
                }
            }
        }

        fn render_mini_ai(&mut self, activate: bool) {
            let Some(snap) = self.ai_snap.clone() else {
                return;
            };
            let theme = self.theme();
            let (dpi, work) = monitor_dpi_and_work_area(snap.anchor_x, snap.anchor_y);
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            self.ai_scale = scale;

            let card_w = 364.0f32;
            let has_body = !snap.status_text.is_empty() || !snap.output_text.is_empty();
            let Some(fmt_title) = create_text_format(&self.d2d.dwrite_factory, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD) else {
                return;
            };
            let Some(fmt_sm) = create_text_format(&self.d2d.dwrite_factory, 12.0, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };
            let Some(fmt_chip) = create_text_format(&self.d2d.dwrite_factory, 12.5, DWRITE_FONT_WEIGHT_MEDIUM) else {
                return;
            };
            let Some(fmt_body) = create_text_format(&self.d2d.dwrite_factory, 13.0, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };

            let out_measured = if !snap.output_text.is_empty() {
                measure_text_wrapped(&self.d2d.dwrite_factory, &fmt_body, &snap.output_text, card_w - 40.0, 140.0)
            } else {
                None
            };
            let body_box_h = if has_body {
                let text_h = out_measured.as_ref().map(|(_, h, _)| *h).unwrap_or(20.0);
                (text_h + 34.0).clamp(52.0, 174.0)
            } else {
                0.0
            };
            let footer_h = if snap.is_busy || !snap.output_text.is_empty() { 40.0 } else { 0.0 };
            let card_h = 54.0 + 72.0 + if has_body { body_box_h + 8.0 } else { 0.0 } + footer_h + 10.0;
            let dip_w = card_w + SHADOW_PAD * 2.0;
            let dip_h = card_h + SHADOW_PAD * 2.0;

            let (win_x, win_y) = place_popup_near_caret(
                snap.anchor_x,
                snap.anchor_y - 20,
                snap.anchor_y,
                (card_w * scale).ceil() as i32,
                (card_h * scale).ceil() as i32,
                (SHADOW_PAD * scale).round() as i32,
                work,
                (8.0 * scale).round() as i32,
            );

            self.ai_hits.clear();
            let close_r = D2D_RECT_F {
                left: SHADOW_PAD + card_w - 30.0,
                top: SHADOW_PAD + 10.0,
                right: SHADOW_PAD + card_w - 10.0,
                bottom: SHADOW_PAD + 30.0,
            };
            let full_r = D2D_RECT_F {
                left: SHADOW_PAD + card_w - 98.0,
                top: SHADOW_PAD + 10.0,
                right: SHADOW_PAD + card_w - 36.0,
                bottom: SHADOW_PAD + 30.0,
            };
            self.ai_hits.push((AiHit::Close, close_r));
            self.ai_hits.push((AiHit::FullPanel, full_r));

            let chip_w = (card_w - 24.0 - 12.0) / 3.0;
            let chip_h = 30.0;
            for (i, (id, _)) in MINI_AI_CHIPS.iter().enumerate() {
                let row = i / 3;
                let col = i % 3;
                let cx = SHADOW_PAD + 12.0 + col as f32 * (chip_w + 6.0);
                let cy = SHADOW_PAD + 54.0 + row as f32 * (chip_h + 6.0);
                self.ai_hits.push((
                    AiHit::Chip((*id).to_string()),
                    D2D_RECT_F {
                        left: cx,
                        top: cy,
                        right: cx + chip_w,
                        bottom: cy + chip_h,
                    },
                ));
            }

            let footer_top = SHADOW_PAD + card_h - footer_h - 4.0;
            if snap.is_busy {
                self.ai_hits.push((
                    AiHit::Stop,
                    D2D_RECT_F {
                        left: SHADOW_PAD + card_w - 92.0,
                        top: footer_top + 6.0,
                        right: SHADOW_PAD + card_w - 12.0,
                        bottom: footer_top + 34.0,
                    },
                ));
            } else if !snap.output_text.is_empty() {
                self.ai_hits.push((
                    AiHit::Paste,
                    D2D_RECT_F {
                        left: SHADOW_PAD + card_w - 106.0,
                        top: footer_top + 6.0,
                        right: SHADOW_PAD + card_w - 12.0,
                        bottom: footer_top + 34.0,
                    },
                ));
                self.ai_hits.push((
                    AiHit::Copy,
                    D2D_RECT_F {
                        left: SHADOW_PAD + card_w - 168.0,
                        top: footer_top + 6.0,
                        right: SHADOW_PAD + card_w - 114.0,
                        bottom: footer_top + 34.0,
                    },
                ));
            }

            let hover = self.ai_hover.clone();
            let hits = self.ai_hits.clone();
            let card_rect = D2D_RECT_F {
                left: SHADOW_PAD,
                top: SHADOW_PAD,
                right: SHADOW_PAD + card_w,
                bottom: SHADOW_PAD + card_h,
            };

            let ok = self.ai_surf.render_layered(
                &mut self.d2d,
                self.ai_hwnd,
                win_x,
                win_y,
                dip_w,
                dip_h,
                dpi,
                255,
                |rt, dw| {
                    draw_card_with_shadow(rt, card_rect, 12.0, &theme);

                    // 顶栏标题 + 选中文本预览
                    if let Some((_, _, tl)) = measure_text(dw, &fmt_title, "✦ AI 快捷助手") {
                        draw_layout(rt, card_rect.left + 14.0, card_rect.top + 10.0, &tl, theme.accent_argb);
                    }
                    let sub_txt = if snap.input_preview.is_empty() {
                        "未选中文本（可点完整面板手动输入）".to_string()
                    } else {
                        format!("选中：{}", snap.input_preview)
                    };
                    if let Some((_, _, sl)) = measure_text_ellipsis(dw, &fmt_sm, &sub_txt, card_w - 28.0) {
                        draw_layout(rt, card_rect.left + 14.0, card_rect.top + 31.0, &sl, theme.text_secondary_argb);
                    }

                    // 右上 [完整面板] & [×]
                    if hover == AiHit::FullPanel {
                        if let Some(b) = make_brush(rt, theme.hover_argb) {
                            let rr = D2D1_ROUNDED_RECT { rect: full_r, radiusX: 6.0, radiusY: 6.0 };
                            unsafe { rt.FillRoundedRectangle(&rr, &b); }
                        }
                    }
                    if let Some((tw, th, tl)) = measure_text(dw, &fmt_sm, "完整面板") {
                        draw_layout(
                            rt,
                            full_r.left + (full_r.right - full_r.left - tw) * 0.5,
                            full_r.top + (full_r.bottom - full_r.top - th) * 0.5,
                            &tl,
                            theme.text_secondary_argb,
                        );
                    }
                    if let Some((tw, th, tl)) = measure_text(dw, &fmt_title, "×") {
                        draw_layout(
                            rt,
                            close_r.left + (close_r.right - close_r.left - tw) * 0.5,
                            close_r.top + (close_r.bottom - close_r.top - th) * 0.5 - 1.0,
                            &tl,
                            theme.text_secondary_argb,
                        );
                    }

                    // 6 枚快捷动作胶囊
                    for (id, label) in MINI_AI_CHIPS {
                        let Some((_, r)) = hits.iter().find(|(h, _)| matches!(h, AiHit::Chip(x) if x == id)) else {
                            continue;
                        };
                        let active = snap.active_action_id == id;
                        let is_hov = matches!(&hover, AiHit::Chip(x) if x == id);
                        let bg = if active {
                            theme.accent_argb
                        } else if is_hov {
                            theme.hover_argb
                        } else {
                            theme.divider_argb()
                        };
                        if let Some(b) = make_brush(rt, bg) {
                            let rr = D2D1_ROUNDED_RECT { rect: *r, radiusX: 8.0, radiusY: 8.0 };
                            unsafe { rt.FillRoundedRectangle(&rr, &b); }
                        }
                        if let Some((tw, th, tl)) = measure_text(dw, &fmt_chip, label) {
                            let tc = if active { theme.accent_text_argb } else { theme.text_primary_argb };
                            draw_layout(
                                rt,
                                r.left + (r.right - r.left - tw) * 0.5,
                                r.top + (r.bottom - r.top - th) * 0.5,
                                &tl,
                                tc,
                            );
                        }
                    }

                    // 流式结果预览区
                    if has_body {
                        let box_r = D2D_RECT_F {
                            left: card_rect.left + 12.0,
                            top: card_rect.top + 132.0,
                            right: card_rect.right - 12.0,
                            bottom: card_rect.top + 132.0 + body_box_h,
                        };
                        if let Some(b) = make_brush(rt, theme.divider_argb()) {
                            let rr = D2D1_ROUNDED_RECT { rect: box_r, radiusX: 8.0, radiusY: 8.0 };
                            unsafe { rt.FillRoundedRectangle(&rr, &b); }
                        }
                        if !snap.status_text.is_empty() {
                            let sc = if snap.is_error {
                                theme.recording_argb()
                            } else {
                                theme.text_secondary_argb
                            };
                            if let Some((_, _, sl)) = measure_text_ellipsis(dw, &fmt_sm, &snap.status_text, card_w - 40.0) {
                                draw_layout(rt, box_r.left + 8.0, box_r.top + 6.0, &sl, sc);
                            }
                        }
                        if let Some((_, _, ref ol)) = out_measured {
                            draw_layout(rt, box_r.left + 8.0, box_r.top + 24.0, ol, theme.text_primary_argb);
                        }
                    }

                    // 底栏操作按钮
                    for (h, r) in &hits {
                        match h {
                            AiHit::Stop => {
                                if let Some(b) = make_brush(rt, theme.recording_argb()) {
                                    let rr = D2D1_ROUNDED_RECT { rect: *r, radiusX: 8.0, radiusY: 8.0 };
                                    unsafe { rt.FillRoundedRectangle(&rr, &b); }
                                }
                                if let Some((tw, th, tl)) = measure_text(dw, &fmt_chip, "停止生成") {
                                    draw_layout(
                                        rt,
                                        r.left + (r.right - r.left - tw) * 0.5,
                                        r.top + (r.bottom - r.top - th) * 0.5,
                                        &tl,
                                        0xFFFFFFFF,
                                    );
                                }
                            }
                            AiHit::Paste => {
                                if let Some(b) = make_brush(rt, theme.accent_argb) {
                                    let rr = D2D1_ROUNDED_RECT { rect: *r, radiusX: 8.0, radiusY: 8.0 };
                                    unsafe { rt.FillRoundedRectangle(&rr, &b); }
                                }
                                if let Some((tw, th, tl)) = measure_text(dw, &fmt_chip, "替换 / 上屏") {
                                    draw_layout(
                                        rt,
                                        r.left + (r.right - r.left - tw) * 0.5,
                                        r.top + (r.bottom - r.top - th) * 0.5,
                                        &tl,
                                        theme.accent_text_argb,
                                    );
                                }
                            }
                            AiHit::Copy => {
                                let bg = if hover == AiHit::Copy { theme.hover_argb } else { theme.divider_argb() };
                                if let Some(b) = make_brush(rt, bg) {
                                    let rr = D2D1_ROUNDED_RECT { rect: *r, radiusX: 8.0, radiusY: 8.0 };
                                    unsafe { rt.FillRoundedRectangle(&rr, &b); }
                                }
                                if let Some((tw, th, tl)) = measure_text(dw, &fmt_chip, "复制") {
                                    draw_layout(
                                        rt,
                                        r.left + (r.right - r.left - tw) * 0.5,
                                        r.top + (r.bottom - r.top - th) * 0.5,
                                        &tl,
                                        theme.text_primary_argb,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                },
            );

            if ok {
                self.pending_win_ops.push(OvWinOp::ShowTopmost {
                    hwnd: self.ai_hwnd,
                    activate,
                });
            }
        }

        // =================== 4. Alt+C 剪贴板历史浮窗 ===================
        fn show_clip(&mut self, snap: ClipboardPopupSnapshot) {
            self.clip_snap = Some(snap);
            self.clip_scroll = 0;
            self.clip_selected = 0;
            self.clip_hover = ClipHit::None;
            self.render_clip(true);
        }

        fn update_clip_items(&mut self, items: Vec<ClipboardHistoryItem>) {
            if let Some(ref mut snap) = self.clip_snap {
                snap.items = items;
                self.clip_scroll = clamp_scroll_offset(snap.items.len(), 8, self.clip_scroll);
                if snap.items.is_empty() {
                    self.clip_selected = 0;
                } else {
                    self.clip_selected = self.clip_selected.min(snap.items.len() - 1);
                }
                self.render_clip(false);
            }
        }

        fn hide_clip(&mut self) {
            self.clip_snap = None;
            self.clip_hover = ClipHit::None;
            self.pending_win_ops.push(OvWinOp::Hide(self.clip_hwnd));
        }

        fn render_clip(&mut self, activate: bool) {
            let Some(snap) = self.clip_snap.clone() else {
                return;
            };
            let theme = self.theme();
            let (dpi, work) = monitor_dpi_and_work_area(snap.anchor_x, snap.anchor_y);
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            self.clip_scale = scale;

            let card_w = 384.0f32;
            let visible_rows = snap.items.len().min(8);
            let list_h = if visible_rows == 0 {
                72.0
            } else {
                visible_rows as f32 * 44.0 + 8.0
            };
            let card_h = 40.0 + list_h + 6.0;
            let dip_w = card_w + SHADOW_PAD * 2.0;
            let dip_h = card_h + SHADOW_PAD * 2.0;

            let (win_x, win_y) = place_popup_near_caret(
                snap.anchor_x,
                snap.anchor_y - 20,
                snap.anchor_y,
                (card_w * scale).ceil() as i32,
                (card_h * scale).ceil() as i32,
                (SHADOW_PAD * scale).round() as i32,
                work,
                (8.0 * scale).round() as i32,
            );

            self.clip_hits.clear();
            let clear_r = D2D_RECT_F {
                left: SHADOW_PAD + card_w - 78.0,
                top: SHADOW_PAD + 8.0,
                right: SHADOW_PAD + card_w - 10.0,
                bottom: SHADOW_PAD + 32.0,
            };
            self.clip_hits.push((ClipHit::ClearUnpinned, clear_r));

            let start = clamp_scroll_offset(snap.items.len(), 8, self.clip_scroll);
            self.clip_scroll = start;
            for slot in 0..visible_rows {
                let idx = start + slot;
                let ry = SHADOW_PAD + 44.0 + slot as f32 * 44.0;
                let row_r = D2D_RECT_F {
                    left: SHADOW_PAD + 8.0,
                    top: ry,
                    right: SHADOW_PAD + card_w - 8.0,
                    bottom: ry + 40.0,
                };
                let del_r = D2D_RECT_F {
                    left: row_r.right - 26.0,
                    top: ry + 8.0,
                    right: row_r.right - 4.0,
                    bottom: ry + 32.0,
                };
                let pin_r = D2D_RECT_F {
                    left: row_r.right - 52.0,
                    top: ry + 8.0,
                    right: row_r.right - 28.0,
                    bottom: ry + 32.0,
                };
                self.clip_hits.push((ClipHit::Delete(idx), del_r));
                self.clip_hits.push((ClipHit::Pin(idx), pin_r));
                self.clip_hits.push((ClipHit::Row(idx), row_r));
            }

            let Some(fmt_title) = create_text_format(&self.d2d.dwrite_factory, 13.5, DWRITE_FONT_WEIGHT_SEMI_BOLD) else {
                return;
            };
            let Some(fmt_item) = create_text_format(&self.d2d.dwrite_factory, 13.0, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };
            let Some(fmt_sm) = create_text_format(&self.d2d.dwrite_factory, 11.5, DWRITE_FONT_WEIGHT_NORMAL) else {
                return;
            };
            let Some(fmt_idx) = create_text_format(&self.d2d.dwrite_factory, 11.5, DWRITE_FONT_WEIGHT_BOLD) else {
                return;
            };

            let now = now_ms();
            let selected = self.clip_selected;
            let hover = self.clip_hover.clone();
            let hits = self.clip_hits.clone();
            let card_rect = D2D_RECT_F {
                left: SHADOW_PAD,
                top: SHADOW_PAD,
                right: SHADOW_PAD + card_w,
                bottom: SHADOW_PAD + card_h,
            };

            let ok = self.clip_surf.render_layered(
                &mut self.d2d,
                self.clip_hwnd,
                win_x,
                win_y,
                dip_w,
                dip_h,
                dpi,
                255,
                |rt, dw| {
                    draw_card_with_shadow(rt, card_rect, 12.0, &theme);

                    // 顶栏
                    let title = format!("剪贴板历史（{}）", snap.items.len());
                    if let Some((_, th, tl)) = measure_text(dw, &fmt_title, &title) {
                        draw_layout(rt, card_rect.left + 14.0, card_rect.top + (38.0 - th) * 0.5, &tl, theme.text_primary_argb);
                    }
                    if let Some((_, th, hl)) = measure_text(dw, &fmt_sm, "1-8 速贴 · Esc 关闭") {
                        draw_layout(rt, card_rect.left + 150.0, card_rect.top + (38.0 - th) * 0.5, &hl, theme.text_secondary_argb);
                    }
                    if hover == ClipHit::ClearUnpinned {
                        if let Some(b) = make_brush(rt, theme.hover_argb) {
                            let rr = D2D1_ROUNDED_RECT { rect: clear_r, radiusX: 6.0, radiusY: 6.0 };
                            unsafe { rt.FillRoundedRectangle(&rr, &b); }
                        }
                    }
                    if let Some((tw, th, tl)) = measure_text(dw, &fmt_sm, "清空未置顶") {
                        draw_layout(
                            rt,
                            clear_r.left + (clear_r.right - clear_r.left - tw) * 0.5,
                            clear_r.top + (clear_r.bottom - clear_r.top - th) * 0.5,
                            &tl,
                            theme.text_secondary_argb,
                        );
                    }
                    if let Some(db) = make_brush(rt, theme.divider_argb()) {
                        unsafe {
                            rt.DrawLine(
                                Vector2 { X: card_rect.left + 10.0, Y: card_rect.top + 38.0 },
                                Vector2 { X: card_rect.right - 10.0, Y: card_rect.top + 38.0 },
                                &db,
                                1.0,
                                None,
                            );
                        }
                    }

                    if snap.items.is_empty() {
                        if let Some((tw, th, tl)) = measure_text(dw, &fmt_sm, "暂无剪贴板记录，复制文本或截图后自动收录") {
                            draw_layout(
                                rt,
                                card_rect.left + (card_w - tw) * 0.5,
                                card_rect.top + 40.0 + (list_h - th) * 0.5,
                                &tl,
                                theme.text_secondary_argb,
                            );
                        }
                        return;
                    }

                    for slot in 0..visible_rows {
                        let idx = start + slot;
                        let it = &snap.items[idx];
                        let Some((_, row_r)) = hits.iter().find(|(h, _)| *h == ClipHit::Row(idx)) else {
                            continue;
                        };
                        let is_row_hov = matches!(
                            hover,
                            ClipHit::Row(i) | ClipHit::Pin(i) | ClipHit::Delete(i) if i == idx
                        );
                        let is_sel = idx == selected;
                        if is_sel || is_row_hov {
                            if let Some(b) = make_brush(rt, theme.hover_argb) {
                                let rr = D2D1_ROUNDED_RECT { rect: *row_r, radiusX: 8.0, radiusY: 8.0 };
                                unsafe { rt.FillRoundedRectangle(&rr, &b); }
                            }
                        }

                        // 序号徽章 1..9
                        let num = format!("{}", slot + 1);
                        let badge_r = D2D_RECT_F {
                            left: row_r.left + 8.0,
                            top: row_r.top + 10.0,
                            right: row_r.left + 26.0,
                            bottom: row_r.top + 30.0,
                        };
                        let badge_bg = if it.pinned { theme.accent_argb } else { theme.divider_argb() };
                        if let Some(b) = make_brush(rt, badge_bg) {
                            let rr = D2D1_ROUNDED_RECT { rect: badge_r, radiusX: 5.0, radiusY: 5.0 };
                            unsafe { rt.FillRoundedRectangle(&rr, &b); }
                        }
                        if let Some((tw, th, tl)) = measure_text(dw, &fmt_idx, &num) {
                            let nc = if it.pinned { theme.accent_text_argb } else { theme.text_secondary_argb };
                            draw_layout(
                                rt,
                                badge_r.left + (18.0 - tw) * 0.5,
                                badge_r.top + (20.0 - th) * 0.5,
                                &tl,
                                nc,
                            );
                        }

                        // 摘要 + 相对时间
                        let tag = match it.kind {
                            ClipboardEntryKind::Text => String::new(),
                            ClipboardEntryKind::Image => "[图片] ".to_string(),
                            ClipboardEntryKind::File => "[文件] ".to_string(),
                        };
                        let line = format!("{tag}{}", it.preview);
                        if let Some((_, _, tl)) = measure_text_ellipsis(dw, &fmt_item, &line, card_w - 116.0) {
                            draw_layout(rt, row_r.left + 34.0, row_r.top + 4.0, &tl, theme.text_primary_argb);
                        }
                        let meta = if it.pinned {
                            format!("置顶 · {}", format_relative_time(it.timestamp_ms, now))
                        } else {
                            format_relative_time(it.timestamp_ms, now)
                        };
                        if let Some((_, _, ml)) = measure_text(dw, &fmt_sm, &meta) {
                            draw_layout(rt, row_r.left + 34.0, row_r.top + 22.0, &ml, theme.text_secondary_argb);
                        }

                        // 右侧 [顶] 与 [×]
                        if is_row_hov || it.pinned {
                            if let Some((_, pr)) = hits.iter().find(|(h, _)| *h == ClipHit::Pin(idx)) {
                                if let Some((tw, th, tl)) = measure_text(dw, &fmt_sm, "顶") {
                                    let pc = if it.pinned { theme.accent_argb } else { theme.text_secondary_argb };
                                    draw_layout(
                                        rt,
                                        pr.left + (pr.right - pr.left - tw) * 0.5,
                                        pr.top + (pr.bottom - pr.top - th) * 0.5,
                                        &tl,
                                        pc,
                                    );
                                }
                            }
                        }
                        if is_row_hov {
                            if let Some((_, dr)) = hits.iter().find(|(h, _)| *h == ClipHit::Delete(idx)) {
                                if let Some((tw, th, tl)) = measure_text(dw, &fmt_title, "×") {
                                    draw_layout(
                                        rt,
                                        dr.left + (dr.right - dr.left - tw) * 0.5,
                                        dr.top + (dr.bottom - dr.top - th) * 0.5 - 1.0,
                                        &tl,
                                        theme.recording_argb(),
                                    );
                                }
                            }
                        }
                    }
                },
            );

            if ok {
                self.pending_win_ops.push(OvWinOp::ShowTopmost {
                    hwnd: self.clip_hwnd,
                    activate,
                });
            }
        }
    }

    // =================== 窗口过程：菜单（兼宿主管道） ===================
    unsafe extern "system" fn menu_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            menu_wnd_proc_inner(hwnd, msg, wparam, lparam)
        }))
        .unwrap_or(LRESULT(0))
    }

    unsafe fn menu_wnd_proc_inner(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_SETTINGCHANGE => {
                with_ov_state(|st| {
                    let dark = is_system_dark_mode();
                    if dark != st.system_dark {
                        st.system_dark = dark;
                        st.redraw_visible_overlays();
                    }
                });
                LRESULT(0)
            }
            WM_OV_THEME => {
                if let Some(id) = pending_theme().lock().ok().and_then(|mut g| g.take()) {
                    with_ov_state(|st| {
                        st.theme_id = id;
                        st.redraw_visible_overlays();
                    });
                }
                LRESULT(0)
            }
            WM_OV_MENU => {
                if let Some(snap) = pending_menu().lock().ok().and_then(|mut g| g.take()) {
                    with_ov_state(|st| {
                        st.show_menu(snap);
                    });
                }
                LRESULT(0)
            }
            WM_OV_VOICE => {
                if let Some(phase) = pending_voice().lock().ok().and_then(|mut g| g.take()) {
                    with_ov_state(|st| {
                        st.set_voice_phase(phase);
                    });
                }
                LRESULT(0)
            }
            WM_OV_AI_SHOW => {
                if let Some((gen, snap)) = pending_ai_show().lock().ok().and_then(|mut g| g.take()) {
                    if gen == AI_SHOW_GEN.load(Ordering::Acquire) {
                        with_ov_state(|st| {
                            st.show_mini_ai(snap, true);
                        });
                    }
                }
                LRESULT(0)
            }
            WM_OV_AI_UPDATE => {
                if let Some((gen, mut snap)) =
                    pending_ai_update().lock().ok().and_then(|mut g| g.take())
                {
                    if gen == AI_SHOW_GEN.load(Ordering::Acquire) {
                        with_ov_state(|st| {
                            if let Some(ref existing) = st.ai_snap {
                                snap.anchor_x = existing.anchor_x;
                                snap.anchor_y = existing.anchor_y;
                                st.show_mini_ai(snap, false);
                            }
                        });
                    }
                }
                LRESULT(0)
            }
            WM_OV_AI_HIDE => {
                let notify = wparam.0 != 0;
                with_ov_state(|st| {
                    st.hide_mini_ai(notify);
                });
                LRESULT(0)
            }
            WM_OV_MENU_HIDE => {
                with_ov_state(|st| {
                    st.hide_menu();
                });
                LRESULT(0)
            }
            WM_OV_CLIP_SHOW => {
                if let Some(snap) = pending_clip_show().lock().ok().and_then(|mut g| g.take()) {
                    with_ov_state(|st| {
                        st.show_clip(snap);
                    });
                }
                LRESULT(0)
            }
            WM_OV_CLIP_UPDATE => {
                if let Some(items) = pending_clip_items().lock().ok().and_then(|mut g| g.take()) {
                    with_ov_state(|st| {
                        st.update_clip_items(items);
                    });
                }
                LRESULT(0)
            }
            WM_OV_CLIP_HIDE => {
                with_ov_state(|st| {
                    st.hide_clip();
                });
                LRESULT(0)
            }
            WM_OV_QUIT => {
                let hwnds = OV_STATE.with(|c| {
                    c.try_borrow_mut()
                        .ok()
                        .and_then(|mut b| b.take())
                        .map(|st| (st.clip_hwnd, st.ai_hwnd, st.voice_hwnd, st.menu_hwnd))
                });
                if let Some((clip, ai, voice, menu)) = hwnds {
                    let _ = DestroyWindow(clip);
                    let _ = DestroyWindow(ai);
                    let _ = DestroyWindow(voice);
                    let _ = DestroyWindow(menu);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    post_host(WM_OV_MENU_HIDE);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                with_ov_state(|st| {
                    if !st.menu_tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        st.menu_tracking = true;
                    }
                    let dx = px / st.menu_scale;
                    let dy = py / st.menu_scale;
                    let hit = st
                        .menu_item_rects
                        .iter()
                        .find(|(_, r)| pt_in(dx, dy, *r))
                        .map(|(i, _)| *i);
                    if hit != st.menu_hover {
                        st.menu_hover = hit;
                        st.render_menu(false);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_ov_state(|st| {
                    st.menu_tracking = false;
                    if st.menu_hover.is_some() {
                        st.menu_hover = None;
                        st.render_menu(false);
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = with_ov_state_ref(|s| s.menu_hover.is_some()).unwrap_or(false);
                if let Ok(cur) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(cur));
                }
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let clicked_id = with_ov_state(|st| {
                    let dx = px / st.menu_scale;
                    let dy = py / st.menu_scale;
                    let idx = st.menu_item_rects.iter().find(|(_, r)| pt_in(dx, dy, *r)).map(|(i, _)| *i)?;
                    let id = st.menu_snap.as_ref()?.items.get(idx)?.id.clone();
                    st.hide_menu();
                    Some(id)
                })
                .flatten();
                if let Some(id) = clicked_id {
                    send_action(OverlayAction::MenuClicked { id });
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    with_ov_state(|st| {
                        st.hide_menu();
                    });
                } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
                    with_ov_state(|st| {
                        if let Some(ref snap) = st.menu_snap {
                            st.menu_hover = step_menu_selection(&snap.items, st.menu_hover, vk == VK_DOWN.0);
                            st.render_menu(false);
                        }
                    });
                } else if vk == VK_RETURN.0 {
                    let id = with_ov_state(|st| {
                        let idx = st.menu_hover?;
                        let id = st.menu_snap.as_ref()?.items.get(idx)?.id.clone();
                        st.hide_menu();
                        Some(id)
                    })
                    .flatten();
                    if let Some(id) = id {
                        send_action(OverlayAction::MenuClicked { id });
                    }
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    // =================== 窗口过程：语音波形 ===================
    unsafe extern "system" fn voice_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            voice_wnd_proc_inner(hwnd, msg, wparam, lparam)
        }))
        .unwrap_or(LRESULT(0))
    }

    unsafe fn voice_wnd_proc_inner(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER if wparam.0 == TIMER_VOICE_TICK => {
                with_ov_state(|st| {
                    st.tick_voice_wave();
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                with_ov_state(|st| {
                    if !st.voice_tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        st.voice_tracking = true;
                    }
                    let dx = px / st.voice_scale;
                    let dy = py / st.voice_scale;
                    let hit = if matches!(st.voice_phase, VoiceWavePhase::Recording) {
                        if pt_in(dx, dy, st.voice_done_rect) {
                            VoiceBtn::Done
                        } else if pt_in(dx, dy, st.voice_cancel_rect) {
                            VoiceBtn::Cancel
                        } else {
                            VoiceBtn::None
                        }
                    } else {
                        VoiceBtn::None
                    };
                    if hit != st.voice_hover {
                        st.voice_hover = hit;
                        st.render_voice_wave();
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_ov_state(|st| {
                    st.voice_tracking = false;
                    if st.voice_hover != VoiceBtn::None {
                        st.voice_hover = VoiceBtn::None;
                        st.render_voice_wave();
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = with_ov_state_ref(|s| s.voice_hover != VoiceBtn::None).unwrap_or(false);
                if let Ok(cur) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(cur));
                }
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let act = with_ov_state_ref(|st| {
                    if !matches!(st.voice_phase, VoiceWavePhase::Recording) {
                        return None;
                    }
                    let dx = px / st.voice_scale;
                    let dy = py / st.voice_scale;
                    if pt_in(dx, dy, st.voice_done_rect) {
                        Some(OverlayAction::VoiceStopAndTranscribe)
                    } else if pt_in(dx, dy, st.voice_cancel_rect) {
                        Some(OverlayAction::VoiceCancel)
                    } else {
                        None
                    }
                })
                .flatten();
                if let Some(a) = act {
                    send_action(a);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    // =================== 窗口过程：迷你 AI 浮窗 ===================
    unsafe extern "system" fn ai_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ai_wnd_proc_inner(hwnd, msg, wparam, lparam)
        }))
        .unwrap_or(LRESULT(0))
    }

    unsafe fn ai_wnd_proc_inner(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    let raw = HOST_HWND_RAW.load(Ordering::SeqCst);
                    if raw != 0 {
                        let _ = PostMessageW(
                            Some(HWND(raw as *mut _)),
                            WM_OV_AI_HIDE,
                            WPARAM(1),
                            LPARAM(0),
                        );
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => {
                with_ov_state(|st| {
                    st.hide_mini_ai(true);
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                with_ov_state(|st| {
                    if !st.ai_tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        st.ai_tracking = true;
                    }
                    let dx = px / st.ai_scale;
                    let dy = py / st.ai_scale;
                    let hit = st
                        .ai_hits
                        .iter()
                        .find(|(_, r)| pt_in(dx, dy, *r))
                        .map(|(h, _)| h.clone())
                        .unwrap_or(AiHit::None);
                    if hit != st.ai_hover {
                        st.ai_hover = hit;
                        st.render_mini_ai(false);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_ov_state(|st| {
                    st.ai_tracking = false;
                    if st.ai_hover != AiHit::None {
                        st.ai_hover = AiHit::None;
                        st.render_mini_ai(false);
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = with_ov_state_ref(|s| s.ai_hover != AiHit::None).unwrap_or(false);
                if let Ok(cur) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(cur));
                }
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let hit = with_ov_state_ref(|st| {
                    let dx = px / st.ai_scale;
                    let dy = py / st.ai_scale;
                    st.ai_hits.iter().find(|(_, r)| pt_in(dx, dy, *r)).map(|(h, _)| h.clone())
                })
                .flatten();
                if let Some(h) = hit {
                    match h {
                        AiHit::Close => {
                            with_ov_state(|st| {
                                st.hide_mini_ai(true);
                            });
                        }
                        AiHit::FullPanel => {
                            with_ov_state(|st| {
                                st.hide_mini_ai(false);
                            });
                            send_action(OverlayAction::MiniAiOpenFullPanel);
                        }
                        AiHit::Chip(action_id) => {
                            send_action(OverlayAction::MiniAiRunAction { action_id });
                        }
                        AiHit::Stop => send_action(OverlayAction::MiniAiStop),
                        AiHit::Paste => {
                            with_ov_state(|st| {
                                st.hide_mini_ai(false);
                            });
                            send_action(OverlayAction::MiniAiPaste);
                        }
                        AiHit::Copy => {
                            with_ov_state(|st| {
                                st.hide_mini_ai(false);
                            });
                            send_action(OverlayAction::MiniAiCopy);
                        }
                        AiHit::None => {}
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    // =================== 窗口过程：剪贴板历史浮窗 ===================
    unsafe extern "system" fn clip_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            clip_wnd_proc_inner(hwnd, msg, wparam, lparam)
        }))
        .unwrap_or(LRESULT(0))
    }

    unsafe fn clip_wnd_proc_inner(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                    post_host(WM_OV_CLIP_HIDE);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                with_ov_state(|st| {
                    if !st.clip_tracking {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        st.clip_tracking = true;
                    }
                    let dx = px / st.clip_scale;
                    let dy = py / st.clip_scale;
                    let hit = st
                        .clip_hits
                        .iter()
                        .find(|(_, r)| pt_in(dx, dy, *r))
                        .map(|(h, _)| h.clone())
                        .unwrap_or(ClipHit::None);
                    if hit != st.clip_hover {
                        st.clip_hover = hit;
                        st.render_clip(false);
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with_ov_state(|st| {
                    st.clip_tracking = false;
                    if st.clip_hover != ClipHit::None {
                        st.clip_hover = ClipHit::None;
                        st.render_clip(false);
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = with_ov_state_ref(|s| s.clip_hover != ClipHit::None).unwrap_or(false);
                if let Ok(cur) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(cur));
                }
                LRESULT(1)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                with_ov_state(|st| {
                    if let Some(ref snap) = st.clip_snap {
                        let next = if delta > 0 {
                            st.clip_scroll.saturating_sub(1)
                        } else {
                            clamp_scroll_offset(snap.items.len(), 8, st.clip_scroll + 1)
                        };
                        if next != st.clip_scroll {
                            st.clip_scroll = next;
                            st.render_clip(false);
                        }
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as f32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let act = with_ov_state(|st| {
                    let dx = px / st.clip_scale;
                    let dy = py / st.clip_scale;
                    let hit = st.clip_hits.iter().find(|(_, r)| pt_in(dx, dy, *r)).map(|(h, _)| h.clone())?;
                    match hit {
                        ClipHit::ClearUnpinned => Some(OverlayAction::ClipboardClearUnpinned),
                        ClipHit::Pin(idx) => {
                            let id = st.clip_snap.as_ref()?.items.get(idx)?.id.clone();
                            Some(OverlayAction::ClipboardTogglePin { id })
                        }
                        ClipHit::Delete(idx) => {
                            let id = st.clip_snap.as_ref()?.items.get(idx)?.id.clone();
                            Some(OverlayAction::ClipboardDelete { id })
                        }
                        ClipHit::Row(idx) => {
                            let id = st.clip_snap.as_ref()?.items.get(idx)?.id.clone();
                            st.hide_clip();
                            Some(OverlayAction::ClipboardPaste { id })
                        }
                        ClipHit::None => None,
                    }
                })
                .flatten();
                if let Some(a) = act {
                    send_action(a);
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    with_ov_state(|st| {
                        st.hide_clip();
                    });
                } else if vk == VK_UP.0 || vk == VK_DOWN.0 {
                    with_ov_state(|st| {
                        if let Some(ref snap) = st.clip_snap {
                            if !snap.items.is_empty() {
                                if vk == VK_UP.0 {
                                    st.clip_selected = st.clip_selected.saturating_sub(1);
                                    if st.clip_selected < st.clip_scroll {
                                        st.clip_scroll = st.clip_selected;
                                    }
                                } else {
                                    st.clip_selected = (st.clip_selected + 1).min(snap.items.len() - 1);
                                    if st.clip_selected >= st.clip_scroll + 8 {
                                        st.clip_scroll = st.clip_selected - 7;
                                    }
                                }
                                st.render_clip(false);
                            }
                        }
                    });
                } else if vk == VK_RETURN.0 {
                    let act = with_ov_state(|st| {
                        let id = st.clip_snap.as_ref()?.items.get(st.clip_selected)?.id.clone();
                        st.hide_clip();
                        Some(OverlayAction::ClipboardPaste { id })
                    })
                    .flatten();
                    if let Some(a) = act {
                        send_action(a);
                    }
                } else if (0x31..=0x38).contains(&vk) {
                    let slot = (vk - 0x31) as usize;
                    let act = with_ov_state(|st| {
                        let total = st.clip_snap.as_ref()?.items.len();
                        let idx = visible_slot_to_item_index(total, st.clip_scroll, slot)?;
                        let id = st.clip_snap.as_ref()?.items.get(idx)?.id.clone();
                        st.hide_clip();
                        Some(OverlayAction::ClipboardPaste { id })
                    })
                    .flatten();
                    if let Some(a) = act {
                        send_action(a);
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn start_overlay_popups_thread(theme_id: String, tx: Sender<OverlayAction>) {
        if let Ok(mut g) = action_tx().lock() {
            *g = Some(tx);
        }
        let _ = pending_menu();
        let _ = pending_voice();
        let _ = pending_ai_show();
        let _ = pending_ai_update();
        let _ = pending_clip_show();
        let _ = pending_clip_items();
        let _ = pending_theme();

        thread::spawn(move || unsafe {
            let Ok(d2d) = D2dContext::new() else {
                return;
            };
            let Ok(hinst) = GetModuleHandleW(None) else {
                return;
            };
            let register = |cls, proc_fn| {
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(proc_fn),
                    hInstance: hinst.into(),
                    lpszClassName: cls,
                    ..Default::default()
                };
                RegisterClassW(&wc);
            };
            let menu_cls = w!("EchoImeModernMenuWindow");
            let voice_cls = w!("EchoImeVoiceWaveWindow");
            let ai_cls = w!("EchoImeMiniAiWindow");
            let clip_cls = w!("EchoImeClipboardPopupWindow");
            register(menu_cls, menu_wnd_proc);
            register(voice_cls, voice_wnd_proc);
            register(ai_cls, ai_wnd_proc);
            register(clip_cls, clip_wnd_proc);

            let Ok(menu_hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                menu_cls,
                w!("EchoIME Menu"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                return;
            };
            let Ok(voice_hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                voice_cls,
                w!("EchoIME Voice"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                let _ = DestroyWindow(menu_hwnd);
                return;
            };
            let Ok(ai_hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                ai_cls,
                w!("EchoIME Mini AI"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                let _ = DestroyWindow(voice_hwnd);
                let _ = DestroyWindow(menu_hwnd);
                return;
            };
            let Ok(clip_hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                clip_cls,
                w!("EchoIME Clipboard"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinst.into()),
                None,
            ) else {
                let _ = DestroyWindow(ai_hwnd);
                let _ = DestroyWindow(voice_hwnd);
                let _ = DestroyWindow(menu_hwnd);
                return;
            };

            let now = Instant::now();
            let st = OverlayState {
                d2d,
                theme_id,
                system_dark: is_system_dark_mode(),
                menu_hwnd,
                menu_surf: LayeredSurface::new(),
                menu_snap: None,
                menu_scale: 1.0,
                menu_item_rects: Vec::new(),
                menu_hover: None,
                menu_tracking: false,
                voice_hwnd,
                voice_surf: LayeredSurface::new(),
                voice_phase: VoiceWavePhase::Hidden,
                voice_started_at: now,
                voice_phase_at: now,
                voice_bars: [0.15; 12],
                voice_scale: 1.0,
                voice_done_rect: D2D_RECT_F::default(),
                voice_cancel_rect: D2D_RECT_F::default(),
                voice_hover: VoiceBtn::None,
                voice_tracking: false,
                ai_hwnd,
                ai_surf: LayeredSurface::new(),
                ai_snap: None,
                ai_scale: 1.0,
                ai_hits: Vec::new(),
                ai_hover: AiHit::None,
                ai_tracking: false,
                clip_hwnd,
                clip_surf: LayeredSurface::new(),
                clip_snap: None,
                clip_scroll: 0,
                clip_selected: 0,
                clip_scale: 1.0,
                clip_hits: Vec::new(),
                clip_hover: ClipHit::None,
                clip_tracking: false,
                pending_win_ops: Vec::new(),
            };

            HOST_HWND_RAW.store(menu_hwnd.0 as isize, Ordering::SeqCst);
            OV_STATE.with(|c| {
                *c.borrow_mut() = Some(st);
            });

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            HOST_HWND_RAW.store(0, Ordering::SeqCst);
        });
    }

    pub fn update_theme_id(theme_id: String) {
        if let Ok(mut g) = pending_theme().lock() {
            *g = Some(theme_id);
        }
        post_host(WM_OV_THEME);
    }

    pub fn show_modern_menu(snap: ModernMenuSnapshot) {
        if let Ok(mut g) = pending_menu().lock() {
            *g = Some(snap);
        }
        post_host(WM_OV_MENU);
    }

    pub fn update_voice_overlay(phase: VoiceWavePhase) {
        if let Ok(mut g) = pending_voice().lock() {
            *g = Some(phase);
        }
        post_host(WM_OV_VOICE);
    }

    pub fn show_mini_ai(snap: MiniAiSnapshot) {
        let gen = AI_SHOW_GEN.fetch_add(1, Ordering::AcqRel) + 1;
        if let Ok(mut g) = pending_ai_update().lock() {
            *g = None;
        }
        if let Ok(mut g) = pending_ai_show().lock() {
            *g = Some((gen, snap));
        }
        post_host(WM_OV_AI_SHOW);
    }

    pub fn update_mini_ai(snap: MiniAiSnapshot) {
        let gen = AI_SHOW_GEN.load(Ordering::Acquire);
        if let Ok(mut g) = pending_ai_update().lock() {
            *g = Some((gen, snap));
        }
        post_host(WM_OV_AI_UPDATE);
    }

    pub fn hide_mini_ai() {
        AI_SHOW_GEN.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut g) = pending_ai_show().lock() {
            *g = None;
        }
        if let Ok(mut g) = pending_ai_update().lock() {
            *g = None;
        }
        post_host(WM_OV_AI_HIDE);
    }

    pub fn show_clipboard_popup(snap: ClipboardPopupSnapshot) {
        if let Ok(mut g) = pending_clip_show().lock() {
            *g = Some(snap);
        }
        post_host(WM_OV_CLIP_SHOW);
    }

    pub fn update_clipboard_popup(items: Vec<ClipboardHistoryItem>) {
        if let Ok(mut g) = pending_clip_items().lock() {
            *g = Some(items);
        }
        post_host(WM_OV_CLIP_UPDATE);
    }

    pub fn hide_clipboard_popup() {
        post_host(WM_OV_CLIP_HIDE);
    }

    pub fn shutdown_overlay_popups() {
        post_host(WM_OV_QUIT);
    }

    pub fn current_anchor_point() -> (i32, i32) {
        detect_fallback_caret()
            .map(|c| (c.left, c.bottom))
            .unwrap_or((480, 320))
    }
}

#[cfg(windows)]
pub use win_impl::{
    current_anchor_point, hide_clipboard_popup, hide_mini_ai, show_clipboard_popup, show_mini_ai,
    show_modern_menu, shutdown_overlay_popups, start_overlay_popups_thread, update_clipboard_popup,
    update_mini_ai, update_theme_id, update_voice_overlay,
};

#[cfg(not(windows))]
pub fn start_overlay_popups_thread(_theme_id: String, _tx: Sender<OverlayAction>) {}
#[cfg(not(windows))]
pub fn update_theme_id(_theme_id: String) {}
#[cfg(not(windows))]
pub fn show_modern_menu(_snap: ModernMenuSnapshot) {}
#[cfg(not(windows))]
pub fn update_voice_overlay(_phase: VoiceWavePhase) {}
#[cfg(not(windows))]
pub fn show_mini_ai(_snap: MiniAiSnapshot) {}
#[cfg(not(windows))]
pub fn update_mini_ai(_snap: MiniAiSnapshot) {}
#[cfg(not(windows))]
pub fn hide_mini_ai() {}
#[cfg(not(windows))]
pub fn show_clipboard_popup(_snap: ClipboardPopupSnapshot) {}
#[cfg(not(windows))]
pub fn update_clipboard_popup(_items: Vec<ClipboardHistoryItem>) {}
#[cfg(not(windows))]
pub fn hide_clipboard_popup() {}
#[cfg(not(windows))]
pub fn shutdown_overlay_popups() {}
#[cfg(not(windows))]
pub fn current_anchor_point() -> (i32, i32) {
    (480, 320)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_navigation_skips_separators_and_wraps() {
        let items = vec![
            ModernMenuItem::item("a", "A", ""),
            ModernMenuItem::separator(),
            ModernMenuItem::item("b", "B", ""),
            ModernMenuItem::danger("c", "C"),
        ];
        assert_eq!(step_menu_selection(&items, None, true), Some(0));
        assert_eq!(step_menu_selection(&items, Some(0), true), Some(2));
        assert_eq!(step_menu_selection(&items, Some(2), true), Some(3));
        assert_eq!(step_menu_selection(&items, Some(3), true), Some(0));
        assert_eq!(step_menu_selection(&items, Some(2), false), Some(0));
        assert_eq!(step_menu_selection(&items, Some(0), false), Some(3));
    }

    #[test]
    fn clipboard_scroll_and_slot_mapping_stay_in_bounds() {
        assert_eq!(clamp_scroll_offset(3, 8, 5), 0);
        assert_eq!(clamp_scroll_offset(15, 8, 10), 7);
        assert_eq!(visible_slot_to_item_index(15, 4, 0), Some(4));
        assert_eq!(visible_slot_to_item_index(15, 4, 8), Some(12));
        assert_eq!(visible_slot_to_item_index(5, 0, 5), None);
    }

    #[test]
    fn menu_placement_never_overlaps_floating_bar() {
        let work = crate::d2d_layered::WorkRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let card_w = 236;
        let card_h = 520;
        let pad = 12;
        let gap = 8;

        let cases = [
            // 右下角（默认位置）
            (1720, 980, 1884, 1016),
            // 左上角
            (20, 20, 184, 56),
            // 右上角
            (1720, 20, 1884, 56),
            // 屏幕纵向正中偏右（上下都放不下 520px 菜单，应自动避让到左侧）
            (1720, 500, 1884, 536),
            // 屏幕纵向正中偏左（上下都放不下 520px 菜单，应自动避让到右侧）
            (20, 500, 184, 536),
        ];

        for bar in cases {
            let (wx, wy) = place_menu_avoiding_rect(
                bar.0,
                bar.1,
                Some(bar),
                card_w,
                card_h,
                pad,
                work,
                gap,
            );
            let ml = wx + pad;
            let mt = wy + pad;
            let mr = ml + card_w;
            let mb = mt + card_h;
            let overlaps = ml < bar.2 && mr > bar.0 && mt < bar.3 && mb > bar.1;
            assert!(
                !overlaps,
                "menu ({ml},{mt},{mr},{mb}) overlapped bar {bar:?}"
            );
            assert!(ml >= work.left + 8 && mr <= work.right - 8);
            assert!(mt >= work.top + 8 && mb <= work.bottom - 8);
        }
    }
}
