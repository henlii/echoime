/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 基于纯 Rust 引擎 wowtype-core（MIT OR Apache-2.0）的 EchoIME 桌面端输入法后端。
 */
use crate::ipc_protocol::{ExpandedCandidateRow, ImeCandidate, ImeContext, ImeStatus};
use crate::rime_engine::{ImeBackend, KeyProcessOutput};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wowtype_core::lexicon::{Lexicon, MemoryLexicon};
use wowtype_core::lm::{BigramLm, LanguageModel};
use wowtype_core::session::{
    keysym, modifier, ArrowKeys, Config as SessionConfig, Frame, Key, KeyAction, Mode, PunctStyle,
    SelectKeys, Session, ShiftToggle,
};
use wowtype_core::shuangpin::Scheme as ShuangpinScheme;
use wowtype_core::syllable::fuzzy;
use wowtype_core::Engine;

const K_RELEASE_MASK: i32 = 1 << 30;
const CTRL_L_KEYSYM: u32 = 0xffe3;
const CTRL_R_KEYSYM: u32 = 0xffe4;
const SHIFT_TAP_MAX_MS: u64 = 500;
const MAX_CONTEXT_CHARS: usize = 160;
const SAVE_EVERY_COMMITS: u32 = 5;
const SAVE_MIN_INTERVAL: Duration = Duration::from_secs(5);
/// Windows 横排翻页展开时最多显示的候选行数。
pub const EXPANDED_MAX_ROWS: usize = 5;

/// 计算横排非首行展开时应显示的页码区间 `[start_page, end_page)`：
/// - 第 1 行（`page_no == 0`）或总行数不超过 1 时返回空区间（自动收起为单行）；
/// - 非首行时最多展示 5 行，并尽量把当前行保持在正中（如共 8 行、当前选中第 4 行 `page_no = 3` → 显示第 2~6 行 `1..6`）。
pub fn compute_expanded_page_range(page_no: usize, total_pages: usize) -> std::ops::Range<usize> {
    if page_no == 0 || total_pages <= 1 {
        return 0..0;
    }
    let visible = total_pages.min(EXPANDED_MAX_ROWS);
    let half = visible / 2;
    let max_start = total_pages.saturating_sub(visible);
    let start = page_no.saturating_sub(half).min(max_start);
    start..(start + visible)
}

/// 默认独立 WowType 用户数据目录（存放 `user.tsv`、`history.tsv`、`custom.tsv`）。
pub fn default_echoime_wowtype_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("EchoIME").join("wowtype");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/share/echoime/wowtype");
    }
    PathBuf::from("EchoIME_WowType")
}

/// 桌面端传递给 `WowTypeEngine` 的实时生效配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WowTypeSettings {
    pub input_schema: String,
    pub page_size: usize,
    pub horizontal: bool,
    pub page_comma_period: bool,
    pub switch_key: String,
    pub shift_switch_mode: String,
    pub trad_toggle_hotkey: String,
    pub punct_toggle_hotkey: String,
    pub emoji_enabled: bool,
    pub typo_correction: bool,
    pub fuzzy_zh_ch_sh: bool,
    pub fuzzy_l_n: bool,
    pub fuzzy_f_h: bool,
    pub fuzzy_r_l: bool,
    pub fuzzy_an_ang: bool,
    pub fuzzy_en_eng: bool,
    pub fuzzy_in_ing: bool,
    pub fuzzy_ian_iang: bool,
    pub fuzzy_uan_uang: bool,
}

impl Default for WowTypeSettings {
    fn default() -> Self {
        Self {
            input_schema: "rime_ice".to_string(),
            page_size: 5,
            horizontal: true,
            page_comma_period: false,
            switch_key: "shift_l".to_string(),
            shift_switch_mode: "commit_code".to_string(),
            trad_toggle_hotkey: "ctrl+shift+f".to_string(),
            punct_toggle_hotkey: "ctrl+period".to_string(),
            emoji_enabled: true,
            typo_correction: true,
            fuzzy_zh_ch_sh: false,
            fuzzy_l_n: false,
            fuzzy_f_h: false,
            fuzzy_r_l: false,
            fuzzy_an_ang: false,
            fuzzy_en_eng: false,
            fuzzy_in_ing: false,
            fuzzy_ian_iang: false,
            fuzzy_uan_uang: false,
        }
    }
}

impl WowTypeSettings {
    pub fn fuzzy_bitmask(&self) -> u32 {
        let mut mask = 0u32;
        if self.fuzzy_zh_ch_sh {
            mask |= fuzzy::ZH | fuzzy::CH | fuzzy::SH;
        }
        if self.fuzzy_l_n {
            mask |= fuzzy::NL;
        }
        if self.fuzzy_f_h {
            mask |= fuzzy::FH;
        }
        if self.fuzzy_r_l {
            mask |= fuzzy::RL;
        }
        if self.fuzzy_an_ang {
            mask |= fuzzy::AN;
        }
        if self.fuzzy_en_eng {
            mask |= fuzzy::EN;
        }
        if self.fuzzy_in_ing {
            mask |= fuzzy::IN;
        }
        if self.fuzzy_ian_iang {
            mask |= fuzzy::IAN;
        }
        if self.fuzzy_uan_uang {
            mask |= fuzzy::UAN;
        }
        mask
    }

    pub fn shuangpin_scheme(&self) -> Option<ShuangpinScheme> {
        match self.input_schema.as_str() {
            "double_pinyin_flypy" => Some(ShuangpinScheme::Xiaohe),
            "double_pinyin" => Some(ShuangpinScheme::Ziranma),
            "double_pinyin_mspy" => Some(ShuangpinScheme::Microsoft),
            "double_pinyin_sogou" => Some(ShuangpinScheme::Sogou),
            "double_pinyin_abc" => Some(ShuangpinScheme::Abc),
            "double_pinyin_jiajia" => Some(ShuangpinScheme::PinyinJiajia),
            "double_pinyin_ziguang" => Some(ShuangpinScheme::Ziguang),
            _ => None,
        }
    }

    pub fn schema_display_name(&self) -> &'static str {
        match self.input_schema.as_str() {
            "double_pinyin_flypy" => "小鹤双拼",
            "double_pinyin" => "自然码双拼",
            "double_pinyin_mspy" => "微软双拼",
            "double_pinyin_sogou" => "搜狗双拼",
            "double_pinyin_abc" => "智能 ABC 双拼",
            "double_pinyin_jiajia" => "拼音加加双拼",
            "double_pinyin_ziguang" => "紫光双拼",
            _ => "全拼",
        }
    }

    fn to_session_config(&self, is_ascii_punct: bool) -> SessionConfig {
        let mut page_keys = wowtype_core::session::page_keys::MINUS;
        if self.page_comma_period {
            page_keys |= wowtype_core::session::page_keys::COMMA;
        }
        let shift_toggle = match self.switch_key.as_str() {
            "shift_l" => ShiftToggle::Left,
            "shift_r" => ShiftToggle::Right,
            "shift_both" => ShiftToggle::Both,
            _ => ShiftToggle::Off,
        };
        SessionConfig {
            page_size: self.page_size.clamp(3, 9),
            calculator: true,
            date_time: true,
            emoji_suggest: self.emoji_enabled,
            horizontal: self.horizontal,
            page_keys,
            select_keys: SelectKeys::Off,
            pick_char: true,
            punct_style: if is_ascii_punct {
                PunctStyle::Halfwidth
            } else {
                PunctStyle::Fullwidth
            },
            auto_space: 0, // 由 IpcRouter 统一控制中英文自动空格
            shift_toggle,
            shift_tap_ms: SHIFT_TAP_MAX_MS as u32,
            shift_double_tap: false,
            translate_mode: false,
            translate_key: false,
            translate_one_shot: false,
            toolbar: false,
            clipboard_history: false,
            shuangpin_keys: false,
            arrow_keys: ArrowKeys::Candidates,
            wubi: false,
            wubi_auto_commit: true,
            wubi_hint: true,
            association: false,
            auto_pair_punct: false,
        }
    }
}

struct SessionState {
    session: Session<'static>,
    context_tail: String,
    ctrl_tap_down: Option<(u32, u64)>,
    shift_composing_down: Option<(u32, u64)>,
    last_cand_start: usize,
    last_cand_cursor: usize,
}

/// 纯 Rust `wowtype-core` 多会话输入法后端（直接实现 `ImeBackend`）。
///
/// 内存安全不变量：
/// - `engine` 通过 `Box::into_raw` 固定在堆上，所有 `Session<'static>` 仅在未调用
///   `mutate_engine` 期间借用 `&Engine`。
/// - 任何需要 `&mut Engine` 的操作必须通过 `mutate_engine()`：先对全部会话调用
///   `set_engine(None)` 解除全部共享借用，再执行可变借用，最后重新挂回 `&Engine`。
/// - `Drop` 中先 `self.sessions.clear()` 释放全部会话，再回收 `Box::from_raw(self.engine.as_ptr())`。
pub struct WowTypeEngine {
    sessions: HashMap<u64, SessionState>,
    engine: NonNull<Engine>,
    next_session_id: u64,
    user_dir: PathBuf,
    sync_dir: PathBuf,
    device_id: String,
    settings: WowTypeSettings,
    session_cfg: SessionConfig,
    is_traditional: bool,
    is_ascii_punct: bool,
    has_word_lm: bool,
    has_nnlm: bool,
    english_count: usize,
    s2t_count: usize,
    learned_since_save: u32,
    last_save_at: Instant,
}

// Engine 与 Session 均为 Send，且 WowTypeEngine 仅在 Mutex 保护下按 &mut self 访问。
unsafe impl Send for WowTypeEngine {}

impl Drop for WowTypeEngine {
    fn drop(&mut self) {
        if self.learned_since_save > 0 {
            let eng = unsafe { self.engine.as_ref() };
            let _ = eng.save_user_dict(self.user_dir.join("user.tsv"));
            let _ = eng.save_history(self.user_dir.join("history.tsv"));
        }
        {
            let eng = unsafe { self.engine.as_ref() };
            let _ = eng.save_wait(Some(Duration::from_secs(2)));
        }
        // 必须先释放所有持有 &'static Engine 的会话，再释放 Engine 本体
        self.sessions.clear();
        unsafe {
            drop(Box::from_raw(self.engine.as_ptr()));
        }
    }
}

impl WowTypeEngine {
    pub fn start(
        data_dir: &Path,
        user_dir: &Path,
        sync_dir: &Path,
        device_id: &str,
        settings: WowTypeSettings,
    ) -> Result<Self, String> {
        let lex_path = data_dir.join("lexicon.tsv");
        if !lex_path.is_file() {
            return Err(format!("未找到词库文件：{}", lex_path.display()));
        }
        let lexicon = MemoryLexicon::from_tsv_path_cached(&lex_path)
            .map_err(|e| format!("加载词库 {} 失败：{e:#}", lex_path.display()))?;
        let lexicon: Arc<dyn Lexicon> = Arc::new(lexicon);

        let lm_path = data_dir.join("words.lm");
        let (lm, has_word_lm): (Arc<dyn LanguageModel>, bool) = if lm_path.is_file() {
            match wowtype_core::lm::load_lm(&lm_path) {
                Ok(loaded) => (loaded, true),
                Err(_) => (Arc::new(BigramLm::default()), false),
            }
        } else {
            (Arc::new(BigramLm::default()), false)
        };

        let mut engine = Engine::new(lexicon, lm);
        engine.prepare_fuzzy();
        engine.set_max_candidates(1000);

        let en_path = data_dir.join("english.txt");
        let english_count = if en_path.is_file() {
            engine.load_english(&en_path).unwrap_or(0)
        } else {
            0
        };

        let s2t_path = data_dir.join("s2t.tsv");
        let s2t_count = if s2t_path.is_file() {
            engine.load_conversion(&s2t_path).unwrap_or(0)
        } else {
            0
        };

        let nnlm_path = data_dir.join("nnlm.bin");
        let has_nnlm = if nnlm_path.is_file() {
            engine.load_nnlm(&nnlm_path).is_ok()
        } else {
            false
        };

        fs::create_dir_all(user_dir)
            .map_err(|e| format!("创建用户词库目录 {} 失败：{e}", user_dir.display()))?;
        let _ = fs::create_dir_all(sync_dir);

        let user_tsv = user_dir.join("user.tsv");
        if user_tsv.is_file() {
            let _ = engine.load_user_dict(&user_tsv);
        }
        let history_tsv = user_dir.join("history.tsv");
        if history_tsv.is_file() {
            let _ = engine.load_history(&history_tsv);
        }
        let custom_tsv = user_dir.join("custom.tsv");
        if custom_tsv.is_file() {
            let _ = engine.load_custom_words(&custom_tsv);
        }
        let extra_tsv = user_dir.join("extra_dicts.tsv");
        if extra_tsv.is_file() {
            let _ = engine.load_extra_dict(&extra_tsv);
        }

        // 首次启动时自动迁移历史 Rime *.userdb.txt，不丢失老用户词库
        let migrated_marker = user_dir.join(".rime_userdb_imported");
        if !migrated_marker.is_file() {
            let imported = import_rime_userdb_from_dirs(&engine, sync_dir);
            if imported > 0 {
                let _ = engine.save_user_dict(&user_tsv);
            }
            let _ = fs::write(&migrated_marker, format!("imported={imported}\n"));
        }

        apply_engine_config(&mut engine, &settings, false);

        let session_cfg = settings.to_session_config(false);
        let engine_ptr = NonNull::new(Box::into_raw(Box::new(engine)))
            .ok_or_else(|| "分配引擎内存失败".to_string())?;

        Ok(Self {
            sessions: HashMap::new(),
            engine: engine_ptr,
            next_session_id: 1,
            user_dir: user_dir.to_path_buf(),
            sync_dir: sync_dir.to_path_buf(),
            device_id: device_id.to_string(),
            settings,
            session_cfg,
            is_traditional: false,
            is_ascii_punct: false,
            has_word_lm,
            has_nnlm,
            english_count,
            s2t_count,
            learned_since_save: 0,
            last_save_at: Instant::now(),
        })
    }

    pub fn version(&self) -> &'static str {
        "WowType 0.7.18"
    }

    pub fn summary(&self) -> String {
        format!(
            "内置纯 Rust 引擎 {}（words.lm={}, nnlm={}, 英文 {} 条, 简繁 {} 条, 纠错={}, 方案={}）",
            self.version(),
            if self.has_word_lm { "已加载" } else { "未加载" },
            if self.has_nnlm { "已加载" } else { "未加载" },
            self.english_count,
            self.s2t_count,
            if self.settings.typo_correction { "开" } else { "关" },
            self.settings.schema_display_name(),
        )
    }

    pub fn user_dir(&self) -> &Path {
        &self.user_dir
    }

    #[inline]
    fn engine_ref(&self) -> &'static Engine {
        // SAFETY: engine 指针在 Drop 释放全部 sessions 后才销毁；调用者持有 &self 且不在 mutate_engine 中
        unsafe { self.engine.as_ref() }
    }

    fn mutate_engine<F, R>(&mut self, f: F) -> R
    where
        F: FnOnce(&mut Engine) -> R,
    {
        for st in self.sessions.values_mut() {
            st.session.set_engine(None);
        }
        // SAFETY: 所有 Session 均已 set_engine(None)，当前不存在任何 &Engine 共享引用
        let res = f(unsafe { self.engine.as_mut() });
        let eng_ref: &'static Engine = unsafe { self.engine.as_ref() };
        for st in self.sessions.values_mut() {
            st.session.set_engine(Some(eng_ref));
        }
        res
    }

    /// 实时应用新设置，无需重启或重新部署。
    pub fn apply_settings(&mut self, settings: WowTypeSettings) {
        self.settings = settings;
        let is_trad = self.is_traditional;
        let settings_clone = self.settings.clone();
        self.mutate_engine(|eng| {
            apply_engine_config(eng, &settings_clone, is_trad);
        });
        self.session_cfg = self.settings.to_session_config(self.is_ascii_punct);
        for st in self.sessions.values_mut() {
            st.session.configure(self.session_cfg);
        }
    }

    /// 实时重载只读分类词库（`user_dir/extra_dicts.tsv`），无需解绑会话或重建基础词库缓存。
    pub fn reload_extra_dicts(&self) -> Result<usize, String> {
        let extra_tsv = self.user_dir.join("extra_dicts.tsv");
        let eng = unsafe { self.engine.as_ref() };
        eng.load_extra_dict(&extra_tsv).map_err(|e| e.to_string())
    }

    /// 实时更新自定义常用语并持久化到 `user_dir/custom.tsv`。
    pub fn set_custom_phrases(&mut self, phrases: &[(String, String, i32)]) -> usize {
        let mut tsv = String::from("# EchoIME custom phrases (code\\ttext\\tfreq)\n");
        for (code, text, weight) in phrases {
            let c = code.replace(['\t', '\r', '\n'], "").trim().to_ascii_lowercase();
            let t = text.replace(['\t', '\r', '\n'], " ").trim().to_string();
            if c.is_empty() || t.is_empty() {
                continue;
            }
            let freq = 1_000_000.0 + ((*weight).clamp(1, 99999) as f64) * 100.0;
            tsv.push_str(&format!("{c}\t{t}\t{freq:.0}\n"));
        }
        let count = self.engine_ref().lexicon().set_custom_tsv(&tsv);
        let custom_path = self.user_dir.join("custom.tsv");
        let tmp = self.user_dir.join("custom.tsv.tmp");
        if fs::write(&tmp, tsv.as_bytes()).is_ok() {
            let _ = fs::remove_file(&custom_path);
            let _ = fs::rename(&tmp, &custom_path);
        }
        count
    }

    /// 从 Rime `custom_phrase.txt`（`text\tcode\tweight`）读取常用语并载入。
    pub fn load_rime_custom_phrase_file(&mut self, path: &Path) -> usize {
        let Ok(raw) = fs::read_to_string(path) else {
            return 0;
        };
        let mut phrases = Vec::new();
        for line in raw.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let mut cols = t.split('\t');
            let (Some(text), Some(code)) = (cols.next(), cols.next()) else {
                continue;
            };
            let weight = cols
                .next()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .unwrap_or(100);
            phrases.push((code.trim().to_string(), text.trim().to_string(), weight));
        }
        if phrases.is_empty() {
            return 0;
        }
        self.set_custom_phrases(&phrases)
    }

    /// 静默同步用户词库：落盘本地 `user.tsv`/`history.tsv`、导出到本机同步目录并合并他机词库（兼容 Android Rime `.userdb.txt`）。
    pub fn sync_user_data_silent(&mut self) -> Result<(), String> {
        let eng = self.engine_ref();
        let user_tsv = self.user_dir.join("user.tsv");
        let history_tsv = self.user_dir.join("history.tsv");
        eng.save_user_dict(&user_tsv)
            .map_err(|e| format!("保存用户词库失败：{e:#}"))?;
        eng.save_history(&history_tsv)
            .map_err(|e| format!("保存输入历史失败：{e:#}"))?;
        self.learned_since_save = 0;
        self.last_save_at = Instant::now();

        let self_id = if self.device_id.trim().is_empty() {
            "echoime-desktop"
        } else {
            self.device_id.trim()
        };
        let self_sync_dir = self.sync_dir.join(self_id);
        fs::create_dir_all(&self_sync_dir)
            .map_err(|e| format!("创建同步目录失败：{e}"))?;

        if user_tsv.is_file() && fs::metadata(&user_tsv).map(|m| m.len()).unwrap_or(0) > 0 {
            let _ = fs::copy(&user_tsv, self_sync_dir.join("echoime_wowtype.user.tsv"));
        }
        if history_tsv.is_file() && fs::metadata(&history_tsv).map(|m| m.len()).unwrap_or(0) > 0 {
            let _ = fs::copy(&history_tsv, self_sync_dir.join("echoime_wowtype.history.tsv"));
        }

        // 合并其他设备目录的 WowType 词库与输入习惯（若他机尚未升级 WowType 则兼容导入 *.userdb.txt）
        let mut merged_user = false;
        let mut merged_hist = false;
        if let Ok(entries) = fs::read_dir(&self.sync_dir) {
            for entry in entries.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                    continue;
                };
                if name == self_id || name.starts_with('.') {
                    continue;
                }
                let peer_tsv = dir.join("echoime_wowtype.user.tsv");
                let peer_hist = dir.join("echoime_wowtype.history.tsv");
                if peer_tsv.is_file() {
                    if merge_wowtype_user_tsv(eng, &peer_tsv) > 0 {
                        merged_user = true;
                    }
                    if peer_hist.is_file() && eng.load_history(&peer_hist).unwrap_or(0) > 0 {
                        merged_hist = true;
                    }
                } else if let Ok(files) = fs::read_dir(&dir) {
                    for f in files.flatten() {
                        let p = f.path();
                        if p.is_file()
                            && p.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.ends_with(".userdb.txt"))
                        {
                            if import_rime_userdb_file(eng, &p) > 0 {
                                merged_user = true;
                            }
                        }
                    }
                }
            }
        }

        if merged_user {
            let _ = eng.save_user_dict(&user_tsv);
        }
        if merged_hist {
            let _ = eng.save_history(&history_tsv);
        }
        Ok(())
    }

    /// 兼容旧 `deploy_silent` 接口：内存中热重载用户词与常用语，无阻塞。
    pub fn deploy_silent(&mut self) -> Result<(), String> {
        let custom_tsv = self.user_dir.join("custom.tsv");
        if custom_tsv.is_file() {
            let _ = self.engine_ref().load_custom_words(&custom_tsv);
        }
        Ok(())
    }

    fn set_traditional(&mut self, on: bool) {
        if self.is_traditional == on {
            return;
        }
        self.is_traditional = on;
        self.mutate_engine(|eng| {
            eng.set_traditional(on);
        });
    }

    fn set_ascii_punct(&mut self, on: bool) {
        if self.is_ascii_punct == on {
            return;
        }
        self.is_ascii_punct = on;
        self.session_cfg = self.settings.to_session_config(on);
        for st in self.sessions.values_mut() {
            st.session.configure(self.session_cfg);
        }
    }

    fn set_emoji_enabled(&mut self, on: bool) {
        if self.settings.emoji_enabled == on {
            return;
        }
        self.settings.emoji_enabled = on;
        self.session_cfg = self.settings.to_session_config(self.is_ascii_punct);
        for st in self.sessions.values_mut() {
            st.session.configure(self.session_cfg);
        }
    }

    fn maybe_persist_learning(&mut self, forgot: bool, learned: bool) {
        if forgot {
            let eng = self.engine_ref();
            let _ = eng.save_user_dict_async(self.user_dir.join("user.tsv"));
            let _ = eng.save_history_async(self.user_dir.join("history.tsv"));
            self.learned_since_save = 0;
            self.last_save_at = Instant::now();
            return;
        }
        if learned {
            self.learned_since_save = self.learned_since_save.saturating_add(1);
            if self.learned_since_save >= SAVE_EVERY_COMMITS
                || self.last_save_at.elapsed() >= SAVE_MIN_INTERVAL
            {
                let eng = self.engine_ref();
                let _ = eng.save_user_dict_async(self.user_dir.join("user.tsv"));
                let _ = eng.save_history_async(self.user_dir.join("history.tsv"));
                self.learned_since_save = 0;
                self.last_save_at = Instant::now();
            }
        }
    }

    fn build_status(&self, session: &Session<'static>) -> ImeStatus {
        ImeStatus {
            schema_id: self.settings.input_schema.clone(),
            schema_name: self.settings.schema_display_name().to_string(),
            is_disabled: false,
            is_composing: session.composing(),
            is_ascii_mode: session.mode() == Mode::English,
            is_full_shape: false,
            is_simplified: !self.is_traditional,
            is_ascii_punct: self.is_ascii_punct,
            is_caps_lock: false,
        }
    }

    fn build_context(&self, st: &mut SessionState, frame: &Frame) -> ImeContext {
        let page_size = self.session_cfg.page_size.max(1);
        let all = st.session.display_candidates();
        let total_pages = all.len().div_ceil(page_size);
        let start = frame.cand_start.min(all.len());
        let end = frame.cand_start.saturating_add(frame.cand_count).min(all.len());
        let candidates: Vec<ImeCandidate> = all[start..end]
            .iter()
            .map(|c| ImeCandidate {
                text: c.text.clone(),
                comment: c.comment.clone(),
            })
            .collect();
        st.last_cand_start = start;
        let highlighted = frame.cand_cursor.unwrap_or(0).min(candidates.len().saturating_sub(1));
        st.last_cand_cursor = highlighted;
        let page_no = start / page_size;
        let select_labels = (1..=page_size).map(|i| i.to_string()).collect();

        let expanded_rows = if self.settings.horizontal {
            let range = compute_expanded_page_range(page_no, total_pages);
            range
                .map(|p| {
                    let r_start = (p * page_size).min(all.len());
                    let r_end = (r_start + page_size).min(all.len());
                    let row_cands: Vec<ImeCandidate> = all[r_start..r_end]
                        .iter()
                        .map(|c| ImeCandidate {
                            text: c.text.clone(),
                            comment: c.comment.clone(),
                        })
                        .collect();
                    let row_labels = (1..=row_cands.len()).map(|i| i.to_string()).collect();
                    ExpandedCandidateRow {
                        page_no: p,
                        start_index: r_start,
                        candidates: row_cands,
                        select_labels: row_labels,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };

        ImeContext {
            preedit: frame.preedit.clone(),
            caret_pos: frame.preedit_cursor,
            sel_start: 0,
            sel_end: 0,
            candidates,
            highlighted_index: highlighted,
            page_no,
            page_size,
            is_last_page: !frame.has_next,
            select_labels,
            expanded_rows,
            total_pages,
        }
    }

    /// 供鼠标跨行点选使用：将指定会话跳转到目标页并校验目标列未越界，便于随后用数字键触发 TSF 提交。
    pub fn jump_to_page(&mut self, session_id: u64, target_page: usize, col_index: usize) -> bool {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return false;
        };
        if !st.session.composing() {
            return false;
        }
        let page_size = self.session_cfg.page_size.max(1);
        let total = st.session.display_candidates().len();
        let total_pages = total.div_ceil(page_size);
        if total_pages == 0 || target_page >= total_pages {
            return false;
        }
        let row_start = target_page * page_size;
        let row_len = total.saturating_sub(row_start).min(page_size);
        if col_index >= row_len {
            return false;
        }
        let cur_page = st.session.view().page;
        if target_page > cur_page {
            for _ in 0..(target_page - cur_page) {
                let _ = st.session.key(&Key::action(KeyAction::NextPage));
            }
        } else if target_page < cur_page {
            for _ in 0..(cur_page - target_page) {
                let _ = st.session.key(&Key::action(KeyAction::PrevPage));
            }
        }
        let new_page = st.session.view().page;
        st.last_cand_start = new_page * page_size;
        st.last_cand_cursor = 0;
        new_page == target_page
    }

    /// 删除指定页第 `index` 项的用户自造词/调频记录，并刷新候选列表。
    pub fn delete_candidate_at_page(
        &mut self,
        session_id: u64,
        page_no: usize,
        index: usize,
    ) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let page_size = self.session_cfg.page_size.max(1);
        let global = page_no.saturating_mul(page_size).saturating_add(index);
        let frame = st.session.forget(global);
        self.finish_frame(session_id, frame, Some(true))
    }

    fn record_commit_context(st: &mut SessionState, eng: &Engine, commit: Option<&str>) {
        let Some(text) = commit else {
            return;
        };
        if text.is_empty() {
            return;
        }
        st.context_tail.push_str(text);
        let char_count = st.context_tail.chars().count();
        if char_count > MAX_CONTEXT_CHARS {
            let skip = char_count - MAX_CONTEXT_CHARS;
            st.context_tail = st.context_tail.chars().skip(skip).collect();
        }
        st.session.set_context(&st.context_tail);
        eng.set_context(&st.context_tail);
    }

    fn matches_trad_hotkey(&self, keycode: i32, mods: u32, release: bool) -> bool {
        if release {
            return false;
        }
        let want_mods = modifier::CTRL | modifier::SHIFT;
        if (mods & (modifier::CTRL | modifier::SHIFT | modifier::ALT | modifier::SUPER)) != want_mods
        {
            return false;
        }
        match self.settings.trad_toggle_hotkey.as_str() {
            "ctrl+shift+f" => matches!(keycode, 0x46 | 0x66),
            "ctrl+shift+j" => matches!(keycode, 0x4a | 0x6a),
            _ => false,
        }
    }

    fn matches_punct_hotkey(&self, keycode: i32, mods: u32, release: bool) -> bool {
        if release || self.settings.punct_toggle_hotkey != "ctrl+period" {
            return false;
        }
        let clean_mods = mods & (modifier::CTRL | modifier::SHIFT | modifier::ALT | modifier::SUPER);
        clean_mods == modifier::CTRL && keycode == keysym::PERIOD as i32
    }

    fn matches_configured_ctrl_switch(&self, sym: u32) -> bool {
        (self.settings.switch_key == "control_l" && sym == CTRL_L_KEYSYM)
            || (self.settings.switch_key == "control_r" && sym == CTRL_R_KEYSYM)
    }

    fn matches_configured_shift_switch(&self, sym: u32) -> bool {
        match self.settings.switch_key.as_str() {
            "shift_l" => sym == keysym::SHIFT_L,
            "shift_r" => sym == keysym::SHIFT_R,
            "shift_both" => sym == keysym::SHIFT_L || sym == keysym::SHIFT_R,
            _ => false,
        }
    }

    fn finish_frame(
        &mut self,
        session_id: u64,
        frame: Frame,
        eaten_override: Option<bool>,
    ) -> KeyProcessOutput {
        let eng = self.engine_ref();
        if let Some(st) = self.sessions.get_mut(&session_id) {
            Self::record_commit_context(st, eng, frame.commit.as_deref());
        }
        self.maybe_persist_learning(frame.forgot, frame.learned);
        let Some(mut st) = self.sessions.remove(&session_id) else {
            return KeyProcessOutput::default();
        };
        let context = self.build_context(&mut st, &frame);
        let status = self.build_status(&st.session);
        self.sessions.insert(session_id, st);
        KeyProcessOutput {
            eaten: eaten_override.unwrap_or(frame.handled),
            commit: frame.commit,
            context,
            status,
        }
    }
}

impl ImeBackend for WowTypeEngine {
    fn create_session(&mut self, _app_name: &str) -> Result<(u64, ImeStatus), String> {
        let sid = self.next_session_id;
        self.next_session_id = self.next_session_id.saturating_add(1);
        let eng_ref = self.engine_ref();
        let mut session = Session::with_engine(eng_ref);
        session.configure(self.session_cfg);
        let status = self.build_status(&session);
        self.sessions.insert(
            sid,
            SessionState {
                session,
                context_tail: String::new(),
                ctrl_tap_down: None,
                shift_composing_down: None,
                last_cand_start: 0,
                last_cand_cursor: 0,
            },
        );
        Ok((sid, status))
    }

    fn destroy_session(&mut self, session_id: u64) {
        self.sessions.remove(&session_id);
        if self.learned_since_save > 0 {
            let eng = self.engine_ref();
            let _ = eng.save_user_dict_async(self.user_dir.join("user.tsv"));
            let _ = eng.save_history_async(self.user_dir.join("history.tsv"));
            self.learned_since_save = 0;
            self.last_save_at = Instant::now();
        }
    }

    fn has_session(&self, session_id: u64) -> bool {
        self.sessions.contains_key(&session_id)
    }

    fn update_surrounding_context(&mut self, session_id: u64, left: &str, right: &str) {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return;
        };
        if !st.session.input().is_empty() {
            return;
        }
        let char_count = left.chars().count();
        st.context_tail = if char_count > MAX_CONTEXT_CHARS {
            left.chars().skip(char_count - MAX_CONTEXT_CHARS).collect()
        } else {
            left.to_string()
        };
        st.session.set_context(&st.context_tail);
        st.session.set_right_context(right);
        let eng = unsafe { self.engine.as_ref() };
        eng.set_context(&st.context_tail);
        eng.set_right_context(right);
    }

    fn process_key(&mut self, session_id: u64, keycode: i32, mask: i32) -> KeyProcessOutput {
        if !self.sessions.contains_key(&session_id) {
            return KeyProcessOutput::default();
        }

        let release = (mask & K_RELEASE_MASK) != 0;
        let mods = (mask as u32) & 0x7F;
        let sym = keycode as u32;
        let now = wowtype_core::now_ms();

        // 1. 简繁切换快捷键
        if self.matches_trad_hotkey(keycode, mods, release) {
            let next_trad = !self.is_traditional;
            self.set_traditional(next_trad);
            let (context, status) = self.get_state(session_id);
            return KeyProcessOutput {
                eaten: true,
                commit: None,
                context,
                status,
            };
        }

        // 2. 中英文标点切换快捷键
        if self.matches_punct_hotkey(keycode, mods, release) {
            let next_punct = !self.is_ascii_punct;
            self.set_ascii_punct(next_punct);
            let (context, status) = self.get_state(session_id);
            return KeyProcessOutput {
                eaten: true,
                commit: None,
                context,
                status,
            };
        }

        // 3. 左/右 Ctrl 单击切换中英文
        if self.settings.switch_key == "control_l" || self.settings.switch_key == "control_r" {
            let is_target_ctrl = self.matches_configured_ctrl_switch(sym);
            let switch_mode = self.settings.shift_switch_mode.clone();
            if is_target_ctrl && !release {
                if let Some(st) = self.sessions.get_mut(&session_id) {
                    if st.ctrl_tap_down.is_none() {
                        st.ctrl_tap_down = Some((sym, now));
                    }
                }
                let (context, status) = self.get_state(session_id);
                return KeyProcessOutput {
                    eaten: false,
                    commit: None,
                    context,
                    status,
                };
            } else if is_target_ctrl && release {
                let valid_tap = self
                    .sessions
                    .get_mut(&session_id)
                    .and_then(|st| st.ctrl_tap_down.take())
                    .is_some_and(|(down_sym, down_ms)| {
                        down_sym == sym && now.saturating_sub(down_ms) <= SHIFT_TAP_MAX_MS
                    });
                if valid_tap {
                    let frame = {
                        let st = self.sessions.get_mut(&session_id).unwrap();
                        let composing = st.session.composing();
                        if composing && switch_mode == "noop" {
                            st.session.frame(false)
                        } else {
                            let mut commit_frame = if composing {
                                if switch_mode == "commit_text" {
                                    st.session.choose(0)
                                } else {
                                    st.session.reset(true)
                                }
                            } else {
                                st.session.frame(false)
                            };
                            let next_mode = if st.session.mode() == Mode::English {
                                Mode::Chinese
                            } else {
                                Mode::English
                            };
                            let mode_frame = st.session.set_mode(next_mode);
                            commit_frame.mode = mode_frame.mode;
                            commit_frame.mode_changed = true;
                            commit_frame.preedit = mode_frame.preedit;
                            commit_frame.cand_count = mode_frame.cand_count;
                            commit_frame.handled = false;
                            commit_frame
                        }
                    };
                    return self.finish_frame(session_id, frame, Some(false));
                }
            } else if !release {
                if let Some(st) = self.sessions.get_mut(&session_id) {
                    st.ctrl_tap_down = None;
                }
            }
        }

        // 4. 编码途中 Shift 的 commit_text / noop 行为覆盖（默认 commit_code 直接由 Session::key 处理）
        if matches!(self.settings.shift_switch_mode.as_str(), "commit_text" | "noop")
            && self.matches_configured_shift_switch(sym)
        {
            let composing = self
                .sessions
                .get(&session_id)
                .map(|st| st.session.composing())
                .unwrap_or(false);
            if composing {
                if !release {
                    if let Some(st) = self.sessions.get_mut(&session_id) {
                        if st.shift_composing_down.is_none() {
                            st.shift_composing_down = Some((sym, now));
                        }
                    }
                    let (context, status) = self.get_state(session_id);
                    return KeyProcessOutput {
                        eaten: false,
                        commit: None,
                        context,
                        status,
                    };
                } else {
                    let valid_tap = self
                        .sessions
                        .get_mut(&session_id)
                        .and_then(|st| st.shift_composing_down.take())
                        .is_some_and(|(down_sym, down_ms)| {
                            down_sym == sym && now.saturating_sub(down_ms) <= SHIFT_TAP_MAX_MS
                        });
                    if valid_tap {
                        if self.settings.shift_switch_mode == "noop" {
                            let (context, status) = self.get_state(session_id);
                            return KeyProcessOutput {
                                eaten: false,
                                commit: None,
                                context,
                                status,
                            };
                        }
                        let frame = {
                            let st = self.sessions.get_mut(&session_id).unwrap();
                            let mut f = st.session.choose(0);
                            let mf = st.session.set_mode(Mode::English);
                            f.mode = mf.mode;
                            f.mode_changed = true;
                            f.preedit = mf.preedit;
                            f.cand_count = mf.cand_count;
                            f.handled = false;
                            f
                        };
                        return self.finish_frame(session_id, frame, Some(false));
                    }
                }
            }
        } else if !release {
            if let Some(st) = self.sessions.get_mut(&session_id) {
                st.shift_composing_down = None;
            }
        }

        // 5. 横排模式下方向下/上与 PageUp/PageDown 统一走整页切换并吃掉边界键，
        //    避免触发 session.rs 内置 5x5 网格，也避免第 1 行多按一下 ↑ 把编辑器光标移走
        if self.settings.horizontal
            && !release
            && (mods & (modifier::CTRL | modifier::ALT | modifier::SUPER)) == 0
            && matches!(
                sym,
                keysym::DOWN | keysym::UP | keysym::PAGE_DOWN | keysym::PAGE_UP
            )
        {
            let composing = self
                .sessions
                .get(&session_id)
                .is_some_and(|st| st.session.composing());
            if composing {
                let action = match sym {
                    keysym::DOWN | keysym::PAGE_DOWN => KeyAction::NextPage,
                    _ => KeyAction::PrevPage,
                };
                let frame = self
                    .sessions
                    .get_mut(&session_id)
                    .unwrap()
                    .session
                    .key(&Key::action(action));
                return self.finish_frame(session_id, frame, Some(true));
            }
        }

        // 6. 交给 wowtype-core Session 处理
        let key = Key {
            keysym: sym,
            modifiers: mods,
            release,
            time_ms: now,
            ..Key::default()
        };
        let frame = {
            let st = self.sessions.get_mut(&session_id).unwrap();
            let f = st.session.key(&key);
            if !f.handled && !release {
                if (mods & (modifier::CTRL | modifier::ALT | modifier::SUPER)) == 0
                    && sym == keysym::BACKSPACE
                {
                    st.context_tail.pop();
                    st.session.set_context(&st.context_tail);
                } else if (mods & (modifier::CTRL | modifier::ALT | modifier::SUPER)) != 0
                    || matches!(
                        sym,
                        keysym::RETURN
                            | keysym::KP_ENTER
                            | keysym::ESCAPE
                            | keysym::TAB
                            | keysym::LEFT
                            | keysym::RIGHT
                            | keysym::UP
                            | keysym::DOWN
                            | keysym::HOME
                            | keysym::END
                            | keysym::DELETE
                    )
                {
                    st.context_tail.clear();
                    st.session.set_context("");
                    st.session.set_right_context("");
                }
            }
            f
        };

        self.finish_frame(session_id, frame, None)
    }

    fn commit_composition(&mut self, session_id: u64) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let frame = st.session.reset(true);
        let has_commit = frame.commit.as_ref().is_some_and(|s| !s.is_empty());
        self.finish_frame(session_id, frame, Some(has_commit))
    }

    fn clear_composition(&mut self, session_id: u64) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let frame = st.session.reset(false);
        self.finish_frame(session_id, frame, Some(true))
    }

    fn select_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let global = st.last_cand_start.saturating_add(index);
        let frame = st.session.choose(global);
        self.finish_frame(session_id, frame, Some(true))
    }

    fn delete_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let global = st.last_cand_start.saturating_add(index);
        let frame = st.session.forget(global);
        self.finish_frame(session_id, frame, Some(true))
    }

    fn delete_candidate_on_page(
        &mut self,
        session_id: u64,
        page_no: usize,
        index: usize,
    ) -> KeyProcessOutput {
        self.delete_candidate_at_page(session_id, page_no, index)
    }

    fn highlight_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let cur = st.last_cand_cursor;
        let mut frame = st.session.frame(true);
        if index > cur {
            for _ in 0..(index - cur) {
                frame = st.session.key(&Key::action(KeyAction::NextCandidate));
            }
        } else if index < cur {
            for _ in 0..(cur - index) {
                frame = st.session.key(&Key::action(KeyAction::PrevCandidate));
            }
        }
        self.finish_frame(session_id, frame, Some(true))
    }

    fn change_page(&mut self, session_id: u64, backward: bool) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let action = if backward {
            KeyAction::PrevPage
        } else {
            KeyAction::NextPage
        };
        let frame = st.session.key(&Key::action(action));
        self.finish_frame(session_id, frame, Some(true))
    }

    fn set_option(&mut self, session_id: u64, option: &str, value: bool) -> (ImeContext, ImeStatus) {
        match option {
            "ascii_mode" => {
                if let Some(st) = self.sessions.get_mut(&session_id) {
                    let mode = if value { Mode::English } else { Mode::Chinese };
                    let _ = st.session.set_mode(mode);
                }
            }
            "simplification" => {
                self.set_traditional(!value);
            }
            "ascii_punct" => {
                self.set_ascii_punct(value);
            }
            "emoji" => {
                self.set_emoji_enabled(value);
            }
            _ => {}
        }
        self.get_state(session_id)
    }

    fn get_state(&mut self, session_id: u64) -> (ImeContext, ImeStatus) {
        let Some(mut st) = self.sessions.remove(&session_id) else {
            return (
                ImeContext::default(),
                ImeStatus {
                    schema_id: self.settings.input_schema.clone(),
                    schema_name: self.settings.schema_display_name().to_string(),
                    is_simplified: !self.is_traditional,
                    is_ascii_punct: self.is_ascii_punct,
                    ..Default::default()
                },
            );
        };
        let frame = st.session.frame(false);
        let context = self.build_context(&mut st, &frame);
        let status = self.build_status(&st.session);
        self.sessions.insert(session_id, st);
        (context, status)
    }
}

fn apply_engine_config(engine: &mut Engine, settings: &WowTypeSettings, is_traditional: bool) {
    match settings.shuangpin_scheme() {
        Some(scheme) => {
            engine.set_shuangpin(true);
            engine.set_shuangpin_scheme(scheme);
        }
        None => {
            engine.set_shuangpin(false);
        }
    }
    let fuzzy_mask = settings.fuzzy_bitmask();
    if fuzzy_mask != 0 {
        engine.set_fuzzy(true);
        engine.set_fuzzy_groups(fuzzy_mask);
    } else {
        engine.set_fuzzy(false);
    }
    engine.set_typo_correction(settings.typo_correction);
    engine.set_traditional(is_traditional);
}

fn import_rime_userdb_from_dirs(engine: &Engine, sync_dir: &Path) -> usize {
    let mut total = 0usize;
    let mut visited = HashSet::new();
    let mut scan_dir = |dir: &Path| {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                if let Ok(sub) = fs::read_dir(&p) {
                    for f in sub.flatten() {
                        let fp = f.path();
                        if fp.is_file()
                            && fp
                                .file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n.ends_with(".userdb.txt"))
                            && visited.insert(fp.clone())
                        {
                            total += import_rime_userdb_file(engine, &fp);
                        }
                    }
                }
            } else if p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".userdb.txt"))
                && visited.insert(p.clone())
            {
                total += import_rime_userdb_file(engine, &p);
            }
        }
    };
    scan_dir(sync_dir);
    if let Some(parent) = sync_dir.parent() {
        scan_dir(parent);
    }
    total
}

/// 解析 Rime `*.userdb.txt`（格式：`pinyin \t word \t c=N d=... t=...`）并合入用户词库。
pub fn import_rime_userdb_file(engine: &Engine, path: &Path) -> usize {
    let Ok(raw) = fs::read_to_string(path) else {
        return 0;
    };
    let mut added = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.split('\t');
        let (Some(raw_py), Some(raw_word), Some(meta)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        let py = raw_py.trim();
        let word = raw_word.trim();
        if py.is_empty() || word.is_empty() || engine.is_forgotten(word) {
            continue;
        }
        // Rime userdb 中 c<=0 表示已删除词条
        let mut commit_count: i64 = 0;
        for token in meta.split_whitespace() {
            if let Some(val) = token.strip_prefix("c=") {
                commit_count = val.parse::<i64>().unwrap_or(0);
            }
        }
        if commit_count <= 0 {
            continue;
        }
        let freq = 5000.0 + (commit_count.min(1000) as f64) * 500.0;
        if let Some((_, existing_freq)) = engine.lexicon().entry(word) {
            if existing_freq >= freq {
                continue;
            }
        }
        if engine.add_user_word(py, word, freq).is_ok() {
            added += 1;
        }
    }
    added
}

fn merge_wowtype_user_tsv(engine: &Engine, path: &Path) -> usize {
    let Ok(raw) = fs::read_to_string(path) else {
        return 0;
    };
    let mut merged = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.split('\t');
        let (Some(py), Some(word)) = (cols.next(), cols.next()) else {
            continue;
        };
        let freq = cols
            .next()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|f| f.is_finite() && *f > 0.0)
            .unwrap_or(10_000.0);
        let py = py.trim();
        let word = word.trim();
        if py.is_empty() || word.is_empty() || engine.is_forgotten(word) {
            continue;
        }
        if let Some((_, existing_freq)) = engine.lexicon().entry(word) {
            if existing_freq >= freq {
                continue;
            }
        }
        if engine.add_user_word(py, word, freq).is_ok() {
            merged += 1;
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc_protocol::{IpcRequest, IpcResponse};
    use crate::rime_engine::IpcRouter;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    fn temp_test_dir(tag: &str) -> PathBuf {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "echoime_wowtype_test_{}_{}_{}",
            tag,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn runtime_data_dir() -> Option<PathBuf> {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../runtime/wowtype-data");
        if p.join("lexicon.tsv").is_file() {
            Some(p)
        } else {
            None
        }
    }

    fn type_ascii(router: &mut IpcRouter<WowTypeEngine>, sid: u64, s: &str) -> ImeContext {
        let mut last = ImeContext::default();
        for ch in s.chars() {
            let (resp, _) = router.handle(IpcRequest::ProcessKey {
                session_id: sid,
                keycode: ch as i32,
                mask: 0,
                has_surrounding: false,
                left_context: String::new(),
                right_context: String::new(),
            });
            if let IpcResponse::KeyResult { context, .. } = resp {
                last = context;
            }
        }
        last
    }

    #[test]
    fn real_lexicon_regression_exact_jianpin_typo_shuangpin_fuzzy_trad_and_sync() {
        let Some(data_dir) = runtime_data_dir() else {
            eprintln!("跳过实测词库回归：未找到 desktop/runtime/wowtype-data/lexicon.tsv");
            return;
        };

        let base = temp_test_dir("regression");
        let user_dir = base.join("wowtype");
        let sync_dir = base.join("sync");
        fs::create_dir_all(sync_dir.join("android-peer")).unwrap();
        // 准备一份 Rime userdb 迁移样本（含正常词条和 c=0 已删词条）
        fs::write(
            sync_dir.join("android-peer/rime_ice.userdb.txt"),
            "# Rime user dictionary\n\
             ce shi ci ku\t测试词库\tc=5 d=0.5 t=100\n\
             yi shan chu\t已删除词\tc=0 d=0.5 t=100\n",
        )
        .unwrap();

        let engine = WowTypeEngine::start(
            &data_dir,
            &user_dir,
            &sync_dir,
            "pc-test",
            WowTypeSettings::default(),
        )
        .expect("WowTypeEngine 应成功加载实测词库");
        assert!(user_dir.join(".rime_userdb_imported").is_file());
        assert!(engine.engine_ref().lexicon().contains("测试词库"));
        assert!(!engine.engine_ref().lexicon().contains("已删除词"));

        let mut router = IpcRouter::new(engine);
        let (resp, _) = router.handle(IpcRequest::StartSession {
            app_name: "notepad.exe".to_string(),
        });
        let sid = match resp {
            IpcResponse::Session { session_id, .. } => session_id,
            other => panic!("意外响应：{other:?}"),
        };

        // 1. 精确全拼 Top-1
        for (py, expected) in [
            ("jiucuo", "纠错"),
            ("cehaohou", "测好后"),
            ("jintiantianqizhenhao", "今天天气真好"),
        ] {
            let ctx = type_ascii(&mut router, sid, py);
            let top = ctx.candidates.first().map(|c| c.text.as_str()).unwrap_or("");
            assert_eq!(top, expected, "精确全拼 {py} 首位应为 {expected}，实际 {top:?}");
            router.handle(IpcRequest::ClearComposition { session_id: sid });
        }

        // 2. 简拼/尾音补全
        for (py, expected) in [
            ("konggej", "空格键"),
            ("shuruf", "输入法"),
            ("zhongg", "中国"),
        ] {
            let ctx = type_ascii(&mut router, sid, py);
            let top = ctx.candidates.first().map(|c| c.text.as_str()).unwrap_or("");
            assert_eq!(top, expected, "简拼补全 {py} 首位应为 {expected}，实际 {top:?}");
            router.handle(IpcRequest::ClearComposition { session_id: sid });
        }

        // 3. 拼写纠错（漏打/错位/邻键）
        for (py, expected) in [
            ("wmen", "我们"),
            ("shurfa", "输入法"),
            ("nihoa", "你好"),
            ("zhogn", "中"),
            ("qomen", "我们"),
        ] {
            let ctx = type_ascii(&mut router, sid, py);
            let texts: Vec<&str> = ctx.candidates.iter().map(|c| c.text.as_str()).collect();
            assert!(
                texts.iter().take(3).any(|&t| t == expected),
                "纠错 {py} 前三应含 {expected}，实际 {texts:?}"
            );
            router.handle(IpcRequest::ClearComposition { session_id: sid });
        }

        // 4. 空格上屏
        let _ = type_ascii(&mut router, sid, "konggej");
        let (resp, _) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: 0x20,
            mask: 0,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
        });
        match resp {
            IpcResponse::KeyResult { eaten, commit, .. } => {
                assert!(eaten);
                assert_eq!(commit.as_deref(), Some("空格键"));
            }
            other => panic!("空格上屏异常：{other:?}"),
        }

        // 5. 自定义常用语（即时生效）
        router.backend_mut().set_custom_phrases(&[(
            "yx".to_string(),
            "user@example.com".to_string(),
            100,
        )]);
        let ctx = type_ascii(&mut router, sid, "yx");
        assert_eq!(
            ctx.candidates.first().map(|c| c.text.as_str()),
            Some("user@example.com")
        );
        router.handle(IpcRequest::ClearComposition { session_id: sid });

        // 6. 繁体切换（即时生效）
        router.handle(IpcRequest::SetOption {
            session_id: sid,
            option: "simplification".to_string(),
            value: false,
        });
        let ctx = type_ascii(&mut router, sid, "zhongguo");
        assert_eq!(ctx.candidates.first().map(|c| c.text.as_str()), Some("中國"));
        router.handle(IpcRequest::ClearComposition { session_id: sid });
        router.handle(IpcRequest::SetOption {
            session_id: sid,
            option: "simplification".to_string(),
            value: true,
        });

        // 7. 模糊音（z/zh）即时生效
        let mut fuzzy_cfg = WowTypeSettings::default();
        fuzzy_cfg.fuzzy_zh_ch_sh = true;
        router.backend_mut().apply_settings(fuzzy_cfg);
        let ctx = type_ascii(&mut router, sid, "zongguo");
        let texts: Vec<&str> = ctx.candidates.iter().map(|c| c.text.as_str()).collect();
        assert!(
            texts.contains(&"中国"),
            "开启 zh/ch/sh 模糊音后 zongguo 应含「中国」，实际 {texts:?}"
        );
        router.handle(IpcRequest::ClearComposition { session_id: sid });

        // 8. 小鹤双拼即时生效（nihc -> 你好）
        let mut sp_cfg = WowTypeSettings::default();
        sp_cfg.input_schema = "double_pinyin_flypy".to_string();
        router.backend_mut().apply_settings(sp_cfg);
        let ctx = type_ascii(&mut router, sid, "nihc");
        assert_eq!(ctx.candidates.first().map(|c| c.text.as_str()), Some("你好"));
        router.handle(IpcRequest::ClearComposition { session_id: sid });

        // 9. 单按左 Shift 切换中英文
        router.backend_mut().apply_settings(WowTypeSettings::default());
        let _ = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: keysym::SHIFT_L as i32,
            mask: modifier::SHIFT as i32,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
        });
        let (resp, _) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: keysym::SHIFT_L as i32,
            mask: K_RELEASE_MASK,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
        });
        match resp {
            IpcResponse::KeyResult { status, .. } => {
                assert!(status.is_ascii_mode, "单按左 Shift 应切换到英文模式");
            }
            other => panic!("Shift 切换异常：{other:?}"),
        }

        // 10. 静默同步导出
        router.backend_mut().sync_user_data_silent().unwrap();
        assert!(sync_dir.join("pc-test/echoime_wowtype.user.tsv").is_file());

        // 11. 5 行展开窗口滑动居中与自动收起（前一步单按 Shift 切了英文，先切回中文）
        router.handle(IpcRequest::SetOption {
            session_id: sid,
            option: "ascii_mode".to_string(),
            value: false,
        });
        let ctx_p0 = type_ascii(&mut router, sid, "shi");
        assert_eq!(ctx_p0.page_no, 0);
        assert!(ctx_p0.expanded_rows.is_empty(), "第 1 行不应展开");
        assert!(ctx_p0.total_pages >= 8, "shi 应有多页候选，实际 {}", ctx_p0.total_pages);

        // 按下方向下键（↓）进入第 2 行 -> 展开 5 行（第 1~5 行）
        let (_, ev_p1) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: keysym::DOWN as i32,
            mask: 0,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
        });
        let ctx_p1 = ev_p1.unwrap().context;
        assert_eq!(ctx_p1.page_no, 1);
        let pages_p1: Vec<usize> = ctx_p1.expanded_rows.iter().map(|r| r.page_no).collect();
        assert_eq!(pages_p1, vec![0, 1, 2, 3, 4]);

        // 再翻两次到第 4 行（page_no = 3）-> 居中显示第 2~6 行（page_no = 1..=5）
        for _ in 0..2 {
            let _ = router.handle(IpcRequest::ChangePage {
                session_id: sid,
                backward: false,
            });
        }
        let (st_resp, _) = router.handle(IpcRequest::GetStatus { session_id: sid });
        let ctx_p3 = match st_resp {
            IpcResponse::State { context, .. } => context,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(ctx_p3.page_no, 3);
        let pages_p3: Vec<usize> = ctx_p3.expanded_rows.iter().map(|r| r.page_no).collect();
        assert_eq!(pages_p3, vec![1, 2, 3, 4, 5]);

        // 跨行跳转到第 2 行（page_no = 1）后直接选第 2 个词上屏
        let expected_pick = ctx_p3.expanded_rows[0].candidates[1].text.clone();
        assert!(router.backend_mut().jump_to_page(sid, 1, 1));
        assert!(!router.backend_mut().jump_to_page(sid, 1, 99));
        let (pick_resp, _) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: b'2' as i32,
            mask: 0,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
        });
        match pick_resp {
            IpcResponse::KeyResult { commit, .. } => {
                assert_eq!(commit.as_deref(), Some(expected_pick.as_str()));
            }
            other => panic!("unexpected {other:?}"),
        }

        // 切回第 1 行自动收起
        let _ = type_ascii(&mut router, sid, "shi");
        let _ = router.handle(IpcRequest::ChangePage {
            session_id: sid,
            backward: false,
        });
        let (_, ev_back) = router.handle(IpcRequest::ChangePage {
            session_id: sid,
            backward: true,
        });
        let ctx_back = ev_back.unwrap().context;
        assert_eq!(ctx_back.page_no, 0);
        assert!(ctx_back.expanded_rows.is_empty(), "切回第 1 行必须自动收起");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn expanded_page_window_keeps_active_row_centered() {
        // 共 8 行：
        assert_eq!(compute_expanded_page_range(0, 8), 0..0); // 第 1 行收起
        assert_eq!(compute_expanded_page_range(1, 8), 0..5); // 第 2 行 -> 12345
        assert_eq!(compute_expanded_page_range(2, 8), 0..5); // 第 3 行 -> 12345
        assert_eq!(compute_expanded_page_range(3, 8), 1..6); // 第 4 行 -> 23456
        assert_eq!(compute_expanded_page_range(4, 8), 2..7); // 第 5 行 -> 34567
        assert_eq!(compute_expanded_page_range(5, 8), 3..8); // 第 6 行 -> 45678
        assert_eq!(compute_expanded_page_range(6, 8), 3..8); // 第 7 行 -> 45678
        assert_eq!(compute_expanded_page_range(7, 8), 3..8); // 第 8 行 -> 45678

        // 不足 5 行时展示全部行：
        assert_eq!(compute_expanded_page_range(0, 3), 0..0);
        assert_eq!(compute_expanded_page_range(1, 3), 0..3);
        assert_eq!(compute_expanded_page_range(2, 3), 0..3);
        assert_eq!(compute_expanded_page_range(0, 1), 0..0);
    }
}
