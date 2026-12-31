/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * Windows 命名管道 IME 服务（承载内置纯 Rust WowTypeEngine + 静默词库同步）。
 */
use crate::candidate_window::{self, ImeUiCommand, ImeUiPreferences};
use crate::custom_phrases::CustomPhrase;
use crate::platform::{self, TrayAction};
use crate::state::AppState;
use crate::weasel_config::{load_weasel_config, WeaselAppearanceConfig};
use echoime_core::ipc_protocol::IpcRequest;
#[cfg(windows)]
use echoime_core::ipc_protocol::{pipe_name_for_user, read_frame, write_frame, IpcResponse};
use echoime_core::rime_bootstrap::default_echoime_rime_dir;
use echoime_core::rime_engine::IpcRouter;
use echoime_core::wowtype_engine::{default_echoime_wowtype_dir, WowTypeEngine, WowTypeSettings};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
#[cfg(windows)]
use std::sync::TryLockError;
use std::thread;

fn is_typing_active(
    composing: bool,
    last_input_ms: u64,
    now_ms: u64,
    quiet_window_ms: u64,
) -> bool {
    if composing {
        return true;
    }
    last_input_ms > 0 && now_ms.saturating_sub(last_input_ms) < quiet_window_ms
}

struct MaintGuard(Arc<AtomicBool>);
impl MaintGuard {
    fn enter(flag: &Arc<AtomicBool>) -> Self {
        flag.store(true, Ordering::Release);
        Self(flag.clone())
    }
}
impl Drop for MaintGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// 供 `AppState` 与 `rime_sync` 调用的内置纯 Rust 拼音引擎句柄。
#[derive(Clone)]
pub struct BuiltinImeHandle {
    router: Arc<Mutex<IpcRouter<WowTypeEngine>>>,
    busy_maint: Arc<AtomicBool>,
    last_input_ms: Arc<AtomicU64>,
    is_composing: Arc<AtomicBool>,
    user_dir: PathBuf,
    wowtype_dir: PathBuf,
    sync_dir: PathBuf,
}

impl BuiltinImeHandle {
    pub fn user_dir(&self) -> &PathBuf {
        &self.user_dir
    }

    pub fn wowtype_dir(&self) -> &PathBuf {
        &self.wowtype_dir
    }

    pub fn sync_dir(&self) -> &PathBuf {
        &self.sync_dir
    }

    pub fn is_user_actively_typing(&self, quiet_window_ms: u64) -> bool {
        is_typing_active(
            self.is_composing.load(Ordering::Acquire),
            self.last_input_ms.load(Ordering::Acquire),
            crate::sync_clipboard::now_ms(),
            quiet_window_ms,
        )
    }

    pub fn wait_until_idle(&self, quiet_window_ms: u64, max_wait: std::time::Duration) -> bool {
        let start = std::time::Instant::now();
        while self.is_user_actively_typing(quiet_window_ms) {
            if start.elapsed() >= max_wait {
                return false;
            }
            thread::sleep(std::time::Duration::from_millis(150));
        }
        true
    }

    pub fn sync_user_data_silent(&self) -> Result<(), String> {
        let _guard_flag = MaintGuard::enter(&self.busy_maint);
        let mut guard = self
            .router
            .lock()
            .map_err(|_| "内置 Rime 引擎锁异常".to_string())?;
        guard.backend_mut().sync_user_data_silent()
    }

    pub fn deploy_silent(&self) -> Result<(), String> {
        let _guard_flag = MaintGuard::enter(&self.busy_maint);
        let mut guard = self
            .router
            .lock()
            .map_err(|_| "内置 Rime 引擎锁异常".to_string())?;
        guard.backend_mut().deploy_silent()
    }

    pub fn toggle_ascii_mode(&self) {
        if let Ok(mut guard) = self.router.lock() {
            let ev = guard.toggle_option_focused("ascii_mode");
            candidate_window::push_render_event(ev);
        }
    }

    pub fn toggle_simplification(&self) {
        if let Ok(mut guard) = self.router.lock() {
            let ev = guard.toggle_option_focused("simplification");
            candidate_window::push_render_event(ev);
        }
    }

    pub fn current_ascii_mode(&self) -> bool {
        self.router
            .lock()
            .map(|g| g.current_ascii_mode())
            .unwrap_or(false)
    }

    pub fn apply_input_behavior(
        &self,
        emoji_enabled: bool,
        auto_space_cn_en: bool,
        remember_app_mode: bool,
    ) {
        if let Ok(mut guard) = self.router.lock() {
            guard.set_input_behavior(emoji_enabled, auto_space_cn_en);
            guard.set_remember_app_mode(remember_app_mode);
        }
    }

    pub fn apply_weasel_settings(
        &self,
        wcfg: &WeaselAppearanceConfig,
        horizontal: bool,
        emoji_enabled: bool,
        auto_convert_symbol: bool,
        auto_pair_punct: bool,
    ) {
        let settings = wowtype_settings_from_weasel(
            wcfg,
            horizontal,
            emoji_enabled,
            auto_convert_symbol,
            auto_pair_punct,
        );
        if let Ok(mut guard) = self.router.lock() {
            guard.backend_mut().apply_settings(settings);
        }
    }

    pub fn apply_custom_phrases(&self, phrases: &[CustomPhrase]) {
        let items: Vec<(String, String, i32)> = phrases
            .iter()
            .map(|p| (p.code.clone(), p.text.clone(), p.weight))
            .collect();
        if let Ok(mut guard) = self.router.lock() {
            guard.backend_mut().set_custom_phrases(&items);
        }
    }

    pub fn reload_extra_dicts(&self) -> Result<usize, String> {
        let guard = self.router.lock().map_err(|_| "IME 引擎锁异常".to_string())?;
        guard.backend().reload_extra_dicts()
    }
}

pub fn wowtype_settings_from_weasel(
    wcfg: &WeaselAppearanceConfig,
    horizontal: bool,
    emoji_enabled: bool,
    auto_convert_symbol: bool,
    auto_pair_punct: bool,
) -> WowTypeSettings {
    WowTypeSettings {
        input_schema: wcfg.input_schema.clone(),
        page_size: wcfg.page_size.clamp(3, 9) as usize,
        horizontal,
        page_comma_period: wcfg.page_comma_period,
        switch_key: wcfg.switch_key.clone(),
        shift_switch_mode: wcfg.shift_switch_mode.clone(),
        trad_toggle_hotkey: wcfg.trad_toggle_hotkey.clone(),
        punct_toggle_hotkey: wcfg.punct_toggle_hotkey.clone(),
        emoji_enabled,
        typo_correction: wcfg.enable_correction,
        auto_convert_symbol,
        auto_pair_punct,
        fuzzy_zh_ch_sh: wcfg.fuzzy_zh_ch_sh,
        fuzzy_l_n: wcfg.fuzzy_l_n,
        fuzzy_f_h: wcfg.fuzzy_f_h,
        fuzzy_r_l: wcfg.fuzzy_r_l,
        fuzzy_an_ang: wcfg.fuzzy_an_ang,
        fuzzy_en_eng: wcfg.fuzzy_en_eng,
        fuzzy_in_ing: wcfg.fuzzy_in_ing,
        fuzzy_ian_iang: wcfg.fuzzy_ian_iang,
        fuzzy_uan_uang: wcfg.fuzzy_uan_uang,
    }
}

fn resolve_wowtype_data_dir(exe_dir: &std::path::Path) -> Option<PathBuf> {
    if let Some(env_dir) = std::env::var_os("ECHOIME_WOWTYPE_DATA_DIR") {
        let p = PathBuf::from(env_dir);
        if p.join("lexicon.tsv").is_file() {
            return Some(p);
        }
    }
    for cand in [
        exe_dir.join("wowtype-data"),
        exe_dir.join("data"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime/wowtype-data"),
    ] {
        if cand.join("lexicon.tsv").is_file() {
            return Some(cand);
        }
    }
    None
}

/// 从当前应用状态构造 IME 浮窗偏好快照。
pub fn prefs_from_state(state: &AppState) -> ImeUiPreferences {
    let cfg = state.config.read().unwrap();
    ImeUiPreferences {
        theme_id: cfg.ime_theme_id.clone(),
        horizontal: cfg.ime_horizontal,
        font_size: cfg.ime_font_size,
        show_floating_bar: cfg.ime_show_floating_bar,
        show_mode_pill: cfg.ime_show_mode_pill,
        floating_bar_x: cfg.ime_floating_bar_x,
        floating_bar_y: cfg.ime_floating_bar_y,
        voice_recording: state.voice_recording.load(Ordering::Relaxed),
    }
}

/// 启动内置纯 Rust WowType 引擎与命名管道服务（若未找到 `wowtype-data/lexicon.tsv`，返回 `None` 降级为伴侣模式）。
pub fn try_start_builtin_ime(
    state: &Arc<AppState>,
    action_tx: mpsc::Sender<TrayAction>,
) -> Option<BuiltinImeHandle> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))?;

    let Some(data_dir) = resolve_wowtype_data_dir(&exe_dir) else {
        state.log(format!(
            "未检测到 wowtype-data/lexicon.tsv（搜索目录 {}），当前以伴侣模式运行",
            exe_dir.display()
        ));
        return None;
    };

    let (
        device_id,
        horizontal,
        emoji_enabled,
        auto_space,
        auto_convert_symbol,
        auto_pair_punct,
        remember_app,
        custom_phrases,
    ) = {
        let cfg = state.config.read().unwrap();
        (
            cfg.device_id.clone(),
            cfg.ime_horizontal,
            cfg.ime_emoji_enabled,
            cfg.ime_auto_space_cn_en,
            cfg.ime_auto_convert_symbol,
            cfg.ime_auto_pair_punct,
            cfg.ime_remember_app_mode,
            cfg.custom_phrases.clone(),
        )
    };
    let user_dir = default_echoime_rime_dir();
    let sync_dir = user_dir.join("sync");
    let wowtype_dir = default_echoime_wowtype_dir();
    let _ = std::fs::create_dir_all(&user_dir);
    let _ = std::fs::create_dir_all(&sync_dir);

    let wcfg = load_weasel_config(&user_dir);
    let initial_settings = wowtype_settings_from_weasel(
        &wcfg,
        horizontal,
        emoji_enabled,
        auto_convert_symbol,
        auto_pair_punct,
    );

    let mut engine = match WowTypeEngine::start(
        &data_dir,
        &wowtype_dir,
        &sync_dir,
        &device_id,
        initial_settings,
    ) {
        Ok(e) => {
            state.log(format!(
                "{}（数据 {}，用户词库 {}）",
                e.summary(),
                data_dir.display(),
                wowtype_dir.display()
            ));
            e
        }
        Err(e) => {
            state.log(format!("启动内置 WowType 引擎失败（降级为伴侣模式）：{e}"));
            return None;
        }
    };

    if !custom_phrases.is_empty() {
        let items: Vec<(String, String, i32)> = custom_phrases
            .iter()
            .map(|p| (p.code.clone(), p.text.clone(), p.weight))
            .collect();
        engine.set_custom_phrases(&items);
    } else {
        let rime_phrase = user_dir.join("custom_phrase.txt");
        if rime_phrase.is_file() {
            engine.load_rime_custom_phrase_file(&rime_phrase);
        }
    }

    let mut ipc_router = IpcRouter::new(engine);
    ipc_router.set_input_behavior(emoji_enabled, auto_space);
    ipc_router.set_remember_app_mode(remember_app);
    let router = Arc::new(Mutex::new(ipc_router));
    let busy_maint = Arc::new(AtomicBool::new(false));
    let last_input_ms = Arc::new(AtomicU64::new(0));
    let is_composing = Arc::new(AtomicBool::new(false));
    let handle = BuiltinImeHandle {
        router: router.clone(),
        busy_maint: busy_maint.clone(),
        last_input_ms: last_input_ms.clone(),
        is_composing: is_composing.clone(),
        user_dir,
        wowtype_dir,
        sync_dir,
    };

    let (cmd_tx, cmd_rx) = mpsc::channel::<ImeUiCommand>();
    candidate_window::start_ime_ui_thread(prefs_from_state(state), cmd_tx);
    {
        let st = state.clone();
        let r = router.clone();
        let tx = action_tx.clone();
        thread::spawn(move || handle_ime_ui_commands(st, r, tx, cmd_rx));
    }
    register_server_exe_in_hkcu();

    #[cfg(windows)]
    {
        let st = state.clone();
        thread::spawn(move || {
            run_windows_pipe_server(st, router, busy_maint, last_input_ms, is_composing, action_tx)
        });
    }

    Some(handle)
}

fn handle_ime_ui_commands(
    state: Arc<AppState>,
    router: Arc<Mutex<IpcRouter<WowTypeEngine>>>,
    action_tx: mpsc::Sender<TrayAction>,
    cmd_rx: mpsc::Receiver<ImeUiCommand>,
) {
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            ImeUiCommand::SelectCandidate {
                session_id,
                page_no,
                index,
                label,
            } => {
                if let Some(target_page) = page_no {
                    let Ok(mut guard) = router.lock() else {
                        continue;
                    };
                    if guard.focused_session_id() != Some(session_id)
                        || !guard.backend_mut().jump_to_page(session_id, target_page, index)
                    {
                        continue;
                    }
                    // jump_to_page 已把 grid_cursor 与 Session 光标定位到目标候选，发 VK_SPACE 直接上屏，
                    // 兼容变长跨列网格与 v 模式计算器（避免数字键拼进算式）
                    drop(guard);
                    platform::send_single_vk(0x20);
                    continue;
                }
                let select_vk = if label.is_empty() {
                    if index < 9 {
                        Some(0x31 + index as u16)
                    } else {
                        None
                    }
                } else if label.chars().count() == 1 {
                    match label.chars().next() {
                        Some(c @ '1'..='9') => Some(c as u16),
                        Some(c) if c.is_ascii_alphabetic() => {
                            Some(c.to_ascii_uppercase() as u16)
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                if let Some(vk) = select_vk {
                    platform::send_single_vk(vk);
                }
            }
            ImeUiCommand::DeleteCandidate {
                session_id,
                page_no,
                index,
            } => {
                if let Ok(mut guard) = router.lock() {
                    if let Some(ev) =
                        guard.delete_candidate_on_current_page(session_id, page_no, index)
                    {
                        candidate_window::push_render_event(ev);
                    }
                }
            }
            ImeUiCommand::ChangePage {
                session_id,
                backward,
            } => {
                if let Ok(mut guard) = router.lock() {
                    let (_, ev) = guard.handle(IpcRequest::ChangePage {
                        session_id,
                        backward,
                    });
                    if let Some(ev) = ev {
                        candidate_window::push_render_event(ev);
                    }
                }
            }
            ImeUiCommand::ToggleAsciiMode => {
                if let Ok(mut guard) = router.lock() {
                    let ev = guard.toggle_option_focused("ascii_mode");
                    guard.record_current_app_ascii(ev.status.is_ascii_mode);
                    candidate_window::push_render_event(ev);
                }
            }
            ImeUiCommand::ToggleCapsLock => {
                platform::send_single_vk(0x14);
            }
            ImeUiCommand::ToggleSimplification => {
                if let Ok(mut guard) = router.lock() {
                    let ev = guard.toggle_option_focused("simplification");
                    candidate_window::push_render_event(ev);
                }
            }
            ImeUiCommand::ToggleHorizontal => {
                let (horizontal, emoji_enabled, auto_convert_symbol, auto_pair_punct) = {
                    let mut cfg = state.config.write().unwrap();
                    cfg.ime_horizontal = !cfg.ime_horizontal;
                    let _ = cfg.save_atomic(&state.config_path);
                    (
                        cfg.ime_horizontal,
                        cfg.ime_emoji_enabled,
                        cfg.ime_auto_convert_symbol,
                        cfg.ime_auto_pair_punct,
                    )
                };
                let wcfg = load_weasel_config(&default_echoime_rime_dir());
                if let Ok(mut guard) = router.lock() {
                    guard.backend_mut().apply_settings(wowtype_settings_from_weasel(
                        &wcfg,
                        horizontal,
                        emoji_enabled,
                        auto_convert_symbol,
                        auto_pair_punct,
                    ));
                }
                candidate_window::update_preferences(prefs_from_state(&state));
            }
            ImeUiCommand::HideFloatingBar => {
                {
                    let mut cfg = state.config.write().unwrap();
                    cfg.ime_show_floating_bar = false;
                    let _ = cfg.save_atomic(&state.config_path);
                }
                candidate_window::update_preferences(prefs_from_state(&state));
            }
            ImeUiCommand::SaveFloatingBarPos { x, y } => {
                let mut cfg = state.config.write().unwrap();
                cfg.ime_floating_bar_x = x;
                cfg.ime_floating_bar_y = y;
                let _ = cfg.save_atomic(&state.config_path);
            }
            ImeUiCommand::ShowFloatingBarMenu { x, y, anchor_rect } => {
                let _ = action_tx.send(TrayAction::ShowContextMenu { x, y, anchor_rect });
            }
            ImeUiCommand::ToggleVoiceInput => {
                let _ = action_tx.send(TrayAction::VoiceHotkey);
            }
            ImeUiCommand::OpenAiAssistant => {
                let _ = action_tx.send(TrayAction::AiHotkey);
            }
            ImeUiCommand::OpenSettings => {
                let _ = action_tx.send(TrayAction::OpenUi);
            }
        }
    }
}

#[cfg(windows)]
fn register_server_exe_in_hkcu() {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let subkey: Vec<u16> = "Software\\EchoIME\\IME\0".encode_utf16().collect();
    let val_name: Vec<u16> = "ServerExe\0".encode_utf16().collect();
    let exe_w: Vec<u16> = exe
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null_mut(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        ) == 0
        {
            let _ = RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                exe_w.as_ptr() as *const u8,
                (exe_w.len() * 2) as u32,
            );
            RegCloseKey(hkey);
        }
    }
}

#[cfg(not(windows))]
fn register_server_exe_in_hkcu() {}

#[cfg(windows)]
fn nonblocking_maint_response(req: &IpcRequest) -> IpcResponse {
    match req {
        IpcRequest::Echo { session_id } => IpcResponse::Alive {
            session_id: *session_id,
        },
        IpcRequest::StartSession { .. } => IpcResponse::Error {
            message: "词库维护中".to_string(),
        },
        IpcRequest::ProcessKey { .. }
        | IpcRequest::CommitComposition { .. }
        | IpcRequest::ClearComposition { .. }
        | IpcRequest::SelectCandidate { .. }
        | IpcRequest::HighlightCandidate { .. }
        | IpcRequest::ChangePage { .. } => IpcResponse::KeyResult {
            eaten: false,
            commit: None,
            cursor_delta: 0,
            delete_before: 0,
            delete_next: false,
            context: Default::default(),
            status: Default::default(),
        },
        IpcRequest::FocusIn { .. }
        | IpcRequest::GetStatus { .. }
        | IpcRequest::SetOption { .. }
        | IpcRequest::ToggleOption { .. } => IpcResponse::State {
            context: Default::default(),
            status: Default::default(),
        },
        IpcRequest::EndSession { .. }
        | IpcRequest::FocusOut { .. }
        | IpcRequest::UpdateCaret { .. }
        | IpcRequest::ShowContextMenu { .. } => IpcResponse::Ok,
    }
}

#[cfg(windows)]
fn foreground_process_name() -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if hproc.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(hproc, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(hproc);
        if ok == 0 || len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/'])
            .next()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
    }
}

#[cfg(windows)]
fn run_windows_pipe_server(
    state: Arc<AppState>,
    router: Arc<Mutex<IpcRouter<WowTypeEngine>>>,
    busy_maint: Arc<AtomicBool>,
    last_input_ms: Arc<AtomicU64>,
    is_composing: Arc<AtomicBool>,
    action_tx: mpsc::Sender<TrayAction>,
) {
    use std::io::{self, Read, Write};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, LocalFree, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    #[link(name = "advapi32")]
    extern "system" {
        fn GetUserNameW(lp_buffer: *mut u16, pcb_buffer: *mut u32) -> i32;
    }

    fn current_windows_username() -> String {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let ok = unsafe { GetUserNameW(buf.as_mut_ptr(), &mut len) };
        if ok != 0 && len > 1 {
            let n = (len as usize).saturating_sub(1).min(buf.len());
            let name = String::from_utf16_lossy(&buf[..n]).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
        std::env::var("USERNAME").unwrap_or_else(|_| "default".to_string())
    }

    fn current_user_sid_string() -> Option<String> {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0
                || token.is_null()
            {
                return None;
            }
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
            if needed == 0 {
                CloseHandle(token);
                return None;
            }
            let mut buf = vec![0u8; needed as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                needed,
                &mut needed,
            );
            CloseHandle(token);
            if ok == 0 {
                return None;
            }
            let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut sid_w: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(token_user.User.Sid, &mut sid_w) == 0 || sid_w.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *sid_w.add(len) != 0 {
                len += 1;
            }
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_w, len));
            LocalFree(sid_w as *mut std::ffi::c_void);
            if sid.starts_with("S-") {
                Some(sid)
            } else {
                None
            }
        }
    }

    struct PipeStream(HANDLE);
    impl Read for PipeStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut n = 0u32;
            let ok = unsafe {
                ReadFile(
                    self.0,
                    buf.as_mut_ptr(),
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(n as usize)
        }
    }
    impl Write for PipeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut n = 0u32;
            let ok = unsafe {
                WriteFile(
                    self.0,
                    buf.as_ptr(),
                    buf.len().min(u32::MAX as usize) as u32,
                    &mut n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(n as usize)
        }
        fn flush(&mut self) -> io::Result<()> {
            unsafe {
                FlushFileBuffers(self.0);
            }
            Ok(())
        }
    }

    let user = current_windows_username();
    let pipe_name = pipe_name_for_user(&user);
    let pipe_w: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    state.log(format!("EchoIME 命名管道服务已监听：{pipe_name}"));

    // 放行 Low Integrity 与 ALL APPLICATION PACKAGES（UWP/Win11 记事本等），
    // 仅授予 SYSTEM、当前用户 SID 与 AppContainer 读写权限，移除宽泛 AU 并拒绝远程客户端
    let sddl_str = match current_user_sid_string() {
        Some(user_sid) => format!(
            "S:(ML;;NW;;;LW)D:(A;;GRGW;;;SY)(A;;GRGW;;;{user_sid})(A;;GRGW;;;AC)\0"
        ),
        None => "S:(ML;;NW;;;LW)D:(A;;GRGW;;;SY)(A;;GRGW;;;OW)(A;;GRGW;;;AC)\0".to_string(),
    };
    let sddl: Vec<u16> = sddl_str.encode_utf16().collect();
    let mut sd: *mut std::ffi::c_void = std::ptr::null_mut();
    let has_sd = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1, // SDDL_REVISION_1
            &mut sd,
            std::ptr::null_mut(),
        ) != 0
    };
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let sa_ptr = if has_sd {
        &mut sa as *mut SECURITY_ATTRIBUTES
    } else {
        std::ptr::null_mut()
    };

    const PIPE_REJECT_REMOTE_CLIENTS_FLAG: u32 = 0x0000_0008;
    let mut first_instance = true;
    while !state.shutdown.load(Ordering::Relaxed) {
        let open_mode = if first_instance {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            PIPE_ACCESS_DUPLEX
        };
        let pipe = unsafe {
            CreateNamedPipeW(
                pipe_w.as_ptr(),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS_FLAG,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                sa_ptr,
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            if first_instance {
                state.log(format!(
                    "EchoIME 命名管道首实例创建失败（错误码 {}），稍后重试",
                    unsafe { GetLastError() }
                ));
            }
            thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }
        first_instance = false;
        let connected = unsafe {
            let ok = ConnectNamedPipe(pipe, std::ptr::null_mut());
            ok != 0 || GetLastError() == ERROR_PIPE_CONNECTED
        };
        if !connected {
            unsafe {
                CloseHandle(pipe);
            }
            continue;
        }

        let r = router.clone();
        let busy = busy_maint.clone();
        let last_in = last_input_ms.clone();
        let comp = is_composing.clone();
        let tx = action_tx.clone();
        let raw_handle = pipe as isize;
        thread::spawn(move || {
            let mut stream = PipeStream(raw_handle as HANDLE);
            loop {
                let req: IpcRequest = match read_frame(&mut stream) {
                    Ok(v) => v,
                    Err(_) => break,
                };
                if let IpcRequest::ShowContextMenu { x, y, .. } = req {
                    let _ = tx.send(TrayAction::ShowContextMenu {
                        x,
                        y,
                        anchor_rect: None,
                    });
                    if write_frame(&mut stream, &IpcResponse::Ok).is_err() {
                        break;
                    }
                    continue;
                }
                if matches!(
                    req,
                    IpcRequest::ProcessKey { .. }
                        | IpcRequest::SelectCandidate { .. }
                        | IpcRequest::HighlightCandidate { .. }
                        | IpcRequest::ChangePage { .. }
                        | IpcRequest::CommitComposition { .. }
                ) {
                    last_in.store(crate::sync_clipboard::now_ms(), Ordering::Release);
                }
                let clear_comp = matches!(
                    req,
                    IpcRequest::FocusOut { .. }
                        | IpcRequest::EndSession { .. }
                        | IpcRequest::ClearComposition { .. }
                        | IpcRequest::CommitComposition { .. }
                );
                let focus_in_sid = match req {
                    IpcRequest::FocusIn { session_id, .. } => Some(session_id),
                    _ => None,
                };
                let (mut resp, mut ui_ev) = if busy.load(Ordering::Acquire) {
                    match r.try_lock() {
                        Ok(mut guard) => guard.handle(req),
                        Err(TryLockError::WouldBlock) => (nonblocking_maint_response(&req), None),
                        Err(TryLockError::Poisoned(_)) => (
                            IpcResponse::Error {
                                message: "引擎锁异常".to_string(),
                            },
                            None,
                        ),
                    }
                } else {
                    match r.lock() {
                        Ok(mut guard) => guard.handle(req),
                        Err(_) => (
                            IpcResponse::Error {
                                message: "引擎锁异常".to_string(),
                            },
                            None,
                        ),
                    }
                };
                if !busy.load(Ordering::Acquire) {
                    if let Some(sid) = focus_in_sid {
                        if let Some(app_name) = foreground_process_name() {
                            if let Ok(mut guard) = r.try_lock() {
                                if let Some(app_ev) = guard.sync_foreground_app(sid, &app_name) {
                                    resp = IpcResponse::State {
                                        context: app_ev.context.clone(),
                                        status: app_ev.status.clone(),
                                    };
                                    ui_ev = Some(app_ev);
                                }
                            }
                        }
                    } else if let Some(ref ev) = ui_ev {
                        if let Ok(mut guard) = r.try_lock() {
                            guard.record_current_app_ascii(ev.status.is_ascii_mode);
                        }
                    }
                }
                if clear_comp {
                    comp.store(false, Ordering::Release);
                } else if let Some(ref ev) = ui_ev {
                    comp.store(ev.status.is_composing, Ordering::Release);
                }
                if let Some(ev) = ui_ev {
                    candidate_window::push_render_event(ev);
                }
                if write_frame(&mut stream, &resp).is_err() {
                    break;
                }
            }
            unsafe {
                DisconnectNamedPipe(raw_handle as HANDLE);
                CloseHandle(raw_handle as HANDLE);
            }
        });
    }

    if has_sd && !sd.is_null() {
        unsafe {
            LocalFree(sd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_typing_active;

    #[test]
    fn typing_active_checks_composing_and_quiet_window() {
        assert!(is_typing_active(true, 0, 10_000, 5_000));
        assert!(is_typing_active(false, 8_000, 10_000, 5_000));
        assert!(!is_typing_active(false, 4_000, 10_000, 5_000));
        assert!(!is_typing_active(false, 0, 10_000, 5_000));
    }
}
