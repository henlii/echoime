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
    RegisterClipboardFormatW, RemoveClipboardFormatListener, SetClipboardData, COPYDATASTRUCT,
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
    KEYBDINPUT, KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VK_C,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows_sys::Win32::UI::Shell::{
    DragQueryFileW, ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetForegroundWindow, GetMessageW, IsWindow,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow,
    TranslateMessage, HICON, ICONINFO, IMAGE_ICON, LR_DEFAULTCOLOR, MSG, SW_SHOWNORMAL, WM_APP,
    WM_CLIPBOARDUPDATE, WM_CLOSE, WM_COPYDATA, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;
const CF_HDROP: u32 = 15;
const WM_TRAYICON: u32 = WM_APP + 1;
const WM_NOTIFY_BALLOON: u32 = WM_APP + 2;
const WM_RELOAD_HOTKEYS: u32 = WM_APP + 3;

const HOTKEY_VOICE: i32 = 1;
const HOTKEY_AI: i32 = 2;
const HOTKEY_CLIPBOARD: i32 = 3;
const COPYDATA_OPEN_OR_SEND: usize = 0x4543_484F;

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Text { text: String, html: String },
    PngImage(Vec<u8>),
    SingleFile(PathBuf),
}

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
static PENDING_HOTKEYS: std::sync::Mutex<Option<(String, String, String)>> =
    std::sync::Mutex::new(None);
static ACTIVE_RECORDER: std::sync::Mutex<Option<ActiveRecorder>> = std::sync::Mutex::new(None);
static VOICE_RMS_LEVEL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static TRAY_ICON_SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 检测 EchoIME TSF COM CLSID 是否已注册到 Windows 系统输入法列表。
pub fn is_tsf_ime_registered() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ,
    };
    let subkey = to_wide("CLSID\\{E7B4A912-3C8E-4F21-9A5D-6E1F8C2B4D10}");
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CLASSES_ROOT, subkey.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
            RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

const ECHOIME_LANGID_HANS: u16 = 0x0804;
const ECHOIME_TIP_STRING: &str =
    "0x0804:{E7B4A912-3C8E-4F21-9A5D-6E1F8C2B4D10}{4A2D8E65-7B19-4C3A-8E0F-1D9C5B7A3E21}";
const ECHOIME_OVERRIDE_STRING: &str =
    "0804:{E7B4A912-3C8E-4F21-9A5D-6E1F8C2B4D10}{4A2D8E65-7B19-4C3A-8E0F-1D9C5B7A3E21}";
const USER_PROFILE_SUBKEY: &str = "Control Panel\\International\\User Profile";
const CLSID_ECHOIME_TEXT_SERVICE: windows::core::GUID =
    windows::core::GUID::from_u128(0xe7b4a912_3c8e_4f21_9a5d_6e1f8c2b4d10);
const GUID_ECHOIME_PROFILE: windows::core::GUID =
    windows::core::GUID::from_u128(0x4a2d8e65_7b19_4c3a_8e0f_1d9c5b7a3e21);

fn install_echoime_layout_or_tip(set_default: bool) -> bool {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    type LayoutOrTipFn = unsafe extern "system" fn(*const u16, u32) -> i32;

    let dll_name = to_wide("input.dll");
    let tip = to_wide(ECHOIME_TIP_STRING);
    unsafe {
        let hmod = LoadLibraryExW(dll_name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        if hmod.is_null() {
            return false;
        }
        let mut ok = false;
        if let Some(raw_install) = GetProcAddress(hmod, b"InstallLayoutOrTip\0".as_ptr()) {
            let func: LayoutOrTipFn = std::mem::transmute(raw_install);
            ok = func(tip.as_ptr(), 0) != 0;
        }
        if set_default {
            if let Some(raw_def) = GetProcAddress(hmod, b"SetDefaultLayoutOrTip\0".as_ptr()) {
                let func: LayoutOrTipFn = std::mem::transmute(raw_def);
                if func(tip.as_ptr(), 0) != 0 {
                    ok = true;
                }
            }
        }
        FreeLibrary(hmod);
        ok
    }
}

fn write_input_method_override() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    let subkey = to_wide(USER_PROFILE_SUBKEY);
    let value_name = to_wide("InputMethodOverride");
    let value_data = to_wide(ECHOIME_OVERRIDE_STRING);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut hkey,
            null_mut(),
        ) != 0
        {
            return false;
        }
        let bytes_len = (value_data.len() * std::mem::size_of::<u16>()) as u32;
        let rc = RegSetValueExW(
            hkey,
            value_name.as_ptr(),
            0,
            REG_SZ,
            value_data.as_ptr() as *const u8,
            bytes_len,
        );
        RegCloseKey(hkey);
        rc == 0
    }
}

/// 检测 Windows 持久「替代默认输入法」是否已指向 EchoIME。
pub fn is_default_tsf_ime() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
    };
    let subkey = to_wide(USER_PROFILE_SUBKEY);
    let value_name = to_wide("InputMethodOverride");
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return false;
        }
        let mut buf = [0u16; 256];
        let mut reg_type = 0u32;
        let mut byte_len = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let rc = RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            null_mut(),
            &mut reg_type,
            buf.as_mut_ptr() as *mut u8,
            &mut byte_len,
        );
        RegCloseKey(hkey);
        if rc != 0 || reg_type != REG_SZ {
            return false;
        }
        let u16_len = (byte_len as usize) / std::mem::size_of::<u16>();
        let trimmed = buf[..u16_len.min(buf.len())]
            .split(|&c| c == 0)
            .next()
            .unwrap_or(&[]);
        let current = String::from_utf16_lossy(trimmed);
        current.trim().eq_ignore_ascii_case(ECHOIME_OVERRIDE_STRING)
    }
}

/// 将 EchoIME 设为 Windows 持久默认输入法（跨重启保持生效），并立即切换到当前会话。
/// 返回 `Ok(true)` 表示已设置持久默认且当前会话已激活，`Ok(false)` 表示未注册 TSF。
pub fn activate_tsf_ime_profile() -> Result<bool, String> {
    use windows::core::Interface;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
    use windows::Win32::UI::TextServices::{
        CLSID_TF_InputProcessorProfiles, GUID_TFCAT_TIP_KEYBOARD, ITfInputProcessorProfileMgr,
        ITfInputProcessorProfiles, TF_INPUTPROCESSORPROFILE, TF_IPPMF_ENABLEPROFILE,
        TF_IPPMF_FORSESSION, TF_PROFILETYPE_INPUTPROCESSOR,
    };

    if !is_tsf_ime_registered() {
        return Ok(false);
    }

    // 1. 先持久化为系统默认输入法（InstallLayoutOrTip + SetDefaultLayoutOrTip + InputMethodOverride），
    //    避免重启进入新登录会话后回切微软拼音或其他输入法。
    let _ = install_echoime_layout_or_tip(true);
    let override_ok = write_input_method_override();

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr_co = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _com_guard = if hr_co.is_ok() {
        ComGuard(true)
    } else if hr_co == RPC_E_CHANGED_MODE {
        ComGuard(false)
    } else {
        return Err(format!("初始化 COM 失败：0x{:08X}", hr_co.0 as u32));
    };

    let mgr: ITfInputProcessorProfileMgr = unsafe {
        CoCreateInstance(
            &CLSID_TF_InputProcessorProfiles,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(|e| format!("创建 TSF 输入法管理器失败：{e}"))?;
    let profiles: Option<ITfInputProcessorProfiles> = mgr.cast().ok();

    if let Some(ref p) = profiles {
        let _ = unsafe {
            p.SetDefaultLanguageProfile(
                ECHOIME_LANGID_HANS,
                &CLSID_ECHOIME_TEXT_SERVICE,
                &GUID_ECHOIME_PROFILE,
            )
        };
    }

    let is_active = |m: &ITfInputProcessorProfileMgr| -> bool {
        let mut active = TF_INPUTPROCESSORPROFILE::default();
        if unsafe { m.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut active) }.is_err() {
            return false;
        }
        active.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR
            && active.langid == ECHOIME_LANGID_HANS
            && active.clsid == CLSID_ECHOIME_TEXT_SERVICE
            && active.guidProfile == GUID_ECHOIME_PROFILE
    };

    if is_active(&mgr) {
        return Ok(true);
    }

    let flags = TF_IPPMF_FORSESSION | TF_IPPMF_ENABLEPROFILE;
    let try_switch_once = || -> windows::core::Result<()> {
        // 若当前会话处于非简体中文语言（如英文 0x0409），先切换输入语言，避免 ActivateProfile 仅记下延迟激活
        if let Some(ref p) = profiles {
            if unsafe { p.GetCurrentLanguage() }.ok() != Some(ECHOIME_LANGID_HANS) {
                let _ = unsafe { p.ChangeCurrentLanguage(ECHOIME_LANGID_HANS) };
            }
        }
        unsafe {
            mgr.ActivateProfile(
                TF_PROFILETYPE_INPUTPROCESSOR,
                ECHOIME_LANGID_HANS,
                &CLSID_ECHOIME_TEXT_SERVICE,
                &GUID_ECHOIME_PROFILE,
                HKL::default(),
                flags,
            )
        }
    };

    let mut last_err: Option<String> = None;

    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(300));
            let _ = install_echoime_layout_or_tip(true);
        }
        match try_switch_once() {
            Ok(()) => {
                if is_active(&mgr) {
                    return Ok(true);
                }
                last_err = None;
            }
            Err(e) => {
                last_err = Some(e.to_string());
            }
        }
    }

    if override_ok {
        return Ok(true);
    }

    match last_err {
        Some(e) => Err(format!("切换至 EchoIME 输入法失败：{e}")),
        None => Err("已提交切换请求，但系统当前活动输入法尚未切到 EchoIME".to_string()),
    }
}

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

pub fn forward_to_running_instance(send_files: &[String]) -> bool {
    let cls = to_wide("EchoIMECompanionWindowClass");
    let payload = serde_json::to_vec(send_files).unwrap_or_else(|_| b"[]".to_vec());
    unsafe {
        let mut hwnd = null_mut();
        for _ in 0..10 {
            hwnd = FindWindowW(cls.as_ptr(), null());
            if !hwnd.is_null() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if hwnd.is_null() {
            return false;
        }
        let cds = COPYDATASTRUCT {
            dwData: COPYDATA_OPEN_OR_SEND,
            cbData: payload.len() as u32,
            lpData: payload.as_ptr() as *mut std::ffi::c_void,
        };
        SendMessageW(
            hwnd,
            WM_COPYDATA,
            0,
            &cds as *const COPYDATASTRUCT as isize,
        );
        true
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

const EXPLORER_SEND_SHELL_KEY: &str = "Software\\Classes\\*\\shell\\EchoIMESendFile";
const EXPLORER_SEND_CMD_KEY: &str = "Software\\Classes\\*\\shell\\EchoIMESendFile\\command";

pub fn is_explorer_context_menu_enabled() -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    };
    let sub = to_wide(EXPLORER_SEND_CMD_KEY);
    let mut hkey: HKEY = null_mut();
    unsafe {
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey);
        if rc == ERROR_SUCCESS {
            RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

pub fn set_explorer_context_menu_enabled(enabled: bool) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_WRITE, REG_SZ,
    };

    let shell_sub = to_wide(EXPLORER_SEND_SHELL_KEY);
    if !enabled {
        let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, shell_sub.as_ptr()) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND || rc == ERROR_PATH_NOT_FOUND {
            return Ok(());
        }
        return Err(format!("删除资源管理器右键菜单失败（错误码 {rc}）"));
    }

    let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败：{e}"))?;
    let exe_str = exe.to_string_lossy();
    let icon_value = exe
        .parent()
        .map(|p| p.join("echoime.ico"))
        .filter(|p| p.is_file())
        .map(|p| format!("\"{}\"", p.to_string_lossy()))
        .unwrap_or_else(|| format!("\"{exe_str}\",0"));
    let cmd_value = format!("\"{exe_str}\" --send \"%1\"");

    let set_reg_sz = |hkey: HKEY, name: Option<&str>, val: &str| -> Result<(), String> {
        let name_w = name.map(to_wide);
        let name_ptr = name_w.as_ref().map_or(null(), |v| v.as_ptr());
        let val_w = to_wide(val);
        let bytes_len = (val_w.len() * 2) as u32;
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                name_ptr,
                0,
                REG_SZ,
                val_w.as_ptr() as *const u8,
                bytes_len,
            )
        };
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("写入注册表项失败（错误码 {rc}）"))
        }
    };

    let mut shell_hkey: HKEY = null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            shell_sub.as_ptr(),
            0,
            null(),
            0,
            KEY_WRITE,
            null(),
            &mut shell_hkey,
            null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("创建右键菜单注册表键失败（错误码 {rc}）"));
    }
    let r1 = set_reg_sz(shell_hkey, None, "使用回响输入法传输")
        .and_then(|_| set_reg_sz(shell_hkey, Some("Icon"), &icon_value));
    unsafe { RegCloseKey(shell_hkey) };
    if let Err(err) = r1 {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, shell_sub.as_ptr()) };
        return Err(err);
    }

    let cmd_sub = to_wide(EXPLORER_SEND_CMD_KEY);
    let mut cmd_hkey: HKEY = null_mut();
    let rc2 = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            cmd_sub.as_ptr(),
            0,
            null(),
            0,
            KEY_WRITE,
            null(),
            &mut cmd_hkey,
            null_mut(),
        )
    };
    if rc2 != ERROR_SUCCESS {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, shell_sub.as_ptr()) };
        return Err(format!("创建右键菜单命令键失败（错误码 {rc2}）"));
    }
    let r2 = set_reg_sz(cmd_hkey, None, &cmd_value);
    unsafe { RegCloseKey(cmd_hkey) };
    if let Err(err) = r2 {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, shell_sub.as_ptr()) };
        return Err(err);
    }
    Ok(())
}

pub fn open_system_keyboard_settings() {
    unsafe {
        let op = to_wide("open");
        let target = to_wide("ms-settings:typing");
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
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }
}

fn parse_hotkey_spec(spec: &str) -> Option<(u32, u32)> {
    let trimmed = spec.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "off" || trimmed == "none" {
        return None;
    }
    let mut mods: u32 = MOD_NOREPEAT;
    let mut key_token: Option<&str> = None;
    for raw in trimmed.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        match part {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            other => {
                if key_token.is_some() {
                    return None;
                }
                key_token = Some(other);
            }
        }
    }
    let key = key_token?;
    let (vk, is_fn_key) = if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_lowercase() {
            ((b - b'a' + 0x41) as u32, false)
        } else if b.is_ascii_digit() {
            (b as u32, false)
        } else {
            return None;
        }
    } else {
        match key {
            "f1" => (0x70, true),
            "f2" => (0x71, true),
            "f3" => (0x72, true),
            "f4" => (0x73, true),
            "f5" => (0x74, true),
            "f6" => (0x75, true),
            "f7" => (0x76, true),
            "f8" => (0x77, true),
            "f9" => (0x78, true),
            "f10" => (0x79, true),
            "f11" => (0x7A, true),
            "f12" => (0x7B, true),
            "space" => (0x20, false),
            "tab" => (0x09, false),
            "enter" | "return" => (0x0D, false),
            "grave" | "backquote" => (0xC0, false),
            "minus" => (0xBD, false),
            "equal" => (0xBB, false),
            "comma" => (0xBC, false),
            "period" => (0xBE, false),
            "slash" => (0xBF, false),
            "semicolon" => (0xBA, false),
            "bracketleft" => (0xDB, false),
            "bracketright" => (0xDD, false),
            "backslash" => (0xDC, false),
            "quote" => (0xDE, false),
            _ => return None,
        }
    };
    if mods == MOD_NOREPEAT && !is_fn_key {
        return None;
    }
    Some((mods, vk))
}

unsafe fn apply_hotkeys_on_window(
    hwnd: HWND,
    voice: &str,
    ai: &str,
    clipboard: &str,
    state: &AppState,
) {
    UnregisterHotKey(hwnd, HOTKEY_VOICE);
    UnregisterHotKey(hwnd, HOTKEY_AI);
    UnregisterHotKey(hwnd, HOTKEY_CLIPBOARD);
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
    if let Some((mods, vk)) = parse_hotkey_spec(clipboard) {
        if RegisterHotKey(hwnd, HOTKEY_CLIPBOARD, mods, vk) == 0 {
            state.log(format!("注册剪贴板历史热键 {clipboard} 失败（可能与其他软件冲突）"));
        } else {
            state.log(format!("已注册全局剪贴板历史热键：{clipboard}"));
        }
    }
}

pub fn reload_hotkeys(voice: &str, ai: &str, clipboard: &str) {
    if let Ok(mut g) = PENDING_HOTKEYS.lock() {
        *g = Some((voice.to_string(), ai.to_string(), clipboard.to_string()));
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

pub fn send_single_vk(vk: u16) {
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
    let inputs = [make_key(vk, 0), make_key(vk, KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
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
            if let Some(ClipboardContent::Text { text, .. }) = read_clipboard_content(2 * 1024 * 1024) {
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
    state.mark_local_clipboard_echo_hash(&crate::hash::hash_text(text));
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

pub fn paste_image_file_to_window(state: &AppState, target_hwnd: isize, path: &Path) -> bool {
    state.suppress_clipboard_for(std::time::Duration::from_secs(3));
    let Some(echo_hash) = write_clipboard_image_file(path) else {
        return false;
    };
    state.mark_local_clipboard_echo_hash(&echo_hash);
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

pub fn current_voice_level() -> f32 {
    (VOICE_RMS_LEVEL.load(Ordering::Relaxed) as f32 / 1000.0).clamp(0.0, 1.0)
}

pub fn cancel_audio_recording() {
    VOICE_RMS_LEVEL.store(0, Ordering::Relaxed);
    let rec = ACTIVE_RECORDER.lock().ok().and_then(|mut g| g.take());
    if let Some(rec) = rec {
        rec.stop_flag.store(true, Ordering::Relaxed);
        let _ = rec.join.join();
    }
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
        const CHUNK_BYTES: usize = 1600; // 50ms @ 16kHz 16-bit mono（驱动 20Hz 实时波形）
        const NUM_BUFS: usize = 8;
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
                            let lv = crate::d2d_layered::compute_pcm16_rms_level(&bufs[idx][..n]);
                            VOICE_RMS_LEVEL.store(lv, Ordering::Relaxed);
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
            VOICE_RMS_LEVEL.store(0, Ordering::Relaxed);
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
            drop(guard);
            let _ = join.join();
            Err(e)
        }
        Err(_) => {
            stop_flag.store(true, Ordering::Relaxed);
            drop(guard);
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

pub fn read_clipboard_content(max_bytes: u64) -> Option<ClipboardContent> {
    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
        }
        let result = (|| -> Option<ClipboardContent> {
            // 自建私有同步服务器场景不过滤敏感剪贴板，允许密码管理器、验证码等内容正常同步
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
            // 3. CF_UNICODETEXT（超长截断保留前段，尽量附带 HTML Format 富文本）
            if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
                let h = GetClipboardData(CF_UNICODETEXT);
                if !h.is_null() {
                    let sz = GlobalSize(h);
                    if sz > 0 {
                        let ptr = GlobalLock(h) as *const u16;
                        if !ptr.is_null() {
                            let total_u16 = sz / 2;
                            let cap_u16 = total_u16.min((max_bytes as usize).saturating_add(1));
                            let slice = std::slice::from_raw_parts(ptr, cap_u16);
                            let mut end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                            let raw_truncated = end == cap_u16 && cap_u16 < total_u16;
                            if end > 0 && (0xD800..=0xDBFF).contains(&slice[end - 1]) {
                                end -= 1;
                            }
                            let decoded = String::from_utf16_lossy(&slice[..end]);
                            GlobalUnlock(h);
                            let truncated =
                                crate::sync_clipboard::truncate_utf8_bytes(&decoded, max_bytes as usize);
                            let was_truncated = raw_truncated || truncated.len() < decoded.len();
                            if !truncated.is_empty() {
                                let mut html = String::new();
                                if !was_truncated {
                                    let html_fmt = RegisterClipboardFormatW(to_wide("HTML Format").as_ptr());
                                    if html_fmt != 0 && IsClipboardFormatAvailable(html_fmt) != 0 {
                                        let hh = GetClipboardData(html_fmt);
                                        if !hh.is_null() {
                                            let hsz = GlobalSize(hh);
                                            if hsz > 0 && (hsz as u64) <= max_bytes.saturating_add(65536) {
                                                let hptr = GlobalLock(hh) as *const u8;
                                                if !hptr.is_null() {
                                                    let raw = std::slice::from_raw_parts(hptr, hsz).to_vec();
                                                    GlobalUnlock(hh);
                                                    if let Some(frag) =
                                                        crate::sync_clipboard::extract_cf_html_fragment(&raw)
                                                    {
                                                        if truncated.len().saturating_add(frag.len())
                                                            <= max_bytes as usize
                                                        {
                                                            html = frag;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                return Some(ClipboardContent::Text {
                                    text: truncated.to_string(),
                                    html,
                                });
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
    write_clipboard_rich_text(text, "")
}

pub fn write_clipboard_rich_text(text: &str, html: &str) -> bool {
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    let cf_html = if html.is_empty() {
        None
    } else {
        Some(crate::sync_clipboard::wrap_cf_html(html))
    };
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
        if ok {
            if let Some(html_bytes) = cf_html {
                let html_fmt = RegisterClipboardFormatW(to_wide("HTML Format").as_ptr());
                if html_fmt != 0 {
                    let hh = GlobalAlloc(GMEM_MOVEABLE, html_bytes.len());
                    if !hh.is_null() {
                        let hptr = GlobalLock(hh) as *mut u8;
                        if !hptr.is_null() {
                            std::ptr::copy_nonoverlapping(
                                html_bytes.as_ptr(),
                                hptr,
                                html_bytes.len(),
                            );
                            GlobalUnlock(hh);
                            if SetClipboardData(html_fmt, hh).is_null() {
                                GlobalFree(hh);
                            }
                        } else {
                            GlobalFree(hh);
                        }
                    }
                }
            }
        }
        CloseClipboard();
        ok
    }
}

pub fn write_clipboard_image_file(path: &Path) -> Option<String> {
    let Ok(raw) = fs::read(path) else {
        return None;
    };
    let Ok(img) = image::load_from_memory(&raw) else {
        return None;
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut png_bytes = Vec::new();
    {
        let mut cursor = Cursor::new(&mut png_bytes);
        if img.write_to(&mut cursor, image::ImageFormat::Png).is_err() {
            return None;
        }
    }
    let dib = rgba_to_dib(w, h, rgba.as_raw());

    unsafe {
        if OpenClipboard(null_mut()) == 0 {
            return None;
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
        if ok {
            Some(crate::hash::deterministic_png_attachment_name_and_hash(&png_bytes).1)
        } else {
            None
        }
    }
}

fn dib_to_png(dib: &[u8]) -> Option<Vec<u8>> {
    // Wrap DIB with 14-byte BITMAPFILEHEADER and decode via image crate
    if dib.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?);
    if header_size < 40 || (header_size as usize) > dib.len() {
        return None;
    }
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);
    let palette_bytes = if bit_count <= 8 {
        let colors = if clr_used > 0 {
            clr_used
        } else {
            1u32.checked_shl(bit_count as u32)?
        };
        colors.checked_mul(4)?
    } else {
        0
    };
    let offset = 14u32.checked_add(header_size)?.checked_add(palette_bytes)?;
    let dib_len_u32 = u32::try_from(dib.len()).ok()?;
    let total_size = 14u32.checked_add(dib_len_u32)?;
    if offset > total_size {
        return None;
    }
    let cap = 14usize.checked_add(dib.len())?;
    let mut bmp = Vec::with_capacity(cap);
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

fn load_echoime_tray_icon(hinst: HINSTANCE) -> HICON {
    unsafe {
        let loaded = LoadImageW(
            hinst,
            1usize as *const u16,
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR,
        ) as HICON;
        if !loaded.is_null() {
            return loaded;
        }
        // 回退：钴蓝 #2563EB 圆底 + 白色声波图标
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
                        let is_white = (x >= 14 && x <= 17 && y >= 8 && y <= 23)
                            || ((x >= 9 && x <= 11 || x >= 20 && x <= 22) && y >= 11 && y <= 20);
                        if is_white {
                            pixels[idx] = 255;
                            pixels[idx + 1] = 255;
                            pixels[idx + 2] = 255;
                            pixels[idx + 3] = 255;
                        } else {
                            // #2563EB in BGRA
                            pixels[idx] = 0xEB;
                            pixels[idx + 1] = 0x63;
                            pixels[idx + 2] = 0x25;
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
                    HOTKEY_CLIPBOARD => {
                        let _ = ctx.action_tx.send(TrayAction::ClipboardHotkey);
                    }
                    _ => {}
                }
            }
            0
        }
        WM_RELOAD_HOTKEYS => {
            if let (Some(ctx), Ok(mut g)) = (WIN_CTX.get(), PENDING_HOTKEYS.lock()) {
                if let Some((voice, ai, clipboard)) = g.take() {
                    apply_hotkeys_on_window(hwnd, &voice, &ai, &clipboard, &ctx.state);
                }
            }
            0
        }
        WM_COPYDATA => {
            if lparam != 0 {
                let cds = &*(lparam as *const COPYDATASTRUCT);
                if cds.dwData == COPYDATA_OPEN_OR_SEND && cds.cbData <= 256 * 1024 {
                    let paths: Vec<String> = if cds.cbData > 0 && !cds.lpData.is_null() {
                        let bytes =
                            std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                        serde_json::from_slice(bytes).unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    if let Some(ctx) = WIN_CTX.get() {
                        let _ = ctx.action_tx.send(TrayAction::ExternalOpenOrSend(paths));
                    }
                    return 1;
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
                let mut pt: POINT = std::mem::zeroed();
                GetCursorPos(&mut pt);
                if let Some(ctx) = WIN_CTX.get() {
                    let _ = ctx
                        .action_tx
                        .send(TrayAction::ShowContextMenu {
                            x: pt.x,
                            y: pt.y,
                            anchor_rect: None,
                        });
                }
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            UnregisterHotKey(hwnd, HOTKEY_VOICE);
            UnregisterHotKey(hwnd, HOTKEY_AI);
            UnregisterHotKey(hwnd, HOTKEY_CLIPBOARD);
            RemoveClipboardFormatListener(hwnd);
            if TRAY_ICON_SHOWN.swap(false, Ordering::Relaxed) {
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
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
            apply_hotkeys_on_window(
                hwnd,
                &cfg.voice_hotkey,
                &cfg.ai_hotkey,
                &cfg.clipboard_hotkey,
                &state,
            );
        }
        let icon = load_echoime_tray_icon(hinst);
        if !is_tsf_ime_registered() {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = icon;
            let tip = to_wide("EchoIME 输入法（点击打开面板）");
            for (i, &c) in tip.iter().take(127).enumerate() {
                nid.szTip[i] = c;
            }
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                TRAY_ICON_SHOWN.store(true, Ordering::Relaxed);
            }
        }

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
