/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * librime 1.18.0 C ABI 动态绑定（参考 rime/librime src/rime_api.h，BSD-3-Clause）。
 */
#![allow(non_camel_case_types, dead_code)]

use std::ffi::{c_char, c_double, c_int, c_void, CStr};
use std::mem::size_of;
use std::path::Path;
use std::ptr;

pub type RimeBool = c_int;
pub type RimeSessionId = usize;

pub const RIME_FALSE: RimeBool = 0;
pub const RIME_TRUE: RimeBool = 1;

#[inline]
pub const fn rime_data_size<T>() -> c_int {
    (size_of::<T>() - size_of::<c_int>()) as c_int
}

#[repr(C)]
pub struct RimeTraits {
    pub data_size: c_int,
    pub shared_data_dir: *const c_char,
    pub user_data_dir: *const c_char,
    pub distribution_name: *const c_char,
    pub distribution_code_name: *const c_char,
    pub distribution_version: *const c_char,
    pub app_name: *const c_char,
    pub modules: *const *const c_char,
    pub min_log_level: c_int,
    pub log_dir: *const c_char,
    pub prebuilt_data_dir: *const c_char,
    pub staging_dir: *const c_char,
}

impl Default for RimeTraits {
    fn default() -> Self {
        Self {
            data_size: rime_data_size::<Self>(),
            shared_data_dir: ptr::null(),
            user_data_dir: ptr::null(),
            distribution_name: ptr::null(),
            distribution_code_name: ptr::null(),
            distribution_version: ptr::null(),
            app_name: ptr::null(),
            modules: ptr::null(),
            min_log_level: 1,
            log_dir: ptr::null(),
            prebuilt_data_dir: ptr::null(),
            staging_dir: ptr::null(),
        }
    }
}

#[repr(C)]
pub struct RimeComposition {
    pub length: c_int,
    pub cursor_pos: c_int,
    pub sel_start: c_int,
    pub sel_end: c_int,
    pub preedit: *mut c_char,
}

#[repr(C)]
pub struct RimeCandidate {
    pub text: *mut c_char,
    pub comment: *mut c_char,
    pub reserved: *mut c_void,
}

#[repr(C)]
pub struct RimeMenu {
    pub page_size: c_int,
    pub page_no: c_int,
    pub is_last_page: RimeBool,
    pub highlighted_candidate_index: c_int,
    pub num_candidates: c_int,
    pub candidates: *mut RimeCandidate,
    pub select_keys: *mut c_char,
}

#[repr(C)]
pub struct RimeCommit {
    pub data_size: c_int,
    pub text: *mut c_char,
}

impl Default for RimeCommit {
    fn default() -> Self {
        Self {
            data_size: rime_data_size::<Self>(),
            text: ptr::null_mut(),
        }
    }
}

#[repr(C)]
pub struct RimeContext {
    pub data_size: c_int,
    pub composition: RimeComposition,
    pub menu: RimeMenu,
    pub commit_text_preview: *mut c_char,
    pub select_labels: *mut *mut c_char,
}

impl Default for RimeContext {
    fn default() -> Self {
        Self {
            data_size: rime_data_size::<Self>(),
            composition: RimeComposition {
                length: 0,
                cursor_pos: 0,
                sel_start: 0,
                sel_end: 0,
                preedit: ptr::null_mut(),
            },
            menu: RimeMenu {
                page_size: 0,
                page_no: 0,
                is_last_page: RIME_FALSE,
                highlighted_candidate_index: 0,
                num_candidates: 0,
                candidates: ptr::null_mut(),
                select_keys: ptr::null_mut(),
            },
            commit_text_preview: ptr::null_mut(),
            select_labels: ptr::null_mut(),
        }
    }
}

#[repr(C)]
pub struct RimeCandidatePreview {
    pub data_size: c_int,
    pub text_before_selection: *mut c_char,
    pub selected_text: *mut c_char,
    pub text_after_selection: *mut c_char,
}

#[repr(C)]
pub struct RimeStatus {
    pub data_size: c_int,
    pub schema_id: *mut c_char,
    pub schema_name: *mut c_char,
    pub is_disabled: RimeBool,
    pub is_composing: RimeBool,
    pub is_ascii_mode: RimeBool,
    pub is_full_shape: RimeBool,
    pub is_simplified: RimeBool,
    pub is_traditional: RimeBool,
    pub is_ascii_punct: RimeBool,
}

impl Default for RimeStatus {
    fn default() -> Self {
        Self {
            data_size: rime_data_size::<Self>(),
            schema_id: ptr::null_mut(),
            schema_name: ptr::null_mut(),
            is_disabled: RIME_FALSE,
            is_composing: RIME_FALSE,
            is_ascii_mode: RIME_FALSE,
            is_full_shape: RIME_FALSE,
            is_simplified: RIME_FALSE,
            is_traditional: RIME_FALSE,
            is_ascii_punct: RIME_FALSE,
        }
    }
}

#[repr(C)]
pub struct RimeCandidateListIterator {
    pub ptr: *mut c_void,
    pub index: c_int,
    pub candidate: RimeCandidate,
}

#[repr(C)]
pub struct RimeConfig {
    pub ptr: *mut c_void,
}

#[repr(C)]
pub struct RimeConfigIterator {
    pub list: *mut c_void,
    pub map: *mut c_void,
    pub index: c_int,
    pub key: *const c_char,
    pub path: *const c_char,
}

#[repr(C)]
pub struct RimeSchemaListItem {
    pub schema_id: *mut c_char,
    pub name: *mut c_char,
    pub reserved: *mut c_void,
}

#[repr(C)]
pub struct RimeSchemaList {
    pub size: usize,
    pub list: *mut RimeSchemaListItem,
}

#[repr(C)]
pub struct RimeStringSlice {
    pub str: *const c_char,
    pub length: usize,
}

pub type RimeNotificationHandler = Option<
    unsafe extern "C" fn(
        context_object: *mut c_void,
        session_id: RimeSessionId,
        message_type: *const c_char,
        message_value: *const c_char,
    ),
>;

#[repr(C)]
pub struct RimeModule {
    pub data_size: c_int,
    pub module_name: *const c_char,
    pub initialize: Option<unsafe extern "C" fn()>,
    pub finalize: Option<unsafe extern "C" fn()>,
    pub get_api: Option<unsafe extern "C" fn() -> *mut c_void>,
}

/// 与 `librime 1.18.0` 的 `struct rime_api_t` 严格逐字段对齐。
#[repr(C)]
pub struct RimeApi {
    pub data_size: c_int,

    pub setup: Option<unsafe extern "C" fn(traits: *mut RimeTraits)>,
    pub set_notification_handler: Option<
        unsafe extern "C" fn(handler: RimeNotificationHandler, context_object: *mut c_void),
    >,

    pub initialize: Option<unsafe extern "C" fn(traits: *mut RimeTraits)>,
    pub finalize: Option<unsafe extern "C" fn()>,

    pub start_maintenance: Option<unsafe extern "C" fn(full_check: RimeBool) -> RimeBool>,
    pub is_maintenance_mode: Option<unsafe extern "C" fn() -> RimeBool>,
    pub join_maintenance_thread: Option<unsafe extern "C" fn()>,

    pub deployer_initialize: Option<unsafe extern "C" fn(traits: *mut RimeTraits)>,
    pub prebuild: Option<unsafe extern "C" fn() -> RimeBool>,
    pub deploy: Option<unsafe extern "C" fn() -> RimeBool>,
    pub deploy_schema: Option<unsafe extern "C" fn(schema_file: *const c_char) -> RimeBool>,
    pub deploy_config_file: Option<
        unsafe extern "C" fn(file_name: *const c_char, version_key: *const c_char) -> RimeBool,
    >,

    pub sync_user_data: Option<unsafe extern "C" fn() -> RimeBool>,

    pub create_session: Option<unsafe extern "C" fn() -> RimeSessionId>,
    pub find_session: Option<unsafe extern "C" fn(session_id: RimeSessionId) -> RimeBool>,
    pub destroy_session: Option<unsafe extern "C" fn(session_id: RimeSessionId) -> RimeBool>,
    pub cleanup_stale_sessions: Option<unsafe extern "C" fn()>,
    pub cleanup_all_sessions: Option<unsafe extern "C" fn()>,

    pub process_key:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, keycode: c_int, mask: c_int) -> RimeBool>,
    pub commit_composition: Option<unsafe extern "C" fn(session_id: RimeSessionId) -> RimeBool>,
    pub clear_composition: Option<unsafe extern "C" fn(session_id: RimeSessionId)>,

    pub get_commit:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, commit: *mut RimeCommit) -> RimeBool>,
    pub free_commit: Option<unsafe extern "C" fn(commit: *mut RimeCommit) -> RimeBool>,
    pub get_context: Option<
        unsafe extern "C" fn(session_id: RimeSessionId, context: *mut RimeContext) -> RimeBool,
    >,
    pub free_context: Option<unsafe extern "C" fn(ctx: *mut RimeContext) -> RimeBool>,
    pub get_status:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, status: *mut RimeStatus) -> RimeBool>,
    pub free_status: Option<unsafe extern "C" fn(status: *mut RimeStatus) -> RimeBool>,

    pub set_option:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, option: *const c_char, value: RimeBool)>,
    pub get_option:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, option: *const c_char) -> RimeBool>,

    pub set_property: Option<
        unsafe extern "C" fn(session_id: RimeSessionId, prop: *const c_char, value: *const c_char),
    >,
    pub get_property: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            prop: *const c_char,
            value: *mut c_char,
            buffer_size: usize,
        ) -> RimeBool,
    >,

    pub get_schema_list: Option<unsafe extern "C" fn(schema_list: *mut RimeSchemaList) -> RimeBool>,
    pub free_schema_list: Option<unsafe extern "C" fn(schema_list: *mut RimeSchemaList)>,

    pub get_current_schema: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            schema_id: *mut c_char,
            buffer_size: usize,
        ) -> RimeBool,
    >,
    pub select_schema:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, schema_id: *const c_char) -> RimeBool>,

    pub schema_open:
        Option<unsafe extern "C" fn(schema_id: *const c_char, config: *mut RimeConfig) -> RimeBool>,
    pub config_open:
        Option<unsafe extern "C" fn(config_id: *const c_char, config: *mut RimeConfig) -> RimeBool>,
    pub config_close: Option<unsafe extern "C" fn(config: *mut RimeConfig) -> RimeBool>,
    pub config_get_bool: Option<
        unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char, value: *mut RimeBool) -> RimeBool,
    >,
    pub config_get_int: Option<
        unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char, value: *mut c_int) -> RimeBool,
    >,
    pub config_get_double: Option<
        unsafe extern "C" fn(
            config: *mut RimeConfig,
            key: *const c_char,
            value: *mut c_double,
        ) -> RimeBool,
    >,
    pub config_get_string: Option<
        unsafe extern "C" fn(
            config: *mut RimeConfig,
            key: *const c_char,
            value: *mut c_char,
            buffer_size: usize,
        ) -> RimeBool,
    >,
    pub config_get_cstring:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char) -> *const c_char>,
    pub config_update_signature:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, signer: *const c_char) -> RimeBool>,
    pub config_begin_map: Option<
        unsafe extern "C" fn(
            iterator: *mut RimeConfigIterator,
            config: *mut RimeConfig,
            key: *const c_char,
        ) -> RimeBool,
    >,
    pub config_next: Option<unsafe extern "C" fn(iterator: *mut RimeConfigIterator) -> RimeBool>,
    pub config_end: Option<unsafe extern "C" fn(iterator: *mut RimeConfigIterator)>,

    pub simulate_key_sequence: Option<
        unsafe extern "C" fn(session_id: RimeSessionId, key_sequence: *const c_char) -> RimeBool,
    >,

    pub register_module: Option<unsafe extern "C" fn(module: *mut RimeModule) -> RimeBool>,
    pub find_module: Option<unsafe extern "C" fn(module_name: *const c_char) -> *mut RimeModule>,
    pub run_task: Option<unsafe extern "C" fn(task_name: *const c_char) -> RimeBool>,

    pub get_shared_data_dir: Option<unsafe extern "C" fn() -> *const c_char>,
    pub get_user_data_dir: Option<unsafe extern "C" fn() -> *const c_char>,
    pub get_sync_dir: Option<unsafe extern "C" fn() -> *const c_char>,

    pub get_user_id: Option<unsafe extern "C" fn() -> *const c_char>,
    pub get_user_data_sync_dir: Option<unsafe extern "C" fn(dir: *mut c_char, buffer_size: usize)>,

    pub config_init: Option<unsafe extern "C" fn(config: *mut RimeConfig) -> RimeBool>,
    pub config_load_string:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, yaml: *const c_char) -> RimeBool>,

    pub config_set_bool: Option<
        unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char, value: RimeBool) -> RimeBool,
    >,
    pub config_set_int: Option<
        unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char, value: c_int) -> RimeBool,
    >,
    pub config_set_double: Option<
        unsafe extern "C" fn(
            config: *mut RimeConfig,
            key: *const c_char,
            value: c_double,
        ) -> RimeBool,
    >,
    pub config_set_string: Option<
        unsafe extern "C" fn(
            config: *mut RimeConfig,
            key: *const c_char,
            value: *const c_char,
        ) -> RimeBool,
    >,

    pub config_get_item: Option<
        unsafe extern "C" fn(
            config: *mut RimeConfig,
            key: *const c_char,
            value: *mut RimeConfig,
        ) -> RimeBool,
    >,
    pub config_set_item: Option<
        unsafe extern "C" fn(
            config: *mut RimeConfig,
            key: *const c_char,
            value: *mut RimeConfig,
        ) -> RimeBool,
    >,
    pub config_clear:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char) -> RimeBool>,
    pub config_create_list:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char) -> RimeBool>,
    pub config_create_map:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char) -> RimeBool>,
    pub config_list_size:
        Option<unsafe extern "C" fn(config: *mut RimeConfig, key: *const c_char) -> usize>,
    pub config_begin_list: Option<
        unsafe extern "C" fn(
            iterator: *mut RimeConfigIterator,
            config: *mut RimeConfig,
            key: *const c_char,
        ) -> RimeBool,
    >,

    pub get_input: Option<unsafe extern "C" fn(session_id: RimeSessionId) -> *const c_char>,
    pub get_caret_pos: Option<unsafe extern "C" fn(session_id: RimeSessionId) -> usize>,
    pub select_candidate:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, index: usize) -> RimeBool>,
    pub get_version: Option<unsafe extern "C" fn() -> *const c_char>,
    pub set_caret_pos: Option<unsafe extern "C" fn(session_id: RimeSessionId, caret_pos: usize)>,
    pub select_candidate_on_current_page:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, index: usize) -> RimeBool>,

    pub candidate_list_begin: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            iterator: *mut RimeCandidateListIterator,
        ) -> RimeBool,
    >,
    pub candidate_list_next:
        Option<unsafe extern "C" fn(iterator: *mut RimeCandidateListIterator) -> RimeBool>,
    pub candidate_list_end: Option<unsafe extern "C" fn(iterator: *mut RimeCandidateListIterator)>,

    pub user_config_open:
        Option<unsafe extern "C" fn(config_id: *const c_char, config: *mut RimeConfig) -> RimeBool>,
    pub candidate_list_from_index: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            iterator: *mut RimeCandidateListIterator,
            index: c_int,
        ) -> RimeBool,
    >,

    pub get_prebuilt_data_dir: Option<unsafe extern "C" fn() -> *const c_char>,
    pub get_staging_dir: Option<unsafe extern "C" fn() -> *const c_char>,

    pub commit_proto:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, commit_builder: *mut c_void)>,
    pub context_proto:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, context_builder: *mut c_void)>,
    pub status_proto:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, status_builder: *mut c_void)>,

    pub get_state_label: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            option_name: *const c_char,
            state: RimeBool,
        ) -> *const c_char,
    >,

    pub delete_candidate:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, index: usize) -> RimeBool>,
    pub delete_candidate_on_current_page:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, index: usize) -> RimeBool>,

    pub get_state_label_abbreviated: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            option_name: *const c_char,
            state: RimeBool,
            abbreviated: RimeBool,
        ) -> RimeStringSlice,
    >,

    pub set_input:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, input: *const c_char) -> RimeBool>,

    pub get_shared_data_dir_s: Option<unsafe extern "C" fn(dir: *mut c_char, buffer_size: usize)>,
    pub get_user_data_dir_s: Option<unsafe extern "C" fn(dir: *mut c_char, buffer_size: usize)>,
    pub get_prebuilt_data_dir_s: Option<unsafe extern "C" fn(dir: *mut c_char, buffer_size: usize)>,
    pub get_staging_dir_s: Option<unsafe extern "C" fn(dir: *mut c_char, buffer_size: usize)>,
    pub get_sync_dir_s: Option<unsafe extern "C" fn(dir: *mut c_char, buffer_size: usize)>,

    pub highlight_candidate:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, index: usize) -> RimeBool>,
    pub highlight_candidate_on_current_page:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, index: usize) -> RimeBool>,

    pub change_page:
        Option<unsafe extern "C" fn(session_id: RimeSessionId, backward: RimeBool) -> RimeBool>,

    pub get_candidate_preview: Option<
        unsafe extern "C" fn(
            session_id: RimeSessionId,
            preview: *mut RimeCandidatePreview,
        ) -> RimeBool,
    >,
    pub free_candidate_preview:
        Option<unsafe extern "C" fn(preview: *mut RimeCandidatePreview) -> RimeBool>,
}

pub type RimeGetApiFn = unsafe extern "C" fn() -> *const RimeApi;

/// 安全读取可选 C 字符串。
pub unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

/// 动态加载 `rime.dll` / `librime.so` 并持有库句柄与 `RimeApi` 指针。
pub struct LoadedRimeLib {
    handle: *mut c_void,
    api: *const RimeApi,
}

// `LoadedRimeLib` 仅在受 `Mutex` 保护的 `EchoRimeEngine` 内部访问。
unsafe impl Send for LoadedRimeLib {}

impl LoadedRimeLib {
    fn validate_api(api: *const RimeApi, lib_path: &Path) -> Result<(), String> {
        if api.is_null() {
            return Err("rime_get_api() 返回空指针".to_string());
        }
        let actual_size = unsafe { ptr::read(ptr::addr_of!((*api).data_size)) };
        let min_size = rime_data_size::<RimeApi>();
        if actual_size < min_size {
            return Err(format!(
                "{} 的 RimeApi::data_size={} 小于最低要求 {}（librime ABI 版本过低或不兼容）",
                lib_path.display(),
                actual_size,
                min_size
            ));
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn load(dll_path: &Path) -> Result<Self, String> {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "kernel32")]
        extern "system" {
            fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
            fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const c_char) -> *mut c_void;
            fn FreeLibrary(h_lib_module: *mut c_void) -> c_int;
            fn GetLastError() -> u32;
        }

        let wide: Vec<u16> = dll_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
        if handle.is_null() {
            let err = unsafe { GetLastError() };
            return Err(format!(
                "加载 {} 失败（Win32 错误码 {err}）",
                dll_path.display()
            ));
        }
        let sym = unsafe { GetProcAddress(handle, b"rime_get_api\0".as_ptr() as *const c_char) };
        if sym.is_null() {
            unsafe {
                FreeLibrary(handle);
            }
            return Err(format!("{} 未导出 rime_get_api 符号", dll_path.display()));
        }
        let get_api: RimeGetApiFn = unsafe { std::mem::transmute(sym) };
        let api = unsafe { get_api() };
        if let Err(err) = Self::validate_api(api, dll_path) {
            unsafe {
                FreeLibrary(handle);
            }
            return Err(err);
        }
        Ok(Self { handle, api })
    }

    #[cfg(not(windows))]
    pub fn load(lib_path: &Path) -> Result<Self, String> {
        use std::ffi::CString;

        extern "C" {
            fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
            fn dlclose(handle: *mut c_void) -> c_int;
        }
        const RTLD_NOW: c_int = 2;

        let path_c = CString::new(lib_path.to_string_lossy().as_bytes())
            .map_err(|e| format!("无效库路径：{e}"))?;
        let handle = unsafe { dlopen(path_c.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return Err(format!("dlopen({}) 失败", lib_path.display()));
        }
        let sym = unsafe { dlsym(handle, b"rime_get_api\0".as_ptr() as *const c_char) };
        if sym.is_null() {
            unsafe {
                dlclose(handle);
            }
            return Err(format!("{} 未导出 rime_get_api 符号", lib_path.display()));
        }
        let get_api: RimeGetApiFn = unsafe { std::mem::transmute(sym) };
        let api = unsafe { get_api() };
        if let Err(err) = Self::validate_api(api, lib_path) {
            unsafe {
                dlclose(handle);
            }
            return Err(err);
        }
        Ok(Self { handle, api })
    }

    pub fn api(&self) -> &RimeApi {
        unsafe { &*self.api }
    }
}

impl Drop for LoadedRimeLib {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        #[cfg(windows)]
        {
            #[link(name = "kernel32")]
            extern "system" {
                fn FreeLibrary(h_lib_module: *mut c_void) -> c_int;
            }
            unsafe {
                FreeLibrary(self.handle);
            }
        }
        #[cfg(not(windows))]
        {
            extern "C" {
                fn dlclose(handle: *mut c_void) -> c_int;
            }
            unsafe {
                dlclose(self.handle);
            }
        }
        self.handle = ptr::null_mut();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rime_struct_data_sizes_are_valid() {
        assert_eq!(
            RimeTraits::default().data_size as usize,
            size_of::<RimeTraits>() - size_of::<c_int>()
        );
        assert_eq!(
            RimeCommit::default().data_size as usize,
            size_of::<RimeCommit>() - size_of::<c_int>()
        );
        assert_eq!(
            RimeContext::default().data_size as usize,
            size_of::<RimeContext>() - size_of::<c_int>()
        );
        assert_eq!(
            RimeStatus::default().data_size as usize,
            size_of::<RimeStatus>() - size_of::<c_int>()
        );
        assert!(size_of::<RimeApi>() > 70 * size_of::<usize>());
    }
}
