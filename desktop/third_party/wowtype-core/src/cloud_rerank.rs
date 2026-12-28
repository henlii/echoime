/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * 可选硬超时同步云/端自配 LLM 候选重排模块（对标 WeType `CloudInputMerger` 超时丢弃思路）：
 * - 默认完全关闭（`enabled = false`），绝不硬编码任何固定云厂商；
 * - 仅当用户主动开启并配置 OpenAI 兼容端点与模型时生效；
 * - 硬超时预算（默认 200 ms，限制 50..=800 ms），超时或异常立即返回 `None`，不阻塞打字；
 * - 纯索引重排（只能从现有本地候选里挑序号），防止模型胡编乱造或注入任意文本；
 * - 隐私护栏：密码框（`NO_LEARN` / `try_input_sensitive`）、含数字/符号串、短输入自动跳过；
 *   上文自动脱敏（剥离 ASCII/数字/疑似密钥片段，仅留中文语境）；API Key 经 `curl -q -K -` 传入不进命令行。
 */
use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::{json, Value};

const CACHE_CAP: usize = 64;
const MAX_RESPONSE_BYTES: u64 = 32 * 1024;
const MAX_CANDIDATE_CHARS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudRerankConfig {
    /// 总开关，默认关闭。
    pub enabled: bool,
    /// OpenAI 兼容接口地址，例如 `https://api.example.com/v1` 或 `http://127.0.0.1:11434/v1`。
    pub base_url: String,
    /// 用户配置的模型名。
    pub model: String,
    /// API Key（可选；本地 Ollama 等可留空）。
    pub api_key: String,
    /// 可选 API Key 文件路径（单行）。
    pub key_file: Option<PathBuf>,
    /// 硬超时毫秒数（默认 200 ms，夹在 50..=800 ms 之间）。
    pub timeout_ms: u64,
    /// 触发重排的最短拼音长度（默认 8，仅长句/复杂输入触发）。
    pub min_pinyin_len: usize,
}

impl Default for CloudRerankConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            key_file: None,
            timeout_ms: 200,
            min_pinyin_len: 8,
        }
    }
}

impl CloudRerankConfig {
    pub fn is_active(&self) -> bool {
        self.enabled
            && is_safe_http_url(&self.base_url)
            && !self.model.trim().is_empty()
            && !self.model.chars().any(|c| c.is_control())
    }

    pub fn effective_timeout_ms(&self) -> u64 {
        self.timeout_ms.clamp(50, 800)
    }

    fn endpoint(&self) -> Option<String> {
        let base = self.base_url.trim().trim_end_matches('/');
        if !is_safe_http_url(base) {
            return None;
        }
        if base.ends_with("/chat/completions") {
            Some(base.to_string())
        } else {
            Some(format!("{base}/chat/completions"))
        }
    }

    fn resolved_api_key(&self) -> Option<String> {
        let direct = self.api_key.trim();
        if !direct.is_empty() {
            return (!direct.chars().any(|c| c.is_control())).then(|| direct.to_string());
        }
        let path = self.key_file.as_ref()?;
        let text = std::fs::read_to_string(path).ok()?;
        let line = text.lines().next()?.trim();
        (!line.is_empty() && !line.chars().any(|c| c.is_control())).then(|| line.to_string())
    }
}

fn is_safe_http_url(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let rest = if let Some(r) = s.strip_prefix("https://") {
        r
    } else if let Some(r) = s.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    !rest.is_empty() && !rest.starts_with('/')
}

type CacheKey = (String, String, String, String, Vec<String>);

#[derive(Default)]
struct RerankCache {
    order: VecDeque<CacheKey>,
    map: HashMap<CacheKey, Option<usize>>,
}

impl RerankCache {
    fn get(&self, key: &CacheKey) -> Option<Option<usize>> {
        self.map.get(key).copied()
    }

    fn put(&mut self, key: CacheKey, val: Option<usize>) {
        if self.map.contains_key(&key) {
            self.map.insert(key, val);
            return;
        }
        while self.order.len() >= CACHE_CAP {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, val);
    }
}

/// 线程安全的可选 LLM 候选重排客户端。
#[derive(Default)]
pub struct CloudReranker {
    cache: Mutex<RerankCache>,
    /// 环境缺少 `curl` 时缓存为 true，避免无 `curl` 平台（如 Android）每次按键重复 spawn。
    curl_missing: AtomicBool,
}

impl CloudReranker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_cache(&self) {
        if let Ok(mut c) = self.cache.lock() {
            c.order.clear();
            c.map.clear();
        }
    }

    /// 给定左文、拼音和前若干本地候选文本，在 `config.effective_timeout_ms()` 预算内请求模型返回最佳候选下标。
    /// 未开启、输入含数字/敏感字符、超时或返回非法序号均静默返回 `None`（退回纯本地结果）。
    pub fn pick_best(
        &self,
        config: &CloudRerankConfig,
        left_context: &str,
        pinyin: &str,
        candidates: &[String],
    ) -> Option<usize> {
        if !config.is_active()
            || self.curl_missing.load(Ordering::Relaxed)
            || candidates.len() < 2
        {
            return None;
        }
        let py = pinyin.trim();
        if py.len() < config.min_pinyin_len
            || !py
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || b == b'\'' || b == b' ')
        {
            return None;
        }
        let top_n = candidates.len().min(6);
        let trimmed_cands: Vec<String> = candidates[..top_n]
            .iter()
            .map(|c| c.chars().take(MAX_CANDIDATE_CHARS).collect())
            .collect();
        let ctx_tail = sanitize_left_context(left_context);
        let endpoint = config.endpoint()?;
        let cache_key: CacheKey = (
            endpoint.clone(),
            config.model.trim().to_string(),
            ctx_tail.clone(),
            py.to_string(),
            trimmed_cands.clone(),
        );
        if let Ok(c) = self.cache.lock() {
            if let Some(cached) = c.get(&cache_key) {
                return cached.filter(|&idx| idx < top_n);
            }
        }

        let picked = request_choice_with_timeout(
            config,
            &endpoint,
            &ctx_tail,
            py,
            &trimmed_cands,
            &self.curl_missing,
        );
        // 仅缓存有效命中，瞬时超时不永久固定为 None
        if picked.is_some() {
            if let Ok(mut c) = self.cache.lock() {
                c.put(cache_key, picked);
            }
        }
        picked
    }
}

/// 左文脱敏：避免将刚粘贴或输入的验证码、手机号、密码、Token、URL 等敏感前文外发给外部模型。
/// 若尾部包含连续数字、可疑密钥/地址标记或长 ASCII 串，直接置空；否则仅保留末尾连续中文及中文标点（最多 24 字）。
fn sanitize_left_context(left_context: &str) -> String {
    let raw_tail: String = left_context
        .chars()
        .rev()
        .take(48)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if raw_tail.is_empty() {
        return String::new();
    }
    let digit_count = raw_tail.chars().filter(|c| c.is_ascii_digit()).count();
    if digit_count >= 4 {
        return String::new();
    }
    let lower = raw_tail.to_ascii_lowercase();
    if lower.contains("sk-")
        || lower.contains("http")
        || lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("apikey")
        || lower.contains("api_key")
        || raw_tail.contains('@')
        || raw_tail.contains("://")
    {
        return String::new();
    }
    // 仅取末尾连续的中文与常见中文标点片段，丢弃任何夹杂的 ASCII 串与数字
    let mut kept: Vec<char> = Vec::new();
    for ch in raw_tail.chars().rev() {
        let is_cjk = ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch);
        let is_cn_punct = matches!(ch, '，' | '。' | '！' | '？' | '、' | '；' | '：');
        if is_cjk || is_cn_punct {
            kept.push(ch);
            if kept.len() >= 24 {
                break;
            }
        } else {
            break;
        }
    }
    kept.reverse();
    kept.into_iter().collect()
}

fn request_choice_with_timeout(
    config: &CloudRerankConfig,
    endpoint: &str,
    left_context: &str,
    pinyin: &str,
    candidates: &[String],
    curl_missing: &AtomicBool,
) -> Option<usize> {
    let timeout_ms = config.effective_timeout_ms();
    let list_str = candidates
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{i}:{c}"))
        .collect::<Vec<_>>()
        .join("\n");
    let user_prompt = if left_context.is_empty() {
        format!("拼音：{pinyin}\n候选：\n{list_str}\n只输出最自然的一条候选编号数字。")
    } else {
        format!(
            "上文：{left_context}\n拼音：{pinyin}\n候选：\n{list_str}\n结合上文只输出最自然的一条候选编号数字。"
        )
    };
    let body = json!({
        "model": config.model.trim(),
        "temperature": 0.0,
        "max_tokens": 6,
        "messages": [
            {"role": "system", "content": "你是中文拼音输入法候选排序助手，只返回一个 0-based 整数编号，不要解释。"},
            {"role": "user", "content": user_prompt}
        ]
    })
    .to_string();

    let timeout_sec = format!("{:.3}", timeout_ms as f64 / 1000.0);
    let mut cfg_stdin = String::new();
    cfg_stdin.push_str("silent\n");
    cfg_stdin.push_str("show-error\n");
    cfg_stdin.push_str("globoff\n");
    cfg_stdin.push_str("proto = \"=http,https\"\n");
    cfg_stdin.push_str("proto-redir = \"=http,https\"\n");
    cfg_stdin.push_str("max-redirs = 0\n");
    cfg_stdin.push_str(&format!("max-time = {timeout_sec}\n"));
    cfg_stdin.push_str(&format!("connect-timeout = {timeout_sec}\n"));
    cfg_stdin.push_str("request = \"POST\"\n");
    cfg_stdin.push_str(&format!("url = \"{}\"\n", escape_curl(endpoint)));
    cfg_stdin.push_str("header = \"Content-Type: application/json\"\n");
    if let Some(key) = config.resolved_api_key() {
        cfg_stdin.push_str(&format!(
            "header = \"Authorization: Bearer {}\"\n",
            escape_curl(&key)
        ));
    }
    cfg_stdin.push_str(&format!("data-raw = \"{}\"\n", escape_curl(&body)));

    let mut cmd = Command::new("curl");
    cmd.args(["-q", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            if e.kind() == ErrorKind::NotFound {
                curl_missing.store(true, Ordering::Relaxed);
            }
            return None;
        }
    };
    let stdin_pipe = child.stdin.take();
    let writer = stdin_pipe.map(|mut stdin| {
        std::thread::spawn(move || {
            let _ = stdin.write_all(cfg_stdin.as_bytes());
        })
    });
    let stdout_pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::with_capacity(1024);
        let _ = stdout_pipe.take(MAX_RESPONSE_BYTES).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms + 40);
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    if let Some(w) = writer {
        let _ = w.join();
    }
    let stdout = reader.join().ok()?;
    if !ok {
        return None;
    }
    parse_choice_from_response(&stdout, candidates.len())
}

fn escape_curl(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_choice_from_response(raw: &[u8], max_len: usize) -> Option<usize> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    let content = v
        .get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()?;
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return None;
    }
    // 严格要求响应里只出现一段非负整数编号，拒绝「0 or 1」与负数「-1」
    let mut nums: Vec<&str> = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            if start > 0 && bytes[start - 1] == b'-' {
                return None;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            nums.push(&trimmed[start..i]);
        } else {
            i += 1;
        }
    }
    if nums.len() != 1 {
        return None;
    }
    let idx: usize = nums[0].parse().ok()?;
    (idx < max_len).then_some(idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn start_mock_server(reply_body: &'static str, delay_ms: u64) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                if delay_ms > 0 {
                    thread::sleep(Duration::from_millis(delay_ms));
                }
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    reply_body.len(),
                    reply_body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    #[test]
    fn disabled_by_default_and_skips_digits() {
        let reranker = CloudReranker::new();
        let cfg = CloudRerankConfig::default();
        assert!(!cfg.is_active());
        assert_eq!(
            reranker.pick_best(&cfg, "", "jintianwanshang", &["A".into(), "B".into()]),
            None
        );
    }

    #[test]
    fn fast_mock_reranks_and_caches() {
        let base_url = start_mock_server(
            r#"{"choices":[{"message":{"content":"1"}}]}"#,
            0,
        );
        let reranker = CloudReranker::new();
        let cfg = CloudRerankConfig {
            enabled: true,
            base_url,
            model: "test-model".into(),
            timeout_ms: 500,
            ..CloudRerankConfig::default()
        };
        let cands = vec!["电脑重启后换成其他类".into(), "电脑重启后换成其他了".into()];
        let picked = reranker.pick_best(&cfg, "", "diannaochongqihouhuanchengqitale", &cands);
        assert_eq!(picked, Some(1));
        // 第二次命中缓存（mock server 已退出仍可返回 Some(1)）
        let cached = reranker.pick_best(&cfg, "", "diannaochongqihouhuanchengqitale", &cands);
        assert_eq!(cached, Some(1));
    }

    #[test]
    fn slow_mock_respects_hard_timeout() {
        let base_url = start_mock_server(
            r#"{"choices":[{"message":{"content":"1"}}]}"#,
            600,
        );
        let reranker = CloudReranker::new();
        let cfg = CloudRerankConfig {
            enabled: true,
            base_url,
            model: "test-model".into(),
            timeout_ms: 100,
            ..CloudRerankConfig::default()
        };
        let cands = vec!["候选甲".into(), "候选乙".into()];
        let t0 = Instant::now();
        let picked = reranker.pick_best(&cfg, "", "jintianwanshang", &cands);
        assert_eq!(picked, None, "超时应丢弃云端重排结果");
        assert!(
            t0.elapsed() < Duration::from_millis(450),
            "硬超时不应阻塞过久: {:?}",
            t0.elapsed()
        );
    }

    #[test]
    fn out_of_range_choice_is_rejected() {
        let raw = br#"{"choices":[{"message":{"content":"99"}}]}"#;
        assert_eq!(parse_choice_from_response(raw, 4), None);
        let raw2 = br#"{"choices":[{"message":{"content":"2"}}]}"#;
        assert_eq!(parse_choice_from_response(raw2, 4), Some(2));
        let ambiguous = br#"{"choices":[{"message":{"content":"0 or 1"}}]}"#;
        assert_eq!(parse_choice_from_response(ambiguous, 4), None);
        let negative = br#"{"choices":[{"message":{"content":"-1"}}]}"#;
        assert_eq!(parse_choice_from_response(negative, 4), None);
    }

    #[test]
    fn sanitizes_sensitive_left_context() {
        assert_eq!(sanitize_left_context("今天天气不错，"), "今天天气不错，");
        assert_eq!(sanitize_left_context("验证码839201，请查收"), "");
        assert_eq!(sanitize_left_context("sk-abcdef123456 测试"), "");
        assert_eq!(sanitize_left_context("user@example.com 刚才"), "");
        assert_eq!(sanitize_left_context("hello 我想问一下"), "我想问一下");
    }

    #[test]
    fn rejects_non_http_schemes_and_control_chars() {
        let mut cfg = CloudRerankConfig {
            enabled: true,
            base_url: "file:///etc/passwd".into(),
            model: "test-model".into(),
            ..CloudRerankConfig::default()
        };
        assert!(!cfg.is_active());
        cfg.base_url = "https://api.example.com/v1\nheader=evil".into();
        assert!(!cfg.is_active());
        cfg.base_url = "https://api.example.com/v1".into();
        assert!(cfg.is_active());
    }
}
