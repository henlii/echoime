/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * Windows 原生 Win32 + WebView2 宿主（零本地 HTTP 端口，动态加载 WebView2Loader.dll）。
 * 承载两个独立窗口槽位：
 * - 独立配置向导窗口（680×560，首次安装自动弹出，也可从设置菜单第 1 项调起）
 * - 设置中心窗口（1020×700，微信输入法极简风）
 */
#[cfg(not(windows))]
use crate::state::AppState;
#[cfg(not(windows))]
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Settings,
    Wizard,
    Transfer,
}

#[cfg(windows)]
mod win_impl {
    use super::WindowKind;
    use crate::config::data_dir;
    use crate::settings_bridge;
    use crate::state::AppState;
    use serde_json::{json, Value};
    use std::cell::RefCell;
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleW, GetProcAddress, LoadLibraryW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, KillTimer, LoadImageW, MessageBoxW, PostMessageW,
        PostQuitMessage, RegisterClassW, SendMessageW, SetForegroundWindow, SetTimer, ShowWindow,
        TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, HWND_MESSAGE, ICON_BIG,
        ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, MB_ICONWARNING, MB_OK, MSG, SM_CXSCREEN,
        SM_CYSCREEN, SW_RESTORE, SW_SHOW, WM_APP, WM_CLOSE, WM_DESTROY, WM_SETICON, WM_SIZE,
        WM_TIMER, WNDCLASSW, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
    };

    const WEBUI_HTML: &str = include_str!("../webui/dist/index.html");

    const WM_OPEN_SETTINGS: u32 = WM_APP + 101;
    const WM_OPEN_WIZARD: u32 = WM_APP + 102;
    const WM_CLOSE_WIZARD: u32 = WM_APP + 103;
    const WM_PUSH_EVENT: u32 = WM_APP + 104;
    const WM_QUIT_APP: u32 = WM_APP + 105;
    const WM_OPEN_TRANSFER: u32 = WM_APP + 106;
    const TIMER_SNAPSHOT_SYNC: usize = 901;

    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn OleInitialize(pv_reserved: *mut c_void) -> i32;
        fn OleUninitialize();
    }

    // ==================== 精确核对自 WebView2.h 的 COM Vtable ====================
    type HRESULT = i32;
    type CreateEnvFn = unsafe extern "system" fn(
        browser_exe_folder: *const u16,
        user_data_folder: *const u16,
        env_options: *mut c_void,
        handler: *mut c_void,
    ) -> HRESULT;

    #[repr(C)]
    struct ComObject {
        vtbl: *const *const c_void,
    }

    unsafe fn com_release(obj: *mut c_void) {
        if obj.is_null() {
            return;
        }
        let vtbl = (*(obj as *const ComObject)).vtbl;
        let release: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl.add(2));
        release(obj);
    }

    unsafe fn env_create_controller(
        env: *mut c_void,
        hwnd: HWND,
        handler: *mut c_void,
    ) -> HRESULT {
        let vtbl = (*(env as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, HWND, *mut c_void) -> HRESULT =
            std::mem::transmute(*vtbl.add(3));
        f(env, hwnd, handler)
    }

    unsafe fn ctrl_put_is_visible(ctrl: *mut c_void, visible: i32) -> HRESULT {
        let vtbl = (*(ctrl as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
            std::mem::transmute(*vtbl.add(4));
        f(ctrl, visible)
    }

    unsafe fn ctrl_put_bounds(ctrl: *mut c_void, bounds: RECT) -> HRESULT {
        let vtbl = (*(ctrl as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, RECT) -> HRESULT =
            std::mem::transmute(*vtbl.add(6));
        f(ctrl, bounds)
    }

    unsafe fn ctrl_close(ctrl: *mut c_void) -> HRESULT {
        let vtbl = (*(ctrl as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void) -> HRESULT =
            std::mem::transmute(*vtbl.add(24));
        f(ctrl)
    }

    unsafe fn ctrl_get_webview(ctrl: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        let vtbl = (*(ctrl as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
            std::mem::transmute(*vtbl.add(25));
        f(ctrl, out)
    }

    unsafe fn wv_get_settings(wv: *mut c_void, out: *mut *mut c_void) -> HRESULT {
        let vtbl = (*(wv as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
            std::mem::transmute(*vtbl.add(3));
        f(wv, out)
    }

    unsafe fn wv_navigate_to_string(wv: *mut c_void, html: *const u16) -> HRESULT {
        let vtbl = (*(wv as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT =
            std::mem::transmute(*vtbl.add(6));
        f(wv, html)
    }

    unsafe fn wv_post_web_message_as_json(wv: *mut c_void, json_w: *const u16) -> HRESULT {
        let vtbl = (*(wv as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT =
            std::mem::transmute(*vtbl.add(32));
        f(wv, json_w)
    }

    unsafe fn wv_add_web_message_received(
        wv: *mut c_void,
        handler: *mut c_void,
        token: *mut i64,
    ) -> HRESULT {
        let vtbl = (*(wv as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT =
            std::mem::transmute(*vtbl.add(34));
        f(wv, handler, token)
    }

    unsafe fn settings_put_bool(settings: *mut c_void, slot: usize, val: i32) -> HRESULT {
        let vtbl = (*(settings as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT =
            std::mem::transmute(*vtbl.add(slot));
        f(settings, val)
    }

    unsafe fn args_try_get_string(args: *mut c_void, out: *mut *mut u16) -> HRESULT {
        let vtbl = (*(args as *const ComObject)).vtbl;
        let f: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> HRESULT =
            std::mem::transmute(*vtbl.add(5));
        f(args, out)
    }

    #[repr(C)]
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct ComGuid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    const IID_IUNKNOWN: ComGuid = ComGuid {
        data1: 0x0000_0000,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    // ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler
    const IID_CREATE_ENV_HANDLER: ComGuid = ComGuid {
        data1: 0x4E8A_3389,
        data2: 0xC9D8,
        data3: 0x4BD2,
        data4: [0xB6, 0xB5, 0x12, 0x4F, 0xEE, 0x6C, 0xC1, 0x4D],
    };
    // ICoreWebView2CreateCoreWebView2ControllerCompletedHandler
    const IID_CREATE_CTRL_HANDLER: ComGuid = ComGuid {
        data1: 0x6C48_19F3,
        data2: 0xC9B7,
        data3: 0x4260,
        data4: [0x81, 0x27, 0xC9, 0xF5, 0xBD, 0xE7, 0xF6, 0x8C],
    };
    // ICoreWebView2WebMessageReceivedEventHandler
    const IID_WEB_MSG_HANDLER: ComGuid = ComGuid {
        data1: 0x5721_3F19,
        data2: 0x00E6,
        data3: 0x49FA,
        data4: [0x8E, 0x07, 0x89, 0x8E, 0xA0, 0x1E, 0xCB, 0xD2],
    };

    const E_POINTER: HRESULT = 0x8000_4003u32 as i32;
    const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;

    // ==================== 通用 COM 回调对象 ====================
    #[repr(C)]
    struct CallbackVtbl {
        qi: unsafe extern "system" fn(*mut c_void, *const c_void, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        invoke: unsafe extern "system" fn(*mut c_void, isize, *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct ComCallback {
        vtbl: *const CallbackVtbl,
        ref_count: AtomicU32,
        expected_iid: ComGuid,
        kind: WindowKind,
        on_invoke: fn(WindowKind, isize, *mut c_void),
    }

    static CALLBACK_VTBL: CallbackVtbl = CallbackVtbl {
        qi: cb_qi,
        add_ref: cb_add_ref,
        release: cb_release,
        invoke: cb_invoke,
    };

    unsafe extern "system" fn cb_qi(
        this: *mut c_void,
        riid: *const c_void,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        if riid.is_null() {
            *ppv = null_mut();
            return E_NOINTERFACE;
        }
        let requested = *(riid as *const ComGuid);
        let obj = &*(this as *const ComCallback);
        if requested == IID_IUNKNOWN || requested == obj.expected_iid {
            *ppv = this;
            cb_add_ref(this);
            0 // S_OK
        } else {
            *ppv = null_mut();
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn cb_add_ref(this: *mut c_void) -> u32 {
        let obj = &*(this as *const ComCallback);
        obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn cb_release(this: *mut c_void) -> u32 {
        let obj = &*(this as *const ComCallback);
        let prev = obj.ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this as *mut ComCallback));
        }
        prev - 1
    }

    unsafe extern "system" fn cb_invoke(
        this: *mut c_void,
        arg1: isize,
        arg2: *mut c_void,
    ) -> HRESULT {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let obj = &*(this as *const ComCallback);
            (obj.on_invoke)(obj.kind, arg1, arg2);
        }));
        0
    }

    fn make_callback(
        kind: WindowKind,
        expected_iid: ComGuid,
        on_invoke: fn(WindowKind, isize, *mut c_void),
    ) -> *mut c_void {
        Box::into_raw(Box::new(ComCallback {
            vtbl: &CALLBACK_VTBL,
            ref_count: AtomicU32::new(1),
            expected_iid,
            kind,
            on_invoke,
        })) as *mut c_void
    }

    // ==================== 宿主全局通信状态 ====================
    static CTRL_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
    static PENDING_OPEN: OnceLock<Mutex<Option<(Option<String>, Option<String>, bool)>>> =
        OnceLock::new();
    static PENDING_TRANSFER_PEER: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    static PENDING_EVENTS: OnceLock<Mutex<Vec<(Option<WindowKind>, String)>>> = OnceLock::new();

    fn pending_open() -> &'static Mutex<Option<(Option<String>, Option<String>, bool)>> {
        PENDING_OPEN.get_or_init(|| Mutex::new(None))
    }

    fn pending_transfer_peer() -> &'static Mutex<Option<String>> {
        PENDING_TRANSFER_PEER.get_or_init(|| Mutex::new(None))
    }

    fn pending_events() -> &'static Mutex<Vec<(Option<WindowKind>, String)>> {
        PENDING_EVENTS.get_or_init(|| Mutex::new(Vec::new()))
    }

    struct WebWindowSlot {
        hwnd: HWND,
        controller: *mut c_void,
        webview: *mut c_void,
        pending_nav: Option<Value>,
    }

    struct HostState {
        state: Arc<AppState>,
        ctrl_hwnd: HWND,
        env: *mut c_void,
        env_creating: bool,
        settings: Option<WebWindowSlot>,
        wizard: Option<WebWindowSlot>,
        transfer: Option<WebWindowSlot>,
    }

    thread_local! {
        static HOST: RefCell<Option<HostState>> = const { RefCell::new(None) };
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    unsafe fn apply_dark_titlebar(hwnd: HWND, dark: bool) {
        let val: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &val as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );
    }

    unsafe fn load_create_env_fn() -> Option<CreateEnvFn> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))?;
        let dll = exe_dir.join("WebView2Loader.dll");
        let dll_w = to_wide(&dll.to_string_lossy());
        let hmod = LoadLibraryW(dll_w.as_ptr());
        if hmod.is_null() {
            return None;
        }
        let sym = b"CreateCoreWebView2EnvironmentWithOptions\0";
        let proc_ptr = GetProcAddress(hmod, sym.as_ptr())?;
        Some(std::mem::transmute(proc_ptr))
    }

    fn on_env_created(_kind: WindowKind, hr: isize, env_ptr: *mut c_void) {
        if (hr as i32) < 0 || env_ptr.is_null() {
            unsafe {
                let title = to_wide("EchoIME 输入法");
                let msg = to_wide(
                    "未能初始化 Microsoft Edge WebView2 运行时，无法打开设置窗口。\n\
                     请确认系统已安装 Edge WebView2 Runtime 后重试。",
                );
                MessageBoxW(null_mut(), msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING);
            }
            HOST.with(|c| {
                if let Ok(mut b) = c.try_borrow_mut() {
                    if let Some(ref mut h) = *b {
                        h.env_creating = false;
                    }
                }
            });
            return;
        }
        unsafe {
            // AddRef 长期持有 environment
            let vtbl = (*(env_ptr as *const ComObject)).vtbl;
            let add_ref: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(1));
            add_ref(env_ptr);
        }
        let to_attach: Vec<(WindowKind, HWND)> = HOST.with(|c| {
            let Ok(mut b) = c.try_borrow_mut() else {
                return Vec::new();
            };
            let Some(ref mut h) = *b else {
                return Vec::new();
            };
            h.env = env_ptr;
            h.env_creating = false;
            let mut out = Vec::new();
            if let Some(ref s) = h.settings {
                if s.controller.is_null() {
                    out.push((WindowKind::Settings, s.hwnd));
                }
            }
            if let Some(ref w) = h.wizard {
                if w.controller.is_null() {
                    out.push((WindowKind::Wizard, w.hwnd));
                }
            }
            if let Some(ref t) = h.transfer {
                if t.controller.is_null() {
                    out.push((WindowKind::Transfer, t.hwnd));
                }
            }
            out
        });
        for (k, hwnd) in to_attach {
            let cb = make_callback(k, IID_CREATE_CTRL_HANDLER, on_controller_created);
            unsafe {
                let _ = env_create_controller(env_ptr, hwnd, cb);
                com_release(cb);
            }
        }
    }

    fn on_controller_created(kind: WindowKind, hr: isize, ctrl_ptr: *mut c_void) {
        if (hr as i32) < 0 || ctrl_ptr.is_null() {
            return;
        }
        unsafe {
            let vtbl = (*(ctrl_ptr as *const ComObject)).vtbl;
            let add_ref: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(1));
            add_ref(ctrl_ptr);

            let mut wv_ptr: *mut c_void = null_mut();
            if ctrl_get_webview(ctrl_ptr, &mut wv_ptr) < 0 || wv_ptr.is_null() {
                com_release(ctrl_ptr);
                return;
            }

            let mut settings_ptr: *mut c_void = null_mut();
            if wv_get_settings(wv_ptr, &mut settings_ptr) >= 0 && !settings_ptr.is_null() {
                let _ = settings_put_bool(settings_ptr, 10, 0); // IsStatusBarEnabled
                let _ = settings_put_bool(settings_ptr, 12, 0); // AreDevToolsEnabled
                let _ = settings_put_bool(settings_ptr, 14, 0); // AreDefaultContextMenusEnabled
                let _ = settings_put_bool(settings_ptr, 18, 0); // IsZoomControlEnabled
                let _ = settings_put_bool(settings_ptr, 20, 0); // IsBuiltInErrorPageEnabled
                com_release(settings_ptr);
            }

            let msg_cb = make_callback(kind, IID_WEB_MSG_HANDLER, on_web_message_received);
            let mut token: i64 = 0;
            let _ = wv_add_web_message_received(wv_ptr, msg_cb, &mut token);
            com_release(msg_cb);

            let hwnd_opt = HOST.with(|c| {
                let Ok(mut b) = c.try_borrow_mut() else {
                    return None;
                };
                let Some(ref mut h) = *b else { return None };
                let slot = match kind {
                    WindowKind::Settings => h.settings.as_mut(),
                    WindowKind::Wizard => h.wizard.as_mut(),
                    WindowKind::Transfer => h.transfer.as_mut(),
                }?;
                slot.controller = ctrl_ptr;
                slot.webview = wv_ptr;
                match kind {
                    WindowKind::Settings => SETTINGS_OPEN.store(true, Ordering::Release),
                    WindowKind::Wizard => WIZARD_OPEN.store(true, Ordering::Release),
                    WindowKind::Transfer => TRANSFER_OPEN.store(true, Ordering::Release),
                }
                Some(slot.hwnd)
            });

            if let Some(hwnd) = hwnd_opt {
                let mut rc = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                GetClientRect(hwnd, &mut rc);
                let _ = ctrl_put_bounds(ctrl_ptr, rc);
                let _ = ctrl_put_is_visible(ctrl_ptr, 1);
                let html_w = to_wide(WEBUI_HTML);
                let _ = wv_navigate_to_string(wv_ptr, html_w.as_ptr());
            } else {
                let _ = ctrl_close(ctrl_ptr);
                com_release(wv_ptr);
                com_release(ctrl_ptr);
            }
        }
    }

    static SETTINGS_OPEN: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static WIZARD_OPEN: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);
    static TRANSFER_OPEN: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    pub fn is_transfer_open() -> bool {
        TRANSFER_OPEN.load(Ordering::Acquire)
    }

    pub fn open_window_kinds() -> (bool, bool) {
        (
            SETTINGS_OPEN.load(Ordering::Acquire),
            WIZARD_OPEN.load(Ordering::Acquire),
        )
    }

    enum BgWork {
        Command {
            state: Arc<AppState>,
            kind: WindowKind,
            id: u64,
            cmd: String,
            payload: Value,
            pending_nav: Option<Value>,
        },
        SnapshotTick {
            state: Arc<AppState>,
        },
    }

    fn bg_worker_tx() -> &'static std::sync::mpsc::Sender<BgWork> {
        static TX: OnceLock<std::sync::mpsc::Sender<BgWork>> = OnceLock::new();
        TX.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<BgWork>();
            std::thread::spawn(move || {
                while let Ok(work) = rx.recv() {
                    match work {
                        BgWork::Command {
                            state,
                            kind,
                            id,
                            cmd,
                            payload,
                            pending_nav,
                        } => {
                            let reply = match settings_bridge::handle_command(
                                state, kind, &cmd, payload,
                            ) {
                                Ok(data) => json!({ "replyId": id, "ok": true, "data": data }),
                                Err(err) => json!({ "replyId": id, "ok": false, "error": err }),
                            };
                            push_event_to(kind, &reply.to_string());
                            if let Some(nav_val) = pending_nav {
                                let ev = json!({ "type": "navigate", "payload": nav_val });
                                push_event_to(kind, &ev.to_string());
                            }
                        }
                        BgWork::SnapshotTick { state } => {
                            settings_bridge::push_snapshot(&state);
                        }
                    }
                }
            });
            tx
        })
    }

    fn on_web_message_received(kind: WindowKind, _sender: isize, args_ptr: *mut c_void) {
        if args_ptr.is_null() {
            return;
        }
        let raw_msg = unsafe {
            let mut wstr: *mut u16 = null_mut();
            if args_try_get_string(args_ptr, &mut wstr) < 0 || wstr.is_null() {
                return;
            }
            let s = wide_ptr_to_string(wstr);
            CoTaskMemFree(wstr as *const c_void);
            s
        };
        let Ok(req) = serde_json::from_str::<Value>(&raw_msg) else {
            return;
        };
        let id = req.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
        let cmd = req
            .get("cmd")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let payload = req.get("payload").cloned().unwrap_or(Value::Null);

        let state_opt = HOST.with(|c| {
            c.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().map(|h| h.state.clone()))
        });
        let Some(state) = state_opt else { return };

        let pending_nav = if cmd == "ui_ready" {
            HOST.with(|c| {
                c.try_borrow_mut().ok().and_then(|mut b| {
                    let h = b.as_mut()?;
                    let slot = match kind {
                        WindowKind::Settings => h.settings.as_mut(),
                        WindowKind::Wizard => h.wizard.as_mut(),
                        WindowKind::Transfer => h.transfer.as_mut(),
                    }?;
                    slot.pending_nav.take()
                })
            })
        } else {
            None
        };

        if cmd == "pick_files" {
            std::thread::spawn(move || {
                let reply = match settings_bridge::handle_command(state, kind, &cmd, payload) {
                    Ok(data) => json!({ "replyId": id, "ok": true, "data": data }),
                    Err(err) => json!({ "replyId": id, "ok": false, "error": err }),
                };
                push_event_to(kind, &reply.to_string());
            });
        } else {
            let _ = bg_worker_tx().send(BgWork::Command {
                state,
                kind,
                id,
                cmd,
                payload,
                pending_nav,
            });
        }
    }

    unsafe fn ensure_env_and_attach(kind: WindowKind, hwnd: HWND) {
        let (existing_env, need_create) = HOST.with(|c| {
            let Ok(mut b) = c.try_borrow_mut() else {
                return (null_mut(), false);
            };
            let Some(ref mut h) = *b else {
                return (null_mut(), false);
            };
            if !h.env.is_null() {
                (h.env, false)
            } else if !h.env_creating {
                h.env_creating = true;
                (null_mut(), true)
            } else {
                (null_mut(), false)
            }
        });
        if !existing_env.is_null() {
            let cb = make_callback(kind, IID_CREATE_CTRL_HANDLER, on_controller_created);
            let _ = env_create_controller(existing_env, hwnd, cb);
            com_release(cb);
        } else if need_create {
            let reset_creating = || {
                HOST.with(|c| {
                    if let Ok(mut b) = c.try_borrow_mut() {
                        if let Some(ref mut h) = *b {
                            h.env_creating = false;
                        }
                    }
                });
            };
            let Some(create_fn) = load_create_env_fn() else {
                reset_creating();
                let title = to_wide("EchoIME 输入法");
                let msg = to_wide(
                    "未找到 WebView2Loader.dll，请重新使用安装包安装 EchoIME。",
                );
                MessageBoxW(null_mut(), msg.as_ptr(), title.as_ptr(), MB_OK | MB_ICONWARNING);
                return;
            };
            let user_data = data_dir().join("WebView2");
            let _ = std::fs::create_dir_all(&user_data);
            let ud_w = to_wide(&user_data.to_string_lossy());
            let cb = make_callback(kind, IID_CREATE_ENV_HANDLER, on_env_created);
            let hr = create_fn(null(), ud_w.as_ptr(), null_mut(), cb);
            com_release(cb);
            if hr < 0 {
                reset_creating();
            }
        }
    }

    unsafe fn open_or_focus_slot(kind: WindowKind, pending_nav: Option<Value>) {
        let existing_hwnd = HOST.with(|c| {
            let Ok(mut b) = c.try_borrow_mut() else {
                return None;
            };
            let h = b.as_mut()?;
            let slot = match kind {
                WindowKind::Settings => h.settings.as_mut(),
                WindowKind::Wizard => h.wizard.as_mut(),
                WindowKind::Transfer => h.transfer.as_mut(),
            }?;
            if pending_nav.is_some() {
                slot.pending_nav = pending_nav.clone();
            }
            Some((slot.hwnd, !slot.webview.is_null()))
        });
        if let Some((hwnd, ready)) = existing_hwnd {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
            if ready {
                if let Some(nav) = pending_nav {
                    let ev = json!({ "type": "navigate", "payload": nav });
                    push_event_to(kind, &ev.to_string());
                }
            }
            return;
        }

        let hinst = GetModuleHandleW(null());
        let cls = match kind {
            WindowKind::Settings => to_wide("EchoImeSettingsWebWindow"),
            WindowKind::Wizard => to_wide("EchoImeWizardWebWindow"),
            WindowKind::Transfer => to_wide("EchoImeTransferWebWindow"),
        };
        let title = match kind {
            WindowKind::Settings => to_wide("EchoIME 设置中心"),
            WindowKind::Wizard => to_wide("EchoIME 配置向导"),
            WindowKind::Transfer => to_wide("EchoIME 文件传输助手"),
        };
        let (w, h_px) = match kind {
            WindowKind::Settings => (1020, 700),
            WindowKind::Wizard => (680, 560),
            WindowKind::Transfer => (720, 520),
        };
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let x = ((sx - w) / 2).max(20);
        let y = ((sy - h_px) / 2).max(20);

        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h_px,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            let _ = GetLastError();
            return;
        }

        let icon = LoadImageW(
            hinst,
            1 as *const u16,
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR | LR_SHARED,
        ) as HICON;
        if !icon.is_null() {
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
        }
        let dark = crate::d2d_layered::win::is_system_dark_mode();
        apply_dark_titlebar(hwnd, dark);

        let ctrl_hwnd = HOST.with(|c| {
            let Ok(mut b) = c.try_borrow_mut() else {
                return null_mut();
            };
            let Some(ref mut host) = *b else {
                return null_mut();
            };
            let slot = WebWindowSlot {
                hwnd,
                controller: null_mut(),
                webview: null_mut(),
                pending_nav,
            };
            match kind {
                WindowKind::Settings => host.settings = Some(slot),
                WindowKind::Wizard => host.wizard = Some(slot),
                WindowKind::Transfer => host.transfer = Some(slot),
            }
            host.ctrl_hwnd
        });
        if !ctrl_hwnd.is_null() {
            SetTimer(ctrl_hwnd, TIMER_SNAPSHOT_SYNC, 3000, None);
        }

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        ensure_env_and_attach(kind, hwnd);
    }

    unsafe fn close_slot(kind: WindowKind) {
        match kind {
            WindowKind::Settings => SETTINGS_OPEN.store(false, Ordering::Release),
            WindowKind::Wizard => WIZARD_OPEN.store(false, Ordering::Release),
            WindowKind::Transfer => TRANSFER_OPEN.store(false, Ordering::Release),
        }
        settings_bridge::reset_snapshot_cache(kind);
        let taken = HOST.with(|c| {
            let Ok(mut b) = c.try_borrow_mut() else {
                return None;
            };
            let h = b.as_mut()?;
            let slot = match kind {
                WindowKind::Settings => h.settings.take(),
                WindowKind::Wizard => h.wizard.take(),
                WindowKind::Transfer => h.transfer.take(),
            };
            let all_closed = h.settings.is_none() && h.wizard.is_none() && h.transfer.is_none();
            if all_closed && !h.ctrl_hwnd.is_null() {
                KillTimer(h.ctrl_hwnd, TIMER_SNAPSHOT_SYNC);
            }
            slot
        });
        if let Some(slot) = taken {
            if !slot.controller.is_null() {
                let _ = ctrl_close(slot.controller);
                com_release(slot.controller);
            }
            if !slot.webview.is_null() {
                com_release(slot.webview);
            }
            if !slot.hwnd.is_null() {
                DestroyWindow(slot.hwnd);
            }
        }
    }

    unsafe extern "system" fn web_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match msg {
            WM_SIZE => {
                let ctrl = HOST.with(|c| {
                    let Ok(b) = c.try_borrow() else { return null_mut() };
                    let Some(ref h) = *b else { return null_mut() };
                    if let Some(ref s) = h.settings {
                        if s.hwnd == hwnd {
                            return s.controller;
                        }
                    }
                    if let Some(ref w) = h.wizard {
                        if w.hwnd == hwnd {
                            return w.controller;
                        }
                    }
                    if let Some(ref t) = h.transfer {
                        if t.hwnd == hwnd {
                            return t.controller;
                        }
                    }
                    null_mut()
                });
                if !ctrl.is_null() {
                    let mut rc = RECT {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    GetClientRect(hwnd, &mut rc);
                    let _ = ctrl_put_bounds(ctrl, rc);
                }
                0
            }
            WM_CLOSE => {
                let kind = HOST.with(|c| {
                    let Ok(b) = c.try_borrow() else { return None };
                    let h = b.as_ref()?;
                    if h.settings.as_ref().map(|s| s.hwnd) == Some(hwnd) {
                        Some(WindowKind::Settings)
                    } else if h.wizard.as_ref().map(|w| w.hwnd) == Some(hwnd) {
                        Some(WindowKind::Wizard)
                    } else if h.transfer.as_ref().map(|t| t.hwnd) == Some(hwnd) {
                        Some(WindowKind::Transfer)
                    } else {
                        None
                    }
                });
                if let Some(k) = kind {
                    close_slot(k);
                } else {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => 0,
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }))
        .unwrap_or(0)
    }

    unsafe extern "system" fn ctrl_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match msg {
            WM_OPEN_SETTINGS => {
                let req = pending_open().lock().ok().and_then(|mut g| g.take());
                let nav = req.map(|(tab, sub, ai)| {
                    json!({ "tab": tab, "subTab": sub, "refreshAi": ai })
                });
                open_or_focus_slot(WindowKind::Settings, nav);
                0
            }
            WM_OPEN_WIZARD => {
                open_or_focus_slot(WindowKind::Wizard, None);
                0
            }
            WM_CLOSE_WIZARD => {
                close_slot(WindowKind::Wizard);
                0
            }
            WM_OPEN_TRANSFER => {
                let peer = pending_transfer_peer().lock().ok().and_then(|mut g| g.take());
                let nav = peer.map(|p| json!({ "peerNodeId": p }));
                open_or_focus_slot(WindowKind::Transfer, nav);
                0
            }
            WM_PUSH_EVENT => {
                let batch: Vec<(Option<WindowKind>, String)> = pending_events()
                    .lock()
                    .ok()
                    .map(|mut q| q.drain(..).collect())
                    .unwrap_or_default();
                for (target, json_str) in batch {
                    let wvs: Vec<*mut c_void> = HOST.with(|c| {
                        let Ok(b) = c.try_borrow() else { return Vec::new() };
                        let Some(ref h) = *b else { return Vec::new() };
                        let mut list = Vec::new();
                        if target.is_none() || target == Some(WindowKind::Settings) {
                            if let Some(ref s) = h.settings {
                                if !s.webview.is_null() {
                                    list.push(s.webview);
                                }
                            }
                        }
                        if target.is_none() || target == Some(WindowKind::Wizard) {
                            if let Some(ref w) = h.wizard {
                                if !w.webview.is_null() {
                                    list.push(w.webview);
                                }
                            }
                        }
                        if target.is_none() || target == Some(WindowKind::Transfer) {
                            if let Some(ref t) = h.transfer {
                                if !t.webview.is_null() {
                                    list.push(t.webview);
                                }
                            }
                        }
                        list
                    });
                    if !wvs.is_empty() {
                        let w = to_wide(&json_str);
                        for wv in wvs {
                            let _ = wv_post_web_message_as_json(wv, w.as_ptr());
                        }
                    }
                }
                0
            }
            WM_TIMER if wparam == TIMER_SNAPSHOT_SYNC => {
                let st_opt = HOST.with(|c| {
                    c.try_borrow()
                        .ok()
                        .and_then(|b| b.as_ref().map(|h| h.state.clone()))
                });
                if let Some(st) = st_opt {
                    let _ = bg_worker_tx().send(BgWork::SnapshotTick { state: st });
                }
                0
            }
            WM_QUIT_APP => {
                close_slot(WindowKind::Transfer);
                close_slot(WindowKind::Wizard);
                close_slot(WindowKind::Settings);
                let env_ptr = HOST.with(|c| {
                    c.try_borrow_mut()
                        .ok()
                        .and_then(|mut b| b.take())
                        .map(|h| h.env)
                        .unwrap_or(null_mut())
                });
                if !env_ptr.is_null() {
                    com_release(env_ptr);
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }))
        .unwrap_or(0)
    }

    pub fn run_main_ui_loop(state: Arc<AppState>, on_ready: impl FnOnce()) {
        unsafe {
            let _ = OleInitialize(null_mut());
            let hinst = GetModuleHandleW(null());
            let reg = |name: &str, proc_fn| {
                let w = to_wide(name);
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(proc_fn),
                    hInstance: hinst,
                    lpszClassName: w.as_ptr(),
                    ..std::mem::zeroed()
                };
                RegisterClassW(&wc);
            };
            reg("EchoImeWebViewCtrl", ctrl_wnd_proc);
            reg("EchoImeSettingsWebWindow", web_wnd_proc);
            reg("EchoImeWizardWebWindow", web_wnd_proc);
            reg("EchoImeTransferWebWindow", web_wnd_proc);

            let cls = to_wide("EchoImeWebViewCtrl");
            let ctrl_hwnd = CreateWindowExW(
                0,
                cls.as_ptr(),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                hinst,
                null(),
            );
            CTRL_HWND_RAW.store(ctrl_hwnd as isize, Ordering::SeqCst);
            HOST.with(|c| {
                *c.borrow_mut() = Some(HostState {
                    state,
                    ctrl_hwnd,
                    env: null_mut(),
                    env_creating: false,
                    settings: None,
                    wizard: None,
                    transfer: None,
                });
            });

            on_ready();

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            CTRL_HWND_RAW.store(0, Ordering::SeqCst);
            if !ctrl_hwnd.is_null() {
                DestroyWindow(ctrl_hwnd);
            }
            OleUninitialize();
        }
    }

    pub fn request_open_settings(
        _state: Arc<AppState>,
        tab: Option<String>,
        sub_tab: Option<String>,
    ) {
        if let Ok(mut g) = pending_open().lock() {
            *g = Some((tab, sub_tab, false));
        }
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_OPEN_SETTINGS, 0, 0);
            }
        }
    }

    pub fn request_open_ai_panel(_state: Arc<AppState>) {
        if let Ok(mut g) = pending_open().lock() {
            *g = Some((Some("ai".to_string()), None, true));
        }
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_OPEN_SETTINGS, 0, 0);
            }
        }
    }

    pub fn request_open_wizard(_state: Arc<AppState>) {
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_OPEN_WIZARD, 0, 0);
            }
        }
    }

    pub fn request_open_transfer(_state: Arc<AppState>, peer_node_id: Option<String>) {
        if let Ok(mut g) = pending_transfer_peer().lock() {
            *g = peer_node_id;
        }
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_OPEN_TRANSFER, 0, 0);
            }
        }
    }

    pub fn request_close_wizard() {
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_CLOSE_WIZARD, 0, 0);
            }
        }
    }

    pub fn push_event_to(kind: WindowKind, json_str: &str) {
        if let Ok(mut q) = pending_events().lock() {
            q.push((Some(kind), json_str.to_string()));
        }
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_PUSH_EVENT, 0, 0);
            }
        }
    }

    pub fn push_event_all(json_str: &str) {
        if let Ok(mut q) = pending_events().lock() {
            q.push((None, json_str.to_string()));
        }
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_PUSH_EVENT, 0, 0);
            }
        }
    }

    pub fn request_quit_main_loop() {
        let raw = CTRL_HWND_RAW.load(Ordering::SeqCst);
        if raw != 0 {
            unsafe {
                PostMessageW(raw as HWND, WM_QUIT_APP, 0, 0);
            }
        }
    }
}

#[cfg(windows)]
pub use win_impl::{
    is_transfer_open, open_window_kinds, push_event_all, push_event_to, request_close_wizard,
    request_open_ai_panel, request_open_settings, request_open_transfer, request_open_wizard,
    request_quit_main_loop, run_main_ui_loop,
};

#[cfg(not(windows))]
pub fn open_window_kinds() -> (bool, bool) {
    (false, false)
}

#[cfg(not(windows))]
pub fn is_transfer_open() -> bool {
    false
}

#[cfg(not(windows))]
pub fn request_open_transfer(_state: Arc<AppState>, _peer_node_id: Option<String>) {}

#[cfg(not(windows))]
pub fn run_main_ui_loop(state: Arc<AppState>, on_ready: impl FnOnce()) {
    on_ready();
    while !state.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

#[cfg(not(windows))]
pub fn request_open_settings(
    _state: Arc<AppState>,
    _tab: Option<String>,
    _sub_tab: Option<String>,
) {
}

#[cfg(not(windows))]
pub fn request_open_ai_panel(_state: Arc<AppState>) {}

#[cfg(not(windows))]
pub fn request_open_wizard(_state: Arc<AppState>) {}

#[cfg(not(windows))]
pub fn request_close_wizard() {}

#[cfg(not(windows))]
pub fn push_event_to(_kind: WindowKind, _json_str: &str) {}

#[cfg(not(windows))]
pub fn push_event_all(_json_str: &str) {}

#[cfg(not(windows))]
pub fn request_quit_main_loop() {}
