/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::{data_dir, models_dir, AppConfig};
use crate::failover::{EndpointConfig, EndpointFailover, SyncError};
use crate::models::{find_model_by_id, locate_offline_asr_model_files, AsrModelArch};
use crate::sync_clipboard::now_ms;
use crate::webdav::WebDavClient;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use url::Url;

pub const CLOUD_AI_PROFILE_PATH: &str = "echoime-transfer/_config/ai_profile.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum EndpointKind {
    Asr,
    Llm,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineEndpointPreset {
    pub id: String,
    pub kind: EndpointKind,
    pub name: String,
    pub primary_url: String,
    #[serde(default)]
    pub backup_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default = "default_preset_timeout")]
    pub timeout_sec: u64,
    #[serde(default)]
    pub built_in: bool,
    #[serde(default)]
    pub note: String,
}

fn default_preset_timeout() -> u64 {
    25
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelKind {
    Llm,
    Asr,
}

/// 单条已配置模型（每一条对应一个供应商的一个模型；同一供应商的多个模型算多条配置）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfiguredModel {
    pub id: String,
    pub name: String,
    pub kind: ModelKind,
    #[serde(default)]
    pub provider_id: String,
    #[serde(default)]
    pub provider_name: String,
    pub base_url: String,
    #[serde(default)]
    pub backup_url: String,
    #[serde(default)]
    pub api_key: String,
    pub model: String,
    #[serde(default = "default_provider_lang")]
    pub language: String,
    #[serde(default = "default_preset_timeout")]
    pub timeout_sec: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub backup_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub llm_models: Vec<String>,
    #[serde(default)]
    pub asr_models: Vec<String>,
    #[serde(default = "default_provider_true")]
    pub supports_llm: bool,
    #[serde(default)]
    pub supports_asr: bool,
    #[serde(default = "default_provider_lang")]
    pub language: String,
    #[serde(default = "default_preset_timeout")]
    pub timeout_sec: u64,
    #[serde(default)]
    pub built_in: bool,
    #[serde(default)]
    pub note: String,
}

fn default_provider_true() -> bool {
    true
}

fn default_provider_lang() -> String {
    String::new()
}

pub fn mask_api_key(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••".to_string();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••{tail}")
}

pub fn builtin_model_providers() -> Vec<ModelProviderConfig> {
    let mk = |id: &str,
              name: &str,
              base_url: &str,
              supports_asr: bool,
              llm_models: &[&str],
              asr_models: &[&str],
              note: &str| {
        ModelProviderConfig {
            id: id.into(),
            name: name.into(),
            base_url: base_url.into(),
            backup_url: String::new(),
            api_key: String::new(),
            llm_models: llm_models.iter().map(|s| (*s).into()).collect(),
            asr_models: asr_models.iter().map(|s| (*s).into()).collect(),
            supports_llm: true,
            supports_asr,
            language: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: note.into(),
        }
    };
    vec![
        mk(
            "siliconflow",
            "硅基流动 SiliconFlow",
            "https://api.siliconflow.cn/v1",
            true,
            &[
                "Qwen/Qwen2.5-7B-Instruct",
                "deepseek-ai/DeepSeek-V3",
                "Qwen/Qwen3-8B",
            ],
            &["FunAudioLLM/SenseVoiceSmall", "TeleAI/TeleSpeechASR"],
            "国内直连，同时支持语音识别与大模型",
        ),
        mk(
            "deepseek",
            "DeepSeek",
            "https://api.deepseek.com/v1",
            false,
            &["deepseek-chat", "deepseek-reasoner"],
            &[],
            "国内直连，中文润色自然",
        ),
        mk(
            "openai",
            "OpenAI",
            "https://api.openai.com/v1",
            true,
            &["gpt-4o-mini", "gpt-4.1-mini", "gpt-4.1-nano"],
            &["gpt-4o-mini-transcribe", "whisper-1"],
            "OpenAI 官方兼容接口",
        ),
        mk(
            "groq",
            "Groq",
            "https://api.groq.com/openai/v1",
            true,
            &["llama-3.3-70b-versatile", "qwen-qwq-32b"],
            &["whisper-large-v3-turbo", "whisper-large-v3"],
            "超低延迟推理与语音识别",
        ),
        mk(
            "dashscope",
            "阿里百炼 DashScope",
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            false,
            &["qwen-turbo", "qwen-plus", "qwen-max"],
            &[],
            "阿里云通义千问 OpenAI 兼容模式",
        ),
        mk(
            "bigmodel",
            "智谱 BigModel",
            "https://open.bigmodel.cn/api/paas/v4",
            false,
            &["glm-4-flash", "glm-4-air", "glm-4-plus"],
            &[],
            "国内直连，轻量快模型",
        ),
        mk(
            "volcengine",
            "火山方舟 Ark",
            "https://ark.cn-beijing.volces.com/api/v3",
            false,
            &["doubao-1-5-lite-32k-250115", "doubao-1-5-pro-32k-250115"],
            &[],
            "字节豆包（可填推理接入点 ep-...）",
        ),
        mk(
            "moonshot",
            "Moonshot Kimi",
            "https://api.moonshot.cn/v1",
            false,
            &["moonshot-v1-8k", "kimi-k2-0711-preview"],
            &[],
            "国内直连，长文润色友好",
        ),
        mk(
            "gemini",
            "Google Gemini",
            "https://generativelanguage.googleapis.com/v1beta/openai",
            false,
            &["gemini-2.5-flash", "gemini-2.0-flash"],
            &[],
            "Google OpenAI 兼容端点",
        ),
        mk(
            "openrouter",
            "OpenRouter",
            "https://openrouter.ai/api/v1",
            false,
            &[
                "openai/gpt-4o-mini",
                "google/gemini-2.5-flash",
                "anthropic/claude-3.5-haiku",
            ],
            &[],
            "多厂商模型聚合网关",
        ),
        mk(
            "ollama",
            "Ollama / 本地服务",
            "http://127.0.0.1:11434/v1",
            true,
            &["qwen2.5:7b", "llama3.2:latest", "gemma3:4b"],
            &["whisper-1"],
            "本地或局域网自建 OpenAI 兼容服务",
        ),
    ]
}

pub fn merged_model_providers(cfg: &AppConfig) -> Vec<ModelProviderConfig> {
    let mut result = builtin_model_providers();
    for saved in &cfg.model_providers {
        if let Some(existing) = result.iter_mut().find(|p| p.id == saved.id) {
            if !saved.base_url.trim().is_empty() {
                existing.base_url = saved.base_url.trim().to_string();
            }
            existing.backup_url = saved.backup_url.trim().to_string();
            existing.api_key = saved.api_key.trim().to_string();
            if !saved.llm_models.is_empty() {
                existing.llm_models = saved.llm_models.clone();
            }
            if !saved.asr_models.is_empty() {
                existing.asr_models = saved.asr_models.clone();
            }
            existing.supports_asr = saved.supports_asr;
            if !saved.language.trim().is_empty() {
                existing.language = saved.language.trim().to_string();
            }
            if saved.timeout_sec >= 5 {
                existing.timeout_sec = saved.timeout_sec.clamp(5, 120);
            }
        } else {
            let mut custom = saved.clone();
            custom.built_in = false;
            result.push(custom);
        }
    }

    // 兼容老配置：若用户此前直接填过 llm_primary_url / asr_primary_url，按 host 回填或生成 legacy_custom
    let any_configured = result.iter().any(|p| !p.api_key.is_empty() || !p.built_in);
    if !any_configured {
        let mut attach_legacy = |url: &str, key: &str, model: &str, is_asr: bool| {
            let host = extract_host(url);
            if host.is_empty() {
                return;
            }
            if let Some(p) = result.iter_mut().find(|p| extract_host(&p.base_url) == host) {
                if p.api_key.is_empty() && !key.trim().is_empty() {
                    p.api_key = key.trim().to_string();
                }
                if !model.trim().is_empty() {
                    let list = if is_asr {
                        p.supports_asr = true;
                        &mut p.asr_models
                    } else {
                        &mut p.llm_models
                    };
                    if !list.iter().any(|m| m == model.trim()) {
                        list.insert(0, model.trim().to_string());
                    }
                }
            } else if !result.iter().any(|p| p.id == "legacy_custom") {
                result.push(ModelProviderConfig {
                    id: "legacy_custom".into(),
                    name: format!("已有自定义服务 ({host})"),
                    base_url: url.trim().to_string(),
                    backup_url: String::new(),
                    api_key: key.trim().to_string(),
                    llm_models: if !is_asr && !model.trim().is_empty() {
                        vec![model.trim().to_string()]
                    } else {
                        Vec::new()
                    },
                    asr_models: if is_asr && !model.trim().is_empty() {
                        vec![model.trim().to_string()]
                    } else {
                        Vec::new()
                    },
                    supports_llm: true,
                    supports_asr: is_asr,
                    language: String::new(),
                    timeout_sec: 20,
                    built_in: false,
                    note: "从已有端点配置自动迁移".into(),
                });
            }
        };
        attach_legacy(&cfg.llm_primary_url, &cfg.llm_api_key, &cfg.llm_model, false);
        attach_legacy(&cfg.asr_primary_url, &cfg.asr_api_key, &cfg.asr_model, true);
    }

    result
}

pub fn build_models_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("接口地址须以 http:// 或 https:// 开头".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let stripped = if lower.ends_with("/chat/completions") {
        &trimmed[..trimmed.len() - "/chat/completions".len()]
    } else if lower.ends_with("/audio/transcriptions") {
        &trimmed[..trimmed.len() - "/audio/transcriptions".len()]
    } else if lower.ends_with("/models") {
        &trimmed[..trimmed.len() - "/models".len()]
    } else {
        trimmed
    };
    Ok(format!("{}/models", stripped.trim_end_matches('/')))
}

pub fn parse_models_list_json(raw: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("模型列表 JSON 解析失败：{e}"))?;
    let arr = v
        .get("data")
        .and_then(|x| x.as_array())
        .or_else(|| v.get("models").and_then(|x| x.as_array()))
        .or_else(|| v.as_array())
        .ok_or_else(|| "响应中未找到模型列表字段（data / models）".to_string())?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in arr {
        let candidate = if let Some(s) = item.as_str() {
            Some(s.trim().to_string())
        } else if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
            Some(id.trim().to_string())
        } else if let Some(name) = item.get("name").and_then(|x| x.as_str()) {
            let t = name.trim();
            Some(t.strip_prefix("models/").unwrap_or(t).trim().to_string())
        } else {
            None
        };
        if let Some(id) = candidate {
            if !id.is_empty() && seen.insert(id.clone()) {
                out.push(id);
            }
        }
    }
    out.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()).then_with(|| a.cmp(b)));
    Ok(out)
}

pub fn fetch_provider_models(
    base_url: &str,
    backup_url: &str,
    api_key: &str,
    timeout_sec: u64,
) -> Result<(Vec<String>, String, u128), String> {
    let primary = base_url.trim();
    if primary.is_empty() {
        return Err("请先填写 API 接口地址".to_string());
    }
    let _ = build_models_url(primary)?;
    let ep = EndpointConfig::new(primary, backup_url.trim(), "", api_key.trim());
    let failover = EndpointFailover::new(ep.clone());
    let t = timeout_sec.clamp(5, 60);
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(t.min(10)))
        .timeout(Duration::from_secs(t))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
    let started = Instant::now();
    let attempt = failover
        .execute(
            |base| {
                let url = build_models_url(base).map_err(SyncError::NonRetryable)?;
                let mut rb = client.get(&url);
                if !ep.password.trim().is_empty() {
                    rb = rb.header("Authorization", format!("Bearer {}", ep.password.trim()));
                }
                rb.send()
                    .map_err(|e| SyncError::Retryable(format!("连接失败：{e}")))
            },
            |resp, _endpoint, used_backup| {
                let code = resp.status().as_u16();
                let route = if used_backup { "备用地址" } else { "主地址" }.to_string();
                let ms = started.elapsed().as_millis();
                match code {
                    200..=299 => {
                        use std::io::Read;
                        let mut buf = Vec::new();
                        resp.take(8 * 1024 * 1024)
                            .read_to_end(&mut buf)
                            .map_err(|e| SyncError::Retryable(format!("读取模型列表失败：{e}")))?;
                        let raw = String::from_utf8_lossy(&buf);
                        let models =
                            parse_models_list_json(&raw).map_err(SyncError::NonRetryable)?;
                        if models.is_empty() {
                            return Err(SyncError::NonRetryable(
                                "接口已连通，但未返回任何模型".to_string(),
                            ));
                        }
                        Ok((models, route, ms))
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "认证失败（HTTP {code}），请检查 API Key"
                    ))),
                    404 | 405 => Err(SyncError::NonRetryable(format!(
                        "该服务商未开放 /models 列表接口（HTTP {code}），可手动输入模型名"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "获取模型列表失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!("服务端错误（HTTP {code}）"))),
                }
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(attempt.value)
}

/// 一次性无损迁移：将旧版 `model_providers` 或扁平 `llm_*` / `asr_*` 迁移为单模型条目列表。
pub fn migrate_configured_models(cfg: &mut AppConfig) -> bool {
    if !cfg.configured_models.is_empty() {
        sync_flat_fields_from_selection(cfg);
        return false;
    }
    let mut list: Vec<ConfiguredModel> = Vec::new();
    let mut seq: u64 = 1;
    let mut push_unique = |kind: ModelKind,
                           provider_id: &str,
                           provider_name: &str,
                           base_url: &str,
                           backup_url: &str,
                           api_key: &str,
                           model: &str,
                           language: &str,
                           timeout_sec: u64|
     -> Option<String> {
        let url = base_url.trim();
        let mdl = model.trim();
        if url.is_empty() || mdl.is_empty() {
            return None;
        }
        if let Some(existing) = list.iter().find(|m| {
            m.kind == kind
                && m.base_url.trim().eq_ignore_ascii_case(url)
                && m.model.trim() == mdl
        }) {
            return Some(existing.id.clone());
        }
        let pname = if provider_name.trim().is_empty() {
            extract_host(url)
        } else {
            provider_name.trim().to_string()
        };
        let id = format!("mdl_mig_{seq}");
        seq += 1;
        let display_name = if pname.is_empty() {
            mdl.to_string()
        } else {
            format!("{pname} · {mdl}")
        };
        list.push(ConfiguredModel {
            id: id.clone(),
            name: display_name,
            kind,
            provider_id: provider_id.trim().to_string(),
            provider_name: pname,
            base_url: url.to_string(),
            backup_url: backup_url.trim().to_string(),
            api_key: api_key.trim().to_string(),
            model: mdl.to_string(),
            language: language.trim().to_string(),
            timeout_sec: timeout_sec.clamp(5, 120),
        });
        Some(id)
    };

    let builtins = builtin_model_providers();
    for p in &cfg.model_providers {
        let base_tpl = builtins.iter().find(|b| b.id == p.id);
        let pname = if p.name.trim().is_empty() {
            base_tpl.map(|b| b.name.as_str()).unwrap_or(&p.id)
        } else {
            p.name.as_str()
        };
        let is_active_llm = !cfg.active_llm_provider_id.is_empty() && cfg.active_llm_provider_id == p.id;
        let is_active_asr = !cfg.active_asr_provider_id.is_empty() && cfg.active_asr_provider_id == p.id;
        let has_user_data = !p.api_key.trim().is_empty() || !p.built_in || is_active_llm || is_active_asr;
        if !has_user_data {
            continue;
        }
        if is_active_llm {
            let mdl = if !cfg.llm_model.trim().is_empty() {
                cfg.llm_model.as_str()
            } else {
                p.llm_models.first().map(|s| s.as_str()).unwrap_or("")
            };
            if let Some(id) = push_unique(
                ModelKind::Llm,
                &p.id,
                pname,
                &p.base_url,
                &p.backup_url,
                &p.api_key,
                mdl,
                &p.language,
                p.timeout_sec,
            ) {
                cfg.selected_llm_model_id = id;
            }
        } else if let Some(first_llm) = p.llm_models.first() {
            push_unique(
                ModelKind::Llm,
                &p.id,
                pname,
                &p.base_url,
                &p.backup_url,
                &p.api_key,
                first_llm,
                &p.language,
                p.timeout_sec,
            );
        }
        if is_active_asr {
            let mdl = if !cfg.asr_model.trim().is_empty() {
                cfg.asr_model.as_str()
            } else {
                p.asr_models.first().map(|s| s.as_str()).unwrap_or("")
            };
            if let Some(id) = push_unique(
                ModelKind::Asr,
                &p.id,
                pname,
                &p.base_url,
                &p.backup_url,
                &p.api_key,
                mdl,
                &p.language,
                p.timeout_sec,
            ) {
                cfg.selected_asr_model_id = id;
            }
        } else if p.supports_asr {
            if let Some(first_asr) = p.asr_models.first() {
                push_unique(
                    ModelKind::Asr,
                    &p.id,
                    pname,
                    &p.base_url,
                    &p.backup_url,
                    &p.api_key,
                    first_asr,
                    &p.language,
                    p.timeout_sec,
                );
            }
        }
    }

    if !cfg.llm_primary_url.trim().is_empty() && !cfg.llm_model.trim().is_empty() {
        let host = extract_host(&cfg.llm_primary_url);
        let tpl = builtins.iter().find(|b| extract_host(&b.base_url) == host);
        if let Some(id) = push_unique(
            ModelKind::Llm,
            tpl.map(|b| b.id.as_str()).unwrap_or("custom"),
            tpl.map(|b| b.name.as_str()).unwrap_or(&host),
            &cfg.llm_primary_url,
            &cfg.llm_backup_url,
            &cfg.llm_api_key,
            &cfg.llm_model,
            "",
            cfg.llm_timeout_sec,
        ) {
            if cfg.selected_llm_model_id.is_empty() {
                cfg.selected_llm_model_id = id;
            }
        }
    }
    if !cfg.asr_primary_url.trim().is_empty() && !cfg.asr_model.trim().is_empty() {
        let host = extract_host(&cfg.asr_primary_url);
        let tpl = builtins.iter().find(|b| extract_host(&b.base_url) == host);
        if let Some(id) = push_unique(
            ModelKind::Asr,
            tpl.map(|b| b.id.as_str()).unwrap_or("custom"),
            tpl.map(|b| b.name.as_str()).unwrap_or(&host),
            &cfg.asr_primary_url,
            &cfg.asr_backup_url,
            &cfg.asr_api_key,
            &cfg.asr_model,
            &cfg.asr_language,
            cfg.asr_timeout_sec,
        ) {
            if cfg.selected_asr_model_id.is_empty() {
                cfg.selected_asr_model_id = id;
            }
        }
    }

    if list.is_empty() {
        return false;
    }
    cfg.configured_models = list;
    sync_flat_fields_from_selection(cfg);
    true
}

/// 将 `selected_llm_model_id` / `selected_asr_model_id` 同步回扁平 `llm_*` / `asr_*` 字段。
pub fn sync_flat_fields_from_selection(cfg: &mut AppConfig) {
    if !cfg.selected_llm_model_id.trim().is_empty() {
        if let Some(m) = cfg
            .configured_models
            .iter()
            .find(|m| m.id == cfg.selected_llm_model_id && m.kind == ModelKind::Llm)
            .cloned()
        {
            cfg.llm_primary_url = m.base_url;
            cfg.llm_backup_url = m.backup_url;
            cfg.llm_api_key = m.api_key;
            cfg.llm_model = m.model;
            cfg.llm_timeout_sec = m.timeout_sec.clamp(5, 120);
        }
    }
    if !cfg.selected_asr_model_id.trim().is_empty() {
        if let Some(m) = cfg
            .configured_models
            .iter()
            .find(|m| m.id == cfg.selected_asr_model_id && m.kind == ModelKind::Asr)
            .cloned()
        {
            cfg.asr_primary_url = m.base_url;
            cfg.asr_backup_url = m.backup_url;
            cfg.asr_api_key = m.api_key;
            cfg.asr_model = m.model;
            cfg.asr_language = m.language.trim().to_string();
            cfg.asr_timeout_sec = m.timeout_sec.clamp(5, 120);
        }
    }
}

/// 解析语音后处理润色实际使用的模型配置（优先 `selected_voice_polish_model_id`，否则跟随默认 LLM）。
pub fn resolve_voice_polish_config(cfg: &AppConfig) -> AppConfig {
    let mut eff = cfg.clone();
    if !cfg.selected_voice_polish_model_id.trim().is_empty() {
        if let Some(m) = cfg
            .configured_models
            .iter()
            .find(|m| m.id == cfg.selected_voice_polish_model_id && m.kind == ModelKind::Llm)
        {
            eff.llm_primary_url = m.base_url.clone();
            eff.llm_backup_url = m.backup_url.clone();
            eff.llm_api_key = m.api_key.clone();
            eff.llm_model = m.model.clone();
            eff.llm_timeout_sec = m.timeout_sec.clamp(5, 120);
        }
    }
    eff
}

pub fn test_configured_model_endpoint(
    kind: ModelKind,
    base_url: &str,
    backup_url: &str,
    api_key: &str,
    model: &str,
    timeout_sec: u64,
) -> Result<String, String> {
    let mut tmp = AppConfig::default();
    match kind {
        ModelKind::Asr => {
            tmp.asr_primary_url = base_url.trim().to_string();
            tmp.asr_backup_url = backup_url.trim().to_string();
            tmp.asr_api_key = api_key.trim().to_string();
            tmp.asr_model = model.trim().to_string();
            tmp.asr_timeout_sec = timeout_sec.clamp(5, 120);
            test_asr_endpoint(&tmp)
        }
        ModelKind::Llm => {
            tmp.llm_primary_url = base_url.trim().to_string();
            tmp.llm_backup_url = backup_url.trim().to_string();
            tmp.llm_api_key = api_key.trim().to_string();
            tmp.llm_model = model.trim().to_string();
            tmp.llm_timeout_sec = timeout_sec.clamp(5, 120);
            test_llm_endpoint(&tmp)
        }
    }
}

pub fn test_provider_endpoint(
    base_url: &str,
    backup_url: &str,
    api_key: &str,
    timeout_sec: u64,
    is_asr: bool,
) -> Result<String, String> {
    let mut tmp = AppConfig::default();
    let t = timeout_sec.clamp(5, 120);
    if is_asr {
        tmp.asr_primary_url = base_url.trim().to_string();
        tmp.asr_backup_url = backup_url.trim().to_string();
        tmp.asr_api_key = api_key.trim().to_string();
        tmp.asr_timeout_sec = t;
        test_asr_endpoint(&tmp)
    } else {
        tmp.llm_primary_url = base_url.trim().to_string();
        tmp.llm_backup_url = backup_url.trim().to_string();
        tmp.llm_api_key = api_key.trim().to_string();
        tmp.llm_timeout_sec = t;
        test_llm_endpoint(&tmp)
    }
}

pub fn builtin_asr_presets() -> Vec<OnlineEndpointPreset> {
    vec![
        OnlineEndpointPreset {
            id: "builtin_asr_groq".into(),
            kind: EndpointKind::Asr,
            name: "Groq Whisper（极速）".into(),
            primary_url: "https://api.groq.com/openai/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "whisper-large-v3-turbo".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "OpenAI 兼容，延迟低".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_asr_siliconflow".into(),
            kind: EndpointKind::Asr,
            name: "硅基流动 SenseVoice".into(),
            primary_url: "https://api.siliconflow.cn/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "FunAudioLLM/SenseVoiceSmall".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 25,
            built_in: true,
            note: "国内直连，中文准确度高".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_asr_openai".into(),
            kind: EndpointKind::Asr,
            name: "OpenAI Transcribe".into(),
            primary_url: "https://api.openai.com/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "gpt-4o-mini-transcribe".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 25,
            built_in: true,
            note: "OpenAI 官方语音接口".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_asr_selfhosted".into(),
            kind: EndpointKind::Asr,
            name: "自建 Whisper 网关示例".into(),
            primary_url: "http://192.168.1.10:8000/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "whisper-1".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "请改为你的局域网或自建服务地址".into(),
        },
    ]
}

pub fn builtin_llm_presets() -> Vec<OnlineEndpointPreset> {
    vec![
        OnlineEndpointPreset {
            id: "builtin_llm_deepseek".into(),
            kind: EndpointKind::Llm,
            name: "DeepSeek Chat".into(),
            primary_url: "https://api.deepseek.com/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "deepseek-chat".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "国内直连，中文润色自然".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_llm_siliconflow".into(),
            kind: EndpointKind::Llm,
            name: "硅基流动 Qwen2.5-7B".into(),
            primary_url: "https://api.siliconflow.cn/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "Qwen/Qwen2.5-7B-Instruct".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "轻量快响应，适合短句续写与润色".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_llm_bigmodel".into(),
            kind: EndpointKind::Llm,
            name: "智谱 GLM-4-Flash".into(),
            primary_url: "https://open.bigmodel.cn/api/paas/v4".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "glm-4-flash".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "快模型，国内直连".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_llm_groq".into(),
            kind: EndpointKind::Llm,
            name: "Groq Llama-3.3-70B".into(),
            primary_url: "https://api.groq.com/openai/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "llama-3.3-70b-versatile".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 15,
            built_in: true,
            note: "极速推理".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_llm_openai".into(),
            kind: EndpointKind::Llm,
            name: "OpenAI GPT-4o-mini".into(),
            primary_url: "https://api.openai.com/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "OpenAI 官方轻量模型".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_llm_openrouter".into(),
            kind: EndpointKind::Llm,
            name: "OpenRouter".into(),
            primary_url: "https://openrouter.ai/api/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "openai/gpt-4o-mini".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "多模型聚合路由".into(),
        },
        OnlineEndpointPreset {
            id: "builtin_llm_selfhosted".into(),
            kind: EndpointKind::Llm,
            name: "自建 Ollama / vLLM 示例".into(),
            primary_url: "http://192.168.1.10:11434/v1".into(),
            backup_url: String::new(),
            api_key: String::new(),
            model: "qwen2.5:7b".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: true,
            note: "请改为你的自建 OpenAI 兼容网关地址".into(),
        },
    ]
}

pub fn extract_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(u) = Url::parse(trimmed) else {
        return String::new();
    };
    let Some(host) = u.host_str() else {
        return String::new();
    };
    let lower = host.to_ascii_lowercase();
    match u.port() {
        Some(p) => format!("{lower}:{p}"),
        None => lower,
    }
}

/// 套用预设时决定 API Key：自定义预设用自身 Key；内置模板仅在同主机时保留现 Key，跨主机清空。
pub fn resolve_api_key_for_apply(
    preset: &OnlineEndpointPreset,
    current_primary_url: &str,
    current_api_key: &str,
) -> String {
    if !preset.built_in {
        return preset.api_key.trim().to_string();
    }
    let old_host = extract_host(current_primary_url);
    let new_host = extract_host(&preset.primary_url);
    if !old_host.is_empty() && old_host == new_host {
        current_api_key.trim().to_string()
    } else {
        String::new()
    }
}

pub fn parse_custom_presets(raw_json: &str) -> Vec<OnlineEndpointPreset> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<OnlineEndpointPreset>>(trimmed)
        .map(|mut v| {
            for p in &mut v {
                p.built_in = false;
            }
            v
        })
        .unwrap_or_default()
}

pub fn encode_custom_presets(list: &[OnlineEndpointPreset]) -> String {
    let clean: Vec<OnlineEndpointPreset> = list
        .iter()
        .cloned()
        .map(|mut p| {
            p.built_in = false;
            p
        })
        .collect();
    serde_json::to_string(&clean).unwrap_or_else(|_| "[]".to_string())
}

/// 编码标准 44 字节 RIFF/WAVE 头 + 16-bit PCM 单声道音频数据。
pub fn encode_wav_pcm16_mono(sample_rate: u32, pcm: &[u8]) -> Vec<u8> {
    let data_len = pcm.len() as u32;
    let riff_size = 36u32.saturating_add(data_len);
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // Mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // BlockAlign
    out.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

pub fn build_asr_multipart_body(
    boundary: &str,
    wav_bytes: &[u8],
    model: &str,
    language: &str,
    prompt: &str,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav_bytes.len() + 512);
    let push_field = |buf: &mut Vec<u8>, name: &str, val: &str| {
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        buf.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        buf.extend_from_slice(val.as_bytes());
        buf.extend_from_slice(b"\r\n");
    };

    if !model.trim().is_empty() {
        push_field(&mut body, "model", model.trim());
    }
    let lang = language.trim();
    if !lang.is_empty() && !lang.eq_ignore_ascii_case("auto") {
        push_field(&mut body, "language", lang);
    }
    if !prompt.trim().is_empty() {
        push_field(&mut body, "prompt", prompt.trim());
    }
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
    body.extend_from_slice(wav_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

pub fn transcribe_wav_online(cfg: &AppConfig, wav_bytes: &[u8]) -> Result<String, String> {
    let primary = cfg.asr_primary_url.trim();
    if primary.is_empty() {
        return Err("未配置在线语音识别（ASR）主地址".to_string());
    }
    let ep = EndpointConfig::new(primary, &cfg.asr_backup_url, "", &cfg.asr_api_key);
    let failover = EndpointFailover::new(ep.clone());
    let timeout = Duration::from_secs(cfg.asr_timeout_sec.clamp(5, 120));
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(timeout)
        .build()
        .map_err(|e| format!("初始化 ASR 客户端失败：{e}"))?;

    let user_english = crate::voice_bilingual::load_default_user_english_words(35);
    let effective_prompt =
        crate::voice_bilingual::build_online_asr_prompt(&cfg.asr_prompt, &user_english);
    let boundary = format!("----EchoIMEBoundary{}", now_ms());
    let body = build_asr_multipart_body(
        &boundary,
        wav_bytes,
        &cfg.asr_model,
        &cfg.asr_language,
        &effective_prompt,
    );
    let content_type = format!("multipart/form-data; boundary={boundary}");

    let attempt = failover
        .execute(
            |base| {
                let url = format!("{}/audio/transcriptions", base.trim_end_matches('/'));
                let mut rb = client
                    .post(&url)
                    .header("Content-Type", &content_type)
                    .body(body.clone());
                if !ep.password.trim().is_empty() {
                    rb = rb.header("Authorization", format!("Bearer {}", ep.password.trim()));
                }
                rb.send()
                    .map_err(|e| SyncError::Retryable(format!("连接 ASR 端点失败：{e}")))
            },
            |resp, _, _| {
                let code = resp.status().as_u16();
                let text = resp
                    .text()
                    .map_err(|e| SyncError::Retryable(format!("读取 ASR 响应失败：{e}")))?;
                match code {
                    200..=299 => {
                        let parsed = serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .and_then(|v| {
                                v.get("text")
                                    .and_then(|t| t.as_str())
                                    .map(|s| s.trim().to_string())
                            })
                            .unwrap_or_else(|| text.trim().to_string());
                        if parsed.is_empty() {
                            Err(SyncError::NonRetryable("未识别到有效语音内容".to_string()))
                        } else {
                            Ok(parsed)
                        }
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "ASR 认证失败（HTTP {code}），请检查 API Key"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "ASR 请求失败（HTTP {code}）：{}",
                        text.chars().take(160).collect::<String>()
                    ))),
                    _ => Err(SyncError::Retryable(format!("ASR 服务端错误（HTTP {code}）"))),
                }
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(attempt.value)
}

pub fn test_asr_endpoint(cfg: &AppConfig) -> Result<String, String> {
    let primary = cfg.asr_primary_url.trim();
    if primary.is_empty() {
        return Err("请先填写 ASR 主地址".to_string());
    }
    let ep = EndpointConfig::new(primary, &cfg.asr_backup_url, "", &cfg.asr_api_key);
    let failover = EndpointFailover::new(ep.clone());
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
    let started = Instant::now();
    let attempt = failover
        .execute(
            |base| {
                let url = format!("{}/models", base.trim_end_matches('/'));
                let mut rb = client.get(&url);
                if !ep.password.trim().is_empty() {
                    rb = rb.header("Authorization", format!("Bearer {}", ep.password.trim()));
                }
                rb.send()
                    .map_err(|e| SyncError::Retryable(format!("连接失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                let route = if used_backup { "备用" } else { "主地址" };
                let ms = started.elapsed().as_millis();
                match code {
                    200..=299 => Ok(format!("ASR 端点连通（{route} {endpoint}，{ms} ms）")),
                    404 | 405 => Ok(format!(
                        "ASR 端点可达（{route} {endpoint}，HTTP {code}，未暴露 /models）"
                    )),
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "ASR 认证失败（HTTP {code}），请检查 API Key"
                    ))),
                    _ => Err(SyncError::Retryable(format!("HTTP {code}"))),
                }
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(attempt.value)
}

fn resolve_sherpa_cli_path(configured: &str, arch: AsrModelArch) -> Option<PathBuf> {
    let exe_name = match arch {
        AsrModelArch::OnlineTransducer => {
            if cfg!(windows) {
                "sherpa-onnx.exe"
            } else {
                "sherpa-onnx"
            }
        }
        AsrModelArch::OfflineSenseVoice | AsrModelArch::OfflineMoonshineV2 => {
            if cfg!(windows) {
                "sherpa-onnx-offline.exe"
            } else {
                "sherpa-onnx-offline"
            }
        }
    };

    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Some(p);
        }
        if p.is_dir() {
            let cand = p.join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    let local_bin = data_dir().join("bin").join(exe_name);
    if local_bin.is_file() {
        return Some(local_bin);
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join(exe_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

pub fn parse_sherpa_cli_output(stdout: &str, stderr: &str) -> Option<String> {
    let mut last_json_text: Option<String> = None;
    for stream in [stdout, stderr] {
        for line in stream.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('{') && trimmed.ends_with('}') {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                    if let Some(t) = v.get("text").and_then(|x| x.as_str()) {
                        let clean = t.trim();
                        if !clean.is_empty() {
                            last_json_text = Some(clean.to_string());
                        }
                    }
                }
            }
        }
    }
    if last_json_text.is_some() {
        return last_json_text;
    }

    for line in stdout.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("----")
            || trimmed.starts_with("Elapsed")
            || trimmed.starts_with("Wave duration")
            || trimmed.starts_with("RTF")
            || trimmed.ends_with(".wav")
        {
            continue;
        }
        return Some(trimmed.to_string());
    }
    None
}

pub fn transcribe_wav_offline(cfg: &AppConfig, wav_bytes: &[u8]) -> Result<String, String> {
    let model_id = cfg.offline_asr_model_id.trim();
    if model_id.is_empty() {
        return Err("未选择离线语音模型，请先在「模型与优化」中下载并设为当前模型".to_string());
    }
    let spec = find_model_by_id(model_id)
        .ok_or_else(|| format!("未知的离线语音模型：{model_id}"))?;
    let arch = spec
        .asr_arch
        .ok_or_else(|| "所选模型不是语音识别模型".to_string())?;
    let files = locate_offline_asr_model_files(&models_dir().join(spec.id), arch)
        .ok_or_else(|| format!("离线模型 {} 未安装或权重不完整", spec.display_name))?;

    let cli_path = resolve_sherpa_cli_path(&cfg.offline_asr_cli_path, arch).ok_or_else(|| {
        "未找到 sherpa-onnx CLI 可执行文件，请在「模型与优化」中填写 sherpa-onnx 路径，或将可执行文件放入数据目录 bin/ 下".to_string()
    })?;

    let cache_dir = data_dir().join("cache");
    fs::create_dir_all(&cache_dir).map_err(|e| format!("创建临时音频目录失败：{e}"))?;
    let tmp_wav = cache_dir.join(format!("voice_tmp_{}.wav", now_ms()));
    fs::write(&tmp_wav, wav_bytes).map_err(|e| format!("写入临时 WAV 失败：{e}"))?;

    let build_base_cmd = |use_hotwords: Option<&PathBuf>| -> Command {
        let mut cmd = Command::new(&cli_path);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.arg(format!("--tokens={}", files.tokens_path.display()));
        match arch {
            AsrModelArch::OnlineTransducer => {
                if let Some(ref enc) = files.encoder_path {
                    cmd.arg(format!("--encoder={}", enc.display()));
                }
                if let Some(ref dec) = files.decoder_path {
                    cmd.arg(format!("--decoder={}", dec.display()));
                }
                if let Some(ref join) = files.joiner_path {
                    cmd.arg(format!("--joiner={}", join.display()));
                }
                if let Some(hw_path) = use_hotwords {
                    cmd.arg("--decoding-method=modified_beam_search");
                    cmd.arg("--max-active-paths=4");
                    cmd.arg(format!("--hotwords-file={}", hw_path.display()));
                    cmd.arg("--hotwords-score=1.5");
                    if let Some(ref vocab) = files.bpe_vocab_path {
                        cmd.arg("--modeling-unit=cjkchar+bpe");
                        cmd.arg(format!("--bpe-vocab={}", vocab.display()));
                    }
                }
            }
            AsrModelArch::OfflineSenseVoice => {
                if let Some(ref m) = files.single_model_path {
                    cmd.arg(format!("--sense-voice-model={}", m.display()));
                    cmd.arg("--sense-voice-language=auto");
                    cmd.arg("--sense-voice-use-itn=1");
                }
            }
            AsrModelArch::OfflineMoonshineV2 => {
                if let Some(ref enc) = files.encoder_path {
                    cmd.arg(format!("--moonshine-encoder={}", enc.display()));
                }
                if let Some(ref dec) = files.merged_decoder_path {
                    cmd.arg(format!("--moonshine-merged-decoder={}", dec.display()));
                }
            }
        }
        cmd.arg(&tmp_wav);
        cmd
    };

    let hotwords_path = if matches!(arch, AsrModelArch::OnlineTransducer) {
        let user_english = crate::voice_bilingual::load_default_user_english_words(35);
        crate::voice_bilingual::prepare_transducer_hotwords_file(
            spec.id,
            &files.tokens_path,
            files.bpe_vocab_path.as_deref(),
            &user_english,
            &cache_dir,
        )
    } else {
        None
    };

    let mut output = build_base_cmd(hotwords_path.as_ref()).output();
    if hotwords_path.is_some()
        && output
            .as_ref()
            .map(|o| !o.status.success())
            .unwrap_or(false)
    {
        // 旧版或不支持热词参数的 sherpa-onnx CLI 自动回退贪心解码，保证识别不中断
        output = build_base_cmd(None).output();
    }
    let _ = fs::remove_file(&tmp_wav);

    let output = output.map_err(|e| format!("执行离线识别 CLI 失败：{e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "离线识别失败（退出码 {:?}）：{}",
            output.status.code(),
            stderr.chars().take(180).collect::<String>()
        ));
    }
    parse_sherpa_cli_output(&stdout, &stderr)
        .ok_or_else(|| "离线识别未返回有效文本".to_string())
}

pub fn parse_sse_delta_line(line: &str) -> Option<String> {
    let data = line.strip_prefix("data:")?.trim();
    if data.is_empty() || data == "[DONE]" {
        return None;
    }
    let v = serde_json::from_str::<serde_json::Value>(data).ok()?;
    let choices = v.get("choices")?.as_array()?;
    let first = choices.first()?;
    if let Some(content) = first
        .get("delta")
        .and_then(|d| d.get("content"))
        .and_then(|c| c.as_str())
    {
        if !content.is_empty() {
            return Some(content.to_string());
        }
    }
    if let Some(content) = first
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
    {
        if !content.is_empty() {
            return Some(content.to_string());
        }
    }
    None
}

pub fn extract_json_chat_content(raw: &str) -> Option<String> {
    let v = serde_json::from_str::<serde_json::Value>(raw).ok()?;
    v.get("choices")?
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()
        .map(|s| s.to_string())
}

pub fn stream_chat_completion<F>(
    cfg: &AppConfig,
    system_prompt: &str,
    user_text: &str,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<String, String>
where
    F: FnMut(&str),
{
    let primary = cfg.llm_primary_url.trim();
    if primary.is_empty() {
        return Err("未配置大模型（LLM）主地址".to_string());
    }
    let model = cfg.llm_model.trim();
    if model.is_empty() {
        return Err("未配置大模型名称（Model）".to_string());
    }
    let ep = EndpointConfig::new(primary, &cfg.llm_backup_url, "", &cfg.llm_api_key);
    let failover = EndpointFailover::new(ep.clone());
    let timeout = Duration::from_secs(cfg.llm_timeout_sec.clamp(5, 120));
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(timeout)
        .build()
        .map_err(|e| format!("初始化 LLM 客户端失败：{e}"))?;

    let payload = serde_json::json!({
        "model": model,
        "stream": true,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_text }
        ]
    });

    let attempt = failover
        .execute(
            |base| {
                let url = format!("{}/chat/completions", base.trim_end_matches('/'));
                let mut rb = client.post(&url).json(&payload);
                if !ep.password.trim().is_empty() {
                    rb = rb.header("Authorization", format!("Bearer {}", ep.password.trim()));
                }
                rb.send()
                    .map_err(|e| SyncError::Retryable(format!("连接 LLM 端点失败：{e}")))
            },
            |resp, _, _| {
                let code = resp.status().as_u16();
                let is_json = resp
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .map(|ct| ct.to_ascii_lowercase().contains("application/json"))
                    .unwrap_or(false);
                match code {
                    200..=299 => {
                        use std::io::Read as _;
                        const MAX_LLM_JSON_BODY_BYTES: u64 = 4 * 1024 * 1024;
                        const MAX_SSE_LINE_BYTES: usize = 256 * 1024;
                        const MAX_LLM_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

                        if is_json {
                            let mut buf = Vec::new();
                            resp.take(MAX_LLM_JSON_BODY_BYTES + 1)
                                .read_to_end(&mut buf)
                                .map_err(|e| SyncError::Retryable(format!("读取响应失败：{e}")))?;
                            if buf.len() as u64 > MAX_LLM_JSON_BODY_BYTES {
                                return Err(SyncError::NonRetryable("LLM 响应体积超过上限".to_string()));
                            }
                            let raw = String::from_utf8_lossy(&buf);
                            let content = extract_json_chat_content(&raw)
                                .ok_or_else(|| SyncError::NonRetryable("LLM 响应缺少内容字段".to_string()))?;
                            on_progress(&content);
                            return Ok(content);
                        }
                        let mut reader = BufReader::new(resp);
                        let mut line = String::new();
                        let mut acc = String::new();
                        loop {
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            line.clear();
                            let n = reader
                                .by_ref()
                                .take((MAX_SSE_LINE_BYTES + 1) as u64)
                                .read_line(&mut line)
                                .map_err(|e| {
                                    SyncError::Retryable(format!("流式读取中断：{e}"))
                                })?;
                            if n == 0 {
                                break;
                            }
                            if n > MAX_SSE_LINE_BYTES {
                                return Err(SyncError::NonRetryable("LLM 流式单行超过安全上限".to_string()));
                            }
                            let trimmed = line.trim();
                            if trimmed == "data: [DONE]" {
                                break;
                            }
                            if let Some(delta) = parse_sse_delta_line(trimmed) {
                                if acc.len().saturating_add(delta.len()) > MAX_LLM_OUTPUT_BYTES {
                                    return Err(SyncError::NonRetryable("LLM 输出内容超过安全上限".to_string()));
                                }
                                acc.push_str(&delta);
                                on_progress(&acc);
                            }
                        }
                        if acc.trim().is_empty() {
                            if cancel_flag.load(Ordering::Relaxed) {
                                return Err(SyncError::NonRetryable("已停止生成".to_string()));
                            }
                            return Err(SyncError::NonRetryable("LLM 返回为空".to_string()));
                        }
                        Ok(acc)
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "LLM 认证失败（HTTP {code}），请检查 API Key"
                    ))),
                    400..=499 => {
                        use std::io::Read as _;
                        let mut err_buf = Vec::new();
                        let _ = resp.take(8 * 1024).read_to_end(&mut err_buf);
                        let body = String::from_utf8_lossy(&err_buf);
                        Err(SyncError::NonRetryable(format!(
                            "LLM 请求失败（HTTP {code}）：{}",
                            body.chars().take(160).collect::<String>()
                        )))
                    }
                    _ => Err(SyncError::Retryable(format!("LLM 服务端错误（HTTP {code}）"))),
                }
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(attempt.value)
}

pub fn polish_voice_transcript(cfg: &AppConfig, raw_text: &str) -> Result<String, String> {
    let eff = resolve_voice_polish_config(cfg);
    if !eff.llm_post_process_enabled || eff.llm_primary_url.trim().is_empty() {
        return Ok(raw_text.to_string());
    }
    let user_english = crate::voice_bilingual::load_default_user_english_words(25);
    let system_prompt = crate::voice_bilingual::build_voice_polish_system_prompt(
        &eff.llm_system_prompt,
        &user_english,
    );
    let cancel = AtomicBool::new(false);
    let polished = stream_chat_completion(
        &eff,
        &system_prompt,
        raw_text,
        &cancel,
        |_| {},
    )?;
    let trimmed = polished.trim();
    if trimmed.is_empty() {
        Ok(raw_text.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub fn test_llm_endpoint(cfg: &AppConfig) -> Result<String, String> {
    let started = Instant::now();
    let cancel = AtomicBool::new(false);
    let reply = stream_chat_completion(
        cfg,
        "只回复 OK",
        "ping",
        &cancel,
        |_| {},
    )?;
    let ms = started.elapsed().as_millis();
    let preview: String = reply.trim().chars().take(24).collect();
    Ok(format!("LLM 连通（{}，{ms} ms，回复：{preview}）", cfg.llm_model))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleBucket {
    Auto,
    Work,
    Casual,
}

#[derive(Debug, Clone, Copy)]
pub struct AiActionSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub system_prompt: &'static str,
    pub is_smart_reply: bool,
}

pub const BUILTIN_AI_ACTIONS: &[AiActionSpec] = &[
    AiActionSpec {
        id: "builtin_translate_en",
        label: "翻译中英",
        system_prompt: "你是中英互译助手。自动识别输入语言：中文译为地道自然的英文，英文译为通顺自然的中文；保留专有名词与代码标识，只输出译文，不要解释。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_polish",
        label: "纠错顺句",
        system_prompt: "你是中文润色助手。修正错别字、理顺语病、去除多余口癖并补全恰当标点，严格保持原意，只输出改写后的正文，不要解释。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_smart_reply",
        label: "AI 帮回",
        system_prompt: "你是智能帮回助手。根据对方发来的消息，给出 3 条可直接发送的简短中文回复，严格按以下 3 行格式输出，每行一条，不要引号、不要多余解释：\n[习惯] 模仿用户真实说话习惯生成的回复\n[正式] 礼貌得体、适合工作或正式场合的回复\n[轻松] 轻松友好、自然亲和的口语回复",
        is_smart_reply: true,
    },
    AiActionSpec {
        id: "builtin_summarize",
        label: "提炼要点",
        system_prompt: "你是信息提炼助手。从长消息、通知或报错内容中提炼 2 至 4 条核心要点与结论，简明直接，每条一行，不要客套话。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_formal",
        label: "更正式",
        system_prompt: "将用户的文字改写为专业、礼貌、清晰得体的工作群或邮件书面表达，保持原意不变，只输出改写后的正文，不要解释。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_polite",
        label: "更委婉",
        system_prompt: "将用户的文字改写为温和、体面、高情商的表达，避免生硬冲撞，保持原意不变，只输出改写后的正文，不要解释。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_bullets",
        label: "整理成条",
        system_prompt: "将用户的口语或杂乱内容整理为结构清晰的 1. 2. 3. 条目清单，保留全部关键信息，只输出整理结果，不要解释。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_translate_ja",
        label: "译日文",
        system_prompt: "你是中日互译助手。中文译为自然地道的日文，日文译为通顺中文，只输出译文，不要罗马音也不要解释。",
        is_smart_reply: false,
    },
    AiActionSpec {
        id: "builtin_direct_ask",
        label: "指令直出",
        system_prompt: "直接按用户的要求或问题生成可直接发送的成品文本。力求简洁实用，不要开场白、不要客套话、不要额外解释。",
        is_smart_reply: false,
    },
];

pub fn find_ai_action(id: &str) -> Option<&'static AiActionSpec> {
    BUILTIN_AI_ACTIONS.iter().find(|a| a.id == id)
}

pub fn classify_tone_bucket(requested: StyleBucket, incoming: &str) -> StyleBucket {
    if requested != StyleBucket::Auto {
        return requested;
    }
    let work_cues = [
        "您好", "您", "麻烦", "辛苦", "收到", "确认", "方案", "会议", "汇报", "需求", "上线",
        "排期", "客户", "合同", "审批", "同步", "反馈", "评审", "谢谢", "感谢",
    ];
    let casual_cues = [
        "哈哈", "笑死", "吃啥", "吃饭", "火锅", "奶茶", "回家", "睡了", "走起", "行吧", "好嘞",
        "没毛病", "无语", "咋样", "干嘛", "在哪", "等我", "hhh", "666",
    ];
    let lower = incoming.to_lowercase();
    let mut work_score = 0;
    let mut casual_score = 0;
    for w in work_cues {
        if lower.contains(w) {
            work_score += 1;
        }
    }
    for c in casual_cues {
        if lower.contains(c) {
            casual_score += 2;
        }
    }
    if work_score > casual_score {
        StyleBucket::Work
    } else {
        StyleBucket::Casual
    }
}

pub fn build_effective_ai_system_prompt(
    action: &AiActionSpec,
    requested_bucket: StyleBucket,
    input_text: &str,
    work_profile: &str,
    casual_profile: &str,
) -> String {
    if !action.is_smart_reply {
        return action.system_prompt.to_string();
    }
    let bucket = classify_tone_bucket(requested_bucket, input_text);
    let profile = match bucket {
        StyleBucket::Work => work_profile.trim(),
        _ => casual_profile.trim(),
    };
    if !profile.is_empty() {
        let scene = if bucket == StyleBucket::Work {
            "工作/正式"
        } else {
            "熟人/日常"
        };
        format!(
            "{}\n补充要求（当前场景：{scene}，用户个人风格画像：{profile}）：\n第一条 [习惯] 请严格贴合上述个人风格画像生成自然回复。",
            action.system_prompt
        )
    } else {
        action.system_prompt.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAiProfile {
    pub schema_version: u32,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub online_presets: Vec<OnlineEndpointPreset>,
    #[serde(default)]
    pub configured_models: Vec<ConfiguredModel>,
    #[serde(default)]
    pub custom_ai_actions_json: String,
    #[serde(default)]
    pub style_profile_work: String,
    #[serde(default)]
    pub style_profile_casual: String,
    #[serde(default)]
    pub llm_system_prompt: String,
    #[serde(default)]
    pub model_mirror_prefix: String,
}

pub fn build_cloud_ai_profile(cfg: &AppConfig, include_keys: bool) -> CloudAiProfile {
    let mut presets = parse_custom_presets(&cfg.online_presets_json);
    let mut configured_models = cfg.configured_models.clone();
    if !include_keys {
        for p in &mut presets {
            p.api_key.clear();
        }
        for m in &mut configured_models {
            m.api_key.clear();
        }
    }
    CloudAiProfile {
        schema_version: 2,
        updated_at_ms: now_ms(),
        online_presets: presets,
        configured_models,
        custom_ai_actions_json: cfg.custom_ai_actions_json.clone(),
        style_profile_work: cfg.style_profile_work.clone(),
        style_profile_casual: cfg.style_profile_casual.clone(),
        llm_system_prompt: cfg.llm_system_prompt.clone(),
        model_mirror_prefix: cfg.model_mirror_prefix.clone(),
    }
}

pub fn push_ai_profile_to_cloud(
    dav_ep: &EndpointConfig,
    cfg: &AppConfig,
    include_keys: bool,
) -> Result<(), String> {
    if !dav_ep.is_configured() {
        return Err("未配置同步服务器地址".to_string());
    }
    let client = WebDavClient::new(dav_ep.clone()).map_err(|e| e.to_string())?;
    let _ = client.mkcol("echoime-transfer");
    let _ = client.mkcol("echoime-transfer/_config");
    let profile = build_cloud_ai_profile(cfg, include_keys);
    let body = serde_json::to_vec_pretty(&profile).map_err(|e| format!("序列化失败：{e}"))?;
    client
        .put_bytes(CLOUD_AI_PROFILE_PATH, &body, "application/json; charset=utf-8")
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn pull_ai_profile_from_cloud(dav_ep: &EndpointConfig) -> Result<CloudAiProfile, String> {
    if !dav_ep.is_configured() {
        return Err("未配置同步服务器地址".to_string());
    }
    let client = WebDavClient::new(dav_ep.clone()).map_err(|e| e.to_string())?;
    let bytes = client
        .get_bytes(CLOUD_AI_PROFILE_PATH, 2 * 1024 * 1024)
        .map_err(|e| e.to_string())?;
    serde_json::from_slice::<CloudAiProfile>(&bytes)
        .map_err(|e| format!("解析云端 AI 配置失败：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid_44_bytes() {
        let pcm = vec![0u8; 320];
        let wav = encode_wav_pcm16_mono(16000, &pcm);
        assert_eq!(wav.len(), 44 + 320);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
    }

    #[test]
    fn multipart_body_contains_fields_and_wav() {
        let body = build_asr_multipart_body("B123", b"RIFFxxxx", "whisper-1", "zh", "提示词");
        let s = String::from_utf8_lossy(&body);
        assert!(s.contains("--B123\r\n"));
        assert!(s.contains("name=\"model\"\r\n\r\nwhisper-1"));
        assert!(s.contains("name=\"language\"\r\n\r\nzh"));
        assert!(s.contains("filename=\"voice.wav\""));
        assert!(s.contains("--B123--\r\n"));
    }

    #[test]
    fn sse_delta_and_json_fallback_parse() {
        let line = r#"data: {"choices":[{"delta":{"content":"你好"}}]}"#;
        assert_eq!(parse_sse_delta_line(line).as_deref(), Some("你好"));
        assert_eq!(parse_sse_delta_line("data: [DONE]"), None);
        let json = r#"{"choices":[{"message":{"content":"世界"}}]}"#;
        assert_eq!(extract_json_chat_content(json).as_deref(), Some("世界"));
    }

    #[test]
    fn sherpa_cli_output_parses_json_text() {
        let stdout = "/tmp/a.wav\n{\"lang\":\"\",\"text\":\"今天天气不错。\"}\nElapsed: 0.2s\n";
        assert_eq!(
            parse_sherpa_cli_output(stdout, "").as_deref(),
            Some("今天天气不错。")
        );
    }

    #[test]
    fn cross_host_preset_clears_api_key() {
        let preset = &builtin_llm_presets()[0]; // api.deepseek.com
        assert_eq!(
            resolve_api_key_for_apply(preset, "https://api.openai.com/v1", "sk-secret"),
            ""
        );
        assert_eq!(
            resolve_api_key_for_apply(preset, "https://api.deepseek.com/v1", "sk-secret"),
            "sk-secret"
        );
    }

    #[test]
    fn cloud_profile_strips_api_keys_by_default() {
        let mut cfg = AppConfig::default();
        cfg.online_presets_json = encode_custom_presets(&[OnlineEndpointPreset {
            id: "c1".into(),
            kind: EndpointKind::Llm,
            name: "My".into(),
            primary_url: "https://api.example.com/v1".into(),
            backup_url: String::new(),
            api_key: "sk-live-secret".into(),
            model: "demo".into(),
            language: String::new(),
            prompt: String::new(),
            timeout_sec: 20,
            built_in: false,
            note: String::new(),
        }]);
        let stripped = build_cloud_ai_profile(&cfg, false);
        assert_eq!(stripped.online_presets[0].api_key, "");
        let kept = build_cloud_ai_profile(&cfg, true);
        assert_eq!(kept.online_presets[0].api_key, "sk-live-secret");
    }

    #[test]
    fn builtin_providers_all_valid_and_key_masked() {
        let list = builtin_model_providers();
        assert_eq!(list.len(), 11);
        for p in &list {
            assert!(
                p.base_url.starts_with("https://") || p.base_url.starts_with("http://"),
                "invalid url: {}",
                p.base_url
            );
            assert!(!p.llm_models.is_empty());
        }
        assert_eq!(mask_api_key(""), "");
        assert_eq!(mask_api_key("123456"), "••••");
        assert_eq!(mask_api_key("sk-1234567890abcd"), "sk-••••abcd");
    }

    #[test]
    fn build_models_url_and_parse_models_json() {
        assert_eq!(
            build_models_url("https://api.example.com/v1/").unwrap(),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            build_models_url("https://api.example.com/v1/chat/completions").unwrap(),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            build_models_url("https://api.example.com/v1/models").unwrap(),
            "https://api.example.com/v1/models"
        );
        assert!(build_models_url("ftp://example.com/v1").is_err());

        let parsed = parse_models_list_json(
            r#"{"object":"list","data":[{"id":"gpt-4o-mini"},{"id":"deepseek-chat"},{"id":"gpt-4o-mini"}]}"#,
        )
        .unwrap();
        assert_eq!(parsed, vec!["deepseek-chat", "gpt-4o-mini"]);

        let gemini = parse_models_list_json(
            r#"{"models":[{"name":"models/gemini-2.5-flash"},{"id":"gemini-2.0-flash"}]}"#,
        )
        .unwrap();
        assert_eq!(gemini, vec!["gemini-2.0-flash", "gemini-2.5-flash"]);

        let arr = parse_models_list_json(r#"["qwen2.5:7b","llama3.2"]"#).unwrap();
        assert_eq!(arr, vec!["llama3.2", "qwen2.5:7b"]);

        assert!(parse_models_list_json("not-json").is_err());
    }
}
