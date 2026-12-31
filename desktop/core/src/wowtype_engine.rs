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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn atomic_write_file(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = dest.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
    fs::write(&tmp, bytes)?;
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn atomic_copy_file(src: &Path, dest: &Path) -> std::io::Result<()> {
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = dest.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
    fs::copy(src, &tmp)?;
    if let Err(e) = fs::rename(&tmp, dest) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn sanitize_device_id(raw: &str) -> String {
    let filtered: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_' | '.'))
        .collect();
    let trimmed = filtered.trim_matches('.');
    if trimmed.is_empty() || trimmed.contains("..") {
        "echoime-desktop".to_string()
    } else {
        trimmed.to_string()
    }
}
use wowtype_core::lexicon::{Lexicon, MemoryLexicon};
use wowtype_core::lm::{BigramLm, LanguageModel};
use wowtype_core::session::{
    key_hints, keysym, modifier, ArrowKeys, Config as SessionConfig, Frame, Key, KeyAction, Mode,
    PunctStyle, SelectKeys, Session, ShiftToggle,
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
/// Windows 横排展开时最多显示的候选行数。
pub const EXPANDED_MAX_ROWS: usize = 5;

/// 微信风格候选网格中的单个候选格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridCell {
    pub global_index: usize,
    pub col_start: usize,
    pub col_span: usize,
}

/// 微信风格候选网格中的一行（包含该行内全部候选及其起止列）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridRowLayout {
    pub row_no: usize,
    pub start_index: usize,
    pub cells: Vec<GridCell>,
}

fn visual_char_units(s: &str) -> f32 {
    let mut u = 0.0f32;
    for ch in s.chars() {
        if matches!(ch, 'M' | 'W' | 'm' | 'w') {
            u += 0.90;
        } else if ch.is_ascii_uppercase() {
            u += 0.72;
        } else if ch.is_ascii() {
            u += 0.58;
        } else {
            u += 1.0;
        }
    }
    u
}

/// 展开态多行网格的单个选项固定单元宽度（DIP）：
/// 仅由字号、序号列宽与左右内边距决定，绝不随候选文字或翻页内容抖动；
/// 1 倍格稳定容纳 3 个全角汉字，超长候选按整数倍率（2x / 3x / ...）跨列。
pub fn expanded_grid_unit_width(font_sz: f32, num_col_w: f32, cell_pad_x: f32) -> f32 {
    (cell_pad_x * 2.0 + num_col_w + font_sz * 3.4 + 4.0)
        .round()
        .max(80.0)
}

/// 展开态多行网格的固定窗口卡片宽度（DIP，不受预编辑长度或当前页词长拉伸）。
pub fn expanded_grid_card_width(
    grid_cols: usize,
    unit_col_w: f32,
    grid_side_pad: f32,
    scrollbar_gutter: f32,
    max_card_w: f32,
) -> f32 {
    let cols = grid_cols.clamp(3, 9) as f32;
    let grid_w = grid_side_pad * 2.0 + cols * unit_col_w + scrollbar_gutter;
    grid_w.clamp(112.0, max_card_w.max(112.0))
}

/// 按候选文字（含注释）视觉长度计算应占据的网格列数（`1..=grid_cols`）：
/// - 1~3 个汉字（或等效短英文）占 1 倍格；
/// - 4~8 个汉字占 2 倍格；
/// - 9~13 个汉字占 3 倍格，之后每超出 5 个汉字宽增加 1 倍格。
pub fn candidate_col_span(text: &str, comment: &str, grid_cols: usize) -> usize {
    let cols = grid_cols.max(1);
    let mut units = visual_char_units(text);
    if !comment.is_empty() {
        units += 0.4 + visual_char_units(comment) * 0.75;
    }
    let span = if units <= 3.0 {
        1
    } else {
        1 + ((units - 3.0) / 5.0).ceil() as usize
    };
    span.clamp(1, cols)
}

/// 按动态列跨度将候选列表排布为多行微信风格网格。
pub fn pack_candidate_rows_from_pairs<'a, I>(items: I, grid_cols: usize) -> Vec<GridRowLayout>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let cols = grid_cols.max(1);
    let mut rows: Vec<GridRowLayout> = Vec::new();
    let mut cur_cells: Vec<GridCell> = Vec::new();
    let mut used = 0usize;

    for (idx, (text, comment)) in items.into_iter().enumerate() {
        let span = candidate_col_span(text, comment, cols);
        if used + span > cols && !cur_cells.is_empty() {
            let start_index = cur_cells[0].global_index;
            let row_no = rows.len();
            rows.push(GridRowLayout {
                row_no,
                start_index,
                cells: std::mem::take(&mut cur_cells),
            });
            used = 0;
        }
        cur_cells.push(GridCell {
            global_index: idx,
            col_start: used,
            col_span: span,
        });
        used += span;
    }
    if !cur_cells.is_empty() {
        let start_index = cur_cells[0].global_index;
        let row_no = rows.len();
        rows.push(GridRowLayout {
            row_no,
            start_index,
            cells: cur_cells,
        });
    }
    rows
}

/// 自然滚动的 5 行视口起始行计算（不锁定当前行居中）：
/// - 仅在当前行滚出 `[view_start, view_start + 5)` 时按需上/下滚动视口。
pub fn adjust_expanded_view_start(
    active_row: usize,
    total_rows: usize,
    current_view_start: usize,
) -> usize {
    if total_rows <= EXPANDED_MAX_ROWS {
        return 0;
    }
    let max_start = total_rows - EXPANDED_MAX_ROWS;
    let mut start = current_view_start.min(max_start);
    if active_row < start {
        start = active_row;
    } else if active_row >= start + EXPANDED_MAX_ROWS {
        start = active_row + 1 - EXPANDED_MAX_ROWS;
    }
    start.min(max_start)
}

fn find_cursor_in_rows(rows: &[GridRowLayout], global_index: usize) -> (usize, usize) {
    for (r_idx, row) in rows.iter().enumerate() {
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.global_index == global_index {
                return (r_idx, c_idx);
            }
        }
    }
    (0, 0)
}

fn pick_cell_by_col(row: &GridRowLayout, target_col_start: usize) -> usize {
    for cell in &row.cells {
        if target_col_start >= cell.col_start && target_col_start < cell.col_start + cell.col_span {
            return cell.global_index;
        }
    }
    row.cells
        .last()
        .map(|c| c.global_index)
        .unwrap_or(row.start_index)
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
    pub auto_convert_symbol: bool,
    pub auto_pair_punct: bool,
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
            auto_convert_symbol: true,
            auto_pair_punct: true,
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
            auto_pair_punct: self.auto_pair_punct,
            numeric_punct_halfwidth: self.auto_convert_symbol,
        }
    }
}

struct SessionState {
    session: Session<'static>,
    context_tail: String,
    right_context_head: Option<char>,
    has_surrounding: bool,
    no_learn: bool,
    ctrl_tap_down: Option<(u32, u64)>,
    shift_composing_down: Option<(u32, u64)>,
    last_cand_start: usize,
    last_cand_cursor: usize,
    grid_expanded: bool,
    grid_cursor: usize,
    grid_view_start_row: usize,
    grid_sig: String,
}

impl SessionState {
    fn reset_grid(&mut self) {
        self.grid_expanded = false;
        self.grid_cursor = 0;
        self.grid_view_start_row = 0;
    }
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
        let _ = atomic_write_file(&custom_path, tsv.as_bytes());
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

        let self_id = sanitize_device_id(&self.device_id);
        let self_sync_dir = self.sync_dir.join(&self_id);
        fs::create_dir_all(&self_sync_dir)
            .map_err(|e| format!("创建同步目录失败：{e}"))?;

        if user_tsv.is_file() && fs::metadata(&user_tsv).map(|m| m.len()).unwrap_or(0) > 0 {
            let _ = atomic_copy_file(&user_tsv, &self_sync_dir.join("echoime_wowtype.user.tsv"));
        }
        if history_tsv.is_file() && fs::metadata(&history_tsv).map(|m| m.len()).unwrap_or(0) > 0 {
            let _ = atomic_copy_file(
                &history_tsv,
                &self_sync_dir.join("echoime_wowtype.history.tsv"),
            );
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
        let page_size = self.session_cfg.page_size.clamp(3, 9);
        let composing = st.session.composing();
        let sig = format!("{}\x1f{}", st.session.input(), frame.preedit);
        let sig_changed = !composing || sig != st.grid_sig;
        if sig_changed {
            st.reset_grid();
            st.grid_sig = sig;
        }
        let all = st.session.display_candidates();
        if all.is_empty() {
            st.grid_expanded = false;
            st.grid_cursor = 0;
            st.grid_view_start_row = 0;
        }

        if self.settings.horizontal && !all.is_empty() {
            let rows = pack_candidate_rows_from_pairs(
                all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                page_size,
            );
            let total_pages = rows.len();
            st.grid_cursor = st.grid_cursor.min(all.len().saturating_sub(1));
            let (active_row, active_col) = find_cursor_in_rows(&rows, st.grid_cursor);
            if total_pages <= 1 {
                st.grid_expanded = false;
                st.grid_view_start_row = 0;
            } else if st.grid_expanded {
                st.grid_view_start_row =
                    adjust_expanded_view_start(active_row, total_pages, st.grid_view_start_row);
            } else {
                st.grid_view_start_row = 0;
            }
            let synced_cursor = st.grid_cursor;
            let cur_row = &rows[active_row];
            let candidates: Vec<ImeCandidate> = cur_row
                .cells
                .iter()
                .map(|cell| {
                    let c = &all[cell.global_index];
                    ImeCandidate {
                        text: c.text.clone(),
                        comment: c.comment.clone(),
                        col_start: cell.col_start,
                        col_span: cell.col_span,
                    }
                })
                .collect();
            let select_labels: Vec<String> = (1..=candidates.len()).map(|i| i.to_string()).collect();
            st.last_cand_start = cur_row.start_index;
            st.last_cand_cursor = active_col;

            let expanded_rows = if st.grid_expanded && total_pages > 1 {
                let end_row = (st.grid_view_start_row + EXPANDED_MAX_ROWS).min(total_pages);
                rows[st.grid_view_start_row..end_row]
                    .iter()
                    .map(|row| {
                        let row_cands: Vec<ImeCandidate> = row
                            .cells
                            .iter()
                            .map(|cell| {
                                let c = &all[cell.global_index];
                                ImeCandidate {
                                    text: c.text.clone(),
                                    comment: c.comment.clone(),
                                    col_start: cell.col_start,
                                    col_span: cell.col_span,
                                }
                            })
                            .collect();
                        let row_labels = (1..=row_cands.len()).map(|i| i.to_string()).collect();
                        ExpandedCandidateRow {
                            page_no: row.row_no,
                            start_index: row.start_index,
                            candidates: row_cands,
                            select_labels: row_labels,
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            st.session.set_cursor_index(synced_cursor);

            return ImeContext {
                preedit: frame.preedit.clone(),
                caret_pos: frame.preedit_cursor,
                sel_start: 0,
                sel_end: 0,
                candidates,
                highlighted_index: active_col,
                page_no: active_row,
                page_size,
                is_last_page: active_row + 1 >= total_pages,
                select_labels,
                expanded_rows,
                total_pages,
                expanded_view_start: st.grid_view_start_row,
            };
        }

        let total_pages = all.len().div_ceil(page_size);
        let start = frame.cand_start.min(all.len());
        let end = frame.cand_start.saturating_add(frame.cand_count).min(all.len());
        let candidates: Vec<ImeCandidate> = all[start..end]
            .iter()
            .enumerate()
            .map(|(i, c)| ImeCandidate {
                text: c.text.clone(),
                comment: c.comment.clone(),
                col_start: i,
                col_span: 1,
            })
            .collect();
        st.last_cand_start = start;
        let highlighted = frame.cand_cursor.unwrap_or(0).min(candidates.len().saturating_sub(1));
        st.last_cand_cursor = highlighted;
        let page_no = start / page_size;
        let select_labels = (1..=page_size).map(|i| i.to_string()).collect();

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
            expanded_rows: Vec::new(),
            total_pages,
            expanded_view_start: 0,
        }
    }

    /// 供鼠标跨行点选使用：将指定会话跳转到目标行并校验目标列未越界，便于随后用数字键触发 TSF 提交。
    pub fn jump_to_page(&mut self, session_id: u64, target_page: usize, col_index: usize) -> bool {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return false;
        };
        if !st.session.composing() {
            return false;
        }
        let page_size = self.session_cfg.page_size.clamp(3, 9);
        let all = st.session.display_candidates();
        if self.settings.horizontal {
            let rows = pack_candidate_rows_from_pairs(
                all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                page_size,
            );
            let Some(row) = rows.get(target_page) else {
                return false;
            };
            let Some(cell) = row.cells.get(col_index) else {
                return false;
            };
            let target_global = cell.global_index;
            let row_start = row.start_index;
            st.grid_cursor = target_global;
            st.last_cand_start = row_start;
            st.last_cand_cursor = col_index;
            st.session.set_cursor_index(target_global);
            return true;
        }

        let total = all.len();
        let total_pages = total.div_ceil(page_size);
        if total_pages == 0 || target_page >= total_pages {
            return false;
        }
        let row_start = target_page * page_size;
        let row_len = total.saturating_sub(row_start).min(page_size);
        if col_index >= row_len {
            return false;
        }
        let target_global = row_start + col_index;
        st.session.set_cursor_index(target_global);
        st.last_cand_start = row_start;
        st.last_cand_cursor = col_index;
        true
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
        let page_size = self.session_cfg.page_size.clamp(3, 9);
        let global = if self.settings.horizontal {
            let all = st.session.display_candidates();
            let rows = pack_candidate_rows_from_pairs(
                all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                page_size,
            );
            let Some(cell) = rows.get(page_no).and_then(|r| r.cells.get(index)) else {
                let frame = st.session.frame(true);
                return self.finish_frame(session_id, frame, Some(true));
            };
            cell.global_index
        } else {
            page_no.saturating_mul(page_size).saturating_add(index)
        };
        let frame = st.session.forget(global);
        self.finish_frame(session_id, frame, Some(true))
    }

    fn record_commit_context(st: &mut SessionState, eng: &Engine, commit: Option<&str>) {
        if st.no_learn {
            return;
        }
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
            if frame.delete_before > 0 {
                for _ in 0..frame.delete_before {
                    st.context_tail.pop();
                }
            }
            let effective_commit: Option<String> = frame.commit.as_deref().map(|text| {
                if frame.cursor_delta < 0 {
                    let keep = text
                        .chars()
                        .count()
                        .saturating_sub(frame.cursor_delta.unsigned_abs() as usize);
                    st.right_context_head = text.chars().nth(keep);
                    text.chars().take(keep).collect()
                } else {
                    text.to_string()
                }
            });
            if frame.cursor_delta > 0 || frame.delete_next {
                let skipped_right = if frame.cursor_delta > 0 && frame.commit.is_none() {
                    st.right_context_head
                } else {
                    None
                };
                st.right_context_head = None;
                st.has_surrounding = false;
                st.session.set_right_context("");
                eng.set_right_context("");
                if let Some(ch) = skipped_right {
                    let s = ch.to_string();
                    Self::record_commit_context(st, eng, Some(&s));
                }
            }
            Self::record_commit_context(st, eng, effective_commit.as_deref());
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
            cursor_delta: frame.cursor_delta,
            delete_before: frame.delete_before,
            delete_next: frame.delete_next,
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
                right_context_head: None,
                has_surrounding: false,
                no_learn: false,
                ctrl_tap_down: None,
                shift_composing_down: None,
                last_cand_start: 0,
                last_cand_cursor: 0,
                grid_expanded: false,
                grid_cursor: 0,
                grid_view_start_row: 0,
                grid_sig: String::new(),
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
        st.has_surrounding = true;
        st.right_context_head = right.chars().next();
        st.session.set_context(&st.context_tail);
        st.session.set_right_context(right);
        let eng = unsafe { self.engine.as_ref() };
        eng.set_context(&st.context_tail);
        eng.set_right_context(right);
    }

    fn set_no_learn(&mut self, session_id: u64, no_learn: bool) {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return;
        };
        st.no_learn = no_learn;
        if no_learn {
            st.context_tail.clear();
            st.right_context_head = None;
            st.has_surrounding = false;
            st.session.set_context("");
            st.session.set_right_context("");
            let eng = unsafe { self.engine.as_ref() };
            eng.set_context("");
            eng.set_right_context("");
        }
    }

    fn context_tail_char(&self, session_id: u64) -> Option<char> {
        self.sessions
            .get(&session_id)
            .and_then(|st| st.context_tail.chars().last())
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
                ..Default::default()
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
                ..Default::default()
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
                    ..Default::default()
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
                                    let pick = if self.settings.horizontal {
                                        st.grid_cursor
                                    } else {
                                        st.last_cand_start.saturating_add(st.last_cand_cursor)
                                    };
                                    st.reset_grid();
                                    st.session.choose(pick)
                                } else {
                                    st.reset_grid();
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
                        ..Default::default()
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
                                ..Default::default()
                            };
                        }
                        let frame = {
                            let st = self.sessions.get_mut(&session_id).unwrap();
                            let pick = if self.settings.horizontal {
                                st.grid_cursor
                            } else {
                                st.last_cand_start.saturating_add(st.last_cand_cursor)
                            };
                            st.reset_grid();
                            let mut f = st.session.choose(pick);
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

        // 5. 横排模式微信风格候选网格交互：
        //    - 方向键（← → ↑ ↓）四向选词；↓ 或 → 跨行自动展开 5 行自然滚动网格；
        //    - 展开后回到第 1 行不收起，在第 1 行再次按「-」（或 PageUp / ,）收起回单行；
        //    - 空格上屏当前选中词，数字 1..9 按当前选中行的实际候选个数上屏。
        if self.settings.horizontal
            && !release
            && (mods & (modifier::CTRL | modifier::ALT | modifier::SUPER | modifier::SHIFT)) == 0
        {
            let grid_cols = self.session_cfg.page_size.clamp(3, 9);
            let handled_frame: Option<Frame> = {
                let st = self.sessions.get_mut(&session_id).unwrap();
                let composing = st.session.composing();
                let in_v_calc = st.session.is_calc_active();
                let (all_len, rows) = if composing {
                    let all = st.session.display_candidates();
                    let r = pack_candidate_rows_from_pairs(
                        all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                        grid_cols,
                    );
                    (all.len(), r)
                } else {
                    (0, Vec::new())
                };
                let in_literal_symbol = composing && st.session.is_literal_symbol_input();
                let bypass_grid_keys = in_v_calc || in_literal_symbol;
                if composing && all_len > 0 {
                    let total_rows = rows.len();
                    st.grid_cursor = st.grid_cursor.min(all_len.saturating_sub(1));
                    let (active_row, active_col) = find_cursor_in_rows(&rows, st.grid_cursor);
                    let cur_col_start = rows
                        .get(active_row)
                        .and_then(|r| r.cells.get(active_col))
                        .map(|c| c.col_start)
                        .unwrap_or(0);

                    let is_next_row = sym == keysym::PAGE_DOWN
                        || (!bypass_grid_keys
                            && (sym == keysym::EQUAL
                                || (self.settings.page_comma_period && sym == keysym::PERIOD)));
                    let is_prev_row = sym == keysym::PAGE_UP
                        || (!bypass_grid_keys
                            && (sym == keysym::MINUS
                                || (self.settings.page_comma_period && sym == keysym::COMMA)));
                    let digit_idx = if (0x31..=0x39).contains(&sym) {
                        Some((sym - 0x31) as usize)
                    } else if ((keysym::KP_0 + 1)..=keysym::KP_9).contains(&sym) {
                        Some((sym - (keysym::KP_0 + 1)) as usize)
                    } else {
                        None
                    };

                    if sym == keysym::RIGHT {
                        if st.grid_cursor + 1 < all_len {
                            st.grid_cursor += 1;
                            let (new_row, _) = find_cursor_in_rows(&rows, st.grid_cursor);
                            if new_row > 0 && total_rows > 1 {
                                st.grid_expanded = true;
                            }
                            if st.grid_expanded {
                                st.grid_view_start_row = adjust_expanded_view_start(
                                    new_row,
                                    total_rows,
                                    st.grid_view_start_row,
                                );
                            }
                        }
                        st.session.set_cursor_index(st.grid_cursor);
                        Some(st.session.frame(true))
                    } else if sym == keysym::LEFT {
                        st.grid_cursor = st.grid_cursor.saturating_sub(1);
                        if st.grid_expanded {
                            let (new_row, _) = find_cursor_in_rows(&rows, st.grid_cursor);
                            st.grid_view_start_row = adjust_expanded_view_start(
                                new_row,
                                total_rows,
                                st.grid_view_start_row,
                            );
                        }
                        st.session.set_cursor_index(st.grid_cursor);
                        Some(st.session.frame(true))
                    } else if sym == keysym::DOWN {
                        if active_row + 1 < total_rows {
                            let next_row = active_row + 1;
                            st.grid_expanded = true;
                            st.grid_cursor = pick_cell_by_col(&rows[next_row], cur_col_start);
                            st.grid_view_start_row = adjust_expanded_view_start(
                                next_row,
                                total_rows,
                                st.grid_view_start_row,
                            );
                        }
                        st.session.set_cursor_index(st.grid_cursor);
                        Some(st.session.frame(true))
                    } else if sym == keysym::UP {
                        if active_row > 0 {
                            let prev_row = active_row - 1;
                            st.grid_cursor = pick_cell_by_col(&rows[prev_row], cur_col_start);
                            if st.grid_expanded {
                                st.grid_view_start_row = adjust_expanded_view_start(
                                    prev_row,
                                    total_rows,
                                    st.grid_view_start_row,
                                );
                            }
                        }
                        st.session.set_cursor_index(st.grid_cursor);
                        Some(st.session.frame(true))
                    } else if is_next_row {
                        if total_rows > 1 {
                            if active_row + 1 < total_rows {
                                let next_row = active_row + 1;
                                st.grid_expanded = true;
                                st.grid_cursor = rows[next_row].cells[0].global_index;
                                st.grid_view_start_row = adjust_expanded_view_start(
                                    next_row,
                                    total_rows,
                                    st.grid_view_start_row,
                                );
                                st.session.set_cursor_index(st.grid_cursor);
                            }
                            Some(st.session.frame(true))
                        } else if sym == keysym::PAGE_DOWN {
                            Some(st.session.frame(true))
                        } else {
                            None
                        }
                    } else if is_prev_row {
                        if st.grid_expanded {
                            if active_row > 0 {
                                let prev_row = active_row - 1;
                                st.grid_cursor = rows[prev_row].cells[0].global_index;
                                st.grid_view_start_row = adjust_expanded_view_start(
                                    prev_row,
                                    total_rows,
                                    st.grid_view_start_row,
                                );
                                st.session.set_cursor_index(st.grid_cursor);
                            } else {
                                // 第 1 行再次按「-」/上一行操作 -> 收起回单行
                                st.grid_expanded = false;
                                st.grid_view_start_row = 0;
                            }
                            Some(st.session.frame(true))
                        } else if total_rows > 1 || sym == keysym::PAGE_UP {
                            Some(st.session.frame(true))
                        } else {
                            None
                        }
                    } else if sym == keysym::SPACE {
                        let pick = st.grid_cursor;
                        st.reset_grid();
                        Some(st.session.choose(pick))
                    } else if !bypass_grid_keys && digit_idx.is_some() {
                        let d = digit_idx.unwrap();
                        if let Some(cell) = rows.get(active_row).and_then(|r| r.cells.get(d)) {
                            let pick = cell.global_index;
                            st.reset_grid();
                            Some(st.session.choose(pick))
                        } else {
                            Some(st.session.frame(true))
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(frame) = handled_frame {
                return self.finish_frame(session_id, frame, Some(true));
            }
        }

        // 6. 交给 wowtype-core Session 处理
        let frame = {
            let st = self.sessions.get_mut(&session_id).unwrap();
            let mut hints = 0u32;
            let (prev_char, next_char) = if st.no_learn {
                hints |= key_hints::NO_LEARN | key_hints::NO_AUTO_SPACE;
                (None, None)
            } else {
                if st.has_surrounding {
                    hints |= key_hints::SURROUNDING | key_hints::NEXT_CHAR;
                }
                (st.context_tail.chars().last(), st.right_context_head)
            };
            let key = Key {
                keysym: sym,
                modifiers: mods,
                release,
                prev_char,
                next_char,
                hints,
                time_ms: now,
                ..Key::default()
            };
            let f = st.session.key(&key);
            if !f.handled && !release && !st.no_learn {
                let has_ctrl_alt = (mods & (modifier::CTRL | modifier::ALT | modifier::SUPER)) != 0;
                if !has_ctrl_alt && sym == keysym::BACKSPACE {
                    st.context_tail.pop();
                    st.session.set_context(&st.context_tail);
                } else if !has_ctrl_alt && ((0x20..=0x7E).contains(&sym) || (keysym::KP_0..=keysym::KP_9).contains(&sym)) {
                    let typed_ch = if (keysym::KP_0..=keysym::KP_9).contains(&sym) {
                        Some(char::from(b'0' + (sym - keysym::KP_0) as u8))
                    } else {
                        char::from_u32(sym)
                    };
                    if let Some(ch) = typed_ch {
                        st.context_tail.push(ch);
                        let char_count = st.context_tail.chars().count();
                        if char_count > MAX_CONTEXT_CHARS {
                            let skip = char_count - MAX_CONTEXT_CHARS;
                            st.context_tail = st.context_tail.chars().skip(skip).collect();
                        }
                        st.session.set_context(&st.context_tail);
                    }
                } else if has_ctrl_alt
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
                            | keysym::PAGE_UP
                            | keysym::PAGE_DOWN
                            | keysym::DELETE
                            | keysym::KP_DELETE
                            | keysym::KP_DECIMAL
                            | keysym::KP_ADD
                            | keysym::KP_SUBTRACT
                            | keysym::KP_MULTIPLY
                            | keysym::KP_DIVIDE
                            | 0xff95..=0xff9e
                    )
                {
                    st.context_tail.clear();
                    st.right_context_head = None;
                    st.has_surrounding = false;
                    st.session.set_context("");
                    st.session.set_right_context("");
                    let eng = unsafe { self.engine.as_ref() };
                    eng.set_context("");
                    eng.set_right_context("");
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
        let global = if self.settings.horizontal {
            let page_size = self.session_cfg.page_size.clamp(3, 9);
            let all = st.session.display_candidates();
            let rows = pack_candidate_rows_from_pairs(
                all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                page_size,
            );
            let (active_row, _) = find_cursor_in_rows(&rows, st.grid_cursor);
            rows.get(active_row)
                .and_then(|r| r.cells.get(index))
                .map(|c| c.global_index)
                .unwrap_or_else(|| st.last_cand_start.saturating_add(index))
        } else {
            st.last_cand_start.saturating_add(index)
        };
        st.reset_grid();
        let frame = st.session.choose(global);
        self.finish_frame(session_id, frame, Some(true))
    }

    fn delete_candidate(&mut self, session_id: u64, index: usize) -> KeyProcessOutput {
        let Some(st) = self.sessions.get_mut(&session_id) else {
            return KeyProcessOutput::default();
        };
        let global = if self.settings.horizontal {
            let page_size = self.session_cfg.page_size.clamp(3, 9);
            let all = st.session.display_candidates();
            let rows = pack_candidate_rows_from_pairs(
                all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                page_size,
            );
            let (active_row, _) = find_cursor_in_rows(&rows, st.grid_cursor);
            rows.get(active_row)
                .and_then(|r| r.cells.get(index))
                .map(|c| c.global_index)
                .unwrap_or_else(|| st.last_cand_start.saturating_add(index))
        } else {
            st.last_cand_start.saturating_add(index)
        };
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
        if self.settings.horizontal {
            let page_size = self.session_cfg.page_size.clamp(3, 9);
            let all = st.session.display_candidates();
            let rows = pack_candidate_rows_from_pairs(
                all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                page_size,
            );
            let (active_row, _) = find_cursor_in_rows(&rows, st.grid_cursor);
            if let Some(cell) = rows.get(active_row).and_then(|r| r.cells.get(index)) {
                st.grid_cursor = cell.global_index;
                st.session.set_cursor_index(st.grid_cursor);
            }
            let frame = st.session.frame(true);
            return self.finish_frame(session_id, frame, Some(true));
        }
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
        if self.settings.horizontal {
            let composing = st.session.composing();
            let page_size = self.session_cfg.page_size.clamp(3, 9);
            let (all_len, rows) = if composing {
                let all = st.session.display_candidates();
                let r = pack_candidate_rows_from_pairs(
                    all.iter().map(|c| (c.text.as_str(), c.comment.as_str())),
                    page_size,
                );
                (all.len(), r)
            } else {
                (0, Vec::new())
            };
            if composing && all_len > 0 {
                let total_rows = rows.len();
                st.grid_cursor = st.grid_cursor.min(all_len.saturating_sub(1));
                let (active_row, _) = find_cursor_in_rows(&rows, st.grid_cursor);
                if backward {
                    if st.grid_expanded {
                        if active_row > 0 {
                            let prev_row = active_row - 1;
                            st.grid_cursor = rows[prev_row].cells[0].global_index;
                            st.grid_view_start_row = adjust_expanded_view_start(
                                prev_row,
                                total_rows,
                                st.grid_view_start_row,
                            );
                            st.session.set_cursor_index(st.grid_cursor);
                        } else {
                            st.grid_expanded = false;
                            st.grid_view_start_row = 0;
                        }
                    }
                } else if active_row + 1 < total_rows {
                    let next_row = active_row + 1;
                    st.grid_expanded = true;
                    st.grid_cursor = rows[next_row].cells[0].global_index;
                    st.grid_view_start_row = adjust_expanded_view_start(
                        next_row,
                        total_rows,
                        st.grid_view_start_row,
                    );
                    st.session.set_cursor_index(st.grid_cursor);
                }
            }
            let frame = st.session.frame(true);
            return self.finish_frame(session_id, frame, Some(true));
        }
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
                no_learn: false,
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
            no_learn: false,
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
            no_learn: false,
        });
        let (resp, _) = router.handle(IpcRequest::ProcessKey {
            session_id: sid,
            keycode: keysym::SHIFT_L as i32,
            mask: K_RELEASE_MASK,
            has_surrounding: false,
            left_context: String::new(),
            right_context: String::new(),
            no_learn: false,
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

        // 11. 微信风格 5 行自然滚动展开、回到第 1 行不收起、第 1 行再按「-」收起、四方向键选词与跨行点选
        router.handle(IpcRequest::SetOption {
            session_id: sid,
            option: "ascii_mode".to_string(),
            value: false,
        });
        let send_key = |r: &mut IpcRouter<WowTypeEngine>, sym: u32| {
            r.handle(IpcRequest::ProcessKey {
                session_id: sid,
                keycode: sym as i32,
                mask: 0,
                has_surrounding: false,
                left_context: String::new(),
                right_context: String::new(),
                no_learn: false,
            })
        };

        let ctx_p0 = type_ascii(&mut router, sid, "shi");
        assert_eq!(ctx_p0.page_no, 0);
        assert!(ctx_p0.expanded_rows.is_empty(), "初始第 1 行应为单行态");
        assert!(ctx_p0.total_pages >= 8, "shi 应有多页候选，实际 {}", ctx_p0.total_pages);

        // 方向右键（→）在单行内切换选中项，不展开
        let (_, ev_r1) = send_key(&mut router, keysym::RIGHT);
        let ctx_r1 = ev_r1.unwrap().context;
        assert_eq!(ctx_r1.page_no, 0);
        assert_eq!(ctx_r1.highlighted_index, 1);
        assert!(ctx_r1.expanded_rows.is_empty());

        // 方向下键（↓）进入第 2 行 -> 展开 5 行（第 1~5 行，视口从 0 起自然滚动），且保持同列对齐
        let (_, ev_p1) = send_key(&mut router, keysym::DOWN);
        let ctx_p1 = ev_p1.unwrap().context;
        assert_eq!(ctx_p1.page_no, 1);
        assert_eq!(ctx_p1.highlighted_index, 1);
        assert_eq!(ctx_p1.expanded_view_start, 0);
        let pages_p1: Vec<usize> = ctx_p1.expanded_rows.iter().map(|r| r.page_no).collect();
        assert_eq!(pages_p1, vec![0, 1, 2, 3, 4]);

        // 连续下翻到第 4 行（page_no = 3）-> 不锁定居中，仍停留在 0..5；再翻到第 6 行（page_no = 5）才自然滚到 1..6
        for _ in 0..2 {
            let _ = send_key(&mut router, keysym::EQUAL);
        }
        let (st_resp, _) = router.handle(IpcRequest::GetStatus { session_id: sid });
        let ctx_p3 = match st_resp {
            IpcResponse::State { context, .. } => context,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(ctx_p3.page_no, 3);
        let pages_p3: Vec<usize> = ctx_p3.expanded_rows.iter().map(|r| r.page_no).collect();
        assert_eq!(pages_p3, vec![0, 1, 2, 3, 4], "第 4 行在 0..5 视口内不应锁定居中");

        for _ in 0..2 {
            let _ = send_key(&mut router, keysym::EQUAL);
        }
        let (st_resp5, _) = router.handle(IpcRequest::GetStatus { session_id: sid });
        let ctx_p5 = match st_resp5 {
            IpcResponse::State { context, .. } => context,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(ctx_p5.page_no, 5);
        let pages_p5: Vec<usize> = ctx_p5.expanded_rows.iter().map(|r| r.page_no).collect();
        assert_eq!(pages_p5, vec![1, 2, 3, 4, 5], "第 6 行越出视口底部后自然下滚一行");

        // 跨行跳转到第 2 行（page_no = 1）第 2 项并用数字键 2 上屏
        let expected_pick = ctx_p5.expanded_rows[0].candidates[1].text.clone();
        assert!(router.backend_mut().jump_to_page(sid, 1, 1));
        assert!(!router.backend_mut().jump_to_page(sid, 1, 99));
        let (pick_resp, _) = send_key(&mut router, b'2' as u32);
        match pick_resp {
            IpcResponse::KeyResult { commit, .. } => {
                assert_eq!(commit.as_deref(), Some(expected_pick.as_str()));
            }
            other => panic!("unexpected {other:?}"),
        }

        // 展开后回到第 1 行不收起；在第 1 行再次按「-」收起回单行
        let _ = type_ascii(&mut router, sid, "shi");
        let _ = send_key(&mut router, keysym::EQUAL); // 展开到第 2 行
        let (_, ev_back0) = send_key(&mut router, keysym::MINUS); // 回到第 1 行 -> 保持展开
        let ctx_back0 = ev_back0.unwrap().context;
        assert_eq!(ctx_back0.page_no, 0);
        assert_eq!(ctx_back0.expanded_rows.len(), 5, "展开后回到第 1 行不应自动收起");

        let (_, ev_collapse) = send_key(&mut router, keysym::MINUS); // 第 1 行再按「-」-> 收起回单行
        let ctx_collapse = ev_collapse.unwrap().context;
        assert_eq!(ctx_collapse.page_no, 0);
        assert!(ctx_collapse.expanded_rows.is_empty(), "第 1 行再次按「-」应回到单行");

        // 方向键选中非首项后按空格直接上屏该选中项
        let expected_space = ctx_collapse.candidates[2].text.clone();
        let _ = send_key(&mut router, keysym::RIGHT);
        let _ = send_key(&mut router, keysym::RIGHT);
        let (sp_resp, _) = send_key(&mut router, keysym::SPACE);
        match sp_resp {
            IpcResponse::KeyResult { commit, .. } => {
                assert_eq!(commit.as_deref(), Some(expected_space.as_str()));
            }
            other => panic!("unexpected {other:?}"),
        }

        // 12. 中文状态输入字母后再输标点：标点进入预编辑输入栏，不立刻顶字上屏
        let ctx_punc_zh = type_ascii(&mut router, sid, "nihao,");
        assert_eq!(ctx_punc_zh.preedit, "nihao,", "逗号应进入预编辑栏");
        assert_eq!(
            ctx_punc_zh.candidates.first().map(|c| c.text.as_str()),
            Some("你好，")
        );
        assert_eq!(
            ctx_punc_zh.candidates.get(1).map(|c| c.text.as_str()),
            Some("nihao,")
        );
        let (sp_zh, _) = send_key(&mut router, keysym::SPACE);
        match sp_zh {
            IpcResponse::KeyResult { commit, .. } => assert_eq!(commit.as_deref(), Some("你好，")),
            other => panic!("unexpected {other:?}"),
        }

        // 网址/标识符/代码片段（带点号、下划线、冒号、斜杠、数字）全部留在输入栏并保持英文原串
        let ctx_url = type_ascii(&mut router, sid, "abc.def");
        assert_eq!(ctx_url.preedit, "abc.def");
        assert_eq!(
            ctx_url.candidates.first().map(|c| c.text.as_str()),
            Some("abc.def")
        );
        let (sp_url, _) = send_key(&mut router, keysym::SPACE);
        match sp_url {
            IpcResponse::KeyResult { commit, .. } => assert_eq!(commit.as_deref(), Some("abc.def")),
            other => panic!("unexpected {other:?}"),
        }

        let ctx_code = type_ascii(&mut router, sid, "test_1.txt");
        assert_eq!(ctx_code.preedit, "test_1.txt");
        assert_eq!(
            ctx_code.candidates.first().map(|c| c.text.as_str()),
            Some("test_1.txt")
        );
        let (sp_code, _) = send_key(&mut router, keysym::SPACE);
        match sp_code {
            IpcResponse::KeyResult { commit, .. } => {
                assert_eq!(commit.as_deref(), Some("test_1.txt"))
            }
            other => panic!("unexpected {other:?}"),
        }

        // 中文书名号、顿号、引号配对状态同步，以及微软双拼分号键（ing）不受行内标点误判影响
        let ctx_book = type_ascii(&mut router, sid, "kan<santi>");
        assert_eq!(ctx_book.preedit, "kan<santi>");
        assert_eq!(
            ctx_book.candidates.first().map(|c| c.text.as_str()),
            Some("看《三体》")
        );
        router.handle(IpcRequest::ClearComposition { session_id: sid });

        let ctx_q1 = type_ascii(&mut router, sid, "nihao\"");
        assert_eq!(ctx_q1.candidates.first().map(|c| c.text.as_str()), Some("你好“"));
        let _ = send_key(&mut router, keysym::SPACE);
        let ctx_q2 = type_ascii(&mut router, sid, "shijie\"");
        assert_eq!(
            ctx_q2.candidates.first().map(|c| c.text.as_str()),
            Some("世界”"),
            "上屏左引号后再次输入引号应自动配对右引号"
        );
        let _ = send_key(&mut router, keysym::SPACE);

        let mut mspy_cfg = WowTypeSettings::default();
        mspy_cfg.input_schema = "double_pinyin_mspy".to_string();
        router.backend_mut().apply_settings(mspy_cfg);
        let ctx_mspy = type_ascii(&mut router, sid, "m;");
        assert!(
            ctx_mspy.candidates.iter().any(|c| c.text == "明" || c.text == "名"),
            "微软双拼 m; 应正常出 ming 候选，实际 {:?}",
            ctx_mspy.candidates.iter().map(|c| &c.text).collect::<Vec<_>>()
        );
        router.handle(IpcRequest::ClearComposition { session_id: sid });
        router.backend_mut().apply_settings(WowTypeSettings::default());

        // 未输入字母时直接按标点仍立即上屏中文标点
        let (bare_comma, _) = send_key(&mut router, b',' as u32);
        match bare_comma {
            IpcResponse::KeyResult { commit, status, .. } => {
                assert_eq!(commit.as_deref(), Some("，"));
                assert!(!status.is_composing);
            }
            other => panic!("unexpected {other:?}"),
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn wechat_grid_variable_span_and_natural_viewport_scroll() {
        // 6 列网格按长度自动跨列：9 字占 3 列 + 4 字占 2 列 + 2 字占 1 列 = 满 1 行；后续 6 个短词满第 2 行
        let sample = [
            ("你好腻害哈哈哈哈哈", ""),
            ("你好腻害", ""),
            ("你好", ""),
            ("你号", ""),
            ("拟好", ""),
            ("你哈", ""),
            ("你", ""),
            ("呢", ""),
            ("拟", ""),
        ];
        let rows = pack_candidate_rows_from_pairs(sample, 6);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].cells.len(), 3);
        assert_eq!(
            rows[0].cells.iter().map(|c| (c.col_start, c.col_span)).collect::<Vec<_>>(),
            vec![(0, 3), (3, 2), (5, 1)]
        );
        assert_eq!(rows[1].cells.len(), 6);
        assert_eq!(
            rows[1].cells.iter().map(|c| (c.col_start, c.col_span)).collect::<Vec<_>>(),
            vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (5, 1)]
        );

        // 自然滚动视口（共 8 行，每屏 5 行）：不锁定居中，越界才滚动
        let mut v = 0;
        for row in 0..=4 {
            v = adjust_expanded_view_start(row, 8, v);
            assert_eq!(v, 0, "row={row} 仍在 0..5 内不应滚屏");
        }
        v = adjust_expanded_view_start(5, 8, v);
        assert_eq!(v, 1);
        v = adjust_expanded_view_start(4, 8, v);
        assert_eq!(v, 1, "回退到 row=4 仍在 1..6 内不应跳屏");
        v = adjust_expanded_view_start(0, 8, v);
        assert_eq!(v, 0);
        assert_eq!(adjust_expanded_view_start(2, 3, 0), 0);

        // 3 个汉字占 1 倍格，4 个汉字占 2 倍格（与微信展开网格完全一致）
        let wechat_rows = pack_candidate_rows_from_pairs(
            [
                ("你好压抑", ""),
                ("你好呀有", ""),
                ("你好呀要", ""),
                ("你好吖有", ""),
                ("你好吖", ""),
                ("你好", ""),
                ("你号", ""),
                ("拟好", ""),
            ],
            6,
        );
        assert_eq!(wechat_rows.len(), 2);
        assert_eq!(
            wechat_rows[0]
                .cells
                .iter()
                .map(|c| (c.col_start, c.col_span))
                .collect::<Vec<_>>(),
            vec![(0, 2), (2, 2), (4, 2)]
        );
        assert_eq!(
            wechat_rows[1]
                .cells
                .iter()
                .map(|c| (c.col_start, c.col_span))
                .collect::<Vec<_>>(),
            vec![(0, 2), (2, 1), (3, 1), (4, 1), (5, 1)]
        );

        // 宽大写英文（如 WWWW / GitHub）应升至 2 倍列避免 1 倍格截断，短缩写（API / iOS）保持 1 倍列
        assert_eq!(candidate_col_span("API", "", 6), 1);
        assert_eq!(candidate_col_span("iOS", "", 6), 1);
        assert_eq!(candidate_col_span("WWWW", "", 6), 2);
        assert_eq!(candidate_col_span("GitHub", "", 6), 2);
        assert_eq!(candidate_col_span("超长整句候选测试内容一二三四五六七八九十", "", 5), 5);

        // 展开态固定单元宽与固定框宽仅依赖字号与列数，不随内容或页数变化
        let unit = expanded_grid_unit_width(15.0, 16.0, 8.0);
        assert_eq!(unit, 87.0);
        let card5 = expanded_grid_card_width(5, unit, 6.0, 10.0, 920.0);
        let card6 = expanded_grid_card_width(6, unit, 6.0, 10.0, 920.0);
        assert_eq!(card5, 6.0 * 2.0 + 5.0 * 87.0 + 10.0);
        assert_eq!(card6, 6.0 * 2.0 + 6.0 * 87.0 + 10.0);
    }
}
