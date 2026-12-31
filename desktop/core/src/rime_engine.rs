/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::ipc_protocol::{
    CaretRect, ImeCandidate, ImeContext, ImeStatus, IpcRequest, IpcResponse,
};
use crate::pinyin_corrector::{can_segment_valid_pinyin, repair_broken_pinyin};
use crate::reranker::{strip_echoime_meta, RerankerModel, SessionReranker};
use crate::rime_ffi::{
    cstr_to_string, LoadedRimeLib, RimeCandidateListIterator, RimeCommit, RimeContext,
    RimeSessionId, RimeStatus, RimeTraits, RIME_FALSE, RIME_TRUE,
};
use std::collections::HashMap;
use std::ffi::CString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct KeyProcessOutput {
    pub eaten: bool,
    pub commit: Option<String>,
    pub cursor_delta: i32,
    pub delete_before: u32,
    pub delete_next: bool,
    pub context: ImeContext,
    pub status: ImeStatus,
}

/// 平台无关输入法后端抽象，支持在无 `rime.dll` 的测试环境用 Mock 完整验证 IPC 路由。
pub trait ImeBackend {
    fn create_session(&mut self, app_name: &str) -> Result<(u64, ImeStatus), String>;
    fn destroy_session(&mut self, session_id: u64);
    fn has_session(&self, session_id: u64) -> bool;
    fn update_surrounding_context(&mut self, _session_id: u64, _left: &str, _right: &str) {}
    fn set_no_learn(&mut self, _session_id: u64, _no_learn: bool) {}
    fn context_tail_char(&self, _session_id: u64) -> Option<char> {
        None
    }
    fn process_key(&mut self, session_id: u64, keycode: i32, mask: i32) -> KeyProcessOutput;
    fn commit_composition(&mut self, session_id: u64) -> KeyProcessOutput;
    fn clear_composition(&mut self, session_id: u64) -> KeyProcessOutput;
    fn select_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput;
    fn delete_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput;
    fn delete_candidate_on_page(
        &mut self,
        session_id: u64,
        _page_no: usize,
        index: usize,
    ) -> KeyProcessOutput {
        self.delete_candidate(session_id, index)
    }
    fn highlight_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput;
    fn change_page(&mut self, session_id: u64, backward: bool) -> KeyProcessOutput;
    fn set_option(&mut self, session_id: u64, option: &str, value: bool) -> (ImeContext, ImeStatus);
    fn get_state(&mut self, session_id: u64) -> (ImeContext, ImeStatus);
}

#[derive(Debug, Clone)]
pub struct UiRenderEvent {
    pub session_id: u64,
    pub visible: bool,
    pub ime_active: bool,
    pub caret: CaretRect,
    pub context: ImeContext,
    pub status: ImeStatus,
    pub mode_badge: Option<String>,
}

/// 统一 IPC 路由器：维护活跃会话的光标位置、状态变化与 UI 渲染快照。
pub struct IpcRouter<B: ImeBackend> {
    backend: B,
    carets: HashMap<u64, CaretRect>,
    focused_session: Option<u64>,
    last_status: HashMap<u64, ImeStatus>,
    fallback_ascii_mode: bool,
    fallback_simplified: bool,
    fallback_ascii_punct: bool,
    fallback_caps_lock: Option<bool>,
    emoji_enabled: bool,
    auto_space_cn_en: bool,
    last_committed_char: HashMap<u64, char>,
    remember_app_mode: bool,
    per_app_ascii: HashMap<String, bool>,
    current_app_key: Option<String>,
}

const DEFAULT_ASCII_APPS: &[&str] = &[
    "windowsterminal.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "code.exe",
    "idea64.exe",
    "pycharm64.exe",
    "clion64.exe",
    "devenv.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
];

fn is_cjk_char(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

pub fn maybe_insert_cn_en_space(prev: Option<char>, commit: &str) -> String {
    if commit.is_empty() {
        return String::new();
    }
    let formatted = wowtype_core::autospace::format_cn_en_spacing(commit);
    let Some(p) = prev else {
        return formatted;
    };
    let Some(first) = formatted.chars().next() else {
        return String::new();
    };
    let need_space = (is_cjk_char(p) && first.is_ascii_alphanumeric())
        || (p.is_ascii_alphanumeric() && is_cjk_char(first));
    if need_space {
        format!(" {formatted}")
    } else {
        formatted
    }
}

impl<B: ImeBackend> IpcRouter<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            carets: HashMap::new(),
            focused_session: None,
            last_status: HashMap::new(),
            fallback_ascii_mode: false,
            fallback_simplified: true,
            fallback_ascii_punct: false,
            fallback_caps_lock: None,
            emoji_enabled: true,
            auto_space_cn_en: false,
            last_committed_char: HashMap::new(),
            remember_app_mode: true,
            per_app_ascii: HashMap::new(),
            current_app_key: None,
        }
    }

    pub fn set_remember_app_mode(&mut self, enabled: bool) {
        self.remember_app_mode = enabled;
    }

    pub fn record_current_app_ascii(&mut self, is_ascii: bool) {
        if !self.remember_app_mode {
            return;
        }
        if let Some(ref app) = self.current_app_key {
            self.per_app_ascii.insert(app.clone(), is_ascii);
        }
    }

    /// 切换前台应用时按应用名恢复上次记忆的中英文状态；终端/IDE 首次进入默认英文。
    pub fn sync_foreground_app(&mut self, session_id: u64, app_key: &str) -> Option<UiRenderEvent> {
        let key = app_key.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        self.current_app_key = Some(key.clone());
        if !self.remember_app_mode {
            return None;
        }
        let target_ascii = if let Some(&saved) = self.per_app_ascii.get(&key) {
            saved
        } else if DEFAULT_ASCII_APPS.contains(&key.as_str()) {
            self.per_app_ascii.insert(key, true);
            true
        } else {
            let cur = self
                .last_status
                .get(&session_id)
                .map(|s| s.is_ascii_mode)
                .unwrap_or(self.fallback_ascii_mode);
            self.per_app_ascii.insert(key, cur);
            return None;
        };
        let (context, mut status) = self.backend.set_option(session_id, "ascii_mode", target_ascii);
        status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
        self.last_status.insert(session_id, status.clone());
        self.fallback_ascii_mode = status.is_ascii_mode;
        let caret = self.carets.get(&session_id).copied().unwrap_or_default();
        Some(UiRenderEvent {
            session_id,
            visible: status.is_composing && !context.candidates.is_empty(),
            ime_active: self.focused_session.is_some(),
            caret,
            context,
            status,
            mode_badge: None,
        })
    }

    /// 删除指定候选页（或当前页）第 `index` 项的用户自造词/调频记录，并刷新候选列表。
    pub fn delete_candidate_on_current_page(
        &mut self,
        session_id: u64,
        page_no: Option<usize>,
        index: usize,
    ) -> Option<UiRenderEvent> {
        let mut out = match page_no {
            Some(p) => self.backend.delete_candidate_on_page(session_id, p, index),
            None => self.backend.delete_candidate(session_id, index),
        };
        out.status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
        self.last_status.insert(session_id, out.status.clone());
        let caret = self.carets.get(&session_id).copied().unwrap_or_default();
        Some(UiRenderEvent {
            session_id,
            visible: out.status.is_composing && !out.context.candidates.is_empty(),
            ime_active: self.focused_session.is_some(),
            caret,
            context: out.context,
            status: out.status,
            mode_badge: None,
        })
    }

    pub fn set_input_behavior(&mut self, emoji_enabled: bool, auto_space_cn_en: bool) {
        self.emoji_enabled = emoji_enabled;
        self.auto_space_cn_en = auto_space_cn_en;
        let sids: Vec<u64> = self.last_status.keys().copied().collect();
        for sid in sids {
            let _ = self.backend.set_option(sid, "emoji", emoji_enabled);
        }
        if let Some(sid) = self.focused_session {
            let _ = self.backend.set_option(sid, "emoji", emoji_enabled);
        }
    }

    fn apply_commit_spacing(&mut self, session_id: u64, commit: Option<String>) -> Option<String> {
        let text = commit?;
        if text.is_empty() {
            return Some(text);
        }
        let out = if self.auto_space_cn_en {
            let prev = self.last_committed_char.get(&session_id).copied();
            maybe_insert_cn_en_space(prev, &text)
        } else {
            text
        };
        if let Some(last) = out.chars().last() {
            self.last_committed_char.insert(session_id, last);
        }
        Some(out)
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    pub fn focused_session_id(&self) -> Option<u64> {
        self.focused_session
    }

    pub fn current_ascii_mode(&self) -> bool {
        if let Some(sid) = self.focused_session {
            if let Some(st) = self.last_status.get(&sid) {
                return st.is_ascii_mode;
            }
        }
        self.fallback_ascii_mode
    }

    fn detect_mode_badge(
        &mut self,
        session_id: u64,
        new_status: &ImeStatus,
        is_caps_down: bool,
    ) -> Option<String> {
        let caps_changed = is_caps_down && self.fallback_caps_lock != Some(new_status.is_caps_lock);
        let badge = if caps_changed {
            if new_status.is_caps_lock {
                Some("大写".to_string())
            } else {
                Some(if new_status.is_ascii_mode { "英" } else { "中" }.to_string())
            }
        } else {
            self.last_status.get(&session_id).and_then(|prev| {
                if prev.is_ascii_mode != new_status.is_ascii_mode {
                    Some(if new_status.is_ascii_mode { "英" } else { "中" }.to_string())
                } else if prev.is_simplified != new_status.is_simplified {
                    Some(if new_status.is_simplified { "简" } else { "繁" }.to_string())
                } else {
                    None
                }
            })
        };
        self.last_status.insert(session_id, new_status.clone());
        self.fallback_ascii_mode = new_status.is_ascii_mode;
        self.fallback_simplified = new_status.is_simplified;
        self.fallback_ascii_punct = new_status.is_ascii_punct;
        badge
    }

    /// 供悬浮状态栏调用：切换当前焦点会话（或全局回退态）的 `ascii_mode` / `simplification` / `ascii_punct`。
    pub fn toggle_option_focused(&mut self, option: &str) -> UiRenderEvent {
        if let Some(sid) = self.focused_session {
            let (_, cur_status) = self.backend.get_state(sid);
            let next_val = match option {
                "ascii_mode" => !cur_status.is_ascii_mode,
                "simplification" => !cur_status.is_simplified,
                "ascii_punct" => !cur_status.is_ascii_punct,
                _ => false,
            };
            let (_, ev) = self.handle(IpcRequest::SetOption {
                session_id: sid,
                option: option.to_string(),
                value: next_val,
            });
            if let Some(ev) = ev {
                return ev;
            }
        }
        let badge = match option {
            "ascii_mode" => {
                self.fallback_ascii_mode = !self.fallback_ascii_mode;
                Some(if self.fallback_ascii_mode { "英" } else { "中" }.to_string())
            }
            "simplification" => {
                self.fallback_simplified = !self.fallback_simplified;
                Some(if self.fallback_simplified { "简" } else { "繁" }.to_string())
            }
            "ascii_punct" => {
                self.fallback_ascii_punct = !self.fallback_ascii_punct;
                None
            }
            _ => None,
        };
        UiRenderEvent {
            session_id: 0,
            visible: false,
            ime_active: self.focused_session.is_some(),
            caret: CaretRect::default(),
            context: ImeContext::default(),
            status: ImeStatus {
                is_ascii_mode: self.fallback_ascii_mode,
                is_simplified: self.fallback_simplified,
                is_ascii_punct: self.fallback_ascii_punct,
                is_caps_lock: self.fallback_caps_lock.unwrap_or(false),
                ..Default::default()
            },
            mode_badge: badge,
        }
    }

    pub fn handle(&mut self, req: IpcRequest) -> (IpcResponse, Option<UiRenderEvent>) {
        match req {
            IpcRequest::StartSession { app_name } => match self.backend.create_session(&app_name) {
                Ok((session_id, mut status)) => {
                    let _ = self.backend.set_option(session_id, "emoji", self.emoji_enabled);
                    status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                    self.focused_session = Some(session_id);
                    self.last_status.insert(session_id, status.clone());
                    self.last_committed_char.remove(&session_id);
                    self.fallback_ascii_mode = status.is_ascii_mode;
                    self.fallback_simplified = status.is_simplified;
                    self.fallback_ascii_punct = status.is_ascii_punct;
                    (IpcResponse::Session { session_id, status }, None)
                }
                Err(message) => (IpcResponse::Error { message }, None),
            },
            IpcRequest::EndSession { session_id } => {
                self.backend.destroy_session(session_id);
                self.carets.remove(&session_id);
                self.last_status.remove(&session_id);
                self.last_committed_char.remove(&session_id);
                let ev = if self.focused_session == Some(session_id) {
                    self.focused_session = None;
                    Some(UiRenderEvent {
                        session_id,
                        visible: false,
                        ime_active: false,
                        caret: CaretRect::default(),
                        context: ImeContext::default(),
                        status: ImeStatus {
                            is_ascii_mode: self.fallback_ascii_mode,
                            is_simplified: self.fallback_simplified,
                            is_ascii_punct: self.fallback_ascii_punct,
                            is_caps_lock: self.fallback_caps_lock.unwrap_or(false),
                            ..Default::default()
                        },
                        mode_badge: None,
                    })
                } else {
                    None
                };
                (IpcResponse::Ok, ev)
            }
            IpcRequest::Echo { session_id } => (IpcResponse::Alive { session_id }, None),
            IpcRequest::ProcessKey {
                session_id,
                keycode,
                mask,
                has_surrounding,
                left_context,
                right_context,
                no_learn,
            } => {
                self.focused_session = Some(session_id);
                self.backend.set_no_learn(session_id, no_learn);
                if has_surrounding && !no_learn {
                    self.backend
                        .update_surrounding_context(session_id, &left_context, &right_context);
                }
                let mut out = self.backend.process_key(session_id, keycode, mask);
                // TSF key_event.cpp 遵循 X11 约定：VK_CAPITAL 按下时已对 kLockMask 取反（传翻转前状态），
                // 松开时传翻转后状态，因此按下时再异或一次得到翻转后的真实大写状态。
                let is_caps_down = keycode == 0xffe5 && (mask & 0x4000_0000) == 0;
                out.status.is_caps_lock = ((mask & 0x02) != 0) ^ is_caps_down;
                let commit = if no_learn || out.delete_before > 0 || out.cursor_delta != 0 {
                    if no_learn {
                        self.last_committed_char.remove(&session_id);
                    } else if let Some(ref text) = out.commit {
                        let ch_before = if out.cursor_delta < 0 {
                            let keep = text
                                .chars()
                                .count()
                                .saturating_sub(out.cursor_delta.unsigned_abs() as usize);
                            keep.checked_sub(1).and_then(|idx| text.chars().nth(idx))
                        } else {
                            text.chars().last()
                        };
                        if let Some(ch) = ch_before {
                            self.last_committed_char.insert(session_id, ch);
                        }
                    } else if out.cursor_delta > 0 {
                        let skipped = if has_surrounding {
                            right_context
                                .chars()
                                .nth((out.cursor_delta as usize).saturating_sub(1))
                        } else {
                            None
                        }
                        .or_else(|| self.backend.context_tail_char(session_id));
                        if let Some(ch) = skipped {
                            self.last_committed_char.insert(session_id, ch);
                        } else {
                            self.last_committed_char.remove(&session_id);
                        }
                    }
                    out.commit
                } else {
                    self.apply_commit_spacing(session_id, out.commit)
                };
                if no_learn {
                    self.last_committed_char.remove(&session_id);
                } else if !out.eaten && (mask & 0x4000_0000) == 0 {
                    // 含 Ctrl/Alt/Super 的组合快捷键（如 Ctrl+C/V/A）或导航/删除/回车键均重置自动空格记忆
                    if (mask & (0x04 | 0x08 | 0x40)) != 0 {
                        self.last_committed_char.remove(&session_id);
                    } else if (0x20..=0x7E).contains(&keycode) {
                        if let Some(ch) = char::from_u32(keycode as u32) {
                            self.last_committed_char.insert(session_id, ch);
                        }
                    } else if (0xFFB0..=0xFFB9).contains(&keycode) {
                        let ch = char::from(b'0' + (keycode - 0xFFB0) as u8);
                        self.last_committed_char.insert(session_id, ch);
                    } else if matches!(
                        keycode,
                        0xff08
                            | 0xff09
                            | 0xff0d
                            | 0xff1b
                            | 0xff50..=0xff57
                            | 0xff8d
                            | 0xff95..=0xff9f
                            | 0xffaa
                            | 0xffab
                            | 0xffad
                            | 0xffae
                            | 0xffaf
                            | 0xffff
                    ) {
                        self.last_committed_char.remove(&session_id);
                    }
                }
                let mode_badge = self.detect_mode_badge(session_id, &out.status, is_caps_down);
                self.fallback_caps_lock = Some(out.status.is_caps_lock);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let visible = out.status.is_composing
                    && (!out.context.preedit.is_empty() || !out.context.candidates.is_empty());
                let ev = UiRenderEvent {
                    session_id,
                    visible,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: out.context.clone(),
                    status: out.status.clone(),
                    mode_badge,
                };
                (
                    IpcResponse::KeyResult {
                        eaten: out.eaten,
                        commit,
                        cursor_delta: out.cursor_delta,
                        delete_before: out.delete_before,
                        delete_next: out.delete_next,
                        context: out.context,
                        status: out.status,
                    },
                    Some(ev),
                )
            }
            IpcRequest::CommitComposition { session_id } => {
                let mut out = self.backend.commit_composition(session_id);
                out.status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                let commit = self.apply_commit_spacing(session_id, out.commit);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let ev = UiRenderEvent {
                    session_id,
                    visible: false,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: out.context.clone(),
                    status: out.status.clone(),
                    mode_badge: None,
                };
                (
                    IpcResponse::KeyResult {
                        eaten: out.eaten,
                        commit,
                        cursor_delta: out.cursor_delta,
                        delete_before: out.delete_before,
                        delete_next: out.delete_next,
                        context: out.context,
                        status: out.status,
                    },
                    Some(ev),
                )
            }
            IpcRequest::ClearComposition { session_id } => {
                let mut out = self.backend.clear_composition(session_id);
                out.status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let ev = UiRenderEvent {
                    session_id,
                    visible: false,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: out.context.clone(),
                    status: out.status.clone(),
                    mode_badge: None,
                };
                (
                    IpcResponse::KeyResult {
                        eaten: out.eaten,
                        commit: out.commit,
                        cursor_delta: out.cursor_delta,
                        delete_before: out.delete_before,
                        delete_next: out.delete_next,
                        context: out.context,
                        status: out.status,
                    },
                    Some(ev),
                )
            }
            IpcRequest::SelectCandidate { session_id, index } => {
                let mut out = self.backend.select_candidate(session_id, index);
                out.status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                let commit = self.apply_commit_spacing(session_id, out.commit);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let visible = out.status.is_composing && !out.context.candidates.is_empty();
                let ev = UiRenderEvent {
                    session_id,
                    visible,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: out.context.clone(),
                    status: out.status.clone(),
                    mode_badge: None,
                };
                (
                    IpcResponse::KeyResult {
                        eaten: out.eaten,
                        commit,
                        cursor_delta: out.cursor_delta,
                        delete_before: out.delete_before,
                        delete_next: out.delete_next,
                        context: out.context,
                        status: out.status,
                    },
                    Some(ev),
                )
            }
            IpcRequest::HighlightCandidate { session_id, index } => {
                let mut out = self.backend.highlight_candidate(session_id, index);
                out.status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let visible = out.status.is_composing && !out.context.candidates.is_empty();
                let ev = UiRenderEvent {
                    session_id,
                    visible,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: out.context.clone(),
                    status: out.status.clone(),
                    mode_badge: None,
                };
                (
                    IpcResponse::KeyResult {
                        eaten: out.eaten,
                        commit: out.commit,
                        cursor_delta: out.cursor_delta,
                        delete_before: out.delete_before,
                        delete_next: out.delete_next,
                        context: out.context,
                        status: out.status,
                    },
                    Some(ev),
                )
            }
            IpcRequest::ChangePage {
                session_id,
                backward,
            } => {
                let mut out = self.backend.change_page(session_id, backward);
                out.status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let visible = out.status.is_composing && !out.context.candidates.is_empty();
                let ev = UiRenderEvent {
                    session_id,
                    visible,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: out.context.clone(),
                    status: out.status.clone(),
                    mode_badge: None,
                };
                (
                    IpcResponse::KeyResult {
                        eaten: out.eaten,
                        commit: out.commit,
                        cursor_delta: out.cursor_delta,
                        delete_before: out.delete_before,
                        delete_next: out.delete_next,
                        context: out.context,
                        status: out.status,
                    },
                    Some(ev),
                )
            }
            IpcRequest::FocusIn { session_id, .. } => {
                self.focused_session = Some(session_id);
                self.last_committed_char.remove(&session_id);
                let (context, mut status) = self.backend.get_state(session_id);
                status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                self.last_status.insert(session_id, status.clone());
                self.fallback_ascii_mode = status.is_ascii_mode;
                self.fallback_simplified = status.is_simplified;
                self.fallback_ascii_punct = status.is_ascii_punct;
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let ev = UiRenderEvent {
                    session_id,
                    visible: false,
                    ime_active: true,
                    caret,
                    context: context.clone(),
                    status: status.clone(),
                    mode_badge: None,
                };
                (IpcResponse::State { context, status }, Some(ev))
            }
            IpcRequest::FocusOut { session_id } => {
                self.last_committed_char.remove(&session_id);
                let ev = if self.focused_session == Some(session_id) {
                    self.focused_session = None;
                    Some(UiRenderEvent {
                        session_id,
                        visible: false,
                        ime_active: false,
                        caret: CaretRect::default(),
                        context: ImeContext::default(),
                        status: ImeStatus {
                            is_ascii_mode: self.fallback_ascii_mode,
                            is_simplified: self.fallback_simplified,
                            is_ascii_punct: self.fallback_ascii_punct,
                            is_caps_lock: self.fallback_caps_lock.unwrap_or(false),
                            ..Default::default()
                        },
                        mode_badge: None,
                    })
                } else {
                    None
                };
                (IpcResponse::Ok, ev)
            }
            IpcRequest::UpdateCaret {
                session_id,
                left,
                top,
                right,
                bottom,
            } => {
                let rect = CaretRect {
                    left,
                    top,
                    right,
                    bottom,
                };
                self.carets.insert(session_id, rect);
                let ev = if self.focused_session == Some(session_id) {
                    let (context, mut status) = self.backend.get_state(session_id);
                    status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                    let visible = status.is_composing
                        && (!context.preedit.is_empty() || !context.candidates.is_empty());
                    if visible {
                        Some(UiRenderEvent {
                            session_id,
                            visible: true,
                            ime_active: true,
                            caret: rect,
                            context,
                            status,
                            mode_badge: None,
                        })
                    } else {
                        None
                    }
                } else {
                    None
                };
                (IpcResponse::Ok, ev)
            }
            IpcRequest::SetOption {
                session_id,
                option,
                value,
            } => {
                let (context, mut status) = self.backend.set_option(session_id, &option, value);
                status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                let mode_badge = self.detect_mode_badge(session_id, &status, false);
                let caret = self.carets.get(&session_id).copied().unwrap_or_default();
                let visible = status.is_composing
                    && (!context.preedit.is_empty() || !context.candidates.is_empty());
                let ev = UiRenderEvent {
                    session_id,
                    visible,
                    ime_active: self.focused_session.is_some(),
                    caret,
                    context: context.clone(),
                    status: status.clone(),
                    mode_badge,
                };
                (IpcResponse::State { context, status }, Some(ev))
            }
            IpcRequest::ToggleOption { session_id, option } => {
                let (_, cur_status) = self.backend.get_state(session_id);
                let next_val = match option.as_str() {
                    "ascii_mode" => !cur_status.is_ascii_mode,
                    "simplification" => !cur_status.is_simplified,
                    "ascii_punct" => !cur_status.is_ascii_punct,
                    _ => false,
                };
                self.handle(IpcRequest::SetOption {
                    session_id,
                    option,
                    value: next_val,
                })
            }
            IpcRequest::ShowContextMenu { .. } => (IpcResponse::Ok, None),
            IpcRequest::GetStatus { session_id } => {
                let (context, mut status) = self.backend.get_state(session_id);
                status.is_caps_lock = self.fallback_caps_lock.unwrap_or(false);
                (IpcResponse::State { context, status }, None)
            }
        }
    }
}

/// 基于 `librime` C ABI 的多会话进程内 Rime 引擎（全程静默，无「算法维护」弹窗）。
pub struct EchoRimeEngine {
    lib: LoadedRimeLib,
    shared_data_dir: PathBuf,
    user_data_dir: PathBuf,
    log_dir: PathBuf,
    next_id: u64,
    sessions: HashMap<u64, RimeSessionId>,
    initialized: bool,
    reranker_model: Option<RerankerModel>,
    session_rerankers: HashMap<u64, SessionReranker>,
    promoted_override: HashMap<u64, (usize, ImeCandidate)>,
    typo_overlay: HashMap<u64, Vec<ImeCandidate>>,
    override_highlight: HashMap<u64, usize>,
    scratch_rime_sid: Option<RimeSessionId>,
}

impl EchoRimeEngine {
    pub fn start(
        dll_path: &Path,
        shared_data_dir: &Path,
        user_data_dir: &Path,
        log_dir: &Path,
    ) -> Result<Self, String> {
        let lib = LoadedRimeLib::load(dll_path)?;
        let mut engine = Self {
            lib,
            shared_data_dir: shared_data_dir.to_path_buf(),
            user_data_dir: user_data_dir.to_path_buf(),
            log_dir: log_dir.to_path_buf(),
            next_id: 1,
            sessions: HashMap::new(),
            initialized: false,
            reranker_model: None,
            session_rerankers: HashMap::new(),
            promoted_override: HashMap::new(),
            typo_overlay: HashMap::new(),
            override_highlight: HashMap::new(),
            scratch_rime_sid: None,
        };
        engine.init_rime(true, false)?;
        Ok(engine)
    }

    pub fn set_reranker_model(&mut self, model: Option<RerankerModel>) {
        self.reranker_model = model;
        self.session_rerankers.clear();
        self.promoted_override.clear();
        self.override_highlight.clear();
    }

    fn enable_meta_option(&self, rime_sid: RimeSessionId) {
        if let (Some(set_opt), Ok(name)) =
            (self.lib.api().set_option, CString::new("_echoime_meta"))
        {
            unsafe {
                set_opt(rime_sid, name.as_ptr(), RIME_TRUE);
            }
        }
    }

    fn ensure_scratch_session(&mut self) -> Option<RimeSessionId> {
        if !self.initialized {
            return None;
        }
        if let Some(sid) = self.scratch_rime_sid {
            return Some(sid);
        }
        let create = self.lib.api().create_session?;
        let sid = unsafe { create() };
        if sid != 0 {
            self.enable_meta_option(sid);
            self.scratch_rime_sid = Some(sid);
            Some(sid)
        } else {
            None
        }
    }

    /// 将当前会话已激活的纠错叠加或神经重排提升应用到 `ImeContext`（单一渲染真源，保证界面显示与空格上屏绝对一致）。
    fn apply_active_overrides(
        &self,
        session_id: u64,
        status: &ImeStatus,
        ctx: &mut ImeContext,
    ) {
        if !status.is_composing
            || status.is_ascii_mode
            || ctx.page_no != 0
            || ctx.candidates.is_empty()
        {
            return;
        }
        let max_len = ctx.page_size.max(5).max(ctx.candidates.len());
        if let Some(overlay) = self.typo_overlay.get(&session_id) {
            if !overlay.is_empty() {
                let mut merged = overlay.clone();
                merged.extend(ctx.candidates.iter().cloned());
                merged.truncate(max_len);
                ctx.candidates = merged;
                if let Some(&hl) = self.override_highlight.get(&session_id) {
                    if hl < ctx.candidates.len() {
                        ctx.highlighted_index = hl;
                    }
                }
            }
            return;
        }
        if let Some((promoted_idx, promoted_cand)) = self.promoted_override.get(&session_id) {
            if *promoted_idx < ctx.candidates.len() {
                ctx.candidates.remove(*promoted_idx);
                ctx.candidates.insert(0, promoted_cand.clone());
                ctx.candidates.truncate(max_len);
                if let Some(&hl) = self.override_highlight.get(&session_id) {
                    if hl < ctx.candidates.len() {
                        ctx.highlighted_index = hl;
                    }
                }
            }
        }
    }

    fn get_raw_input(&self, sid: RimeSessionId) -> String {
        let Some(get_input) = self.lib.api().get_input else {
            return String::new();
        };
        unsafe { cstr_to_string(get_input(sid)) }
    }

    fn record_commit_context(&mut self, session_id: u64, commit: &Option<String>) {
        if let Some(ref text) = commit {
            if let Some(rr) = self.session_rerankers.get_mut(&session_id) {
                rr.push_commit(text);
            }
        }
    }

    /// 对当前第 0 页组合候选执行两道严格门控增强：
    /// 1. 若为 `rime_ice` 且输入无法切分为合法拼音音节，走 `pinyin_corrector` 临时查询修复候选；
    /// 2. 否则若已加载 `chinese-ime-lm` 重排模型，按 `echoime_meta.lua` 提供的精确元数据执行门控重排。
    fn enhance_context(
        &mut self,
        session_id: u64,
        sid: RimeSessionId,
        status: &ImeStatus,
        ctx: &mut ImeContext,
        first_meta: Option<(bool, bool)>,
    ) {
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);

        if !status.is_composing
            || status.is_ascii_mode
            || ctx.page_no != 0
            || ctx.candidates.is_empty()
        {
            return;
        }

        // Gate 1: 严格零误伤邻键/错序纠错（仅 rime_ice 全拼、Rime 首选未覆盖全段且输入破损时触发）
        if status.schema_id == "rime_ice" {
            let raw = self.get_raw_input(sid);
            let exact_english_hit = ctx.candidates[0].text.eq_ignore_ascii_case(&raw);
            let top_covers_whole = match first_meta {
                Some((ans, dict)) => ans && dict,
                None => {
                    let segs = ctx.preedit.split_whitespace().count();
                    let top_text = &ctx.candidates[0].text;
                    segs > 0
                        && top_text.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                        && top_text.chars().count() >= segs
                }
            };
            if !top_covers_whole && !exact_english_hit && !can_segment_valid_pinyin(&raw) {
                let repairs = repair_broken_pinyin(&raw);
                if !repairs.is_empty() {
                    if let Some(scratch_sid) = self.ensure_scratch_session() {
                        let mut overlay: Vec<ImeCandidate> = Vec::new();
                        for rep in repairs {
                            if let (Some(set_in), Ok(c_rep)) =
                                (self.lib.api().set_input, CString::new(rep.as_str()))
                            {
                                unsafe {
                                    set_in(scratch_sid, c_rep.as_ptr());
                                }
                                let (s_ctx, s_meta) = self.read_context_with_first_meta(scratch_sid);
                                if let Some(clear) = self.lib.api().clear_composition {
                                    unsafe {
                                        clear(scratch_sid);
                                    }
                                }
                                if let Some(top) = s_ctx.candidates.first() {
                                    let is_cjk = top
                                        .text
                                        .chars()
                                        .all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
                                        && !top.text.is_empty();
                                    let is_real_dict_hit = match s_meta {
                                        Some((ans, dict)) => ans && dict,
                                        None => {
                                            let segs = s_ctx.preedit.split_whitespace().count();
                                            segs >= 2 && top.text.chars().count() == segs
                                        }
                                    };
                                    let dup_existing = ctx.candidates[0].text == top.text
                                        || overlay.iter().any(|o| o.text == top.text);
                                    if is_cjk && is_real_dict_hit && !dup_existing {
                                        let hint = if s_ctx.preedit.is_empty() {
                                            rep.clone()
                                        } else {
                                            s_ctx.preedit
                                        };
                                        overlay.push(ImeCandidate {
                                            text: top.text.clone(),
                                            comment: format!("纠错: {hint}"),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                        }
                        if !overlay.is_empty() {
                            self.typo_overlay.insert(session_id, overlay);
                            self.apply_active_overrides(session_id, status, ctx);
                            return;
                        }
                    }
                }
            }
        }

        // Gate 2: chinese-ime-lm 门控神经重排（需已加载模型且 echoime_meta.lua 提供精确元数据）
        let Some(ref model) = self.reranker_model else {
            return;
        };
        let (Some(iter_begin), Some(iter_next), Some(iter_end)) = (
            self.lib.api().candidate_list_begin,
            self.lib.api().candidate_list_next,
            self.lib.api().candidate_list_end,
        ) else {
            return;
        };

        let mut iter = RimeCandidateListIterator {
            ptr: std::ptr::null_mut(),
            index: 0,
            candidate: crate::rime_ffi::RimeCandidate {
                text: std::ptr::null_mut(),
                comment: std::ptr::null_mut(),
                reserved: std::ptr::null_mut(),
            },
        };
        let page_len = ctx.candidates.len();
        let mut meta_cands: Vec<(String, String, bool, bool)> = Vec::new();
        if unsafe { iter_begin(sid, &mut iter) == RIME_TRUE } {
            while meta_cands.len() < page_len && unsafe { iter_next(&mut iter) == RIME_TRUE } {
                let text = unsafe { cstr_to_string(iter.candidate.text) };
                let raw_comment = unsafe { cstr_to_string(iter.candidate.comment) };
                let (clean_comment, meta) = strip_echoime_meta(&raw_comment);
                let Some((ans, dict)) = meta else {
                    unsafe { iter_end(&mut iter) };
                    return;
                };
                meta_cands.push((text, clean_comment, ans, dict));
            }
            unsafe { iter_end(&mut iter) };
        }
        if meta_cands.len() < 2 {
            return;
        }
        let rr = self
            .session_rerankers
            .entry(session_id)
            .or_insert_with(|| model.new_session());
        let facts: Vec<(String, bool, bool)> = meta_cands
            .iter()
            .map(|(t, _, ans, dict)| (t.clone(), *ans, *dict))
            .collect();
        if let Some(promoted) = rr.best_promotion(&facts) {
            if promoted > 0 && promoted < page_len {
                let (p_text, p_comment, _, _) = &meta_cands[promoted];
                let promoted_cand = ImeCandidate {
                    text: p_text.clone(),
                    comment: p_comment.clone(),
                    ..Default::default()
                };
                self.promoted_override
                    .insert(session_id, (promoted, promoted_cand));
                self.apply_active_overrides(session_id, status, ctx);
            }
        }
    }

    fn init_rime(&mut self, call_setup: bool, full_check: bool) -> Result<(), String> {
        let _ = std::fs::create_dir_all(&self.shared_data_dir);
        let _ = std::fs::create_dir_all(&self.user_data_dir);
        let _ = std::fs::create_dir_all(&self.log_dir);

        let shared_c = CString::new(self.shared_data_dir.to_string_lossy().as_bytes())
            .map_err(|e| format!("shared_data_dir 无效：{e}"))?;
        let user_c = CString::new(self.user_data_dir.to_string_lossy().as_bytes())
            .map_err(|e| format!("user_data_dir 无效：{e}"))?;
        let log_c = CString::new(self.log_dir.to_string_lossy().as_bytes())
            .map_err(|e| format!("log_dir 无效：{e}"))?;
        let dist_name = CString::new("EchoIME").unwrap();
        let dist_code = CString::new("EchoIME").unwrap();
        let dist_ver = CString::new("0.4.0").unwrap();
        let app_name = CString::new("rime.echoime").unwrap();

        let mut traits = RimeTraits {
            shared_data_dir: shared_c.as_ptr(),
            user_data_dir: user_c.as_ptr(),
            distribution_name: dist_name.as_ptr(),
            distribution_code_name: dist_code.as_ptr(),
            distribution_version: dist_ver.as_ptr(),
            app_name: app_name.as_ptr(),
            min_log_level: 2, // ERROR 及以上才写日志
            log_dir: log_c.as_ptr(),
            ..Default::default()
        };

        let api = self.lib.api();
        let Some(init) = api.initialize else {
            return Err("librime 缺少 initialize 接口".to_string());
        };
        unsafe {
            if call_setup {
                if let Some(setup) = api.setup {
                    setup(&mut traits);
                }
            }
            init(&mut traits);
            if let Some(start_maint) = api.start_maintenance {
                if start_maint(if full_check { RIME_TRUE } else { RIME_FALSE }) == RIME_TRUE {
                    if let Some(join) = api.join_maintenance_thread {
                        join();
                    }
                }
            }
        }
        self.initialized = true;
        Ok(())
    }

    /// 进程内真静默词库同步：直接调用 `librime.sync_user_data()`，不弹任何系统气泡。
    pub fn sync_user_data_silent(&mut self) -> Result<(), String> {
        if !self.initialized {
            return Err("librime 尚未初始化".to_string());
        }
        let api = self.lib.api();
        let Some(sync_fn) = api.sync_user_data else {
            return Err("librime 未提供 sync_user_data 接口".to_string());
        };
        let ok = unsafe { sync_fn() == RIME_TRUE };
        if ok {
            Ok(())
        } else {
            Err("librime sync_user_data 返回失败".to_string())
        }
    }

    /// 进程内真静默重新部署，自动重建活跃会话。
    pub fn deploy_silent(&mut self) -> Result<(), String> {
        let api = self.lib.api();
        if api.initialize.is_none() {
            return Err("librime 缺少 initialize 接口，放弃重新部署".to_string());
        }
        // 在 finalize 前先验证目录路径参数，避免中途失败导致引擎不可用
        let _ = CString::new(self.shared_data_dir.to_string_lossy().as_bytes())
            .map_err(|e| format!("shared_data_dir 无效：{e}"))?;
        let _ = CString::new(self.user_data_dir.to_string_lossy().as_bytes())
            .map_err(|e| format!("user_data_dir 无效：{e}"))?;
        let _ = CString::new(self.log_dir.to_string_lossy().as_bytes())
            .map_err(|e| format!("log_dir 无效：{e}"))?;

        let old_keys: Vec<u64> = self.sessions.keys().copied().collect();
        if self.initialized {
            unsafe {
                if let Some(clean) = api.cleanup_all_sessions {
                    clean();
                }
                if let Some(fin) = api.finalize {
                    fin();
                }
            }
            self.initialized = false;
        }
        self.sessions.clear();
        self.scratch_rime_sid = None;
        self.promoted_override.clear();
        self.typo_overlay.clear();
        self.override_highlight.clear();
        if let Err(e) = self.init_rime(false, true) {
            let _ = self.init_rime(false, false);
            return Err(e);
        }
        for id in old_keys {
            if let Some(create) = self.lib.api().create_session {
                let rime_sid = unsafe { create() };
                if rime_sid != 0 {
                    self.enable_meta_option(rime_sid);
                    self.sessions.insert(id, rime_sid);
                }
            }
        }
        Ok(())
    }

    pub fn version(&self) -> String {
        if let Some(get_ver) = self.lib.api().get_version {
            unsafe { cstr_to_string(get_ver()) }
        } else {
            "unknown".to_string()
        }
    }

    fn resolve_or_create_rime_session(&mut self, session_id: u64) -> Option<RimeSessionId> {
        if !self.initialized {
            return None;
        }
        if let Some(&sid) = self.sessions.get(&session_id) {
            if let Some(find) = self.lib.api().find_session {
                if unsafe { find(sid) == RIME_TRUE } {
                    return Some(sid);
                }
            } else {
                return Some(sid);
            }
        }
        let create = self.lib.api().create_session?;
        let sid = unsafe { create() };
        if sid != 0 {
            self.enable_meta_option(sid);
            self.sessions.insert(session_id, sid);
            Some(sid)
        } else {
            None
        }
    }

    fn read_commit(&self, sid: RimeSessionId) -> Option<String> {
        let api = self.lib.api();
        let get_commit = api.get_commit?;
        let mut commit = RimeCommit::default();
        let has = unsafe { get_commit(sid, &mut commit) == RIME_TRUE };
        let text = if has && !commit.text.is_null() {
            let s = unsafe { cstr_to_string(commit.text) };
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        } else {
            None
        };
        if let Some(free_commit) = api.free_commit {
            unsafe {
                free_commit(&mut commit);
            }
        }
        text
    }

    fn read_context(&self, sid: RimeSessionId) -> ImeContext {
        self.read_context_with_first_meta(sid).0
    }

    fn read_context_with_first_meta(&self, sid: RimeSessionId) -> (ImeContext, Option<(bool, bool)>) {
        let api = self.lib.api();
        let Some(get_context) = api.get_context else {
            return (ImeContext::default(), None);
        };
        let mut ctx = RimeContext::default();
        let ok = unsafe { get_context(sid, &mut ctx) == RIME_TRUE };
        let mut out = ImeContext::default();
        let mut first_meta = None;
        if ok {
            out.preedit = unsafe { cstr_to_string(ctx.composition.preedit) };
            out.caret_pos = ctx.composition.cursor_pos.max(0) as usize;
            out.sel_start = ctx.composition.sel_start.max(0) as usize;
            out.sel_end = ctx.composition.sel_end.max(0) as usize;

            out.page_size = ctx.menu.page_size.max(0) as usize;
            out.page_no = ctx.menu.page_no.max(0) as usize;
            out.is_last_page = ctx.menu.is_last_page == RIME_TRUE;
            out.highlighted_index = ctx.menu.highlighted_candidate_index.max(0) as usize;

            let n = ctx.menu.num_candidates.max(0) as usize;
            if n > 0 && !ctx.menu.candidates.is_null() {
                out.candidates.reserve(n);
                for i in 0..n {
                    let cand = unsafe { &*ctx.menu.candidates.add(i) };
                    let raw_comment = unsafe { cstr_to_string(cand.comment) };
                    let (clean_comment, meta) = strip_echoime_meta(&raw_comment);
                    if i == 0 {
                        first_meta = meta;
                    }
                    out.candidates.push(ImeCandidate {
                        text: unsafe { cstr_to_string(cand.text) },
                        comment: clean_comment,
                        ..Default::default()
                    });
                }
            }
            if n > 0 && !ctx.select_labels.is_null() {
                out.select_labels.reserve(n);
                for i in 0..n {
                    let lbl = unsafe { *ctx.select_labels.add(i) };
                    out.select_labels.push(unsafe { cstr_to_string(lbl) });
                }
            }
        }
        if let Some(free_ctx) = api.free_context {
            unsafe {
                free_ctx(&mut ctx);
            }
        }
        (out, first_meta)
    }

    fn read_status(&self, sid: RimeSessionId) -> ImeStatus {
        let api = self.lib.api();
        let Some(get_status) = api.get_status else {
            return ImeStatus::default();
        };
        let mut st = RimeStatus::default();
        let ok = unsafe { get_status(sid, &mut st) == RIME_TRUE };
        let mut out = ImeStatus::default();
        if ok {
            out.schema_id = unsafe { cstr_to_string(st.schema_id) };
            out.schema_name = unsafe { cstr_to_string(st.schema_name) };
            out.is_disabled = st.is_disabled == RIME_TRUE;
            out.is_composing = st.is_composing == RIME_TRUE;
            out.is_ascii_mode = st.is_ascii_mode == RIME_TRUE;
            out.is_full_shape = st.is_full_shape == RIME_TRUE;
            out.is_simplified = st.is_simplified == RIME_TRUE;
            out.is_ascii_punct = st.is_ascii_punct == RIME_TRUE;
            // 雾凇拼音及其双拼衍生方案使用 traditionalization（false=简, true=繁）而非 simplification
            if out.schema_id == "rime_ice" || out.schema_id.starts_with("double_pinyin") {
                if let (Some(get_opt), Ok(opt_c)) =
                    (api.get_option, CString::new("traditionalization"))
                {
                    let is_trad = unsafe { get_opt(sid, opt_c.as_ptr()) == RIME_TRUE };
                    out.is_simplified = !is_trad;
                }
            }
        }
        if let Some(free_st) = api.free_status {
            unsafe {
                free_st(&mut st);
            }
        }
        out
    }
}

impl Drop for EchoRimeEngine {
    fn drop(&mut self) {
        if self.initialized {
            let api = self.lib.api();
            unsafe {
                if let Some(clean) = api.cleanup_all_sessions {
                    clean();
                }
                if let Some(fin) = api.finalize {
                    fin();
                }
            }
            self.initialized = false;
        }
    }
}

impl ImeBackend for EchoRimeEngine {
    fn create_session(&mut self, _app_name: &str) -> Result<(u64, ImeStatus), String> {
        if !self.initialized {
            return Err("librime 尚未初始化".to_string());
        }
        let create = self
            .lib
            .api()
            .create_session
            .ok_or_else(|| "librime 缺少 create_session".to_string())?;
        let rime_sid = unsafe { create() };
        if rime_sid == 0 {
            return Err("librime create_session 返回 0".to_string());
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.enable_meta_option(rime_sid);
        self.sessions.insert(id, rime_sid);
        let status = self.read_status(rime_sid);
        Ok((id, status))
    }

    fn destroy_session(&mut self, session_id: u64) {
        self.session_rerankers.remove(&session_id);
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);
        if let Some(rime_sid) = self.sessions.remove(&session_id) {
            if self.initialized {
                if let Some(destroy) = self.lib.api().destroy_session {
                    unsafe {
                        destroy(rime_sid);
                    }
                }
            }
        }
    }

    fn has_session(&self, session_id: u64) -> bool {
        self.sessions.contains_key(&session_id)
    }

    fn process_key(&mut self, session_id: u64, keycode: i32, mask: i32) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };

        const IGNORED_LOCK_MASKS: i32 = (1 << 1) | (1 << 4);
        let has_override = self.typo_overlay.contains_key(&session_id)
            || self.promoted_override.contains_key(&session_id);
        if has_override && (mask & !IGNORED_LOCK_MASKS) == 0 {
            let ui_idx = if keycode == 0x20 {
                Some(self.override_highlight.get(&session_id).copied().unwrap_or(0))
            } else if (0x31..=0x39).contains(&keycode) {
                Some((keycode - 0x31) as usize)
            } else {
                None
            };
            if let Some(idx) = ui_idx {
                return self.select_candidate(session_id, idx);
            }
        }

        let eaten = self
            .lib
            .api()
            .process_key
            .map(|f| unsafe { f(sid, keycode, mask) == RIME_TRUE })
            .unwrap_or(false);
        let commit = self.read_commit(sid);
        self.record_commit_context(session_id, &commit);
        let (mut context, first_meta) = self.read_context_with_first_meta(sid);
        let status = self.read_status(sid);
        self.enhance_context(session_id, sid, &status, &mut context, first_meta);
        KeyProcessOutput {
            eaten,
            commit,
            context,
            status,
            ..Default::default()
        }
    }

    fn commit_composition(&mut self, session_id: u64) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);
        let eaten = self
            .lib
            .api()
            .commit_composition
            .map(|f| unsafe { f(sid) == RIME_TRUE })
            .unwrap_or(false);
        let commit = self.read_commit(sid);
        self.record_commit_context(session_id, &commit);
        let context = self.read_context(sid);
        let status = self.read_status(sid);
        KeyProcessOutput {
            eaten,
            commit,
            context,
            status,
            ..Default::default()
        }
    }

    fn clear_composition(&mut self, session_id: u64) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);
        if let Some(clear) = self.lib.api().clear_composition {
            unsafe {
                clear(sid);
            }
        }
        let context = self.read_context(sid);
        let status = self.read_status(sid);
        KeyProcessOutput {
            eaten: true,
            commit: None,
            context,
            status,
            ..Default::default()
        }
    }

    fn select_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };

        if self.typo_overlay.contains_key(&session_id) {
            let mut preview_ctx = self.read_context(sid);
            let status = self.read_status(sid);
            self.apply_active_overrides(session_id, &status, &mut preview_ctx);
            if index >= preview_ctx.candidates.len() {
                return KeyProcessOutput {
                    eaten: false,
                    commit: None,
                    context: preview_ctx,
                    status,
                    ..Default::default()
                };
            }
            let overlay = self.typo_overlay.remove(&session_id).unwrap();
            self.override_highlight.remove(&session_id);
            if index < overlay.len() {
                let chosen = overlay[index].text.clone();
                if let Some(clear) = self.lib.api().clear_composition {
                    unsafe {
                        clear(sid);
                    }
                }
                let commit = Some(chosen);
                self.record_commit_context(session_id, &commit);
                let context = self.read_context(sid);
                let status = self.read_status(sid);
                return KeyProcessOutput {
                    eaten: true,
                    commit,
                    context,
                    status,
                    ..Default::default()
                };
            }
            let rime_idx = index - overlay.len();
            let eaten = self
                .lib
                .api()
                .select_candidate_on_current_page
                .map(|f| unsafe { f(sid, rime_idx) == RIME_TRUE })
                .unwrap_or(false);
            let commit = self.read_commit(sid);
            self.record_commit_context(session_id, &commit);
            let (mut context, first_meta) = self.read_context_with_first_meta(sid);
            let status = self.read_status(sid);
            self.enhance_context(session_id, sid, &status, &mut context, first_meta);
            return KeyProcessOutput {
                eaten,
                commit,
                context,
                status,
                ..Default::default()
            };
        }

        if self.promoted_override.contains_key(&session_id) {
            let mut preview_ctx = self.read_context(sid);
            let status = self.read_status(sid);
            self.apply_active_overrides(session_id, &status, &mut preview_ctx);
            if index >= preview_ctx.candidates.len() {
                return KeyProcessOutput {
                    eaten: false,
                    commit: None,
                    context: preview_ctx,
                    status,
                    ..Default::default()
                };
            }
            let (promoted, _) = self.promoted_override.remove(&session_id).unwrap();
            self.override_highlight.remove(&session_id);
            let target_page_idx = if index == 0 {
                promoted
            } else if index <= promoted {
                index - 1
            } else {
                index
            };
            let eaten = self
                .lib
                .api()
                .select_candidate_on_current_page
                .map(|f| unsafe { f(sid, target_page_idx) == RIME_TRUE })
                .unwrap_or(false);
            let commit = self.read_commit(sid);
            self.record_commit_context(session_id, &commit);
            let (mut context, first_meta) = self.read_context_with_first_meta(sid);
            let status = self.read_status(sid);
            self.enhance_context(session_id, sid, &status, &mut context, first_meta);
            return KeyProcessOutput {
                eaten,
                commit,
                context,
                status,
                ..Default::default()
            };
        }

        let eaten = self
            .lib
            .api()
            .select_candidate_on_current_page
            .map(|f| unsafe { f(sid, index) == RIME_TRUE })
            .unwrap_or(false);
        let commit = self.read_commit(sid);
        self.record_commit_context(session_id, &commit);
        let (mut context, first_meta) = self.read_context_with_first_meta(sid);
        let status = self.read_status(sid);
        self.enhance_context(session_id, sid, &status, &mut context, first_meta);
        KeyProcessOutput {
            eaten,
            commit,
            context,
            status,
            ..Default::default()
        }
    }

    fn delete_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);
        let eaten = self
            .lib
            .api()
            .delete_candidate_on_current_page
            .map(|f| unsafe { f(sid, index) == RIME_TRUE })
            .unwrap_or(false);
        let context = self.read_context(sid);
        let status = self.read_status(sid);
        KeyProcessOutput {
            eaten,
            commit: None,
            context,
            status,
            ..Default::default()
        }
    }

    fn highlight_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };
        let has_override = self.typo_overlay.contains_key(&session_id)
            || self.promoted_override.contains_key(&session_id);
        if has_override {
            let mut context = self.read_context(sid);
            let status = self.read_status(sid);
            self.apply_active_overrides(session_id, &status, &mut context);
            let eaten = if index < context.candidates.len() {
                self.override_highlight.insert(session_id, index);
                context.highlighted_index = index;
                true
            } else {
                false
            };
            return KeyProcessOutput {
                eaten,
                commit: None,
                context,
                status,
                ..Default::default()
            };
        }
        let eaten = self
            .lib
            .api()
            .highlight_candidate_on_current_page
            .map(|f| unsafe { f(sid, index) == RIME_TRUE })
            .unwrap_or(false);
        let context = self.read_context(sid);
        let status = self.read_status(sid);
        KeyProcessOutput {
            eaten,
            commit: None,
            context,
            status,
            ..Default::default()
        }
    }

    fn change_page(&mut self, session_id: u64, backward: bool) -> KeyProcessOutput {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return KeyProcessOutput::default();
        };
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);
        let eaten = self
            .lib
            .api()
            .change_page
            .map(|f| unsafe { f(sid, if backward { RIME_TRUE } else { RIME_FALSE }) == RIME_TRUE })
            .unwrap_or(false);
        let context = self.read_context(sid);
        let status = self.read_status(sid);
        KeyProcessOutput {
            eaten,
            commit: None,
            context,
            status,
            ..Default::default()
        }
    }

    fn set_option(&mut self, session_id: u64, option: &str, value: bool) -> (ImeContext, ImeStatus) {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return (ImeContext::default(), ImeStatus::default());
        };
        self.promoted_override.remove(&session_id);
        self.typo_overlay.remove(&session_id);
        self.override_highlight.remove(&session_id);
        if let (Some(set_opt), Ok(opt_c)) = (self.lib.api().set_option, CString::new(option)) {
            unsafe {
                set_opt(sid, opt_c.as_ptr(), if value { RIME_TRUE } else { RIME_FALSE });
            }
            if option == "simplification" {
                let st = self.read_status(sid);
                if st.schema_id == "rime_ice" || st.schema_id.starts_with("double_pinyin") {
                    if let Ok(trad_c) = CString::new("traditionalization") {
                        unsafe {
                            set_opt(
                                sid,
                                trad_c.as_ptr(),
                                if value { RIME_FALSE } else { RIME_TRUE },
                            );
                        }
                    }
                }
            }
        }
        (self.read_context(sid), self.read_status(sid))
    }

    fn get_state(&mut self, session_id: u64) -> (ImeContext, ImeStatus) {
        let Some(sid) = self.resolve_or_create_rime_session(session_id) else {
            return (ImeContext::default(), ImeStatus::default());
        };
        let mut context = self.read_context(sid);
        let status = self.read_status(sid);
        self.apply_active_overrides(session_id, &status, &mut context);
        (context, status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockBackend {
        preedit: String,
        ascii_mode: bool,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                preedit: String::new(),
                ascii_mode: false,
            }
        }
        fn make_state(&self) -> (ImeContext, ImeStatus) {
            let composing = !self.preedit.is_empty();
            let cands = if self.preedit == "nihao" {
                vec![
                    ImeCandidate {
                        text: "你好".into(),
                        comment: String::new(),
                        ..Default::default()
                    },
                    ImeCandidate {
                        text: "拟好".into(),
                        comment: String::new(),
                        ..Default::default()
                    },
                ]
            } else {
                vec![]
            };
            (
                ImeContext {
                    preedit: self.preedit.clone(),
                    caret_pos: self.preedit.len(),
                    candidates: cands,
                    page_size: 5,
                    ..Default::default()
                },
                ImeStatus {
                    schema_id: "rime_ice".into(),
                    schema_name: "雾凇拼音".into(),
                    is_composing: composing,
                    is_ascii_mode: self.ascii_mode,
                    ..Default::default()
                },
            )
        }
    }

    impl ImeBackend for MockBackend {
        fn create_session(&mut self, _app_name: &str) -> Result<(u64, ImeStatus), String> {
            Ok((1, self.make_state().1))
        }
        fn destroy_session(&mut self, _session_id: u64) {
            self.preedit.clear();
        }
        fn has_session(&self, session_id: u64) -> bool {
            session_id == 1
        }
        fn process_key(&mut self, _session_id: u64, keycode: i32, _mask: i32) -> KeyProcessOutput {
            if let Some(ch) = char::from_u32(keycode as u32) {
                if ch.is_ascii_alphabetic() {
                    self.preedit.push(ch);
                    let (context, status) = self.make_state();
                    return KeyProcessOutput {
                        eaten: true,
                        commit: None,
                        context,
                        status,
                        ..Default::default()
                    };
                }
            }
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: false,
                commit: None,
                context,
                status,
                ..Default::default()
            }
        }
        fn commit_composition(&mut self, _session_id: u64) -> KeyProcessOutput {
            let text = std::mem::take(&mut self.preedit);
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: true,
                commit: if text.is_empty() { None } else { Some(text) },
                context,
                status,
                ..Default::default()
            }
        }
        fn clear_composition(&mut self, _session_id: u64) -> KeyProcessOutput {
            self.preedit.clear();
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: true,
                commit: None,
                context,
                status,
                ..Default::default()
            }
        }
        fn select_candidate(&mut self, _session_id: u64, index: usize) -> KeyProcessOutput {
            let (ctx, _) = self.make_state();
            let chosen = ctx.candidates.get(index).map(|c| c.text.clone());
            self.preedit.clear();
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: chosen.is_some(),
                commit: chosen,
                context,
                status,
                ..Default::default()
            }
        }
        fn delete_candidate(&mut self, _session_id: u64, _index: usize) -> KeyProcessOutput {
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: true,
                commit: None,
                context,
                status,
                ..Default::default()
            }
        }
        fn highlight_candidate(&mut self, _session_id: u64, _index: usize) -> KeyProcessOutput {
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: true,
                commit: None,
                context,
                status,
                ..Default::default()
            }
        }
        fn change_page(&mut self, _session_id: u64, _backward: bool) -> KeyProcessOutput {
            let (context, status) = self.make_state();
            KeyProcessOutput {
                eaten: true,
                commit: None,
                context,
                status,
                ..Default::default()
            }
        }
        fn set_option(
            &mut self,
            _session_id: u64,
            option: &str,
            value: bool,
        ) -> (ImeContext, ImeStatus) {
            if option == "ascii_mode" {
                self.ascii_mode = value;
            }
            self.make_state()
        }
        fn get_state(&mut self, _session_id: u64) -> (ImeContext, ImeStatus) {
            self.make_state()
        }
    }

    #[test]
    fn ipc_router_drives_session_key_caret_and_select() {
        let mut router = IpcRouter::new(MockBackend::new());
        let (resp, _) = router.handle(IpcRequest::StartSession {
            app_name: "notepad.exe".into(),
        });
        let sid = match resp {
            IpcResponse::Session { session_id, .. } => session_id,
            other => panic!("unexpected {other:?}"),
        };

        router.handle(IpcRequest::UpdateCaret {
            session_id: sid,
            left: 100,
            top: 200,
            right: 102,
            bottom: 224,
        });

        let mut last_ev = None;
        for ch in "nihao".chars() {
            let (_, ev) = router.handle(IpcRequest::ProcessKey {
                session_id: sid,
                keycode: ch as i32,
                mask: 0,
                has_surrounding: false,
                left_context: String::new(),
                right_context: String::new(),
                no_learn: false,
            });
            last_ev = ev;
        }
        let ev = last_ev.unwrap();
        assert!(ev.visible);
        assert!(ev.mode_badge.is_none());
        assert_eq!(ev.caret.left, 100);
        assert_eq!(ev.context.candidates[0].text, "你好");

        let (sel_resp, sel_ev) = router.handle(IpcRequest::SelectCandidate {
            session_id: sid,
            index: 0,
        });
        match sel_resp {
            IpcResponse::KeyResult { commit, eaten, .. } => {
                assert!(eaten);
                assert_eq!(commit.as_deref(), Some("你好"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!sel_ev.unwrap().visible);
    }

    #[test]
    fn ipc_router_emits_mode_badge_on_ascii_toggle() {
        let mut router = IpcRouter::new(MockBackend::new());
        // 无活跃会话时也能切换回退态
        let ev0 = router.toggle_option_focused("ascii_mode");
        assert_eq!(ev0.mode_badge.as_deref(), Some("英"));
        assert!(ev0.status.is_ascii_mode);

        let (resp, _) = router.handle(IpcRequest::StartSession {
            app_name: "code.exe".into(),
        });
        let sid = match resp {
            IpcResponse::Session { session_id, .. } => session_id,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(router.focused_session_id(), Some(sid));

        let (_, ev_en) = router.handle(IpcRequest::SetOption {
            session_id: sid,
            option: "ascii_mode".into(),
            value: true,
        });
        assert_eq!(ev_en.unwrap().mode_badge.as_deref(), Some("英"));

        let (_, ev_zh) = router.handle(IpcRequest::SetOption {
            session_id: sid,
            option: "ascii_mode".into(),
            value: false,
        });
        assert_eq!(ev_zh.unwrap().mode_badge.as_deref(), Some("中"));

        let ev_toggle = router.toggle_option_focused("ascii_mode");
        assert_eq!(ev_toggle.mode_badge.as_deref(), Some("英"));
        assert!(router.current_ascii_mode());

        let (_, ev_ipc_toggle) = router.handle(IpcRequest::ToggleOption {
            session_id: sid,
            option: "ascii_mode".into(),
        });
        assert_eq!(ev_ipc_toggle.unwrap().mode_badge.as_deref(), Some("中"));
        assert!(!router.current_ascii_mode());
    }

    #[test]
    fn ipc_router_emits_caps_lock_badge_and_preserves_state() {
        let mut router = IpcRouter::new(MockBackend::new());
        let (resp, _) = router.handle(IpcRequest::StartSession {
            app_name: "notepad.exe".into(),
        });
        let sid = match resp {
            IpcResponse::Session { session_id, .. } => session_id,
            other => panic!("unexpected {other:?}"),
        };

        // 按 TSF key_event.cpp 约定：按下 VK_CAPITAL 开启大写时，传翻转前 mask = 0x00（OnTestKeyDown）
        let (_, ev_on) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: 0xffe5,
            mask: 0x00,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
            no_learn: false,
        });
        let ev_on = ev_on.unwrap();
        assert!(ev_on.status.is_caps_lock);
        assert_eq!(ev_on.mode_badge.as_deref(), Some("大写"));

        // 紧接着 OnKeyDown 再次传入相同按下事件，不重复弹窗
        let (_, ev_on_dup) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: 0xffe5,
            mask: 0x00,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
            no_learn: false,
        });
        let ev_on_dup = ev_on_dup.unwrap();
        assert!(ev_on_dup.status.is_caps_lock);
        assert!(ev_on_dup.mode_badge.is_none());

        // Caps Lock 松开（带 kReleaseMask 与翻转后 kLockMask = 0x02），不重复弹窗
        let (_, ev_up) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: 0xffe5,
            mask: 0x4000_0002,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
            no_learn: false,
        });
        let ev_up = ev_up.unwrap();
        assert!(ev_up.status.is_caps_lock);
        assert!(ev_up.mode_badge.is_none());

        // 非按键事件（GetStatus）保持大写状态不丢失
        let (st_resp, _) = router.handle(IpcRequest::GetStatus { session_id: sid });
        match st_resp {
            IpcResponse::State { status, .. } => assert!(status.is_caps_lock),
            other => panic!("unexpected {other:?}"),
        }

        // Caps Lock 再次按下关闭（翻转前 mask = 0x02），恢复提示「中」
        let (_, ev_off) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: 0xffe5,
            mask: 0x02,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
            no_learn: false,
        });
        let ev_off = ev_off.unwrap();
        assert!(!ev_off.status.is_caps_lock);
        assert_eq!(ev_off.mode_badge.as_deref(), Some("中"));
    }
}
