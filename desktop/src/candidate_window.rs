/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 桌面端独立输入法 2 期：微信输入法风格 Direct2D 分层浮窗总控
 * 1. EchoImeCandidateWindow   —— 自动浅/深色圆角柔阴影候选窗（横/竖排、高亮胶囊、翻页箭头、悬停与滚轮）
 * 2. EchoImeModePillWindow    —— 光标旁「中/英/简/繁」瞬时状态胶囊（鼠标穿透、平滑淡出）
 * 3. EchoImeFloatingBarWindow —— 可拖拽可隐藏迷你悬浮状态栏（钴蓝徽章 | 中/英 | 简/繁 | 语音 | AI | 设置）
 */
use echoime_core::rime_engine::UiRenderEvent;
use std::sync::mpsc::Sender;

#[derive(Debug, Clone)]
pub enum ImeUiCommand {
    SelectCandidate {
        session_id: u64,
        page_no: Option<usize>,
        index: usize,
        label: String,
    },
    DeleteCandidate {
        session_id: u64,
        page_no: Option<usize>,
        index: usize,
    },
    ChangePage {
        session_id: u64,
        backward: bool,
    },
    ToggleAsciiMode,
    ToggleCapsLock,
    ToggleSimplification,
    ToggleHorizontal,
    HideFloatingBar,
    ToggleVoiceInput,
    OpenAiAssistant,
    OpenSettings,
    SaveFloatingBarPos {
        x: i32,
        y: i32,
    },
    ShowFloatingBarMenu {
        x: i32,
        y: i32,
        anchor_rect: Option<(i32, i32, i32, i32)>,
    },
}

#[derive(Debug, Clone)]
pub struct ImeUiPreferences {
    pub theme_id: String,
    pub horizontal: bool,
    pub font_size: u32,
    pub show_floating_bar: bool,
    pub show_mode_pill: bool,
    pub floating_bar_x: i32,
    pub floating_bar_y: i32,
    pub voice_recording: bool,
}

impl Default for ImeUiPreferences {
    fn default() -> Self {
        Self {
            theme_id: "auto".to_string(),
            horizontal: true,
            font_size: 16,
            show_floating_bar: true,
            show_mode_pill: true,
            floating_bar_x: -1,
            floating_bar_y: -1,
            voice_recording: false,
        }
    }
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use crate::d2d_layered::{
        place_popup_near_caret, utf8_byte_offset_to_utf16,
        win::{
            create_text_format, detect_fallback_caret, draw_card_with_shadow, draw_echo_logo,
            draw_layout, is_system_dark_mode, make_brush, measure_text, monitor_dpi_and_work_area,
            D2dContext, LayeredSurface,
        },
    };
    use echoime_core::ipc_protocol::{CaretRect, ImeStatus};
    use echoime_core::theme_tokens::{resolve_theme, ThemeTokens};
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::thread;
    use std::time::Instant;
    use windows::core::w;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
    use windows::Win32::Graphics::Direct2D::{
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ROUNDED_RECT,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
        GetMessageW, IsWindowVisible, KillTimer, LoadCursorW, PostMessageW, PostQuitMessage,
        RegisterClassW, SetCursor, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
        CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, IDC_HAND, MA_NOACTIVATE, MSG,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_APP, WM_DESTROY,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
        WM_SETCURSOR, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows_numerics::Vector2;

    const WM_MOUSELEAVE: u32 = 0x02A3;
    const WM_CAPTURECHANGED: u32 = 0x0215;
    const WM_CANCELMODE: u32 = 0x001F;

    const WM_ECHO_RENDER: u32 = WM_APP + 21;
    const WM_ECHO_PREFS: u32 = WM_APP + 22;
    const WM_ECHO_VOICE: u32 = WM_APP + 23;
    const WM_ECHO_QUIT: u32 = WM_APP + 24;

    const TIMER_PILL_FADE: usize = 1;
    const TIMER_BAR_TOOLTIP: usize = 2;
    const TIMER_BAR_AUTOHIDE: usize = 3;
    const TIMER_CAPS_POLL: usize = 4;
    const PILL_HOLD_MS: u128 = 650;
    const PILL_FADE_MS: u128 = 220;
    const BAR_TOOLTIP_DELAY_MS: u32 = 320;
    const BAR_AUTOHIDE_DEBOUNCE_MS: u32 = 250;
    const CAPS_POLL_MS: u32 = 200;
    const CAPS_TSF_DEBOUNCE_MS: u128 = 400;
    const VK_CAPITAL_CODE: i32 = 0x14;

    fn is_os_caps_lock_on() -> bool {
        unsafe { (GetKeyState(VK_CAPITAL_CODE) & 1) != 0 }
    }

    const SHADOW_PAD: f32 = 12.0;
    const PILL_SHADOW_PAD: f32 = 10.0;
    const FLOAT_BAR_W: f32 = 164.0;
    const FLOAT_BAR_H: f32 = 36.0;

    static LATEST_EVENT: OnceLock<Mutex<Option<UiRenderEvent>>> = OnceLock::new();
    static LATEST_PREFS: OnceLock<Mutex<Option<ImeUiPreferences>>> = OnceLock::new();
    static LATEST_VOICE: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
    static CMD_SENDER: OnceLock<Mutex<Option<Sender<ImeUiCommand>>>> = OnceLock::new();
    static CAND_HWND_RAW: AtomicIsize = AtomicIsize::new(0);

    fn latest_event() -> &'static Mutex<Option<UiRenderEvent>> {
        LATEST_EVENT.get_or_init(|| Mutex::new(None))
    }
    fn latest_prefs() -> &'static Mutex<Option<ImeUiPreferences>> {
        LATEST_PREFS.get_or_init(|| Mutex::new(None))
    }
    fn latest_voice() -> &'static Mutex<Option<bool>> {
        LATEST_VOICE.get_or_init(|| Mutex::new(None))
    }
    fn cmd_sender() -> &'static Mutex<Option<Sender<ImeUiCommand>>> {
        CMD_SENDER.get_or_init(|| Mutex::new(None))
    }

    fn send_cmd(cmd: ImeUiCommand) {
        if let Ok(guard) = cmd_sender().lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.send(cmd);
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum CandHit {
        None,
        Candidate(usize),
        PrevPage,
        NextPage,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum BarHit {
        None,
        Logo,
        Ascii,
        Simp,
        Voice,
        Ai,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum PillAccent {
        Accent,
        Secondary,
        CapsLock,
    }

    struct CandHitRegion {
        page_no: usize,
        index: usize,
        label: String,
        rect: D2D_RECT_F,
    }

    struct UiThreadState {
        d2d: D2dContext,
        cand_hwnd: HWND,
        pill_hwnd: HWND,
        bar_hwnd: HWND,
        tip_hwnd: HWND,
        cand_surface: LayeredSurface,
        pill_surface: LayeredSurface,
        bar_surface: LayeredSurface,
        tip_surface: LayeredSurface,

        prefs: ImeUiPreferences,
        system_dark: bool,
        ime_active: bool,
        pending_hide_bar: bool,
        last_event: Option<UiRenderEvent>,
        last_status: ImeStatus,

        // 候选窗交互缓存
        cand_scale: f32,
        cand_hits: Vec<CandHitRegion>,
        prev_rect: Option<D2D_RECT_F>,
        next_rect: Option<D2D_RECT_F>,
        cand_hover: CandHit,
        cand_tracking: bool,

        // 光标旁中/英/大写状态胶囊
        pill_text: String,
        pill_accent: PillAccent,
        pill_card_w: f32,
        pill_shown_at: Option<Instant>,
        pill_pos: (i32, i32),
        pill_dpi: f32,
        caps_event_at: Option<Instant>,

        // 悬浮状态栏交互缓存
        bar_x: i32,
        bar_y: i32,
        bar_dpi: f32,
        bar_scale: f32,
        bar_hover: BarHit,
        bar_tracking: bool,
        bar_dragging: bool,
        bar_drag_moved: bool,
        bar_drag_start_cursor: POINT,
        bar_drag_start_win: (i32, i32),
        bar_down_hit: BarHit,
        bar_tooltip_hit: BarHit,
    }

    thread_local! {
        static UI_STATE: RefCell<Option<UiThreadState>> = const { RefCell::new(None) };
    }

    fn point_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
        x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
    }

    fn resolved_theme(prefs: &ImeUiPreferences, system_dark: bool) -> ThemeTokens {
        resolve_theme(&prefs.theme_id, system_dark)
    }

    impl UiThreadState {
        fn current_theme(&self) -> ThemeTokens {
            resolved_theme(&self.prefs, self.system_dark)
        }

        fn bar_button_rects() -> [(BarHit, D2D_RECT_F); 5] {
            let cy = SHADOW_PAD + FLOAT_BAR_H * 0.5;
            let btn_h = 26.0;
            let top = cy - btn_h * 0.5;
            let bottom = cy + btn_h * 0.5;
            let mut x = SHADOW_PAD + 6.0;
            let logo = D2D_RECT_F {
                left: x,
                top,
                right: x + 26.0,
                bottom,
            };
            x += 32.0;
            let ascii = D2D_RECT_F {
                left: x,
                top,
                right: x + 28.0,
                bottom,
            };
            x += 30.0;
            let simp = D2D_RECT_F {
                left: x,
                top,
                right: x + 28.0,
                bottom,
            };
            x += 30.0;
            let voice = D2D_RECT_F {
                left: x,
                top,
                right: x + 28.0,
                bottom,
            };
            x += 30.0;
            let ai = D2D_RECT_F {
                left: x,
                top,
                right: x + 28.0,
                bottom,
            };
            [
                (BarHit::Logo, logo),
                (BarHit::Ascii, ascii),
                (BarHit::Simp, simp),
                (BarHit::Voice, voice),
                (BarHit::Ai, ai),
            ]
        }

        fn bar_card_screen_rect(&self) -> (i32, i32, i32, i32) {
            let left = self.bar_x + (SHADOW_PAD * self.bar_scale).round() as i32;
            let top = self.bar_y + (SHADOW_PAD * self.bar_scale).round() as i32;
            let right = self.bar_x + ((SHADOW_PAD + FLOAT_BAR_W) * self.bar_scale).round() as i32;
            let bottom = self.bar_y + ((SHADOW_PAD + FLOAT_BAR_H) * self.bar_scale).round() as i32;
            (left, top, right, bottom)
        }

        fn ensure_bar_initial_pos(&mut self) {
            let unset = self.prefs.floating_bar_x == -1 && self.prefs.floating_bar_y == -1;
            let (dpi, work) = monitor_dpi_and_work_area(
                if unset { 0 } else { self.prefs.floating_bar_x },
                if unset { 0 } else { self.prefs.floating_bar_y },
            );
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            let win_w = ((FLOAT_BAR_W + SHADOW_PAD * 2.0) * scale).ceil() as i32;
            let win_h = ((FLOAT_BAR_H + SHADOW_PAD * 2.0) * scale).ceil() as i32;
            let pad_px = (SHADOW_PAD * scale).round() as i32;
            if unset {
                self.bar_x = work.right - win_w + pad_px - 20;
                self.bar_y = work.bottom - win_h + pad_px - 16;
            } else {
                self.bar_x = self
                    .prefs
                    .floating_bar_x
                    .clamp(work.left - pad_px + 4, work.right - win_w + pad_px - 4);
                self.bar_y = self
                    .prefs
                    .floating_bar_y
                    .clamp(work.top - pad_px + 4, work.bottom - win_h + pad_px - 4);
            }
            self.bar_dpi = dpi;
            self.bar_scale = scale;
        }

        fn render_candidate(&mut self) {
            let Some(ev) = self.last_event.clone() else {
                unsafe {
                    let _ = ShowWindow(self.cand_hwnd, SW_HIDE);
                }
                return;
            };
            if !ev.visible || (ev.context.preedit.is_empty() && ev.context.candidates.is_empty()) {
                self.cand_hits.clear();
                self.prev_rect = None;
                self.next_rect = None;
                self.cand_hover = CandHit::None;
                unsafe {
                    let _ = ShowWindow(self.cand_hwnd, SW_HIDE);
                }
                return;
            }

            // 候选窗出现时隐藏瞬时中/英胶囊，避免重叠
            if self.pill_shown_at.is_some() {
                self.hide_mode_pill();
            }

            let theme = self.current_theme();
            let font_sz = self.prefs.font_size.clamp(13, 24) as f32;
            let horizontal = self.prefs.horizontal;
            let caret = if ev.caret.left == 0 && ev.caret.top == 0 && ev.caret.bottom == 0 {
                detect_fallback_caret().unwrap_or(CaretRect {
                    left: 360,
                    top: 280,
                    right: 362,
                    bottom: 302,
                })
            } else {
                ev.caret
            };
            let (dpi, work) = monitor_dpi_and_work_area(caret.left, caret.bottom);
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            self.cand_scale = scale;

            let Some(fmt_pre) =
                create_text_format(&self.d2d.dwrite_factory, (font_sz - 1.0).max(12.0), DWRITE_FONT_WEIGHT_NORMAL)
            else {
                return;
            };
            let Some(fmt_cand) =
                create_text_format(&self.d2d.dwrite_factory, font_sz, DWRITE_FONT_WEIGHT_NORMAL)
            else {
                return;
            };
            let Some(fmt_label) =
                create_text_format(&self.d2d.dwrite_factory, (font_sz - 2.0).max(11.0), DWRITE_FONT_WEIGHT_MEDIUM)
            else {
                return;
            };
            let Some(fmt_comment) =
                create_text_format(&self.d2d.dwrite_factory, (font_sz - 3.0).max(11.0), DWRITE_FONT_WEIGHT_NORMAL)
            else {
                return;
            };
            let Some(fmt_arrow) =
                create_text_format(&self.d2d.dwrite_factory, font_sz + 1.0, DWRITE_FONT_WEIGHT_MEDIUM)
            else {
                return;
            };

            let has_preedit = !ev.context.preedit.is_empty();
            let has_cands = !ev.context.candidates.is_empty();
            let is_expanded_multi =
                horizontal && has_cands && !ev.context.expanded_rows.is_empty();
            let show_pager =
                has_cands && (ev.context.page_no > 0 || !ev.context.is_last_page || is_expanded_multi);

            let pre_measured = if has_preedit {
                measure_text(&self.d2d.dwrite_factory, &fmt_pre, &ev.context.preedit)
            } else {
                None
            };
            let pre_row_h = if let Some((_, h, _)) = &pre_measured {
                (*h + 12.0).max(28.0)
            } else if is_expanded_multi {
                28.0
            } else {
                0.0
            };
            let pre_w = pre_measured.as_ref().map(|(w, _, _)| *w + 26.0).unwrap_or(0.0);

            // 固定序号子列宽度（所有行共用该左缩进，保证文字垂直严格左对齐）
            let digit_sample_w = measure_text(&self.d2d.dwrite_factory, &fmt_label, "8")
                .map(|(w, _, _)| w)
                .unwrap_or(9.0);
            let num_col_w = (digit_sample_w + 6.0).max(16.0);
            let cell_pad_x = 8.0f32;

            struct MeasuredCand {
                label: String,
                label_h: f32,
                label_layout: Option<windows::Win32::Graphics::DirectWrite::IDWriteTextLayout>,
                text_w: f32,
                text_h: f32,
                text_layout: windows::Win32::Graphics::DirectWrite::IDWriteTextLayout,
                comment: Option<(f32, f32, windows::Win32::Graphics::DirectWrite::IDWriteTextLayout)>,
                pill_w: f32,
                pill_h: f32,
                col: usize,
                col_start: usize,
                col_span: usize,
                hit_idx: usize,
            }

            struct MeasuredRow {
                page_no: usize,
                is_active: bool,
                items: Vec<MeasuredCand>,
                row_h: f32,
                row_top: f32,
            }

            let mut measured_cands: Vec<MeasuredCand> = Vec::new();
            let mut measured_rows: Vec<MeasuredRow> = Vec::new();
            let grid_cols = ev.context.page_size.clamp(3, 9);
            // 展开态单选固定单元宽度（不随候选文字长度或翻页抖动）；展开前保持自动宽度
            let unit_col_w = echoime_core::wowtype_engine::expanded_grid_unit_width(
                font_sz,
                num_col_w,
                cell_pad_x,
            );
            let page_ind_measured = if is_expanded_multi {
                let total_p = ev.context.total_pages.max(ev.context.page_no + 1);
                let ind_str = format!("{}/{}", ev.context.page_no + 1, total_p);
                measure_text(&self.d2d.dwrite_factory, &fmt_comment, &ind_str)
            } else {
                None
            };

            if is_expanded_multi {
                for row in &ev.context.expanded_rows {
                    let is_active = row.page_no == ev.context.page_no;
                    let mut items: Vec<MeasuredCand> = Vec::with_capacity(row.candidates.len());
                    let mut fallback_col = 0usize;
                    for (col, cand) in row.candidates.iter().enumerate() {
                        let Some((tw, th, tl)) =
                            measure_text(&self.d2d.dwrite_factory, &fmt_cand, &cand.text)
                        else {
                            continue;
                        };
                        let comment = if !cand.comment.is_empty() {
                            measure_text(&self.d2d.dwrite_factory, &fmt_comment, &cand.comment)
                        } else {
                            None
                        };
                        let cw = comment.as_ref().map(|(w, _, _)| *w + 4.0).unwrap_or(0.0);
                        let raw_start = if cand.col_span > 0 {
                            cand.col_start
                        } else {
                            let s = fallback_col;
                            fallback_col += 1;
                            s
                        };
                        if raw_start >= grid_cols {
                            continue;
                        }
                        let c_start = raw_start;
                        let c_span = cand.col_span.max(1).min(grid_cols - c_start);

                        let (lbl, lh, ll) = if is_active {
                            let lstr = row
                                .select_labels
                                .get(col)
                                .filter(|s| !s.is_empty())
                                .cloned()
                                .unwrap_or_else(|| format!("{}", col + 1));
                            if let Some((_, h, lay)) =
                                measure_text(&self.d2d.dwrite_factory, &fmt_label, &lstr)
                            {
                                (lstr, h, Some(lay))
                            } else {
                                (String::new(), 0.0, None)
                            }
                        } else {
                            (String::new(), 0.0, None)
                        };
                        let req_cell_w = cell_pad_x + num_col_w + tw + cw + cell_pad_x + 4.0;
                        let pill_h = (th.max(lh) + 8.0).max(28.0);
                        items.push(MeasuredCand {
                            label: lbl,
                            label_h: lh,
                            label_layout: ll,
                            text_w: tw,
                            text_h: th,
                            text_layout: tl,
                            comment,
                            pill_w: req_cell_w,
                            pill_h,
                            col,
                            col_start: c_start,
                            col_span: c_span,
                            hit_idx: 0,
                        });
                    }
                    let max_h = items.iter().map(|c| c.pill_h).fold(28.0f32, f32::max);
                    measured_rows.push(MeasuredRow {
                        page_no: row.page_no,
                        is_active,
                        items,
                        row_h: max_h + 8.0,
                        row_top: 0.0,
                    });
                }
            } else {
                measured_cands.reserve(ev.context.candidates.len());
                for (idx, cand) in ev.context.candidates.iter().enumerate() {
                    let lbl = ev
                        .context
                        .select_labels
                        .get(idx)
                        .filter(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| format!("{}", idx + 1));
                    let Some((_, lh, ll)) =
                        measure_text(&self.d2d.dwrite_factory, &fmt_label, &lbl)
                    else {
                        continue;
                    };
                    let Some((tw, th, tl)) =
                        measure_text(&self.d2d.dwrite_factory, &fmt_cand, &cand.text)
                    else {
                        continue;
                    };
                    let comment = if !cand.comment.is_empty() {
                        measure_text(&self.d2d.dwrite_factory, &fmt_comment, &cand.comment)
                    } else {
                        None
                    };
                    let cw = comment.as_ref().map(|(w, _, _)| *w + 4.0).unwrap_or(0.0);
                    let pill_w = (cell_pad_x + num_col_w + tw + cw + cell_pad_x).max(40.0);
                    let pill_h = (th.max(lh) + 10.0).max(30.0);
                    measured_cands.push(MeasuredCand {
                        label: lbl,
                        label_h: lh,
                        label_layout: Some(ll),
                        text_w: tw,
                        text_h: th,
                        text_layout: tl,
                        comment,
                        pill_w,
                        pill_h,
                        col: idx,
                        col_start: cand.col_start,
                        col_span: cand.col_span.max(1),
                        hit_idx: idx,
                    });
                }
            }

            let show_scrollbar =
                is_expanded_multi && ev.context.total_pages > measured_rows.len().max(1);
            // 展开态恒定预留右侧滚动条槽位，避免页数在 5 行上下切换时框宽跳动
            let scrollbar_gutter = if is_expanded_multi { 10.0 } else { 0.0 };
            let grid_side_pad = 6.0f32;
            let pager_w = if show_pager { 52.0 } else { 0.0 };
            let header_min_w = if is_expanded_multi {
                let ind_w = page_ind_measured.as_ref().map(|(w, _, _)| *w + 10.0).unwrap_or(0.0);
                pre_w + ind_w + pager_w + 12.0
            } else {
                pre_w
            };
            let max_card_w = (((work.right - work.left) as f32 / scale) - SHADOW_PAD * 2.0 - 16.0)
                .clamp(240.0, 920.0);
            let (cand_area_w, cand_area_h) = if !has_cands {
                (0.0, 0.0)
            } else if is_expanded_multi {
                let grid_w = echoime_core::wowtype_engine::expanded_grid_card_width(
                    grid_cols,
                    unit_col_w,
                    grid_side_pad,
                    scrollbar_gutter,
                    max_card_w,
                );
                let rows_h: f32 = measured_rows.iter().map(|r| r.row_h).sum::<f32>();
                (grid_w, rows_h + 8.0)
            } else if horizontal {
                let items_w: f32 = measured_cands.iter().map(|c| c.pill_w).sum::<f32>()
                    + (measured_cands.len().saturating_sub(1) as f32) * 4.0;
                let max_h = measured_cands
                    .iter()
                    .map(|c| c.pill_h)
                    .fold(30.0f32, f32::max);
                (16.0 + items_w + pager_w, max_h + 12.0)
            } else {
                let max_w = measured_cands
                    .iter()
                    .map(|c| c.pill_w)
                    .fold(140.0f32, f32::max);
                let total_h: f32 = measured_cands.iter().map(|c| c.pill_h).sum::<f32>()
                    + (measured_cands.len().saturating_sub(1) as f32) * 4.0;
                let footer_h = if show_pager { 28.0 } else { 0.0 };
                (max_w + 16.0, total_h + 12.0 + footer_h)
            };

            // 展开态框宽严格固定为网格满列宽（不受预编辑长度撑宽）；展开前按内容自动适配宽度
            let card_w = if is_expanded_multi {
                cand_area_w
            } else {
                header_min_w.max(cand_area_w).clamp(112.0, max_card_w)
            };
            let card_h = (pre_row_h + cand_area_h).max(36.0);
            let dip_w = card_w + SHADOW_PAD * 2.0;
            let dip_h = card_h + SHADOW_PAD * 2.0;

            let card_w_px = (card_w * scale).ceil() as i32;
            let card_h_px = (card_h * scale).ceil() as i32;
            let shadow_px = (SHADOW_PAD * scale).round() as i32;
            let gap_px = (6.0 * scale).round() as i32;
            let (win_x, win_y) = place_popup_near_caret(
                caret.left,
                caret.top,
                caret.bottom,
                card_w_px,
                card_h_px,
                shadow_px,
                work,
                gap_px,
            );

            // 预计算命中区域
            self.cand_hits.clear();
            self.prev_rect = None;
            self.next_rect = None;
            let cand_top = SHADOW_PAD + pre_row_h + if is_expanded_multi { 4.0 } else { 6.0 };
            if has_cands {
                if is_expanded_multi {
                    if show_pager {
                        let pr_right = SHADOW_PAD + card_w - 8.0;
                        let py = SHADOW_PAD + (pre_row_h - 24.0).max(0.0) * 0.5;
                        self.next_rect = Some(D2D_RECT_F {
                            left: pr_right - 22.0,
                            top: py,
                            right: pr_right,
                            bottom: py + 24.0,
                        });
                        self.prev_rect = Some(D2D_RECT_F {
                            left: pr_right - 46.0,
                            top: py,
                            right: pr_right - 24.0,
                            bottom: py + 24.0,
                        });
                    }
                    let grid_left = SHADOW_PAD + grid_side_pad;
                    let col_w = ((card_w - grid_side_pad * 2.0 - scrollbar_gutter)
                        / (grid_cols as f32))
                        .max(16.0);
                    let mut y = cand_top;
                    for row in &mut measured_rows {
                        row.row_top = y;
                        for item in &mut row.items {
                            let cell_left = grid_left + (item.col_start as f32) * col_w;
                            let cell_right =
                                grid_left + ((item.col_start + item.col_span) as f32) * col_w;
                            let r = D2D_RECT_F {
                                left: cell_left + 2.0,
                                top: y + 3.0,
                                right: (cell_right - 2.0).max(cell_left + 16.0),
                                bottom: y + row.row_h - 3.0,
                            };
                            let hit_idx = self.cand_hits.len();
                            item.hit_idx = hit_idx;
                            self.cand_hits.push(CandHitRegion {
                                page_no: row.page_no,
                                index: item.col,
                                label: item.label.clone(),
                                rect: r,
                            });
                        }
                        y += row.row_h;
                    }
                } else if horizontal {
                    let mut x = SHADOW_PAD + 8.0;
                    for (idx, item) in measured_cands.iter_mut().enumerate() {
                        let r = D2D_RECT_F {
                            left: x,
                            top: cand_top,
                            right: x + item.pill_w,
                            bottom: cand_top + item.pill_h,
                        };
                        let hit_idx = self.cand_hits.len();
                        item.hit_idx = hit_idx;
                        self.cand_hits.push(CandHitRegion {
                            page_no: ev.context.page_no,
                            index: item.col,
                            label: item.label.clone(),
                            rect: r,
                        });
                        x += item.pill_w + 4.0;
                    }
                    if show_pager {
                        let pr_right = SHADOW_PAD + card_w - 6.0;
                        let py = cand_top + (cand_area_h - 12.0 - 26.0).max(0.0) * 0.5;
                        self.next_rect = Some(D2D_RECT_F {
                            left: pr_right - 22.0,
                            top: py,
                            right: pr_right,
                            bottom: py + 26.0,
                        });
                        self.prev_rect = Some(D2D_RECT_F {
                            left: pr_right - 46.0,
                            top: py,
                            right: pr_right - 24.0,
                            bottom: py + 26.0,
                        });
                    }
                } else {
                    let mut y = cand_top;
                    for (idx, item) in measured_cands.iter_mut().enumerate() {
                        let r = D2D_RECT_F {
                            left: SHADOW_PAD + 8.0,
                            top: y,
                            right: SHADOW_PAD + card_w - 8.0,
                            bottom: y + item.pill_h,
                        };
                        let hit_idx = self.cand_hits.len();
                        item.hit_idx = hit_idx;
                        self.cand_hits.push(CandHitRegion {
                            page_no: ev.context.page_no,
                            index: item.col,
                            label: item.label.clone(),
                            rect: r,
                        });
                        y += item.pill_h + 4.0;
                    }
                    if show_pager {
                        let pr_right = SHADOW_PAD + card_w - 8.0;
                        let py = y + 2.0;
                        self.next_rect = Some(D2D_RECT_F {
                            left: pr_right - 22.0,
                            top: py,
                            right: pr_right,
                            bottom: py + 24.0,
                        });
                        self.prev_rect = Some(D2D_RECT_F {
                            left: pr_right - 46.0,
                            top: py,
                            right: pr_right - 24.0,
                            bottom: py + 24.0,
                        });
                    }
                }
            }

            let hover = self.cand_hover;
            let hi_idx = ev.context.highlighted_index;
            let has_prev = ev.context.page_no > 0 || is_expanded_multi;
            let has_next = !ev.context.is_last_page;
            let prev_rect = self.prev_rect;
            let next_rect = self.next_rect;
            let hit_rects: Vec<D2D_RECT_F> = self.cand_hits.iter().map(|h| h.rect).collect();
            let caret_utf16 = utf8_byte_offset_to_utf16(&ev.context.preedit, ev.context.caret_pos);

            let prev_glyph = measure_text(&self.d2d.dwrite_factory, &fmt_arrow, "‹");
            let next_glyph = measure_text(&self.d2d.dwrite_factory, &fmt_arrow, "›");

            let card_rect = D2D_RECT_F {
                left: SHADOW_PAD,
                top: SHADOW_PAD,
                right: SHADOW_PAD + card_w,
                bottom: SHADOW_PAD + card_h,
            };

            let ok = self.cand_surface.render_layered(
                &mut self.d2d,
                self.cand_hwnd,
                win_x,
                win_y,
                dip_w,
                dip_h,
                dpi,
                255,
                |rt, _dw| {
                    draw_card_with_shadow(rt, card_rect, theme.corner_radius_px as f32, &theme);

                    // 1. 预编辑栏 + 品牌色竖光标（展开态同时在右上角显示页码与翻页箭头，预编辑超长时随光标横向卷动并裁剪防重叠）
                    if let Some((_, pre_h, ref pre_layout)) = pre_measured {
                        let base_px = card_rect.left + 12.0;
                        let py = card_rect.top + (pre_row_h - pre_h) * 0.5;
                        let pre_right_limit = if is_expanded_multi {
                            let ind_w = page_ind_measured
                                .as_ref()
                                .map(|(w, _, _)| *w + 12.0)
                                .unwrap_or(0.0);
                            prev_rect
                                .map(|pr| pr.left - ind_w - 6.0)
                                .unwrap_or(card_rect.right - 10.0)
                        } else {
                            card_rect.right - 10.0
                        }
                        .max(base_px + 20.0);
                        let pre_clip = D2D_RECT_F {
                            left: card_rect.left + 6.0,
                            top: card_rect.top,
                            right: pre_right_limit,
                            bottom: card_rect.top + pre_row_h,
                        };
                        let mut cx = 0.0f32;
                        let mut cy = 0.0f32;
                        let mut htm = DWRITE_HIT_TEST_METRICS::default();
                        let hit_ok = unsafe {
                            pre_layout
                                .HitTestTextPosition(caret_utf16, false, &mut cx, &mut cy, &mut htm)
                                .is_ok()
                        };
                        let max_vis_w = (pre_right_limit - base_px - 4.0).max(16.0);
                        let scroll_x = if hit_ok && cx > max_vis_w {
                            cx - max_vis_w
                        } else {
                            0.0
                        };
                        let px = base_px - scroll_x;
                        unsafe {
                            rt.PushAxisAlignedClip(
                                &pre_clip,
                                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                            );
                        }
                        draw_layout(rt, px, py, pre_layout, theme.text_primary_argb);

                        unsafe {
                            if hit_ok {
                                if let Some(caret_b) = make_brush(rt, theme.accent_argb) {
                                    let lx = px + cx + 0.5;
                                    rt.DrawLine(
                                        Vector2 { X: lx, Y: py + 2.0 },
                                        Vector2 {
                                            X: lx,
                                            Y: py + pre_h - 2.0,
                                        },
                                        &caret_b,
                                        1.5,
                                        None,
                                    );
                                }
                            }
                            rt.PopAxisAlignedClip();
                        }
                    }

                    if is_expanded_multi {
                        if let (Some((iw, ih, ref il)), Some(pr)) = (&page_ind_measured, prev_rect) {
                            draw_layout(
                                rt,
                                pr.left - iw - 8.0,
                                card_rect.top + (pre_row_h - ih) * 0.5,
                                il,
                                theme.text_secondary_argb,
                            );
                        }
                    }

                    if (pre_measured.is_some() || is_expanded_multi) && has_cands {
                        if let Some(div_b) = make_brush(rt, theme.divider_argb()) {
                            let dy = card_rect.top + pre_row_h;
                            unsafe {
                                rt.DrawLine(
                                    Vector2 {
                                        X: card_rect.left + 10.0,
                                        Y: dy,
                                    },
                                    Vector2 {
                                        X: card_rect.right - 10.0,
                                        Y: dy,
                                    },
                                    &div_b,
                                    1.0,
                                    None,
                                );
                            }
                        }
                    }

                    // 2. 候选词（微信风格多行对齐网格 vs 单行/竖排态）
                    if is_expanded_multi {
                        for (row_idx, row) in measured_rows.iter().enumerate() {
                            // 行间细分割线（微信风格）
                            if row_idx > 0 {
                                if let Some(div_b) = make_brush(rt, theme.divider_argb()) {
                                    unsafe {
                                        rt.DrawLine(
                                            Vector2 {
                                                X: card_rect.left + 8.0,
                                                Y: row.row_top,
                                            },
                                            Vector2 {
                                                X: card_rect.right - 8.0 - scrollbar_gutter,
                                                Y: row.row_top,
                                            },
                                            &div_b,
                                            0.8,
                                            None,
                                        );
                                    }
                                }
                            }
                            for item in &row.items {
                                let Some(&rect) = hit_rects.get(item.hit_idx) else {
                                    continue;
                                };
                                // 只有当前选中项显示背景色（整行不额外加背景色或左侧色条）
                                let is_hi = row.is_active && item.col == hi_idx;
                                let is_hov =
                                    hover == CandHit::Candidate(item.hit_idx) && !is_hi;
                                if is_hi {
                                    if let Some(b) = make_brush(rt, theme.accent_argb) {
                                        let rr = D2D1_ROUNDED_RECT {
                                            rect,
                                            radiusX: theme.item_radius_px as f32,
                                            radiusY: theme.item_radius_px as f32,
                                        };
                                        unsafe {
                                            rt.FillRoundedRectangle(&rr, &b);
                                        }
                                    }
                                } else if is_hov {
                                    if let Some(b) = make_brush(rt, theme.hover_argb) {
                                        let rr = D2D1_ROUNDED_RECT {
                                            rect,
                                            radiusX: theme.item_radius_px as f32,
                                            radiusY: theme.item_radius_px as f32,
                                        };
                                        unsafe {
                                            rt.FillRoundedRectangle(&rr, &b);
                                        }
                                    }
                                }

                                let lbl_color = if is_hi {
                                    theme.hi_index_label_argb()
                                } else {
                                    theme.index_label_argb()
                                };
                                let txt_color = if is_hi {
                                    theme.accent_text_argb
                                } else {
                                    theme.text_primary_argb
                                };
                                let cmt_color = if is_hi {
                                    theme.hi_index_label_argb()
                                } else {
                                    theme.comment_argb()
                                };

                                let item_h = rect.bottom - rect.top;
                                let text_clip = D2D_RECT_F {
                                    left: rect.left,
                                    top: rect.top,
                                    right: (rect.right - cell_pad_x * 0.5).max(rect.left + 8.0),
                                    bottom: rect.bottom,
                                };
                                unsafe {
                                    rt.PushAxisAlignedClip(
                                        &text_clip,
                                        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                                    );
                                }
                                // 仅选中行绘制序号，序号占固定左子列；文字统一从固定缩进位置起笔，保持各行严格左对齐
                                if let Some(ref ll) = item.label_layout {
                                    draw_layout(
                                        rt,
                                        rect.left + cell_pad_x,
                                        rect.top + (item_h - item.label_h) * 0.5,
                                        ll,
                                        lbl_color,
                                    );
                                }
                                let text_x = rect.left + cell_pad_x + num_col_w;
                                draw_layout(
                                    rt,
                                    text_x,
                                    rect.top + (item_h - item.text_h) * 0.5,
                                    &item.text_layout,
                                    txt_color,
                                );
                                if let Some((_, ch, ref cl)) = item.comment {
                                    draw_layout(
                                        rt,
                                        text_x + item.text_w + 4.0,
                                        rect.top + (item_h - ch) * 0.5,
                                        cl,
                                        cmt_color,
                                    );
                                }
                                unsafe {
                                    rt.PopAxisAlignedClip();
                                }
                            }
                        }

                        // 右侧细滚动条指示器（多于 5 行时显示）
                        if show_scrollbar {
                            let track_top = cand_top + 4.0;
                            let track_bottom = (card_rect.bottom - 6.0).max(track_top + 20.0);
                            let track_h = track_bottom - track_top;
                            let vis_rows = measured_rows.len().max(1) as f32;
                            let tot_rows = ev.context.total_pages.max(measured_rows.len()).max(1) as f32;
                            let thumb_h = (track_h * (vis_rows / tot_rows)).clamp(18.0, track_h);
                            let max_scroll = (tot_rows - vis_rows).max(1.0);
                            let ratio = (ev.context.expanded_view_start as f32 / max_scroll).clamp(0.0, 1.0);
                            let thumb_top = track_top + (track_h - thumb_h) * ratio;
                            let thumb_color = if theme.is_dark {
                                0x48FF_FFFFu32
                            } else {
                                0x3800_0000u32
                            };
                            if let Some(sb) = make_brush(rt, thumb_color) {
                                let thumb_rect = D2D_RECT_F {
                                    left: card_rect.right - 7.5,
                                    top: thumb_top,
                                    right: card_rect.right - 3.5,
                                    bottom: thumb_top + thumb_h,
                                };
                                let rr = D2D1_ROUNDED_RECT {
                                    rect: thumb_rect,
                                    radiusX: 2.0,
                                    radiusY: 2.0,
                                };
                                unsafe {
                                    rt.FillRoundedRectangle(&rr, &sb);
                                }
                            }
                        }
                    } else {
                        for (idx, item) in measured_cands.iter().enumerate() {
                            let Some(&rect) = hit_rects.get(item.hit_idx) else {
                                continue;
                            };
                            let is_hi = idx == hi_idx;
                            let is_hov = hover == CandHit::Candidate(item.hit_idx) && !is_hi;
                            if is_hi {
                                if let Some(b) = make_brush(rt, theme.accent_argb) {
                                    let rr = D2D1_ROUNDED_RECT {
                                        rect,
                                        radiusX: theme.item_radius_px as f32,
                                        radiusY: theme.item_radius_px as f32,
                                    };
                                    unsafe {
                                        rt.FillRoundedRectangle(&rr, &b);
                                    }
                                }
                            } else if is_hov {
                                if let Some(b) = make_brush(rt, theme.hover_argb) {
                                    let rr = D2D1_ROUNDED_RECT {
                                        rect,
                                        radiusX: theme.item_radius_px as f32,
                                        radiusY: theme.item_radius_px as f32,
                                    };
                                    unsafe {
                                        rt.FillRoundedRectangle(&rr, &b);
                                    }
                                }
                            }

                            let lbl_color = if is_hi {
                                theme.hi_index_label_argb()
                            } else {
                                theme.index_label_argb()
                            };
                            let txt_color = if is_hi {
                                theme.accent_text_argb
                            } else {
                                theme.text_primary_argb
                            };
                            let cmt_color = if is_hi {
                                theme.hi_index_label_argb()
                            } else {
                                theme.comment_argb()
                            };

                            let item_h = rect.bottom - rect.top;
                            if let Some(ref ll) = item.label_layout {
                                draw_layout(
                                    rt,
                                    rect.left + cell_pad_x,
                                    rect.top + (item_h - item.label_h) * 0.5,
                                    ll,
                                    lbl_color,
                                );
                            }
                            let text_x = rect.left + cell_pad_x + num_col_w;
                            draw_layout(
                                rt,
                                text_x,
                                rect.top + (item_h - item.text_h) * 0.5,
                                &item.text_layout,
                                txt_color,
                            );
                            if let Some((_, ch, ref cl)) = item.comment {
                                draw_layout(
                                    rt,
                                    text_x + item.text_w + 4.0,
                                    rect.top + (item_h - ch) * 0.5,
                                    cl,
                                    cmt_color,
                                );
                            }
                        }
                    }

                    // 3. 翻页箭头 ‹ ›
                    if let (Some(pr), Some(nr)) = (prev_rect, next_rect) {
                        if horizontal && !is_expanded_multi {
                            if let Some(div_b) = make_brush(rt, theme.divider_argb()) {
                                let vx = pr.left - 4.0;
                                unsafe {
                                    rt.DrawLine(
                                        Vector2 { X: vx, Y: pr.top + 4.0 },
                                        Vector2 {
                                            X: vx,
                                            Y: pr.bottom - 4.0,
                                        },
                                        &div_b,
                                        1.0,
                                        None,
                                    );
                                }
                            }
                        }
                        if hover == CandHit::PrevPage && has_prev {
                            if let Some(b) = make_brush(rt, theme.hover_argb) {
                                let rr = D2D1_ROUNDED_RECT {
                                    rect: pr,
                                    radiusX: 6.0,
                                    radiusY: 6.0,
                                };
                                unsafe {
                                    rt.FillRoundedRectangle(&rr, &b);
                                }
                            }
                        }
                        if hover == CandHit::NextPage && has_next {
                            if let Some(b) = make_brush(rt, theme.hover_argb) {
                                let rr = D2D1_ROUNDED_RECT {
                                    rect: nr,
                                    radiusX: 6.0,
                                    radiusY: 6.0,
                                };
                                unsafe {
                                    rt.FillRoundedRectangle(&rr, &b);
                                }
                            }
                        }
                        if let Some((gw, gh, ref gl)) = prev_glyph {
                            let c = if has_prev {
                                theme.text_secondary_argb
                            } else {
                                theme.disabled_argb()
                            };
                            draw_layout(
                                rt,
                                pr.left + (pr.right - pr.left - gw) * 0.5,
                                pr.top + (pr.bottom - pr.top - gh) * 0.5 - 1.0,
                                gl,
                                c,
                            );
                        }
                        if let Some((gw, gh, ref gl)) = next_glyph {
                            let c = if has_next {
                                theme.text_secondary_argb
                            } else {
                                theme.disabled_argb()
                            };
                            draw_layout(
                                rt,
                                nr.left + (nr.right - nr.left - gw) * 0.5,
                                nr.top + (nr.bottom - nr.top - gh) * 0.5 - 1.0,
                                gl,
                                c,
                            );
                        }
                    }
                },
            );

            if ok {
                unsafe {
                    let _ = SetWindowPos(
                        self.cand_hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(self.cand_hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }

        fn show_mode_pill(&mut self, badge: &str, caret_hint: CaretRect) {
            if !self.prefs.show_mode_pill {
                return;
            }
            let caret = if caret_hint.left == 0 && caret_hint.top == 0 && caret_hint.bottom == 0 {
                detect_fallback_caret().unwrap_or(CaretRect {
                    left: 360,
                    top: 280,
                    right: 362,
                    bottom: 302,
                })
            } else {
                caret_hint
            };
            let (dpi, work) = monitor_dpi_and_work_area(caret.left, caret.bottom);
            let scale = (dpi / 96.0).clamp(1.0, 4.0);
            let measured_w = create_text_format(
                &self.d2d.dwrite_factory,
                16.0,
                DWRITE_FONT_WEIGHT_BOLD,
            )
            .and_then(|fmt| measure_text(&self.d2d.dwrite_factory, &fmt, badge))
            .map(|(tw, _, _)| tw)
            .unwrap_or(16.0);
            let card_w = 38.0f32.max(measured_w + 20.0);
            let card_h = 32.0f32;
            let (wx, wy) = place_popup_near_caret(
                caret.left + (8.0 * scale).round() as i32,
                caret.top,
                caret.bottom,
                (card_w * scale).ceil() as i32,
                (card_h * scale).ceil() as i32,
                (PILL_SHADOW_PAD * scale).round() as i32,
                work,
                (4.0 * scale).round() as i32,
            );
            self.pill_text = badge.to_string();
            self.pill_accent = match badge {
                "大写" => PillAccent::CapsLock,
                "英" => PillAccent::Secondary,
                _ => PillAccent::Accent,
            };
            self.pill_card_w = card_w;
            self.pill_shown_at = Some(Instant::now());
            self.pill_pos = (wx, wy);
            self.pill_dpi = dpi;
            self.render_mode_pill(255);
            unsafe {
                let _ = SetWindowPos(
                    self.pill_hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.pill_hwnd, SW_SHOWNOACTIVATE);
                let _ = SetTimer(Some(self.pill_hwnd), TIMER_PILL_FADE, 30, None);
            }
        }

        fn render_mode_pill(&mut self, alpha: u8) {
            let theme = self.current_theme();
            let card_w = self.pill_card_w.max(38.0);
            let card_h = 32.0f32;
            let dip_w = card_w + PILL_SHADOW_PAD * 2.0;
            let dip_h = card_h + PILL_SHADOW_PAD * 2.0;
            let Some(fmt) = create_text_format(
                &self.d2d.dwrite_factory,
                16.0,
                DWRITE_FONT_WEIGHT_BOLD,
            ) else {
                return;
            };
            let measured = measure_text(&self.d2d.dwrite_factory, &fmt, &self.pill_text);
            let text_color = match self.pill_accent {
                PillAccent::CapsLock => {
                    if theme.is_dark {
                        0xFFFBBF24
                    } else {
                        0xFFD97706
                    }
                }
                PillAccent::Accent => theme.accent_argb,
                PillAccent::Secondary => theme.text_secondary_argb,
            };
            let card_rect = D2D_RECT_F {
                left: PILL_SHADOW_PAD,
                top: PILL_SHADOW_PAD,
                right: PILL_SHADOW_PAD + card_w,
                bottom: PILL_SHADOW_PAD + card_h,
            };
            let (wx, wy) = self.pill_pos;
            let dpi = self.pill_dpi;
            self.pill_surface.render_layered(
                &mut self.d2d,
                self.pill_hwnd,
                wx,
                wy,
                dip_w,
                dip_h,
                dpi,
                alpha,
                |rt, _dw| {
                    draw_card_with_shadow(rt, card_rect, 10.0, &theme);
                    if let Some((tw, th, ref tl)) = measured {
                        draw_layout(
                            rt,
                            card_rect.left + (card_w - tw) * 0.5,
                            card_rect.top + (card_h - th) * 0.5,
                            tl,
                            text_color,
                        );
                    }
                },
            );
        }

        fn hide_mode_pill(&mut self) {
            self.pill_shown_at = None;
            unsafe {
                let _ = KillTimer(Some(self.pill_hwnd), TIMER_PILL_FADE);
                let _ = ShowWindow(self.pill_hwnd, SW_HIDE);
            }
        }

        fn tick_mode_pill(&mut self) {
            let Some(shown_at) = self.pill_shown_at else {
                self.hide_mode_pill();
                return;
            };
            let elapsed = shown_at.elapsed().as_millis();
            if elapsed < PILL_HOLD_MS {
                return;
            }
            let fade_elapsed = elapsed - PILL_HOLD_MS;
            if fade_elapsed >= PILL_FADE_MS {
                self.hide_mode_pill();
            } else {
                let ratio = 1.0 - (fade_elapsed as f32 / PILL_FADE_MS as f32);
                let alpha = (ratio * 255.0).clamp(0.0, 255.0) as u8;
                self.render_mode_pill(alpha);
            }
        }

        fn hide_bar_tooltip(&mut self) {
            self.bar_tooltip_hit = BarHit::None;
            unsafe {
                let _ = KillTimer(Some(self.bar_hwnd), TIMER_BAR_TOOLTIP);
                let _ = ShowWindow(self.tip_hwnd, SW_HIDE);
            }
        }

        fn bar_tooltip_text(hit: BarHit, caps_lock: bool) -> Option<&'static str> {
            match hit {
                BarHit::Logo => Some("EchoIME 菜单（拖拽可移动）"),
                BarHit::Ascii if caps_lock => Some("大写锁定已开启（点击或按 CapsLock 关闭）"),
                BarHit::Ascii => Some("切换中 / 英输入 (Shift)"),
                BarHit::Simp => Some("切换简 / 繁体"),
                BarHit::Voice => Some("语音输入 (Alt+V)"),
                BarHit::Ai => Some("AI 快捷助手 (Alt+Q)"),
                BarHit::None => None,
            }
        }

        fn show_bar_tooltip(&mut self, hit: BarHit) {
            let Some(text) = Self::bar_tooltip_text(hit, self.last_status.is_caps_lock) else {
                self.hide_bar_tooltip();
                return;
            };
            let rects = Self::bar_button_rects();
            let Some((_, btn_r)) = rects.iter().find(|(h, _)| *h == hit) else {
                self.hide_bar_tooltip();
                return;
            };
            let theme = self.current_theme();
            let Some(fmt) = create_text_format(
                &self.d2d.dwrite_factory,
                12.0,
                DWRITE_FONT_WEIGHT_NORMAL,
            ) else {
                return;
            };
            let Some((tw, th, tl)) = measure_text(&self.d2d.dwrite_factory, &fmt, text) else {
                return;
            };
            let card_w = tw + 18.0;
            let card_h = (th + 10.0).max(26.0);
            let pad = 8.0f32;
            let dip_w = card_w + pad * 2.0;
            let dip_h = card_h + pad * 2.0;

            let scale = self.bar_scale;
            let btn_cx = self.bar_x + (((btn_r.left + btn_r.right) * 0.5) * scale).round() as i32;
            let bar_top_px = self.bar_y + (SHADOW_PAD * scale).round() as i32;
            let bar_bottom_px = self.bar_y + ((SHADOW_PAD + FLOAT_BAR_H) * scale).round() as i32;
            let (_, work) = monitor_dpi_and_work_area(btn_cx, bar_top_px);
            let win_w = (dip_w * scale).ceil() as i32;
            let _win_h = (dip_h * scale).ceil() as i32;
            let pad_px = (pad * scale).round() as i32;
            let gap = (6.0 * scale).round() as i32;

            let mut wx = btn_cx - win_w / 2;
            wx = wx.clamp(work.left - pad_px + 4, work.right - win_w + pad_px - 4);
            let above_y = bar_top_px - gap - (card_h * scale).ceil() as i32 - pad_px;
            let wy = if above_y + pad_px >= work.top + 4 {
                above_y
            } else {
                bar_bottom_px + gap - pad_px
            };

            let card_rect = D2D_RECT_F {
                left: pad,
                top: pad,
                right: pad + card_w,
                bottom: pad + card_h,
            };
            let ok = self.tip_surface.render_layered(
                &mut self.d2d,
                self.tip_hwnd,
                wx,
                wy,
                dip_w,
                dip_h,
                self.bar_dpi,
                255,
                |rt, _dw| {
                    draw_card_with_shadow(rt, card_rect, 7.0, &theme);
                    draw_layout(
                        rt,
                        card_rect.left + (card_w - tw) * 0.5,
                        card_rect.top + (card_h - th) * 0.5,
                        &tl,
                        theme.text_primary_argb,
                    );
                },
            );
            if ok {
                self.bar_tooltip_hit = hit;
                unsafe {
                    let _ = SetWindowPos(
                        self.tip_hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(self.tip_hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }

        fn render_floating_bar(&mut self) {
            if !self.prefs.show_floating_bar || !self.ime_active {
                self.hide_bar_tooltip();
                unsafe {
                    let _ = ShowWindow(self.bar_hwnd, SW_HIDE);
                }
                return;
            }
            let theme = self.current_theme();
            let dip_w = FLOAT_BAR_W + SHADOW_PAD * 2.0;
            let dip_h = FLOAT_BAR_H + SHADOW_PAD * 2.0;
            let Some(fmt_btn) = create_text_format(
                &self.d2d.dwrite_factory,
                14.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
            ) else {
                return;
            };
            let is_caps = self.last_status.is_caps_lock;
            let ascii_lbl = if is_caps {
                "大"
            } else if self.last_status.is_ascii_mode {
                "英"
            } else {
                "中"
            };
            let simp_lbl = if self.last_status.is_simplified {
                "简"
            } else {
                "繁"
            };
            let ascii_m = measure_text(&self.d2d.dwrite_factory, &fmt_btn, ascii_lbl);
            let simp_m = measure_text(&self.d2d.dwrite_factory, &fmt_btn, simp_lbl);
            let rects = Self::bar_button_rects();
            let hover = self.bar_hover;
            let is_ascii = self.last_status.is_ascii_mode;
            let voice_rec = self.prefs.voice_recording;
            let card_rect = D2D_RECT_F {
                left: SHADOW_PAD,
                top: SHADOW_PAD,
                right: SHADOW_PAD + FLOAT_BAR_W,
                bottom: SHADOW_PAD + FLOAT_BAR_H,
            };

            let d2d_factory = self.d2d.d2d_factory.clone();
            let was_visible = unsafe { IsWindowVisible(self.bar_hwnd).as_bool() };
            let ok = self.bar_surface.render_layered(
                &mut self.d2d,
                self.bar_hwnd,
                self.bar_x,
                self.bar_y,
                dip_w,
                dip_h,
                self.bar_dpi,
                255,
                |rt, _dw| {
                    draw_card_with_shadow(rt, card_rect, FLOAT_BAR_H * 0.5, &theme);

                    // 悬停 / 状态高亮背景
                    for (hit, r) in rects {
                        let fill_color = if hit == BarHit::Voice && voice_rec {
                            Some(theme.recording_argb())
                        } else if hit == BarHit::Ascii && is_caps {
                            Some(if hover == hit {
                                if theme.is_dark { 0x55F59E0B } else { 0x3CD97706 }
                            } else if theme.is_dark {
                                0x38F59E0B
                            } else {
                                0x26D97706
                            })
                        } else if hover == hit {
                            Some(theme.hover_argb)
                        } else {
                            None
                        };
                        if let Some(c) = fill_color {
                            if let Some(b) = make_brush(rt, c) {
                                let radius = if hit == BarHit::Logo { 13.0 } else { 8.0 };
                                let rr = D2D1_ROUNDED_RECT {
                                    rect: r,
                                    radiusX: radius,
                                    radiusY: radius,
                                };
                                unsafe {
                                    rt.FillRoundedRectangle(&rr, &b);
                                }
                            }
                        }
                    }

                    // 1. EchoIME F1 钴蓝圆形徽章 Logo
                    let logo_r = rects[0].1;
                    let lcx = (logo_r.left + logo_r.right) * 0.5;
                    let lcy = (logo_r.top + logo_r.bottom) * 0.5;
                    draw_echo_logo(rt, &d2d_factory, lcx, lcy, 11.5);

                    // 2. 大（大写锁定）/ 中 / 英
                    if let Some((tw, th, ref tl)) = ascii_m {
                        let r = rects[1].1;
                        let color = if is_caps {
                            if theme.is_dark {
                                0xFFFBBF24
                            } else {
                                0xFFB45309
                            }
                        } else if is_ascii {
                            theme.text_secondary_argb
                        } else {
                            theme.accent_argb
                        };
                        draw_layout(
                            rt,
                            r.left + (r.right - r.left - tw) * 0.5,
                            r.top + (r.bottom - r.top - th) * 0.5,
                            tl,
                            color,
                        );
                    }

                    // 3. 简 / 繁
                    if let Some((tw, th, ref tl)) = simp_m {
                        let r = rects[2].1;
                        draw_layout(
                            rt,
                            r.left + (r.right - r.left - tw) * 0.5,
                            r.top + (r.bottom - r.top - th) * 0.5,
                            tl,
                            theme.text_primary_argb,
                        );
                    }

                    // 4. 麦克风矢量图标
                    let vr = rects[3].1;
                    let vcx = (vr.left + vr.right) * 0.5;
                    let vcy = (vr.top + vr.bottom) * 0.5;
                    let mic_color = if voice_rec {
                        0xFFFFFFFF
                    } else {
                        theme.text_primary_argb
                    };
                    if let Some(mb) = make_brush(rt, mic_color) {
                        let capsule = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: vcx - 3.2,
                                top: vcy - 7.0,
                                right: vcx + 3.2,
                                bottom: vcy + 1.5,
                            },
                            radiusX: 3.2,
                            radiusY: 3.2,
                        };
                        unsafe {
                            rt.DrawRoundedRectangle(&capsule, &mb, 1.5, None);
                            rt.DrawLine(
                                Vector2 { X: vcx - 5.5, Y: vcy + 1.5 },
                                Vector2 { X: vcx - 5.5, Y: vcy + 3.5 },
                                &mb,
                                1.4,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: vcx + 5.5, Y: vcy + 1.5 },
                                Vector2 { X: vcx + 5.5, Y: vcy + 3.5 },
                                &mb,
                                1.4,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: vcx - 5.5, Y: vcy + 3.5 },
                                Vector2 { X: vcx + 5.5, Y: vcy + 3.5 },
                                &mb,
                                1.4,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: vcx, Y: vcy + 3.5 },
                                Vector2 { X: vcx, Y: vcy + 7.0 },
                                &mb,
                                1.5,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: vcx - 3.0, Y: vcy + 7.0 },
                                Vector2 { X: vcx + 3.0, Y: vcy + 7.0 },
                                &mb,
                                1.5,
                                None,
                            );
                        }
                    }

                    // 5. AI 四角星矢量图标
                    let ar = rects[4].1;
                    let acx = (ar.left + ar.right) * 0.5;
                    let acy = (ar.top + ar.bottom) * 0.5;
                    if let Some(ab) = make_brush(rt, theme.accent_argb) {
                        unsafe {
                            rt.DrawLine(
                                Vector2 { X: acx, Y: acy - 6.5 },
                                Vector2 { X: acx, Y: acy + 6.5 },
                                &ab,
                                1.6,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: acx - 6.5, Y: acy },
                                Vector2 { X: acx + 6.5, Y: acy },
                                &ab,
                                1.6,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: acx - 3.2, Y: acy - 3.2 },
                                Vector2 { X: acx + 3.2, Y: acy + 3.2 },
                                &ab,
                                1.3,
                                None,
                            );
                            rt.DrawLine(
                                Vector2 { X: acx + 3.2, Y: acy - 3.2 },
                                Vector2 { X: acx - 3.2, Y: acy + 3.2 },
                                &ab,
                                1.3,
                                None,
                            );
                        }
                    }
                },
            );

            // 仅在由隐藏转为显示时提升一次 TOPMOST；已可见时原地刷新，避免悬停重绘把悬浮条顶到弹出菜单上方
            if ok && !was_visible {
                unsafe {
                    let _ = SetWindowPos(
                        self.bar_hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(self.bar_hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
    }

    fn hit_test_cand(st: &UiThreadState, px: i32, py: i32) -> CandHit {
        let dx = px as f32 / st.cand_scale;
        let dy = py as f32 / st.cand_scale;
        if let Some(r) = st.prev_rect {
            if point_in_rect(dx, dy, r) {
                return CandHit::PrevPage;
            }
        }
        if let Some(r) = st.next_rect {
            if point_in_rect(dx, dy, r) {
                return CandHit::NextPage;
            }
        }
        for (hit_idx, h) in st.cand_hits.iter().enumerate() {
            if point_in_rect(dx, dy, h.rect) {
                return CandHit::Candidate(hit_idx);
            }
        }
        CandHit::None
    }

    fn hit_test_bar(st: &UiThreadState, px: i32, py: i32) -> BarHit {
        let dx = px as f32 / st.bar_scale;
        let dy = py as f32 / st.bar_scale;
        for (hit, r) in UiThreadState::bar_button_rects() {
            if point_in_rect(dx, dy, r) {
                return hit;
            }
        }
        BarHit::None
    }

    unsafe extern "system" fn cand_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_SETTINGCHANGE => {
                UI_STATE.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() {
                        let dark = is_system_dark_mode();
                        if dark != st.system_dark {
                            st.system_dark = dark;
                            st.render_candidate();
                            st.render_floating_bar();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_BAR_AUTOHIDE => {
                let _ = KillTimer(Some(hwnd), TIMER_BAR_AUTOHIDE);
                UI_STATE.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() {
                        if st.pending_hide_bar && !st.bar_dragging {
                            st.pending_hide_bar = false;
                            st.ime_active = false;
                            let _ = KillTimer(Some(hwnd), TIMER_CAPS_POLL);
                            st.render_floating_bar();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_CAPS_POLL => {
                UI_STATE.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() {
                        if !st.ime_active {
                            let _ = KillTimer(Some(hwnd), TIMER_CAPS_POLL);
                            return;
                        }
                        if st
                            .caps_event_at
                            .is_some_and(|t| t.elapsed().as_millis() < CAPS_TSF_DEBOUNCE_MS)
                        {
                            return;
                        }
                        let os_caps = is_os_caps_lock_on();
                        if os_caps != st.last_status.is_caps_lock {
                            st.last_status.is_caps_lock = os_caps;
                            st.render_floating_bar();
                            if st.bar_tooltip_hit == BarHit::Ascii {
                                st.show_bar_tooltip(BarHit::Ascii);
                            }
                            let cand_visible =
                                st.last_event.as_ref().is_some_and(|ev| ev.visible);
                            if !cand_visible {
                                let caret =
                                    st.last_event.as_ref().map(|ev| ev.caret).unwrap_or_default();
                                let badge = if os_caps {
                                    "大写"
                                } else if st.last_status.is_ascii_mode {
                                    "英"
                                } else {
                                    "中"
                                };
                                st.show_mode_pill(badge, caret);
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_ECHO_RENDER => {
                let ev = latest_event().lock().ok().and_then(|mut g| g.take());
                if let Some(ev) = ev {
                    UI_STATE.with(|cell| {
                        if let Some(ref mut st) = *cell.borrow_mut() {
                            let badge = ev.mode_badge.clone();
                            let caret = ev.caret;
                            let visible = ev.visible;
                            let active = ev.ime_active;
                            let became_active = active && !st.ime_active;
                            let mut status_changed = false;
                            let mut caps_changed = false;
                            if active {
                                let mut incoming_status = ev.status.clone();
                                // 以系统真实 CapsLock 开关位为准，避免非按键事件（FocusIn/SetOption 等）用过期回退值覆盖悬浮条
                                incoming_status.is_caps_lock = if badge.as_deref() == Some("大写") {
                                    true
                                } else {
                                    is_os_caps_lock_on()
                                };
                                caps_changed =
                                    st.last_status.is_caps_lock != incoming_status.is_caps_lock;
                                if caps_changed || badge.as_deref() == Some("大写") {
                                    st.caps_event_at = Some(Instant::now());
                                }
                                status_changed = st.last_status.is_ascii_mode
                                    != incoming_status.is_ascii_mode
                                    || st.last_status.is_simplified != incoming_status.is_simplified
                                    || caps_changed;
                                st.last_status = incoming_status;
                            }
                            st.cand_hover = CandHit::None;
                            st.last_event = Some(ev);
                            st.render_candidate();
                            if active {
                                if st.pending_hide_bar {
                                    let _ = KillTimer(Some(hwnd), TIMER_BAR_AUTOHIDE);
                                    st.pending_hide_bar = false;
                                }
                                st.ime_active = true;
                                if became_active {
                                    let _ = SetTimer(
                                        Some(hwnd),
                                        TIMER_CAPS_POLL,
                                        CAPS_POLL_MS,
                                        None,
                                    );
                                }
                                if status_changed || became_active {
                                    st.render_floating_bar();
                                }
                                if caps_changed && st.bar_tooltip_hit == BarHit::Ascii {
                                    st.show_bar_tooltip(BarHit::Ascii);
                                }
                            } else if st.ime_active && !st.pending_hide_bar {
                                st.pending_hide_bar = true;
                                let _ = SetTimer(
                                    Some(hwnd),
                                    TIMER_BAR_AUTOHIDE,
                                    BAR_AUTOHIDE_DEBOUNCE_MS,
                                    None,
                                );
                            }
                            if let Some(b) = badge {
                                if !visible {
                                    st.show_mode_pill(&b, caret);
                                }
                            }
                        }
                    });
                }
                LRESULT(0)
            }
            WM_ECHO_PREFS => {
                let prefs = latest_prefs().lock().ok().and_then(|mut g| g.take());
                if let Some(prefs) = prefs {
                    UI_STATE.with(|cell| {
                        if let Some(ref mut st) = *cell.borrow_mut() {
                            st.prefs = prefs;
                            st.ensure_bar_initial_pos();
                            st.render_candidate();
                            st.render_floating_bar();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_ECHO_VOICE => {
                let rec = latest_voice().lock().ok().and_then(|mut g| g.take());
                if let Some(rec) = rec {
                    UI_STATE.with(|cell| {
                        if let Some(ref mut st) = *cell.borrow_mut() {
                            st.prefs.voice_recording = rec;
                            st.render_floating_bar();
                        }
                    });
                }
                LRESULT(0)
            }
            WM_ECHO_QUIT => {
                let hwnds = UI_STATE.with(|cell| {
                    cell.try_borrow_mut()
                        .ok()
                        .and_then(|mut b| b.take())
                        .map(|st| (st.tip_hwnd, st.pill_hwnd, st.bar_hwnd, st.cand_hwnd))
                });
                if let Some((tip, pill, bar, cand)) = hwnds {
                    let _ = DestroyWindow(tip);
                    let _ = DestroyWindow(pill);
                    let _ = DestroyWindow(bar);
                    let _ = DestroyWindow(cand);
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                UI_STATE.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() {
                        if !st.cand_tracking {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            let _ = TrackMouseEvent(&mut tme);
                            st.cand_tracking = true;
                        }
                        let hit = hit_test_cand(st, px, py);
                        if hit != st.cand_hover {
                            st.cand_hover = hit;
                            st.render_candidate();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                UI_STATE.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() {
                        st.cand_tracking = false;
                        if st.cand_hover != CandHit::None {
                            st.cand_hover = CandHit::None;
                            st.render_candidate();
                        }
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = UI_STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|st| st.cand_hover != CandHit::None)
                        .unwrap_or(false)
                });
                if let Ok(cur) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(cur));
                }
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                UI_STATE.with(|cell| {
                    if let Some(ref st) = *cell.borrow() {
                        let Some(ref ev) = st.last_event else {
                            return;
                        };
                        match hit_test_cand(st, px, py) {
                            CandHit::Candidate(hit_idx) => {
                                if let Some(h) = st.cand_hits.get(hit_idx) {
                                    send_cmd(ImeUiCommand::SelectCandidate {
                                        session_id: ev.session_id,
                                        page_no: Some(h.page_no),
                                        index: h.index,
                                        label: h.label.clone(),
                                    });
                                }
                            }
                            CandHit::PrevPage
                                if ev.context.page_no > 0
                                    || !ev.context.expanded_rows.is_empty() =>
                            {
                                send_cmd(ImeUiCommand::ChangePage {
                                    session_id: ev.session_id,
                                    backward: true,
                                });
                            }
                            CandHit::NextPage if !ev.context.is_last_page => {
                                send_cmd(ImeUiCommand::ChangePage {
                                    session_id: ev.session_id,
                                    backward: false,
                                });
                            }
                            _ => {}
                        }
                    }
                });
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                UI_STATE.with(|cell| {
                    if let Some(ref st) = *cell.borrow() {
                        let Some(ref ev) = st.last_event else {
                            return;
                        };
                        if let CandHit::Candidate(hit_idx) = hit_test_cand(st, px, py) {
                            if let Some(h) = st.cand_hits.get(hit_idx) {
                                send_cmd(ImeUiCommand::DeleteCandidate {
                                    session_id: ev.session_id,
                                    page_no: Some(h.page_no),
                                    index: h.index,
                                });
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                UI_STATE.with(|cell| {
                    if let Some(ref st) = *cell.borrow() {
                        if let Some(ref ev) = st.last_event {
                            if delta > 0
                                && (ev.context.page_no > 0 || !ev.context.expanded_rows.is_empty())
                            {
                                send_cmd(ImeUiCommand::ChangePage {
                                    session_id: ev.session_id,
                                    backward: true,
                                });
                            } else if delta < 0 && !ev.context.is_last_page {
                                send_cmd(ImeUiCommand::ChangePage {
                                    session_id: ev.session_id,
                                    backward: false,
                                });
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn pill_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER if wparam.0 == TIMER_PILL_FADE => {
                UI_STATE.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() {
                        st.tick_mode_pill();
                    }
                });
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn tip_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_MOUSEACTIVATE {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe extern "system" fn bar_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bar_wnd_proc_inner(hwnd, msg, wparam, lparam)
        }))
        .unwrap_or(LRESULT(0))
    }

    unsafe fn bar_wnd_proc_inner(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER if wparam.0 == TIMER_BAR_TOOLTIP => {
                let _ = KillTimer(Some(hwnd), TIMER_BAR_TOOLTIP);
                UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            if !st.bar_dragging && st.bar_hover != BarHit::None {
                                let hit = st.bar_hover;
                                st.show_bar_tooltip(hit);
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            if st.bar_dragging {
                                st.hide_bar_tooltip();
                                let mut cur = POINT::default();
                                if GetCursorPos(&mut cur).is_ok() {
                                    let dx = cur.x - st.bar_drag_start_cursor.x;
                                    let dy = cur.y - st.bar_drag_start_cursor.y;
                                    if dx.abs() > 4 || dy.abs() > 4 {
                                        st.bar_drag_moved = true;
                                    }
                                    if st.bar_drag_moved {
                                        let (dpi, work) = monitor_dpi_and_work_area(cur.x, cur.y);
                                        let scale = (dpi / 96.0).clamp(1.0, 4.0);
                                        let win_w = ((FLOAT_BAR_W + SHADOW_PAD * 2.0) * scale)
                                            .ceil() as i32;
                                        let win_h = ((FLOAT_BAR_H + SHADOW_PAD * 2.0) * scale)
                                            .ceil() as i32;
                                        let pad_px = (SHADOW_PAD * scale).round() as i32;
                                        st.bar_dpi = dpi;
                                        st.bar_scale = scale;
                                        st.bar_x = (st.bar_drag_start_win.0 + dx).clamp(
                                            work.left - pad_px + 4,
                                            work.right - win_w + pad_px - 4,
                                        );
                                        st.bar_y = (st.bar_drag_start_win.1 + dy).clamp(
                                            work.top - pad_px + 4,
                                            work.bottom - win_h + pad_px - 4,
                                        );
                                        st.render_floating_bar();
                                    }
                                }
                                return;
                            }
                            if !st.bar_tracking {
                                let mut tme = TRACKMOUSEEVENT {
                                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                    dwFlags: TME_LEAVE,
                                    hwndTrack: hwnd,
                                    dwHoverTime: 0,
                                };
                                let _ = TrackMouseEvent(&mut tme);
                                st.bar_tracking = true;
                            }
                            let hit = hit_test_bar(st, px, py);
                            if hit != st.bar_hover {
                                st.bar_hover = hit;
                                st.render_floating_bar();
                                st.hide_bar_tooltip();
                                if hit != BarHit::None {
                                    let _ = SetTimer(
                                        Some(hwnd),
                                        TIMER_BAR_TOOLTIP,
                                        BAR_TOOLTIP_DELAY_MS,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            st.bar_tracking = false;
                            st.hide_bar_tooltip();
                            if st.bar_hover != BarHit::None {
                                st.bar_hover = BarHit::None;
                                st.render_floating_bar();
                            }
                        }
                    }
                });
                LRESULT(0)
            }
            WM_SETCURSOR => {
                let hand = UI_STATE.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|b| b.as_ref().map(|st| st.bar_hover != BarHit::None))
                        .unwrap_or(false)
                });
                if let Ok(cur) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(cur));
                }
                LRESULT(1)
            }
            WM_LBUTTONDOWN => {
                let px = (lparam.0 & 0xFFFF) as i16 as i32;
                let py = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let should_capture = UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            st.hide_bar_tooltip();
                            let mut cur = POINT::default();
                            let _ = GetCursorPos(&mut cur);
                            st.bar_dragging = true;
                            st.bar_drag_moved = false;
                            st.bar_drag_start_cursor = cur;
                            st.bar_drag_start_win = (st.bar_x, st.bar_y);
                            st.bar_down_hit = hit_test_bar(st, px, py);
                            return true;
                        }
                    }
                    false
                });
                // 必须在释放 RefCell 借用后再调用 SetCapture，避免同步重入 WM_CAPTURECHANGED
                if should_capture {
                    SetCapture(hwnd);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let action = UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            if st.bar_dragging {
                                st.bar_dragging = false;
                                let moved = st.bar_drag_moved;
                                st.bar_drag_moved = false;
                                let pos = (st.bar_x, st.bar_y);
                                let hit = st.bar_down_hit;
                                let caps_lock = st.last_status.is_caps_lock;
                                let bar_rect = st.bar_card_screen_rect();
                                st.hide_bar_tooltip();
                                if st.pending_hide_bar {
                                    let _ = SetTimer(
                                        Some(st.cand_hwnd),
                                        TIMER_BAR_AUTOHIDE,
                                        BAR_AUTOHIDE_DEBOUNCE_MS,
                                        None,
                                    );
                                }
                                return Some((moved, pos, hit, caps_lock, bar_rect));
                            }
                        }
                    }
                    None
                });
                // 先释放 RefCell 再调 ReleaseCapture，彻底避免 WM_CAPTURECHANGED 重入导致 RefCell panic
                if let Some((moved, pos, hit, caps_lock, bar_rect)) = action {
                    let _ = ReleaseCapture();
                    if moved {
                        send_cmd(ImeUiCommand::SaveFloatingBarPos { x: pos.0, y: pos.1 });
                    } else {
                        match hit {
                            BarHit::Logo => {
                                send_cmd(ImeUiCommand::ShowFloatingBarMenu {
                                    x: bar_rect.0,
                                    y: bar_rect.1,
                                    anchor_rect: Some(bar_rect),
                                });
                            }
                            BarHit::Ascii if caps_lock => send_cmd(ImeUiCommand::ToggleCapsLock),
                            BarHit::Ascii => send_cmd(ImeUiCommand::ToggleAsciiMode),
                            BarHit::Simp => send_cmd(ImeUiCommand::ToggleSimplification),
                            BarHit::Voice => send_cmd(ImeUiCommand::ToggleVoiceInput),
                            BarHit::Ai => send_cmd(ImeUiCommand::OpenAiAssistant),
                            BarHit::None => {}
                        }
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                let save_pos = UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            if st.bar_dragging {
                                let moved = st.bar_drag_moved;
                                let pos = (st.bar_x, st.bar_y);
                                st.bar_dragging = false;
                                st.bar_drag_moved = false;
                                if st.pending_hide_bar {
                                    let _ = SetTimer(
                                        Some(st.cand_hwnd),
                                        TIMER_BAR_AUTOHIDE,
                                        BAR_AUTOHIDE_DEBOUNCE_MS,
                                        None,
                                    );
                                }
                                if moved {
                                    return Some(pos);
                                }
                            }
                        }
                    }
                    None
                });
                if let Some((x, y)) = save_pos {
                    send_cmd(ImeUiCommand::SaveFloatingBarPos { x, y });
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let bar_rect = UI_STATE.with(|cell| {
                    if let Ok(mut b) = cell.try_borrow_mut() {
                        if let Some(ref mut st) = *b {
                            st.hide_bar_tooltip();
                            return Some(st.bar_card_screen_rect());
                        }
                    }
                    None
                });
                if let Some(r) = bar_rect {
                    send_cmd(ImeUiCommand::ShowFloatingBarMenu {
                        x: r.0,
                        y: r.1,
                        anchor_rect: Some(r),
                    });
                } else {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    send_cmd(ImeUiCommand::ShowFloatingBarMenu {
                        x: pt.x,
                        y: pt.y,
                        anchor_rect: None,
                    });
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn start_ime_ui_thread(initial_prefs: ImeUiPreferences, cmd_tx: Sender<ImeUiCommand>) {
        if let Ok(mut g) = cmd_sender().lock() {
            *g = Some(cmd_tx);
        }
        let _ = latest_event();
        let _ = latest_prefs();
        let _ = latest_voice();

        thread::spawn(move || unsafe {
            let Ok(d2d) = D2dContext::new() else {
                return;
            };
            let Ok(hinst) = GetModuleHandleW(None) else {
                return;
            };

            let cand_cls = w!("EchoImeCandidateWindow");
            let pill_cls = w!("EchoImeModePillWindow");
            let bar_cls = w!("EchoImeFloatingBarWindow");
            let tip_cls = w!("EchoImeBarTooltipWindow");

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
            register(cand_cls, cand_wnd_proc);
            register(pill_cls, pill_wnd_proc);
            register(bar_cls, bar_wnd_proc);
            register(tip_cls, tip_wnd_proc);

            let Ok(cand_hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                cand_cls,
                w!("EchoIME Candidates"),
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

            let Ok(pill_hwnd) = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT,
                pill_cls,
                w!("EchoIME Mode"),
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
                let _ = DestroyWindow(cand_hwnd);
                return;
            };

            let Ok(bar_hwnd) = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                bar_cls,
                w!("EchoIME Bar"),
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
                let _ = DestroyWindow(pill_hwnd);
                let _ = DestroyWindow(cand_hwnd);
                return;
            };

            let Ok(tip_hwnd) = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT,
                tip_cls,
                w!("EchoIME Tip"),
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
                let _ = DestroyWindow(bar_hwnd);
                let _ = DestroyWindow(pill_hwnd);
                let _ = DestroyWindow(cand_hwnd);
                return;
            };

            let mut st = UiThreadState {
                d2d,
                cand_hwnd,
                pill_hwnd,
                bar_hwnd,
                tip_hwnd,
                cand_surface: LayeredSurface::new(),
                pill_surface: LayeredSurface::new(),
                bar_surface: LayeredSurface::new(),
                tip_surface: LayeredSurface::new(),
                prefs: initial_prefs,
                system_dark: is_system_dark_mode(),
                ime_active: false,
                pending_hide_bar: false,
                last_event: None,
                last_status: ImeStatus {
                    is_simplified: true,
                    is_caps_lock: is_os_caps_lock_on(),
                    ..Default::default()
                },
                cand_scale: 1.0,
                cand_hits: Vec::new(),
                prev_rect: None,
                next_rect: None,
                cand_hover: CandHit::None,
                cand_tracking: false,
                pill_text: String::new(),
                pill_accent: PillAccent::Accent,
                pill_card_w: 38.0,
                pill_shown_at: None,
                pill_pos: (0, 0),
                pill_dpi: 96.0,
                caps_event_at: None,
                bar_x: 0,
                bar_y: 0,
                bar_dpi: 96.0,
                bar_scale: 1.0,
                bar_hover: BarHit::None,
                bar_tracking: false,
                bar_dragging: false,
                bar_drag_moved: false,
                bar_drag_start_cursor: POINT::default(),
                bar_drag_start_win: (0, 0),
                bar_down_hit: BarHit::None,
                bar_tooltip_hit: BarHit::None,
            };
            st.ensure_bar_initial_pos();
            st.render_floating_bar();

            CAND_HWND_RAW.store(cand_hwnd.0 as isize, Ordering::SeqCst);
            UI_STATE.with(|cell| {
                *cell.borrow_mut() = Some(st);
            });

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            CAND_HWND_RAW.store(0, Ordering::SeqCst);
        });
    }

    pub fn push_render_event(ev: UiRenderEvent) {
        if let Ok(mut g) = latest_event().lock() {
            *g = Some(ev);
        }
        let raw = CAND_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_ECHO_RENDER, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn update_preferences(prefs: ImeUiPreferences) {
        if let Ok(mut g) = latest_prefs().lock() {
            *g = Some(prefs);
        }
        let raw = CAND_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_ECHO_PREFS, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn set_voice_recording(recording: bool) {
        if let Ok(mut g) = latest_voice().lock() {
            *g = Some(recording);
        }
        let raw = CAND_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_ECHO_VOICE, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn shutdown_ime_ui() {
        let raw = CAND_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_ECHO_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[cfg(windows)]
pub use win_impl::{
    push_render_event, set_voice_recording, shutdown_ime_ui, start_ime_ui_thread,
    update_preferences,
};

#[cfg(not(windows))]
pub fn start_ime_ui_thread(_initial_prefs: ImeUiPreferences, _cmd_tx: Sender<ImeUiCommand>) {}

#[cfg(not(windows))]
pub fn push_render_event(_ev: UiRenderEvent) {}

#[cfg(not(windows))]
pub fn update_preferences(_prefs: ImeUiPreferences) {}

#[cfg(not(windows))]
pub fn set_voice_recording(_recording: bool) {}

#[cfg(not(windows))]
pub fn shutdown_ime_ui() {}
