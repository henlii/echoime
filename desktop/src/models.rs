/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use reqwest::blocking::Client;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CUSTOM_YAML_NAME: &str = "rime_ice.custom.yaml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelCategory {
    Asr,
    RimeGrammar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrModelArch {
    OnlineTransducer,
    OfflineSenseVoice,
    OfflineMoonshineV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    TarBz2,
    RawFile,
}

#[derive(Debug, Clone, Copy)]
pub struct OfflineModelSpec {
    pub id: &'static str,
    pub category: ModelCategory,
    pub display_name: &'static str,
    pub short_badge: &'static str,
    pub description: &'static str,
    pub download_url: &'static str,
    pub approx_size_mb: u32,
    pub archive_format: ArchiveFormat,
    pub asr_arch: Option<AsrModelArch>,
    pub prune_non_int8: bool,
    pub grammar_file_name: Option<&'static str>,
    pub grammar_language: Option<&'static str>,
}

pub const OFFLINE_MODELS: &[OfflineModelSpec] = &[
    OfflineModelSpec {
        id: "asr_x_asr_160ms_zh_en_punct",
        category: ModelCategory::Asr,
        display_name: "X-ASR 160ms 中英流式+标点",
        short_badge: "流式 · 自带标点 · 推荐",
        description: "主力推荐：160ms 低延迟实时流式识别，支持中英混读并原生输出标点。",
        download_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-punct-int8-2026-06-05.tar.bz2",
        approx_size_mb: 128,
        archive_format: ArchiveFormat::TarBz2,
        asr_arch: Some(AsrModelArch::OnlineTransducer),
        prune_non_int8: false,
        grammar_file_name: None,
        grammar_language: None,
    },
    OfflineModelSpec {
        id: "asr_sense_voice_funasr_nano",
        category: ModelCategory::Asr,
        display_name: "SenseVoice FunASR-Nano（多语种）",
        short_badge: "离线整句 · 自带标点",
        description: "高准度抗口音与噪声，支持中英日韩粤多语种，适合说完一整段转写。",
        download_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-funasr-nano-int8-2025-12-17.tar.bz2",
        approx_size_mb: 179,
        archive_format: ArchiveFormat::TarBz2,
        asr_arch: Some(AsrModelArch::OfflineSenseVoice),
        prune_non_int8: false,
        grammar_file_name: None,
        grammar_language: None,
    },
    OfflineModelSpec {
        id: "asr_moonshine_base_zh",
        category: ModelCategory::Asr,
        display_name: "Moonshine Base 中文量化版",
        short_badge: "离线整句 · 轻量",
        description: "不足 100 MB 的轻量化中文整句模型，短语音识别快且省空间。",
        download_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-moonshine-base-zh-quantized-2026-02-27.tar.bz2",
        approx_size_mb: 95,
        archive_format: ArchiveFormat::TarBz2,
        asr_arch: Some(AsrModelArch::OfflineMoonshineV2),
        prune_non_int8: false,
        grammar_file_name: None,
        grammar_language: None,
    },
    OfflineModelSpec {
        id: "asr_zipformer_zh_14m",
        category: ModelCategory::Asr,
        display_name: "Zipformer-zh-14M（超轻流式）",
        short_badge: "流式 · 精简约 25 MB",
        description: "极省空间与内存的中文流式模型，安装时自动剔除冗余权重（无标点）。",
        download_url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-streaming-zipformer-zh-14M-2023-02-23.tar.bz2",
        approx_size_mb: 74,
        archive_format: ArchiveFormat::TarBz2,
        asr_arch: Some(AsrModelArch::OnlineTransducer),
        prune_non_int8: true,
        grammar_file_name: None,
        grammar_language: None,
    },
    OfflineModelSpec {
        id: "rime_wanxiang_lts_zh_hans",
        category: ModelCategory::RimeGrammar,
        display_name: "万象简体拼音语法模型",
        short_badge: "雾凇长句增强 · 推荐",
        description: "为雾凇拼音启用 8 字内 Octagram 语境重排，显著提升长句首选准确度。",
        download_url: "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hans.gram",
        approx_size_mb: 364,
        archive_format: ArchiveFormat::RawFile,
        asr_arch: None,
        prune_non_int8: false,
        grammar_file_name: Some("wanxiang-lts-zh-hans.gram"),
        grammar_language: Some("wanxiang-lts-zh-hans"),
    },
    OfflineModelSpec {
        id: "rime_wanxiang_lts_zh_hant",
        category: ModelCategory::RimeGrammar,
        display_name: "万象繁体拼音语法模型",
        short_badge: "繁体长句增强",
        description: "面向繁体中文输入的万象 Octagram 语法模型，安装后自动重新部署小狼毫。",
        download_url: "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hant.gram",
        approx_size_mb: 366,
        archive_format: ArchiveFormat::RawFile,
        asr_arch: None,
        prune_non_int8: false,
        grammar_file_name: Some("wanxiang-lts-zh-hant.gram"),
        grammar_language: Some("wanxiang-lts-zh-hant"),
    },
    OfflineModelSpec {
        id: "reranker_chinese_ime_lm_4m",
        category: ModelCategory::RimeGrammar,
        display_name: "神经整句重排模型（chinese-ime-lm 4M）",
        short_badge: "仅 4.5 MB · 4ms · Apache-2.0",
        description: "纯本地字级神经重排器，结合前文在多条长句候选中选出更自然的首选，严格不覆盖词典精确命中。",
        download_url: "https://github.com/metasequoiaime/chinese-ime-lm/releases/download/model-v1/sentence-model.safetensors",
        approx_size_mb: 5,
        archive_format: ArchiveFormat::RawFile,
        asr_arch: None,
        prune_non_int8: false,
        grammar_file_name: Some("sentence-model.safetensors"),
        grammar_language: None,
    },
];

pub fn find_model_by_id(id: &str) -> Option<&'static OfflineModelSpec> {
    OFFLINE_MODELS.iter().find(|m| m.id == id)
}

pub fn grammar_models() -> Vec<&'static OfflineModelSpec> {
    OFFLINE_MODELS
        .iter()
        .filter(|m| m.category == ModelCategory::RimeGrammar)
        .collect()
}

pub fn asr_models() -> Vec<&'static OfflineModelSpec> {
    OFFLINE_MODELS
        .iter()
        .filter(|m| m.category == ModelCategory::Asr)
        .collect()
}

/// 按可选镜像前缀重写下载地址（仅接受 http:// 或 https:// 前缀）。
pub fn resolve_download_url(raw_url: &str, mirror_prefix: &str) -> String {
    let prefix = mirror_prefix.trim();
    if prefix.is_empty() {
        return raw_url.to_string();
    }
    let lower = prefix.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return raw_url.to_string();
    }
    let normalized = if prefix.ends_with('/') {
        prefix.to_string()
    } else {
        format!("{prefix}/")
    };
    if raw_url
        .to_ascii_lowercase()
        .starts_with(&normalized.to_ascii_lowercase())
    {
        raw_url.to_string()
    } else {
        format!("{normalized}{raw_url}")
    }
}

const GRAMMAR_MANAGED_KEYS: &[&str] = &[
    "grammar/language",
    "grammar/collocation_max_length",
    "grammar/collocation_min_length",
    "grammar/collocation_penalty",
    "grammar/non_collocation_penalty",
    "grammar/weak_collocation_penalty",
    "grammar/rear_penalty",
    "translator/contextual_suggestions",
    "translator/max_homophones",
    "translator/max_homographs",
];

/// 构造更新后的 `*.custom.yaml` 内容；基于结构化 YAML 读写，不依赖注释标记。
/// 若移除语法键后 `patch` 为空则返回空串。
pub fn build_patched_grammar_yaml(
    existing_content: Option<&str>,
    grammar_language: Option<&str>,
) -> String {
    use serde_yaml::{Mapping, Value};

    let mut patch = existing_content
        .and_then(|s| serde_yaml::from_str::<Value>(s).ok())
        .and_then(|v| v.get("patch").and_then(|p| p.as_mapping()).cloned())
        .unwrap_or_default();

    for key in GRAMMAR_MANAGED_KEYS {
        patch.remove(Value::String((*key).to_string()));
    }

    let lang = grammar_language.unwrap_or("").trim();
    if !lang.is_empty() {
        patch.insert(
            Value::String("grammar/language".into()),
            Value::String(lang.to_string()),
        );
        patch.insert(
            Value::String("grammar/collocation_max_length".into()),
            Value::Number(6.into()),
        );
        patch.insert(
            Value::String("grammar/collocation_min_length".into()),
            Value::Number(2.into()),
        );
        patch.insert(
            Value::String("grammar/collocation_penalty".into()),
            Value::Number((-14).into()),
        );
        patch.insert(
            Value::String("grammar/non_collocation_penalty".into()),
            Value::Number((-6).into()),
        );
        patch.insert(
            Value::String("grammar/weak_collocation_penalty".into()),
            Value::Number((-100).into()),
        );
        patch.insert(
            Value::String("grammar/rear_penalty".into()),
            Value::Number((-18).into()),
        );
        patch.insert(
            Value::String("translator/contextual_suggestions".into()),
            Value::Bool(true),
        );
        patch.insert(
            Value::String("translator/max_homophones".into()),
            Value::Number(8.into()),
        );
        patch.insert(
            Value::String("translator/max_homographs".into()),
            Value::Number(8.into()),
        );
    }

    if patch.is_empty() {
        return String::new();
    }

    let mut root = Mapping::new();
    root.insert(Value::String("patch".into()), Value::Mapping(patch));
    serde_yaml::to_string(&Value::Mapping(root)).unwrap_or_default()
}

pub fn detect_active_grammar_language(rime_dir: &Path) -> Option<String> {
    let path = rime_dir.join(CUSTOM_YAML_NAME);
    let content = fs::read_to_string(path).ok()?;
    let doc: serde_yaml::Value = serde_yaml::from_str(&content).ok()?;
    let lang = doc
        .get("patch")
        .and_then(|p| p.as_mapping())
        .and_then(|m| m.get(serde_yaml::Value::String("grammar/language".into())))
        .and_then(|v| v.as_str())?
        .trim();
    if lang.is_empty() {
        None
    } else {
        Some(lang.to_string())
    }
}

fn write_grammar_patch_to_file(file: &Path, grammar_language: Option<&str>) -> Result<(), String> {
    let existing = if file.is_file() {
        Some(
            fs::read_to_string(file)
                .map_err(|e| format!("读取 {} 失败：{e}", file.display()))?,
        )
    } else {
        None
    };
    let updated = build_patched_grammar_yaml(existing.as_deref(), grammar_language);
    if file.is_file() {
        let bak = PathBuf::from(format!("{}.bak", file.to_string_lossy()));
        let _ = fs::copy(file, &bak);
    }
    if updated.is_empty() {
        if file.is_file() {
            fs::remove_file(file).map_err(|e| format!("移除 {} 失败：{e}", file.display()))?;
        }
    } else {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("创建 Rime 目录失败：{e}"))?;
        }
        let tmp = PathBuf::from(format!("{}.tmp", file.to_string_lossy()));
        fs::write(&tmp, updated.as_bytes()).map_err(|e| format!("写入临时配置失败：{e}"))?;
        if file.exists() {
            let _ = fs::remove_file(file);
        }
        fs::rename(&tmp, file).map_err(|e| format!("替换配置文件失败：{e}"))?;
    }
    Ok(())
}

fn detect_active_double_pinyin_schema(rime_dir: &Path) -> Option<String> {
    let content = fs::read_to_string(rime_dir.join("default.custom.yaml")).ok()?;
    let doc: serde_yaml::Value = serde_yaml::from_str(&content).ok()?;
    let schemas = doc
        .get("patch")
        .and_then(|p| p.as_mapping())
        .and_then(|m| m.get(serde_yaml::Value::String("schema_list".into())))
        .and_then(|v| v.as_sequence())?;
    let first = schemas
        .first()
        .and_then(|v| v.as_mapping())
        .and_then(|m| m.get(serde_yaml::Value::String("schema".into())))
        .and_then(|v| v.as_str())?;
    if first.starts_with("double_pinyin") {
        Some(first.to_string())
    } else {
        None
    }
}

pub fn apply_grammar_and_deploy(
    rime_dir: &Path,
    grammar_language: Option<&str>,
) -> Result<(), String> {
    write_grammar_patch_to_file(&rime_dir.join(CUSTOM_YAML_NAME), grammar_language)?;
    if let Some(schema) = detect_active_double_pinyin_schema(rime_dir) {
        let dp_file = rime_dir.join(format!("{schema}.custom.yaml"));
        write_grammar_patch_to_file(&dp_file, grammar_language)?;
    }
    Ok(())
}

/// 启动自愈：将旧版参数写反导致落错目录的语法模型（models/ -> Rime/）和离线语音模型（Rime/ -> models/）迁回正确位置。
pub fn heal_misplaced_downloads(rime_dir: &Path, models_root: &Path) -> Vec<String> {
    let mut healed = Vec::new();
    for spec in OFFLINE_MODELS {
        match spec.category {
            ModelCategory::RimeGrammar => {
                if let Some(file_name) = spec.grammar_file_name {
                    let wrong = models_root.join(file_name);
                    let right = rime_dir.join(file_name);
                    let wrong_ok = fs::metadata(&wrong)
                        .map(|m| m.is_file() && m.len() > 1024 * 1024)
                        .unwrap_or(false);
                    if wrong_ok && !right.is_file() {
                        if let Some(parent) = right.parent() {
                            let _ = fs::create_dir_all(parent);
                        }
                        if fs::rename(&wrong, &right).is_ok()
                            || (fs::copy(&wrong, &right).is_ok() && fs::remove_file(&wrong).is_ok())
                        {
                            healed.push(format!("迁移语法模型 {file_name} 至 Rime 目录"));
                        }
                    }
                }
            }
            ModelCategory::Asr => {
                let wrong = rime_dir.join(spec.id);
                let right = models_root.join(spec.id);
                if wrong.is_dir() && !right.is_dir() {
                    if let Some(parent) = right.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if fs::rename(&wrong, &right).is_ok() {
                        healed.push(format!("迁移语音模型 {} 至 models 目录", spec.id));
                    }
                }
            }
        }
    }
    healed
}

pub fn is_model_installed(
    spec: &OfflineModelSpec,
    rime_dir: &Path,
    models_root: &Path,
) -> bool {
    match spec.category {
        ModelCategory::RimeGrammar => {
            let Some(name) = spec.grammar_file_name else {
                return false;
            };
            let p = rime_dir.join(name);
            fs::metadata(&p).map(|m| m.is_file() && m.len() > 1024 * 1024).unwrap_or(false)
        }
        ModelCategory::Asr => {
            let Some(arch) = spec.asr_arch else {
                return false;
            };
            locate_offline_asr_model_files(&models_root.join(spec.id), arch).is_some()
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedAsrModelFiles {
    pub arch: AsrModelArch,
    pub tokens_path: PathBuf,
    pub encoder_path: Option<PathBuf>,
    pub decoder_path: Option<PathBuf>,
    pub joiner_path: Option<PathBuf>,
    pub merged_decoder_path: Option<PathBuf>,
    pub single_model_path: Option<PathBuf>,
    pub bpe_vocab_path: Option<PathBuf>,
}

fn collect_files_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_files_recursive(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn file_name_lower(p: &Path) -> String {
    p.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn pick_preferred(files: &[PathBuf], keyword: &str, ext: &str) -> Option<PathBuf> {
    let candidates: Vec<&PathBuf> = files
        .iter()
        .filter(|p| {
            let n = file_name_lower(p);
            n.contains(keyword) && n.ends_with(ext)
        })
        .collect();
    candidates
        .iter()
        .find(|p| file_name_lower(p).contains(".int8."))
        .or_else(|| candidates.first())
        .map(|p| (*p).clone())
}

pub fn locate_offline_asr_model_files(
    model_dir: &Path,
    arch: AsrModelArch,
) -> Option<ResolvedAsrModelFiles> {
    if !model_dir.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    collect_files_recursive(model_dir, &mut files);
    if files.is_empty() {
        return None;
    }
    let tokens = files
        .iter()
        .find(|p| file_name_lower(p) == "tokens.txt")?
        .clone();

    match arch {
        AsrModelArch::OnlineTransducer => {
            let encoder = pick_preferred(&files, "encoder", ".onnx")?;
            let decoder = pick_preferred(&files, "decoder", ".onnx")?;
            let joiner = pick_preferred(&files, "joiner", ".onnx")?;
            let bpe_vocab = files
                .iter()
                .find(|p| file_name_lower(p) == "bpe.vocab")
                .or_else(|| {
                    files.iter().find(|p| {
                        let n = file_name_lower(p);
                        n.contains("bpe") && n.ends_with(".vocab")
                    })
                })
                .cloned();
            Some(ResolvedAsrModelFiles {
                arch,
                tokens_path: tokens,
                encoder_path: Some(encoder),
                decoder_path: Some(decoder),
                joiner_path: Some(joiner),
                merged_decoder_path: None,
                single_model_path: None,
                bpe_vocab_path: bpe_vocab,
            })
        }
        AsrModelArch::OfflineSenseVoice => {
            let model = files
                .iter()
                .find(|p| file_name_lower(p) == "model.int8.onnx")
                .or_else(|| files.iter().find(|p| file_name_lower(p).ends_with(".int8.onnx")))
                .or_else(|| files.iter().find(|p| file_name_lower(p) == "model.onnx"))
                .or_else(|| files.iter().find(|p| file_name_lower(p).ends_with(".onnx")))?
                .clone();
            Some(ResolvedAsrModelFiles {
                arch,
                tokens_path: tokens,
                encoder_path: None,
                decoder_path: None,
                joiner_path: None,
                merged_decoder_path: None,
                single_model_path: Some(model),
                bpe_vocab_path: None,
            })
        }
        AsrModelArch::OfflineMoonshineV2 => {
            let encoder = files
                .iter()
                .find(|p| file_name_lower(p) == "encoder_model.ort")
                .cloned()
                .or_else(|| pick_preferred(&files, "encoder", ".ort"))
                .or_else(|| pick_preferred(&files, "encoder", ".onnx"))?;
            let merged = files
                .iter()
                .find(|p| file_name_lower(p) == "decoder_model_merged.ort")
                .cloned()
                .or_else(|| {
                    files
                        .iter()
                        .find(|p| {
                            let n = file_name_lower(p);
                            n.contains("decoder")
                                && n.contains("merged")
                                && (n.ends_with(".ort") || n.ends_with(".onnx"))
                        })
                        .cloned()
                })
                .or_else(|| pick_preferred(&files, "decoder", ".ort"))
                .or_else(|| pick_preferred(&files, "decoder", ".onnx"))?;
            Some(ResolvedAsrModelFiles {
                arch,
                tokens_path: tokens,
                encoder_path: Some(encoder),
                decoder_path: None,
                joiner_path: None,
                merged_decoder_path: Some(merged),
                single_model_path: None,
                bpe_vocab_path: None,
            })
        }
    }
}

fn is_tar_mode_token(tok: &str) -> bool {
    let bytes = tok.as_bytes();
    bytes.len() >= 10
        && matches!(bytes[0], b'-' | b'd')
        && bytes[1..10].iter().all(|b| {
            matches!(
                b,
                b'r' | b'w' | b'x' | b'-' | b's' | b'S' | b't' | b'T'
            )
        })
}

fn token_spans(s: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        spans.push((start, i));
    }
    spans
}

fn extract_tar_entry_path(line: &str) -> Result<&str, String> {
    let spans = token_spans(line);
    let Some(&(s0, e0)) = spans.first() else {
        return Err("归档条目为空".to_string());
    };
    let tok0 = &line[s0..e0];
    if !is_tar_mode_token(tok0) {
        return Ok(line);
    }
    // GNU tar -tvjf: <mode> <owner/group> <size> <YYYY-MM-DD> <HH:MM[:SS]> <path...>
    if spans.len() >= 6 {
        let t3 = &line[spans[3].0..spans[3].1];
        let t4 = &line[spans[4].0..spans[4].1];
        if t3.len() == 10
            && t3.as_bytes()[4] == b'-'
            && t3.as_bytes()[7] == b'-'
            && t4.contains(':')
        {
            return Ok(line[spans[4].1..].trim_start());
        }
    }
    // bsdtar (Windows tar.exe) -tvjf: <mode> <nlink> <uid> <gid> <size> <Mon> <DD> <HH:MM|YYYY> <path...>
    if spans.len() >= 9 {
        let mon = &line[spans[5].0..spans[5].1];
        let day = &line[spans[6].0..spans[6].1];
        let ty = &line[spans[7].0..spans[7].1];
        let is_mon = matches!(
            mon,
            "Jan" | "Feb" | "Mar" | "Apr" | "May" | "Jun" | "Jul" | "Aug" | "Sep" | "Oct" | "Nov" | "Dec"
        );
        let is_day = !day.is_empty() && day.bytes().all(|b| b.is_ascii_digit());
        let is_ty = ty.contains(':') || (ty.len() == 4 && ty.bytes().all(|b| b.is_ascii_digit()));
        if is_mon && is_day && is_ty {
            return Ok(line[spans[7].1..].trim_start());
        }
    }
    Err(format!("无法严格解析归档条目路径，已拒绝解压：{line}"))
}

pub fn validate_tar_entries(listing: &str) -> Result<(), String> {
    for raw in listing.lines() {
        let line = raw.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        // `tar -tvjf` 输出首字符为文件类型：仅放行普通文件 '-' 与目录 'd'，拦截软/硬链接等
        let first = trimmed.as_bytes()[0] as char;
        if matches!(first, 'l' | 'h' | 'b' | 'c' | 'p')
            || trimmed.contains(" -> ")
            || trimmed.contains(" link to ")
        {
            return Err(format!("归档包含链接或特殊文件，已拒绝解压：{trimmed}"));
        }
        let path_part = extract_tar_entry_path(trimmed)?;
        if path_part.is_empty() || path_part.contains('\0') {
            return Err(format!("归档包含空路径或非法字符，已拒绝解压：{trimmed}"));
        }
        if path_part.starts_with('/') || path_part.starts_with('\\') {
            return Err(format!("归档包含绝对路径，已拒绝解压：{path_part}"));
        }
        if path_part.len() >= 2 && path_part.as_bytes()[1] == b':' {
            return Err(format!("归档包含盘符路径，已拒绝解压：{path_part}"));
        }
        for seg in path_part.split(['/', '\\']) {
            if seg == ".." || seg.contains(':') {
                return Err(format!("归档包含路径穿越或非法段，已拒绝解压：{path_part}"));
            }
        }
    }
    Ok(())
}

fn new_hidden_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn prune_redundant_non_int8(dir: &Path) {
    let mut files = Vec::new();
    collect_files_recursive(dir, &mut files);
    let has_int8 = files
        .iter()
        .any(|p| file_name_lower(p).contains(".int8.onnx"));
    if !has_int8 {
        return;
    }
    for p in files {
        let n = file_name_lower(&p);
        if n.ends_with(".onnx") && !n.contains(".int8.") {
            let _ = fs::remove_file(&p);
        }
    }
}

pub fn download_model<F>(
    spec: &OfflineModelSpec,
    mirror_prefix: &str,
    rime_dir: &Path,
    models_root: &Path,
    cancel_flag: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u64, u64, &str),
{
    let url = resolve_download_url(spec.download_url, mirror_prefix);
    fs::create_dir_all(models_root).map_err(|e| format!("创建模型目录失败：{e}"))?;
    let part_path = models_root.join(format!(".{}.part", spec.id));
    let _ = fs::remove_file(&part_path);

    let max_download_bytes = ((spec.approx_size_mb as u64).max(64) * 3 * 1024 * 1024)
        .min(2 * 1024 * 1024 * 1024);

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(1800))
        .build()
        .map_err(|e| format!("初始化下载客户端失败：{e}"))?;

    on_progress(0, (spec.approx_size_mb as u64) * 1024 * 1024, "正在连接…");
    let mut resp = client
        .get(&url)
        .send()
        .map_err(|e| format!("下载连接失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载失败（HTTP {}）", resp.status().as_u16()));
    }
    if let Some(cl) = resp.content_length() {
        if cl > max_download_bytes {
            return Err(format!(
                "远端模型体积超过安全上限（{} MB > {} MB）",
                cl / (1024 * 1024),
                max_download_bytes / (1024 * 1024)
            ));
        }
    }
    let total = resp
        .content_length()
        .unwrap_or((spec.approx_size_mb as u64) * 1024 * 1024);

    let mut file = File::create(&part_path).map_err(|e| format!("创建临时下载文件失败：{e}"))?;
    let mut downloaded = 0u64;
    let mut buf = [0u8; 64 * 1024];
    let mut last_reported = 0u64;

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err("已取消下载".to_string());
        }
        let n = resp.read(&mut buf).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("下载中断：{e}")
        })?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > max_download_bytes {
            drop(file);
            let _ = fs::remove_file(&part_path);
            return Err("下载文件超过模型体积安全上限，已中止".to_string());
        }
        file.write_all(&buf[..n]).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("写入磁盘失败：{e}")
        })?;
        if downloaded.saturating_sub(last_reported) >= 256 * 1024 || downloaded >= total {
            last_reported = downloaded;
            on_progress(downloaded, total, "正在下载…");
        }
    }
    file.flush().map_err(|e| {
        let _ = fs::remove_file(&part_path);
        format!("刷盘失败：{e}")
    })?;
    drop(file);

    match spec.archive_format {
        ArchiveFormat::RawFile => {
            if downloaded < 1024 * 1024 {
                let _ = fs::remove_file(&part_path);
                return Err("下载的文件体积异常偏小，请检查镜像地址或网络".to_string());
            }
            let file_name = spec
                .grammar_file_name
                .ok_or_else(|| {
                    let _ = fs::remove_file(&part_path);
                    "模型缺少语法文件名定义".to_string()
                })?;
            fs::create_dir_all(rime_dir).map_err(|e| {
                let _ = fs::remove_file(&part_path);
                format!("创建 Rime 目录失败：{e}")
            })?;
            let dest = rime_dir.join(file_name);
            if crate::config::atomic_rename_replace(&part_path, &dest).is_err() {
                let staged = crate::config::unique_temp_path(&dest, "gram");
                fs::copy(&part_path, &staged).map_err(|e| {
                    let _ = fs::remove_file(&part_path);
                    format!("复制语法文件失败：{e}")
                })?;
                let _ = fs::remove_file(&part_path);
                crate::config::atomic_rename_replace(&staged, &dest).map_err(|e| {
                    let _ = fs::remove_file(&staged);
                    format!("原子替换语法文件失败：{e}")
                })?;
            }
            on_progress(downloaded, downloaded, "安装完成");
            Ok(dest)
        }
        ArchiveFormat::TarBz2 => {
            on_progress(downloaded, total, "正在校验归档…");
            let list_out = new_hidden_command("tar")
                .args(["-tvjf"])
                .arg(&part_path)
                .output()
                .map_err(|e| {
                    let _ = fs::remove_file(&part_path);
                    format!("调用系统 tar 校验失败：{e}")
                })?;
            if !list_out.status.success() {
                let _ = fs::remove_file(&part_path);
                let stderr = String::from_utf8_lossy(&list_out.stderr);
                return Err(format!("归档损坏或无法读取：{}", stderr.trim()));
            }
            let listing = String::from_utf8_lossy(&list_out.stdout);
            if let Err(e) = validate_tar_entries(&listing) {
                let _ = fs::remove_file(&part_path);
                return Err(e);
            }

            on_progress(downloaded, total, "正在解压模型…");
            let staging = models_root.join(format!(".extract_{}", spec.id));
            if staging.exists() {
                let _ = fs::remove_dir_all(&staging);
            }
            fs::create_dir_all(&staging).map_err(|e| format!("创建解压目录失败：{e}"))?;

            let ext_out = new_hidden_command("tar")
                .args(["-xjf"])
                .arg(&part_path)
                .arg("-C")
                .arg(&staging)
                .output()
                .map_err(|e| {
                    let _ = fs::remove_dir_all(&staging);
                    let _ = fs::remove_file(&part_path);
                    format!("调用系统 tar 解压失败：{e}")
                })?;
            let _ = fs::remove_file(&part_path);
            if !ext_out.status.success() {
                let _ = fs::remove_dir_all(&staging);
                let stderr = String::from_utf8_lossy(&ext_out.stderr);
                return Err(format!("解压模型失败：{}", stderr.trim()));
            }

            if spec.prune_non_int8 {
                prune_redundant_non_int8(&staging);
            }
            if let Some(arch) = spec.asr_arch {
                if locate_offline_asr_model_files(&staging, arch).is_none() {
                    let _ = fs::remove_dir_all(&staging);
                    return Err("解压后未找到完整的语音模型权重文件".to_string());
                }
            }

            let dest = models_root.join(spec.id);
            let backup = models_root.join(format!(
                ".backup_{}_{}",
                spec.id,
                crate::sync_clipboard::now_ms()
            ));
            let moved_old = if dest.exists() {
                if backup.exists() {
                    let _ = fs::remove_dir_all(&backup);
                }
                fs::rename(&dest, &backup).map_err(|e| {
                    let _ = fs::remove_dir_all(&staging);
                    format!("备份旧模型目录失败：{e}")
                })?;
                true
            } else {
                false
            };
            if let Err(e) = fs::rename(&staging, &dest) {
                if moved_old {
                    let _ = fs::rename(&backup, &dest);
                }
                let _ = fs::remove_dir_all(&staging);
                return Err(format!("落盘模型目录失败：{e}"));
            }
            if moved_old {
                let _ = fs::remove_dir_all(&backup);
            }
            on_progress(downloaded, downloaded, "安装完成");
            Ok(dest)
        }
    }
}

pub fn delete_model(
    spec: &OfflineModelSpec,
    rime_dir: &Path,
    models_root: &Path,
) -> Result<(), String> {
    match spec.category {
        ModelCategory::RimeGrammar => {
            if let Some(lang) = spec.grammar_language {
                if detect_active_grammar_language(rime_dir).as_deref() == Some(lang) {
                    apply_grammar_and_deploy(rime_dir, None)?;
                }
            }
            if let Some(name) = spec.grammar_file_name {
                let p = rime_dir.join(name);
                if p.is_file() {
                    fs::remove_file(&p).map_err(|e| format!("删除语法文件失败：{e}"))?;
                }
            }
            Ok(())
        }
        ModelCategory::Asr => {
            let dir = models_root.join(spec.id);
            if dir.is_dir() {
                fs::remove_dir_all(&dir).map_err(|e| format!("删除离线模型目录失败：{e}"))?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammar_yaml_insert_switch_and_remove_preserves_user_keys() {
        let initial = "patch:\n  switches/@0/reset: 0\n";
        let hans = build_patched_grammar_yaml(Some(initial), Some("wanxiang-lts-zh-hans"));
        assert!(hans.contains("switches/@0/reset: 0"));
        assert!(hans.contains("grammar/language: wanxiang-lts-zh-hans"));
        assert!(hans.contains("grammar/collocation_max_length: 6"));
        assert!(hans.contains("grammar/collocation_penalty: -14"));
        assert!(hans.contains("translator/max_homophones: 8"));

        let hant = build_patched_grammar_yaml(Some(&hans), Some("wanxiang-lts-zh-hant"));
        assert!(!hant.contains("wanxiang-lts-zh-hans"));
        assert!(hant.contains("grammar/language: wanxiang-lts-zh-hant"));
        assert!(hant.contains("switches/@0/reset: 0"));

        let removed = build_patched_grammar_yaml(Some(&hant), None);
        assert!(!removed.contains("grammar/language"));
        assert!(removed.contains("switches/@0/reset: 0"));

        let fresh = build_patched_grammar_yaml(None, Some("wanxiang-lts-zh-hans"));
        let empty = build_patched_grammar_yaml(Some(&fresh), None);
        assert!(empty.is_empty());
    }

    #[test]
    fn detect_grammar_without_comment_markers_and_heal_misplaced() {
        let base = std::env::temp_dir().join(format!(
            "echoime_models_heal_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let rime_dir = base.join("Rime");
        let models_root = base.join("models");
        fs::create_dir_all(&rime_dir).unwrap();
        fs::create_dir_all(&models_root).unwrap();

        let patched = build_patched_grammar_yaml(None, Some("wanxiang-lts-zh-hans"));
        fs::write(rime_dir.join(CUSTOM_YAML_NAME), patched).unwrap();
        assert_eq!(
            detect_active_grammar_language(&rime_dir).as_deref(),
            Some("wanxiang-lts-zh-hans")
        );

        let wrong_gram = models_root.join("wanxiang-lts-zh-hans.gram");
        fs::write(&wrong_gram, vec![0u8; 1024 * 1024 + 16]).unwrap();
        let healed = heal_misplaced_downloads(&rime_dir, &models_root);
        assert_eq!(healed.len(), 1);
        assert!(rime_dir.join("wanxiang-lts-zh-hans.gram").is_file());
        assert!(!wrong_gram.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn mirror_prefix_rewrites_cleanly() {
        let raw = "https://github.com/amzxyz/RIME-LMDG/releases/download/LTS/wanxiang-lts-zh-hans.gram";
        assert_eq!(resolve_download_url(raw, ""), raw);
        assert_eq!(resolve_download_url(raw, "not-a-url"), raw);
        assert_eq!(
            resolve_download_url(raw, "https://mirror.example.com"),
            format!("https://mirror.example.com/{raw}")
        );
        assert_eq!(
            resolve_download_url(&format!("https://mirror.example.com/{raw}"), "https://mirror.example.com/"),
            format!("https://mirror.example.com/{raw}")
        );
    }

    #[test]
    fn tar_entry_validation_blocks_traversal() {
        assert!(validate_tar_entries(
            "-rw-r--r-- 0/0 123 2026-01-01 00:00 model/tokens.txt\ndrwxr-xr-x 0/0 0 2026-01-01 00:00 model/\n"
        )
        .is_ok());
        assert!(validate_tar_entries("../evil.txt\n").is_err());
        assert!(validate_tar_entries("a/../../evil.txt\n").is_err());
        assert!(validate_tar_entries("/etc/passwd\n").is_err());
        assert!(validate_tar_entries("C:\\Windows\\evil.dll\n").is_err());
        assert!(validate_tar_entries(
            "lrwxrwxrwx 0/0 0 2026-01-01 00:00 model/link -> /etc/passwd\n"
        )
        .is_err());
        assert!(validate_tar_entries(
            "-rw-r--r-- 0/0 123 2026-01-01 00:00 ../evil dir/tokens.txt\n"
        )
        .is_err());
        assert!(validate_tar_entries(
            "-rw-r--r--  0 0      0       123 Jan  1 00:00 ../evil dir/tokens.txt\n"
        )
        .is_err());
        assert!(validate_tar_entries(
            "-rw-r--r--  0 0      0       123 Jan  1 00:00 model dir/tokens.txt\n"
        )
        .is_ok());
    }
}
