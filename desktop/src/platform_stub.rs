/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#![cfg(not(windows))]

use crate::state::AppState;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum ClipboardContent {
    Text { text: String, html: String },
    PngImage(Vec<u8>),
    SingleFile(PathBuf),
}

#[allow(dead_code)]
pub enum TrayAction {
    OpenUi,
    SyncRime,
    PullClipboard,
    OpenDownloads,
    TogglePause,
    ToggleFloatingBar,
    ShowContextMenu {
        x: i32,
        y: i32,
        anchor_rect: Option<(i32, i32, i32, i32)>,
    },
    ClipboardChanged,
    VoiceHotkey,
    AiHotkey,
    ClipboardHotkey,
    ExternalOpenOrSend(Vec<String>),
    Exit,
}

pub struct SingleInstanceGuard;

pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    Some(SingleInstanceGuard)
}

pub fn forward_to_running_instance(_send_files: &[String]) -> bool {
    false
}
pub fn open_folder(_path: &Path) {}
pub fn open_system_keyboard_settings() {}

pub fn is_explorer_context_menu_enabled() -> bool {
    false
}

pub fn set_explorer_context_menu_enabled(_enabled: bool) -> Result<(), String> {
    Ok(())
}

pub fn pick_files_dialog() -> Vec<String> {
    Vec::new()
}
pub fn show_balloon(_title: &str, _body: &str) {}
pub fn request_tray_quit() {}
pub fn reload_hotkeys(_voice: &str, _ai: &str, _clipboard: &str) {}
pub fn send_single_vk(_vk: u16) {}
pub fn current_voice_level() -> f32 {
    0.0
}
pub fn cancel_audio_recording() {}
pub fn is_tsf_ime_registered() -> bool {
    false
}
pub fn is_default_tsf_ime() -> bool {
    false
}
pub fn activate_tsf_ime_profile() -> Result<bool, String> {
    Ok(false)
}
pub fn get_foreground_window() -> isize {
    0
}
pub fn capture_selected_text(_state: &AppState) -> Option<String> {
    None
}
pub fn paste_text_to_window(_state: &AppState, _target_hwnd: isize, _text: &str) -> bool {
    false
}
pub fn paste_image_file_to_window(_state: &AppState, _target_hwnd: isize, _path: &Path) -> bool {
    false
}
pub fn start_audio_recording() -> Result<(), String> {
    Err("当前平台暂不支持原生麦克风录音".to_string())
}
pub fn stop_audio_recording() -> Result<Vec<u8>, String> {
    Err("当前平台暂不支持原生麦克风录音".to_string())
}

pub fn read_clipboard_content(_max_bytes: u64) -> Option<ClipboardContent> {
    None
}
pub fn write_clipboard_text(_text: &str) -> bool {
    false
}
pub fn write_clipboard_rich_text(_text: &str, _html: &str) -> bool {
    false
}
pub fn write_clipboard_image_file(_path: &Path) -> Option<String> {
    None
}

pub fn run_tray_and_clipboard_loop(
    state: Arc<AppState>,
    _action_tx: std::sync::mpsc::Sender<TrayAction>,
) {
    while !state.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}
