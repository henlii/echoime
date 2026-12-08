/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
#![cfg(windows)]

use crate::state::AppState;
use std::ffi::OsStr;
use std::fs;
use std::io::Cursor;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::Foundation::{
    GetLastError, GlobalFree, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::Media::Audio::{
    waveInAddBuffer, waveInClose, waveInOpen, waveInPrepareHeader, waveInReset, waveInStart,
    waveInStop, waveInUnprepareHeader, CALLBACK_NULL, HWAVEIN, WAVEFORMATEX, WAVEHDR,
    WAVE_FORMAT_PCM, WAVE_MAPPER, WHDR_DONE,
};
use windows_sys::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(
        lp_mutex_attributes: *const std::ffi::c_void,
        b_initial_owner: i32,
        lp_name: *const u16,
    ) -> HANDLE;
}
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, VK_A, VK_C,
    VK_CONTROL, VK_F10, VK_F9, VK_LWIN, VK_MENU, VK_Q, VK_RWIN, VK_SHIFT, VK_V,
};
use windows_sys::Win32::UI::Shell::{
    DragQueryFileW, ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetForegroundWindow,
    GetMessageW, IsWindow, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
    TrackPopupMenu, TranslateMessage, HICON, ICONINFO, MF_SEPARATOR, MF_STRING, MSG, SW_SHOWNORMAL,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_CLIPBOARDUPDATE, WM_COMMAND, WM_DESTROY, WM_HOTKEY,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
const WM_TRAYICON: u32 = WM_APP + 1;
const WM_NOTIFY_BALLOON: u32 = WM_APP + 2;
const WM_RELOAD_HOTKEYS: u32 = WM_APP + 3;

const HOTKEY_VOICE: i32 = 1;
const HOTKEY_AI: i32 = 2;

const MENU_OPEN_UI: usize = 1001;
const MENU_SYNC_RIME: usize = 1002;
const MENU_PULL_SC: usize = 1003;
const MENU_OPEN_DOWNLOADS: usize = 1004;
const MENU_TOGGLE_PAUSE: usize = 1005;
const MENU_EXIT: usize = 1006;
const MENU_VOICE_INPUT: usize = 1007;
const MENU_AI_ASSISTANT: usize = 1008;

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Text(String),
    PngImage(Vec<u8>),
    SingleFile(PathBuf),
}

pub enum TrayAction {
    OpenUi,
    SyncRime,
    PullClipboard,
    OpenDownloads,
    TogglePause,
    ClipboardChanged,
    VoiceHotkey,
    AiHotkey,
    Exit,
}

struct ActiveRecorder {
    stop_flag: Arc<std::sync::atomic::AtomicBool>,
    join: std::thread::JoinHandle<Result<Vec<u8>, String>>,
}

struct GlobalWinContext {
    state: Arc<AppState>,
    action_tx: std::sync::mpsc::Sender<TrayAction>,
    hwnd: std::sync::atomic::AtomicIsize,
}

static WIN_CTX: OnceLock<GlobalWinContext> = OnceLock::new();
static PENDING_BALLOON: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
static PENDING_HOTKEYS: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);
static ACTIVE_RECORDER: std::sync::Mutex<Option<ActiveRecorder>> = std::sync::Mutex::new(None);

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub struct SingleInstanceGuard(HANDLE);
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    unsafe {
        let name = to_wide("Local\\EchoIME_Companion_SingleInstance");
        let h = CreateMutexW(null(), 0, name.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            windows_sys::Win32::Foundation::CloseHandle(h);
            return None;
        }
        Some(SingleInstanceGuard(h))
    }
}

pub fn open_ui_window(port: u16, token: &str) {
    let url = format!("http://127.0.0.1:{port}/?token={token}");
    for edge in [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ] {
        if Path::new(edge).is_file() {
            let _ = Command::new(edge).arg(format!("--app={url}")).spawn();
            return;
        }
    }
    unsafe {
        let op = to_wide("open");
        let target = to_wide(&url);
        ShellExecuteW(null_mut(), op.as_ptr(), target.as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

pub fn open_folder(path: &Path) {
    let _ = fs::create_dir_all(path);
    unsafe {
        let op = to_wide("open");
        let target = to_wide(&path.to_string_lossy());
        ShellExecuteW(null_mut(), op.as_ptr(), target.as_ptr(), null(), null(), SW_SHOWNORMAL);
    }
}

#[repr(C)]
struct OpenFileNameW {
    l_struct_size: u32,
    hwnd_owner: HWND,
    h_instance: HINSTANCE,
    lpstr_filter: *const u16,
    lpstr_custom_filter: *mut u16,
    n_max_cust_filter: u32,
    n_filter_index: u32,
    lpstr_file: *mut u16,
    n_max_file: u32,
    lpstr_file_title: *mut u16,
    n_max_file_title: u32,
    lpstr_initial_dir: *const u16,
    lpstr_title: *const u16,
    flags: u32,
    n_file_offset: u16,
    n_file_extension: u16,
    lpstr_def_ext: *const u16,
    l_cust_data: isize,
    lpfn_hook: usize,
    lp_template_name: *const u16,
    pv_reserved: *mut std::ffi::c_void,
    dw_reserved: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
extern "system" {
    fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
}

pub fn pick_files_dialog() -> Vec<String> {
    const OFN_ALLOWMULTISELECT: u32 = 0x00000200;
    const OFN_EXPLORER: u32 = 0x00080000;
    const OFN_FILEMUSTEXIST: u32 = 0x00001000;
    const OFN_NOCHANGEDIR: u32 = 0x00000008;

    let mut buf: Vec<u16> = vec![0u16; 32768];
    let filter: Vec<u16> = "所有文件 (*.*)\0*.*\0\0".encode_utf16().collect();
    let title = to_wide("选择要发送的文件");
    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: null_mut(),
        h_instance: null_mut(),
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: null_mut(),
        n_max_cust_filter: 0,
        n_filter_index: 1,
        lpstr_file: buf.as_mut_ptr(),
        n_max_file: buf.len() as u32,
        lpstr_file_title: null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: null(),
        lpstr_title: title.as_ptr(),
        flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: null(),
        l_cust_data: 0,
        lpfn_hook: 0,
        lp_template_name: null(),
        pv_reserved: null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    while start < buf.len() && buf[start] != 0 {
        let mut end = start;
        while end < buf.len() && buf[end] != 0 {
            end += 1;
        }
        parts.push(String::from_utf16_lossy(&buf[start..end]));
        start = end + 1;
    }
    if parts.len() <= 1 {
        return parts;
    }
    let dir = PathBuf::from(&parts[0]);
    parts[1..]
        .iter()
        .map(|name| dir.join(name).to_string_lossy().to_string())
        .collect()
}

pub fn show_balloon(title: &str, body: &str) {
    if let Ok(mut guard) = PENDING_BALLOON.lock() {
        *guard = Some((title.to_string(), body.to_string()));
    }
    if let Some(ctx) = WIN_CTX.get() {
        let hwnd = ctx.hwnd.load(Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_NOTIFY_BALLOON, 0, 0);
            }
        }
    }
}

pub fn request_tray_quit() {
    if let Some(ctx) = WIN_CTX.get() {
        let hwnd = ctx.hwnd.load(Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_DESTROY, 0, 0);
            }
        }
    }
}

fn parse_hotkey_spec(spec: &str) -> Option<(u32, u32)> {
    match spec.trim().to_ascii_lowercase().as_str() {
        "alt+v" => Some((MOD_ALT | MOD_NOREPEAT, VK_V as u32)),
        "ctrl+shift+v" => Some((MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_V as u32)),
        "f9" => Some((MOD_NOREPEAT, VK_F9 as u32)),
        "alt+q" => Some((MOD_ALT | MOD_NOREPEAT, VK_Q as u32)),
        "ctrl+shift+a" => Some((MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT, VK_A as u32)),
        "f10" => Some((MOD_NOREPEAT, VK_F10 as u32)),
        _ => None,
    }
}

unsafe fn apply_hotkeys_on_window(hwnd: HWND, voice: &str, ai: &str, state: &AppState) {
    UnregisterHotKey(hwnd, HOTKEY_VOICE);
    UnregisterHotKey(hwnd, HOTKEY_AI);
    if let Some((mods, vk)) = parse_hotkey_spec(voice) {
        if RegisterHotKey(hwnd, HOTKEY_VOICE, mods, vk) == 0 {
            state.log(format!("注册语音热键 {voice} 失败（可能与其他软件冲突）"));
        } else {
            state.log(format!("已注册全局语音热键：{voice}"));
        }
    }
    if let Some((mods, vk)) = parse_hotkey_spec(ai) {
        if RegisterHotKey(hwnd, HOTKEY_AI, mods, vk) == 0 {
            state.log(format!("注册 AI 助手热键 {ai} 失败（可能与其他软件冲突）"));
        } else {
            state.log(format!("已注册全局 AI 助手热键：{ai}"));
        }
    }
}

pub fn reload_hotkeys(voice: &str, ai: &str) {
    if let Ok(mut g) = PENDING_HOTKEYS.lock() {
        *g = Some((voice.to_string(), ai.to_string()));
    }
    if let Some(ctx) = WIN_CTX.get() {
        let hwnd = ctx.hwnd.load(Ordering::Relaxed) as HWND;
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_RELOAD_HOTKEYS, 0, 0);
            }
        }
    }
}

pub fn get_foreground_window() -> isize {
    unsafe { GetForegroundWindow() as isize }
}

fn wait_modifiers_released() {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(350);
    let mods = [
        VK_MENU as i32,
        VK_CONTROL as i32,
        VK_SHIFT as i32,
        VK_LWIN as i32,
        VK_RWIN as i32,
    ];
    while std::time::Instant::now() < deadline {
        let any_down = unsafe { mods.iter().any(|&vk| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0) };
        if !any_down {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

fn send_ctrl_key(vk: u16) {
    let make_key = |code: u16, flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [
        make_key(VK_CONTROL, 0),
        make_key(vk, 0),
        make_key(vk, KEYEVENTF_KEYUP),
        make_key(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

pub fn capture_selected_text(state: &AppState) -> Option<String> {
    state.suppress_clipboard_for(std::time::Duration::from_secs(2));
    let seq_before = unsafe { GetClipboardSequenceNumber() };
    wait_modifiers_released();
    send_ctrl_key(VK_C);

    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(240);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let seq_now = unsafe { GetClipboardSequenceNumber() };
        if seq_now != seq_before {
            if let Some(ClipboardContent::Text(text)) = read_clipboard_content(2 * 1024 * 1024) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(text);
                }
            }
            return None;
        }
    }
    None
}

pub fn paste_text_to_window(state: &AppState, target_hwnd: isize, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    state.suppress_clipboard_for(std::time::Duration::from_secs(3));
    state.mark_pulled_hash(&crate::hash::hash_text(text));
    if !write_clipboard_text(text) {
        return false;
    }
    if target_hwnd != 0 {
        unsafe {
            let hwnd = target_hwnd as HWND;
            if IsWindow(hwnd) != 0 {
                SetForegroundWindow(hwnd);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    wait_modifiers_released();
    send_ctrl_key(VK_V);
    true
}

pub fn start_audio_recording() -> Result<(), String> {
    let mut guard = ACTIVE_RECORDER
        .lock()
        .map_err(|_| "录音状态锁异常".to_string())?;
    if guard.is_some() {
        return Err("已经在录音中".to_string());
    }
    let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_clone = stop_flag.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    let join = std::thread::spawn(move || -> Result<Vec<u8>, String> {
        const SAMPLE_RATE: u32 = 16000;
        const CHUNK_BYTES: usize = 6400; // 200ms @ 16kHz 16-bit mono
        const NUM_BUFS: usize = 4;
        const MAX_PCM_BYTES: usize = 16000 * 2 * 60; // 60s max

        unsafe {
            let wfx = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 1,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * 2,
                nBlockAlign: 2,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let mut hwi: HWAVEIN = null_mut();
            let rc = waveInOpen(
                &mut hwi,
                WAVE_MAPPER,
                &wfx,
                0,
                0,
                CALLBACK_NULL,
            );
            if rc != 0 || hwi.is_null() {
                let err = format!("打开默认麦克风失败（winmm 错误码 {rc}）");
                let _ = ready_tx.send(Err(err.clone()));
                return Err(err);
            }

            let mut bufs: Vec<Box<[u8; CHUNK_BYTES]>> = (0..NUM_BUFS)
                .map(|_| Box::new([0u8; CHUNK_BYTES]))
                .collect();
            let mut hdrs: Vec<Box<WAVEHDR>> = Vec::with_capacity(NUM_BUFS);
            let hdr_size = std::mem::size_of::<WAVEHDR>() as u32;

            for buf in &mut bufs {
                let mut hdr: Box<WAVEHDR> = Box::new(std::mem::zeroed());
                hdr.lpData = buf.as_mut_ptr() as *mut u8;
                hdr.dwBufferLength = CHUNK_BYTES as u32;
                let prepared = waveInPrepareHeader(hwi, &mut *hdr, hdr_size) == 0;
                if !prepared || waveInAddBuffer(hwi, &mut *hdr, hdr_size) != 0 {
                    let _ = waveInReset(hwi);
                    if prepared {
                        let _ = waveInUnprepareHeader(hwi, &mut *hdr, hdr_size);
                    }
                    for prev in &mut hdrs {
                        let _ = waveInUnprepareHeader(hwi, &mut **prev, hdr_size);
                    }
                    let _ = waveInClose(hwi);
                    let err = "初始化音频缓冲区失败".to_string();
                    let _ = ready_tx.send(Err(err.clone()));
                    return Err(err);
                }
                hdrs.push(hdr);
            }

            if waveInStart(hwi) != 0 {
                let _ = waveInReset(hwi);
                for hdr in &mut hdrs {
                    let _ = waveInUnprepareHeader(hwi, &mut **hdr, hdr_size);
                }
                let _ = waveInClose(hwi);
                let err = "启动麦克风采集失败".to_string();
                let _ = ready_tx.send(Err(err.clone()));
                return Err(err);
            }

            let _ = ready_tx.send(Ok(()));
            let mut pcm_out: Vec<u8> = Vec::with_capacity(SAMPLE_RATE as usize * 2 * 5);

            while !stop_clone.load(Ordering::Relaxed) && pcm_out.len() < MAX_PCM_BYTES {
                std::sync::atomic::fence(Ordering::Acquire);
                for (idx, hdr) in hdrs.iter_mut().enumerate() {
                    let flags = std::ptr::read_unaligned(std::ptr::addr_of!(hdr.dwFlags));
                    if (flags & WHDR_DONE) != 0 {
                        let recorded =
                            std::ptr::read_unaligned(std::ptr::addr_of!(hdr.dwBytesRecorded)) as usize;
                        let n = recorded.min(CHUNK_BYTES);
                        if n > 0 {
                            pcm_out.extend_from_slice(&bufs[idx][..n]);
                        }
                        hdr.dwBytesRecorded = 0;
                        hdr.dwFlags = flags & !WHDR_DONE;
                        let _ = waveInAddBuffer(hwi, &mut **hdr, hdr_size);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }

            let _ = waveInStop(hwi);
            let _ = waveInReset(hwi);
            for (idx, hdr) in hdrs.iter_mut().enumerate() {
                let n = (hdr.dwBytesRecorded as usize).min(CHUNK_BYTES);
                if n > 0 && pcm_out.len() < MAX_PCM_BYTES {
                    pcm_out.extend_from_slice(&bufs[idx][..n]);
                }
                let _ = waveInUnprepareHeader(hwi, &mut **hdr, hdr_size);
            }
            let _ = waveInClose(hwi);
            drop(hdrs);
            drop(bufs);

            if pcm_out.len() < 1600 {
                return Err("录音时间过短，未采集到有效语音".to_string());
            }
            Ok(crate::ai_client::encode_wav_pcm16_mono(SAMPLE_RATE, &pcm_out))
        }
    });

    match ready_rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(())) => {
            *guard = Some(ActiveRecorder { stop_flag, join });
            Ok(())
        }
        Ok(Err(e)) => {
            let _ = join.join();
            Err(e)
        }
        Err(_) => {
            stop_flag.store(true, Ordering::Relaxed);
            let _ = join.join();
            Err("麦克风初始化超时".to_string())
        }
    }
}

pub fn stop_audio_recording() -> Result<Vec<u8>, String> {
    let rec = {
        let mut guard = ACTIVE_RECORDER
            .lock()
            .map_err(|_| "录音状态锁异常".to_string())?;
        guard.take()
    };
    let Some(rec) = rec else {
        return Err("当前未在录音".to_string());
    };
    rec.stop_flag.store(true, Ordering::Relaxed);
    rec.join
        .join()
        .map_err(|_| "录音线程异常退出".to_string())?
}

fn is_sensitive_clipboard_present() -> bool {
    unsafe {
        for fmt_name in [
            "ExcludeClipboardContentFromMonitorProcessing",
            "CanIncludeInClipboardHistory",
            "Clipboard Viewer Ignore",
        ] {
            let w = to_wide(fmt_name);
            let fmt = RegisterClipboardFormatW(w.as_ptr());
            if fmt != 0 && IsClipboardFormatAvailable(fmt) != 0 {
                // For CanIncludeInClipboardHistory, value 0 means exclude
                if fmt_name == "CanIncludeInClipboardHistory" {
                    let h = GetClipboardData(fmt);
                    if !h.is_null() && GlobalSize(h) >= 4 {
                        let p = GlobalLock(h) as *const u32;
                        if !p.is_null() {
                            let val = *p;
                            GlobalUnlock(h);
                            if val == 0 {
                                return true;
                            }
                        }
                    }
                } else {
                    return true;
                }
            }
        }
    }
    false
}

pub fn read_clipboard_content(max_bytes: u64) -> Option<ClipboardContent> {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let result = (|| -> Option<ClipboardContent> {
            if is_sensitive_clipboard_present() {
                return None;
            }
            // 1. Registered PNG format
            let png_fmt = RegisterClipboardFormatW(to_wide("PNG").as_ptr());
            if png_fmt != 0 && IsClipboardFormatAvailable(png_fmt) != 0 {
                let h = GetClipboardData(png_fmt);
                if !h.is_null() {
                    let sz = GlobalSize(h);
                    if sz > 0 && (sz as u64) <= max_bytes {
                        let ptr = GlobalLock(h) as *const u8;
                        if !ptr.is_null() {
                            let bytes = std::slice::from_raw_parts(ptr, sz).to_vec();
                            GlobalUnlock(h);
                            return Some(ClipboardContent::PngImage(bytes));
                        }
                    }
                }
            }
            // 2. CF_HDROP (single regular file <= max_bytes)
            if IsClipboardFormatAvailable(CF_HDROP) != 0 {
                let h = GetClipboardData(CF_HDROP);
                if !h.is_null() {
                    let count = DragQueryFileW(h as _, 0xFFFFFFFF, null_mut(), 0);
                    if count == 1 {
                        let len = DragQueryFileW(h as _, 0, null_mut(), 0);
                        if len > 0 && len < 4096 {
                            let mut buf = vec![0u16; (len + 1) as usize];
                            DragQueryFileW(h as _, 0, buf.as_mut_ptr(), len + 1);
                            let s = String::from_utf16_lossy(&buf[..len as usize]);
                            let p = PathBuf::from(s);
                            if let Ok(m) = fs::metadata(&p) {
                                if m.is_file() && m.len() <= max_bytes {
                                    return Some(ClipboardContent::SingleFile(p));
                                }
                            }
                        }
                    }
                    // Multi-file or > max_bytes: silently skip!
                    return None;
                }
            }
            // 3. CF_UNICODETEXT
            if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
                let h = GetClipboardData(CF_UNICODETEXT);
                if !h.is_null() {
                    let sz = GlobalSize(h);
                    if sz > 0 && (sz as u64) <= max_bytes * 2 {
                        let ptr = GlobalLock(h) as *const u16;
                        if !ptr.is_null() {
                            let max_u16 = sz / 2;
                            let slice = std::slice::from_raw_parts(ptr, max_u16);
                            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                            let text = String::from_utf16_lossy(&slice[..end]);
                            GlobalUnlock(h);
                            if !text.is_empty() && (text.len() as u64) <= max_bytes {
                                return Some(ClipboardContent::Text(text));
                            }
                        }
                    }
                }
            }
            // 4. CF_DIB -> PNG
            if IsClipboardFormatAvailable(CF_DIB) != 0 {
                let h = GetClipboardData(CF_DIB);
                if !h.is_null() {
                    let sz = GlobalSize(h);
                    if sz > 40 && (sz as u64) <= max_bytes * 4 {
                        let ptr = GlobalLock(h) as *const u8;
                        if !ptr.is_null() {
                            let dib = std::slice::from_raw_parts(ptr, sz).to_vec();
                            GlobalUnlock(h);
                            if let Some(png_bytes) = dib_to_png(&dib) {
                                if (png_bytes.len() as u64) <= max_bytes {
                                    return Some(ClipboardContent::PngImage(png_bytes));
                                }
                            }
                        }
                    }
                }
            }
            None
        })();
        CloseClipboard();
        result
    }
}

pub fn write_clipboard_text(text: &str) -> bool {
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if h.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(h) as *mut u16;
        if ptr.is_null() {
            GlobalFree(h);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        GlobalUnlock(h);
        let ok = !SetClipboardData(CF_UNICODETEXT, h).is_null();
        if !ok {
            GlobalFree(h);
        }
        CloseClipboard();
        ok
    }
}

pub fn write_clipboard_image_file(path: &Path) -> bool {
    let Ok(raw) = fs::read(path) else {
        return false;
    };
    let Ok(img) = image::load_from_memory(&raw) else {
        return false;
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut png_bytes = Vec::new();
    {
        let mut cursor = Cursor::new(&mut png_bytes);
        if img.write_to(&mut cursor, image::ImageFormat::Png).is_err() {
            return false;
        }
    }
    let dib = rgba_to_dib(w, h, rgba.as_raw());

    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        // Set PNG format
        let png_fmt = RegisterClipboardFormatW(to_wide("PNG").as_ptr());
        if png_fmt != 0 {
            let hp = GlobalAlloc(GMEM_MOVEABLE, png_bytes.len());
            if !hp.is_null() {
                let p = GlobalLock(hp) as *mut u8;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(png_bytes.as_ptr(), p, png_bytes.len());
                    GlobalUnlock(hp);
                    if SetClipboardData(png_fmt, hp).is_null() {
                        GlobalFree(hp);
                    }
                } else {
                    GlobalFree(hp);
                }
            }
        }
        // Set CF_DIB
        let hd = GlobalAlloc(GMEM_MOVEABLE, dib.len());
        let mut ok = false;
        if !hd.is_null() {
            let p = GlobalLock(hd) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(dib.as_ptr(), p, dib.len());
                GlobalUnlock(hd);
                ok = !SetClipboardData(CF_DIB, hd).is_null();
                if !ok {
                    GlobalFree(hd);
                }
            } else {
                GlobalFree(hd);
            }
        }
        CloseClipboard();
        ok
    }
}

fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    // Wrap DIB with 14-byte BITMAPFILEHEADER and decode via image crate
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);
    let palette_bytes = if bit_count <= 8 {
        let colors = if clr_used > 0 { clr_used } else { 1u32 << bit_count };
        colors * 4
    } else {
        0
    };
    let offset = 14 + header_size + palette_bytes;
    let total_size = 14 + dib.len() as u32;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&total_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&offset.to_le_bytes());
    bmp.extend_from_slice(dib);

    let img = image::load_from_memory_with_format(&bmp, image::ImageFormat::Bmp).ok()?;
    let mut out = Vec::new();
    let mut cursor = Cursor::new(&mut out);
    img.write_to(&mut cursor, image::ImageFormat::Png).ok()?;
    Some(out)
}

fn rgba_to_dib(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let pixel_bytes = (width * height * 4) as usize;
    let mut out = Vec::with_capacity(40 + pixel_bytes);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes()); // bottom-up
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    let stride = (width * 4) as usize;
    for y in (0..height as usize).rev() {
        let row = &rgba[y * stride..(y + 1) * stride];
        for px in row.chunks_exact(4) {
            out.push(px[2]); // B
            out.push(px[1]); // G
            out.push(px[0]); // R
            out.push(px[3]); // A
        }
    }
    out
}

fn create_green_tray_icon() -> HICON {
    unsafe {
        let size = 32i32;
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = size;
        bi.bmiHeader.biHeight = -size;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;

        let hdc = GetDC(null_mut());
        let mut bits: *mut std::ffi::c_void = null_mut();
        let hbm_color = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), hdc);

        if !hbm_color.is_null() && !bits.is_null() {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
            let cx = 15.5f32;
            let cy = 15.5f32;
            for y in 0..size {
                for x in 0..size {
                    let dx = x as f32 - cx;
                    let dy = y as f32 - cy;
                    let dist = (dx * dx + dy * dy).sqrt();
                    let idx = ((y * size + x) * 4) as usize;
                    if dist <= 14.2 {
                        // White "E" / echo bars inside #07C160 circle
                        let is_white = (x >= 9 && x <= 12 && y >= 8 && y <= 23)
                            || (x >= 12 && x <= 22 && ((y >= 8 && y <= 11) || (y >= 14 && y <= 17) || (y >= 20 && y <= 23)));
                        if is_white {
                            pixels[idx] = 255;
                            pixels[idx + 1] = 255;
                            pixels[idx + 2] = 255;
                            pixels[idx + 3] = 255;
                        } else {
                            // #07C160 in BGRA
                            pixels[idx] = 0x60;
                            pixels[idx + 1] = 0xC1;
                            pixels[idx + 2] = 0x07;
                            pixels[idx + 3] = 255;
                        }
                    }
                }
            }
        }
        let hbm_mask = CreateBitmap(size, size, 1, 1, null());
        let ii = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let icon = CreateIconIndirect(&ii);
        if !hbm_color.is_null() {
            DeleteObject(hbm_color as _);
        }
        if !hbm_mask.is_null() {
            DeleteObject(hbm_mask as _);
        }
        icon
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            if let Some(ctx) = WIN_CTX.get() {
                match wparam as i32 {
                    HOTKEY_VOICE => {
                        let _ = ctx.action_tx.send(TrayAction::VoiceHotkey);
                    }
                    HOTKEY_AI => {
                        let _ = ctx.action_tx.send(TrayAction::AiHotkey);
                    }
                    _ => {}
                }
            }
            0
        }
        WM_RELOAD_HOTKEYS => {
            if let (Some(ctx), Ok(mut g)) = (WIN_CTX.get(), PENDING_HOTKEYS.lock()) {
                if let Some((voice, ai)) = g.take() {
                    apply_hotkeys_on_window(hwnd, &voice, &ai, &ctx.state);
                }
            }
            0
        }
        WM_CLIPBOARDUPDATE => {
            if let Some(ctx) = WIN_CTX.get() {
                let _ = ctx.action_tx.send(TrayAction::ClipboardChanged);
            }
            0
        }
        WM_NOTIFY_BALLOON => {
            if let Ok(mut g) = PENDING_BALLOON.lock() {
                if let Some((title, body)) = g.take() {
                    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                    nid.hWnd = hwnd;
                    nid.uID = 1;
                    nid.uFlags = NIF_INFO;
                    let wt = to_wide(&title);
                    let wb = to_wide(&body);
                    for (i, &c) in wt.iter().take(63).enumerate() {
                        nid.szInfoTitle[i] = c;
                    }
                    for (i, &c) in wb.iter().take(255).enumerate() {
                        nid.szInfo[i] = c;
                    }
                    Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
            }
            0
        }
        WM_TRAYICON => {
            let ev = (lparam & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                if let Some(ctx) = WIN_CTX.get() {
                    let _ = ctx.action_tx.send(TrayAction::OpenUi);
                }
            } else if ev == WM_RBUTTONUP {
                let paused = WIN_CTX
                    .get()
                    .map(|c| c.state.paused.load(Ordering::Relaxed))
                    .unwrap_or(false);
                let hmenu = CreatePopupMenu();
                if !hmenu.is_null() {
                    AppendMenuW(hmenu, MF_STRING, MENU_OPEN_UI, to_wide("打开 EchoIME 面板").as_ptr());
                    AppendMenuW(hmenu, MF_STRING, MENU_VOICE_INPUT, to_wide("开始/停止语音输入").as_ptr());
                    AppendMenuW(hmenu, MF_STRING, MENU_AI_ASSISTANT, to_wide("打开 AI 助手").as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, MF_STRING, MENU_SYNC_RIME, to_wide("立即同步 Rime 词库").as_ptr());
                    AppendMenuW(hmenu, MF_STRING, MENU_PULL_SC, to_wide("立即拉取剪贴板").as_ptr());
                    AppendMenuW(hmenu, MF_STRING, MENU_OPEN_DOWNLOADS, to_wide("打开接收目录").as_ptr());
                    AppendMenuW(
                        hmenu,
                        MF_STRING,
                        MENU_TOGGLE_PAUSE,
                        to_wide(if paused { "恢复自动同步" } else { "暂停自动同步" }).as_ptr(),
                    );
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
                    AppendMenuW(hmenu, MF_STRING, MENU_EXIT, to_wide("退出 EchoIME 伴侣").as_ptr());
                    let mut pt: POINT = std::mem::zeroed();
                    GetCursorPos(&mut pt);
                    SetForegroundWindow(hwnd);
                    TrackPopupMenu(hmenu, TPM_BOTTOMALIGN | TPM_LEFTALIGN, pt.x, pt.y, 0, hwnd, null());
                    DestroyMenu(hmenu);
                }
            }
            0
        }
        WM_COMMAND => {
            let cmd = wparam & 0xFFFF;
            if let Some(ctx) = WIN_CTX.get() {
                match cmd {
                    MENU_OPEN_UI => {
                        let _ = ctx.action_tx.send(TrayAction::OpenUi);
                    }
                    MENU_VOICE_INPUT => {
                        let _ = ctx.action_tx.send(TrayAction::VoiceHotkey);
                    }
                    MENU_AI_ASSISTANT => {
                        let _ = ctx.action_tx.send(TrayAction::AiHotkey);
                    }
                    MENU_SYNC_RIME => {
                        let _ = ctx.action_tx.send(TrayAction::SyncRime);
                    }
                    MENU_PULL_SC => {
                        let _ = ctx.action_tx.send(TrayAction::PullClipboard);
                    }
                    MENU_OPEN_DOWNLOADS => {
                        let _ = ctx.action_tx.send(TrayAction::OpenDownloads);
                    }
                    MENU_TOGGLE_PAUSE => {
                        let _ = ctx.action_tx.send(TrayAction::TogglePause);
                    }
                    MENU_EXIT => {
                        let _ = ctx.action_tx.send(TrayAction::Exit);
                        DestroyWindow(hwnd);
                    }
                    _ => {}
                }
            }
            0
        }
        WM_DESTROY => {
            UnregisterHotKey(hwnd, HOTKEY_VOICE);
            UnregisterHotKey(hwnd, HOTKEY_AI);
            RemoveClipboardFormatListener(hwnd);
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_tray_and_clipboard_loop(
    state: Arc<AppState>,
    action_tx: std::sync::mpsc::Sender<TrayAction>,
) {
    let _ = WIN_CTX.set(GlobalWinContext {
        state: state.clone(),
        action_tx,
        hwnd: std::sync::atomic::AtomicIsize::new(0),
    });

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(null());
        let cls_name = to_wide("EchoIMECompanionWindowClass");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: cls_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            cls_name.as_ptr(),
            to_wide("EchoIME Companion").as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            state.log("创建 Win32 隐藏消息窗口失败");
            return;
        }
        if let Some(ctx) = WIN_CTX.get() {
            ctx.hwnd.store(hwnd as isize, Ordering::Relaxed);
        }

        AddClipboardFormatListener(hwnd);
        {
            let cfg = state.config.read().unwrap().clone();
            apply_hotkeys_on_window(hwnd, &cfg.voice_hotkey, &cfg.ai_hotkey, &state);
        }
        let icon = create_green_tray_icon();
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = icon;
        let tip = to_wide("EchoIME 伴侣（点击打开面板）");
        for (i, &c) in tip.iter().take(127).enumerate() {
            nid.szTip[i] = c;
        }
        Shell_NotifyIconW(NIM_ADD, &nid);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !icon.is_null() {
            DestroyIcon(icon);
        }
    }
}
