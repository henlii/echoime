/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 *
 * EchoIME 分类词库管理与自动更新：
 * - 拉取滚动发布的 dict-manifest.json（支持 GitHub 镜像前缀与自定义源）
 * - 按需下载/启用分类词库，SHA-256 校验后原子落盘
 * - 合并已启用分类包到 `<user_dir>/extra_dicts.tsv` 并通知 WowType 毫秒级热重载，不污染 user.tsv
 */
use crate::config::{data_dir, AppConfig};
use crate::models::resolve_download_url;
use crate::state::AppState;
use crate::sync_clipboard::now_ms;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const MAX_DICT_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DICT_PACK_BYTES: u64 = 64 * 1024 * 1024;

static DICT_OP_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn dict_op_lock() -> &'static Mutex<()> {
    DICT_OP_LOCK.get_or_init(|| Mutex::new(()))
}

pub const DEFAULT_DICT_MANIFEST_URL: &str =
    "https://github.com/henlii/echoime/releases/download/dict-packs-latest/dict-manifest.json";

pub const DICT_CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictPackMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default_enabled: bool,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub word_count: usize,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictManifest {
    #[serde(default = "default_schema_v1")]
    pub schema_version: u32,
    #[serde(default)]
    pub release_tag: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub last_category_added_at: String,
    #[serde(default)]
    pub packs: Vec<DictPackMeta>,
}

fn default_schema_v1() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictPackView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub installed: bool,
    pub downloading: bool,
    pub default_enabled: bool,
    pub word_count: usize,
    pub size: u64,
    pub version: String,
    pub updated_at: String,
}

pub fn dict_packs_root() -> PathBuf {
    data_dir().join("dict-packs")
}

pub fn cached_manifest_path() -> PathBuf {
    dict_packs_root().join("manifest.json")
}

pub fn pack_file_path(pack_id: &str) -> PathBuf {
    let safe: String = pack_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    dict_packs_root().join("packs").join(format!("{safe}.tsv"))
}

pub fn effective_manifest_url(cfg: &AppConfig) -> String {
    let custom = cfg.dict_manifest_url.trim();
    if custom.is_empty() {
        DEFAULT_DICT_MANIFEST_URL.to_string()
    } else {
        custom.to_string()
    }
}

pub fn seed_manifest() -> DictManifest {
    let base = "https://github.com/henlii/echoime/releases/download/dict-packs-latest";
    let mk = |id: &str, name: &str, desc: &str, default_enabled: bool| DictPackMeta {
        id: id.to_string(),
        name: name.to_string(),
        description: desc.to_string(),
        default_enabled,
        version: String::new(),
        updated_at: String::new(),
        word_count: 0,
        size: 0,
        sha256: String::new(),
        url: format!("{base}/{id}.tsv"),
    };
    DictManifest {
        schema_version: 1,
        release_tag: "dict-packs-latest".to_string(),
        updated_at: String::new(),
        last_category_added_at: String::new(),
        packs: vec![
            mk(
                "daily_chat",
                "日常口语与常用语",
                "日常聊天回应、生活出行、外卖网购、数码软件与职场沟通高频口语短语",
                true,
            ),
            mk("hotwords", "网络热词与新词", "近期流行网络热词、AI 与科技新词，每周自动整理", true),
            mk("tech_it", "科技与开发", "计算机、软件工程、互联网与开发常用术语", false),
            mk("finance", "财经与商业", "金融、证券、财会与商业职场高频词汇", false),
            mk("medical", "医学与健康", "临床医学、常见疾病、药品与健康词汇", false),
            mk("law", "法律与政务", "法律法规、司法诉讼与政务公文常用词", false),
            mk("idiom_poetry", "成语诗词与文史", "成语典故、古诗词名句与历史人物词汇", false),
            mk("life_travel", "地名与美食", "全国地名、景点与各地特色美食词汇", false),
        ],
    }
}

pub fn load_cached_manifest() -> DictManifest {
    let seed = seed_manifest();
    let path = cached_manifest_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut m) = serde_json::from_str::<DictManifest>(&raw) {
            if !m.packs.is_empty() {
                // 补齐本地内置清单新增的默认分类，避免云端清单尚未刷新前界面不可见
                let existing: HashSet<String> = m.packs.iter().map(|p| p.id.clone()).collect();
                let mut missing: Vec<DictPackMeta> = seed
                    .packs
                    .into_iter()
                    .filter(|p| !existing.contains(&p.id))
                    .collect();
                if !missing.is_empty() {
                    missing.extend(m.packs);
                    m.packs = missing;
                }
                return m;
            }
        }
    }
    seed
}

fn find_bundled_seed_pack(pack_id: &str) -> Option<PathBuf> {
    let safe: String = pack_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let file_name = format!("{safe}.tsv");
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join("wowtype-data").join("seed-packs").join(&file_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    for rel in [
        format!("desktop/runtime/wowtype-data/seed-packs/{file_name}"),
        format!("runtime/wowtype-data/seed-packs/{file_name}"),
    ] {
        let p = PathBuf::from(rel);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 首次启动或升级后，将安装包随带的预置分类词库（如 `daily_chat`）初始化到本地 `packs/` 目录，
/// 仅在目标文件尚不存在时复制，绝不覆盖后续云端热更新下载的新版本；随后立即重建并热重载 `extra_dicts.tsv`。
pub fn ensure_bundled_seed_packs(state: &Arc<AppState>) {
    let seed = seed_manifest();
    let enabled_ids = {
        let mut cfg = state.config.write().unwrap();
        if merge_discovered_categories(&mut cfg, &seed) {
            let _ = cfg.save_atomic(&state.config_path);
        }
        cfg.enabled_dict_packs.clone()
    };

    let mut seeded_any = false;
    for id in &enabled_ids {
        let dst = pack_file_path(id);
        if !dst.is_file() {
            if let Some(src) = find_bundled_seed_pack(id) {
                if let Ok(bytes) = fs::read(&src) {
                    if write_atomic(&dst, &bytes).is_ok() {
                        seeded_any = true;
                        state.log(format!("已初始化预置分类词库：{id}"));
                    }
                }
            }
        }
    }

    let need_rebuild = seeded_any
        || state
            .builtin_ime
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|h| !h.wowtype_dir().join("extra_dicts.tsv").is_file());
    if need_rebuild {
        if let Ok(loaded) = rebuild_active_extra_dicts(state) {
            if loaded > 0 {
                state.log(format!("启动已载入分类词库：{loaded} 条扩展词"));
            }
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::config::write_bytes_atomic(path, bytes)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn is_valid_sha256_hex(s: &str) -> bool {
    let t = s.trim();
    t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

fn file_matches_sha256(path: &Path, expected_sha: &str) -> bool {
    if !path.is_file() || !is_valid_sha256_hex(expected_sha) {
        return false;
    }
    fs::read(path)
        .map(|b| sha256_hex(&b).eq_ignore_ascii_case(expected_sha.trim()))
        .unwrap_or(false)
}

pub fn list_pack_views(cfg: &AppConfig, downloading_id: Option<&str>) -> Vec<DictPackView> {
    let manifest = load_cached_manifest();
    let enabled_set: HashSet<&str> = cfg.enabled_dict_packs.iter().map(|s| s.as_str()).collect();
    manifest
        .packs
        .into_iter()
        .map(|p| {
            let installed = pack_file_path(&p.id).is_file();
            let downloading = downloading_id == Some(p.id.as_str());
            DictPackView {
                enabled: enabled_set.contains(p.id.as_str()),
                installed,
                downloading,
                default_enabled: p.default_enabled,
                id: p.id,
                name: p.name,
                description: p.description,
                word_count: p.word_count,
                size: p.size,
                version: p.version,
                updated_at: p.updated_at,
            }
        })
        .collect()
}

/// 将清单中新增的分类登记到 `known_dict_pack_ids`；若为默认开启分类，首次发现时自动启用。
pub fn merge_discovered_categories(cfg: &mut AppConfig, manifest: &DictManifest) -> bool {
    let mut changed = false;
    for pack in &manifest.packs {
        if !cfg.known_dict_pack_ids.iter().any(|id| id == &pack.id) {
            cfg.known_dict_pack_ids.push(pack.id.clone());
            changed = true;
            if pack.default_enabled && !cfg.enabled_dict_packs.iter().any(|id| id == &pack.id) {
                cfg.enabled_dict_packs.push(pack.id.clone());
            }
        }
    }
    changed
}

/// 合并已启用且已安装的分类包到 `<target_extra_tsv>`（原子替换）。
pub fn merge_enabled_packs_to_file(
    enabled_ids: &[String],
    packs_dir: &Path,
    target_extra_tsv: &Path,
) -> Result<usize, String> {
    let mut combined = String::from("# EchoIME active categorized dictionaries (auto-generated)\n");
    let mut file_count = 0usize;
    for id in enabled_ids {
        let safe: String = id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let p = packs_dir.join(format!("{safe}.tsv"));
        if p.is_file() {
            if let Ok(content) = fs::read_to_string(&p) {
                combined.push_str(&content);
                if !combined.ends_with('\n') {
                    combined.push('\n');
                }
                file_count += 1;
            }
        }
    }
    write_atomic(target_extra_tsv, combined.as_bytes())?;
    Ok(file_count)
}

pub fn rebuild_active_extra_dicts(state: &Arc<AppState>) -> Result<usize, String> {
    let enabled = state.config.read().unwrap().enabled_dict_packs.clone();
    let builtin = state.builtin_ime.read().unwrap().clone();
    let Some(handle) = builtin else {
        return Ok(0);
    };
    let target = handle.wowtype_dir().join("extra_dicts.tsv");
    let packs_dir = dict_packs_root().join("packs");
    let _ = merge_enabled_packs_to_file(&enabled, &packs_dir, &target)?;
    handle.reload_extra_dicts()
}

fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(25))
        .user_agent("EchoIME-Desktop/dict-packs")
        .build()
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

fn read_response_limited(
    mut resp: reqwest::blocking::Response,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>, String> {
    if let Some(cl) = resp.content_length() {
        if cl > max_bytes {
            return Err(format!("{label} 超过体积安全上限"));
        }
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("读取 {label} 响应失败: {e}"))?;
        if n == 0 {
            break;
        }
        if (out.len() as u64).saturating_add(n as u64) > max_bytes {
            return Err(format!("{label} 超过体积安全上限"));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

fn download_pack_bytes(
    client: &Client,
    pack: &DictPackMeta,
    mirror_prefix: &str,
) -> Result<Vec<u8>, String> {
    if pack.url.trim().is_empty() {
        return Err(format!("分类 {} 缺少下载地址", pack.id));
    }
    if !is_valid_sha256_hex(&pack.sha256) {
        return Err(format!("{} 缺少有效的 SHA-256 校验值，已拒绝下载", pack.name));
    }
    let url = resolve_download_url(&pack.url, mirror_prefix);
    let resp = client
        .get(&url)
        .send()
        .map_err(|e| format!("下载 {} 失败: {e}", pack.name))?;
    if !resp.status().is_success() {
        return Err(format!("下载 {} 返回 HTTP {}", pack.name, resp.status().as_u16()));
    }
    let bytes = read_response_limited(resp, MAX_DICT_PACK_BYTES, &pack.name)?;
    let actual = sha256_hex(&bytes);
    if !actual.eq_ignore_ascii_case(pack.sha256.trim()) {
        return Err(format!("{} 校验失败（SHA-256 不匹配）", pack.name));
    }
    Ok(bytes)
}

pub fn sync_dict_packs(state: &Arc<AppState>, force: bool) -> Result<String, String> {
    let cfg = state.config.read().unwrap().clone();
    if cfg.offline_privacy_mode {
        let msg = "已开启单机纯离线隐私模式，跳过分类词库联网更新".to_string();
        if force {
            *state.dict_status.write().unwrap() = msg.clone();
        }
        return Ok(msg);
    }
    let _op_guard = dict_op_lock()
        .lock()
        .map_err(|_| "分类词库操作锁异常".to_string())?;
    if state
        .dict_syncing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok("分类词库正在检查更新中".to_string());
    }

    let result = (|| -> Result<String, String> {
        let client = build_http_client()?;
        let raw_url = effective_manifest_url(&cfg);
        let url = resolve_download_url(&raw_url, &cfg.model_mirror_prefix);
        let resp = client
            .get(&url)
            .send()
            .map_err(|e| format!("拉取词库清单失败: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("拉取词库清单返回 HTTP {}", resp.status().as_u16()));
        }
        let body = read_response_limited(resp, MAX_DICT_MANIFEST_BYTES, "词库清单")?;
        let manifest: DictManifest = serde_json::from_slice(&body)
            .map_err(|e| format!("解析词库清单失败: {e}"))?;
        write_atomic(&cached_manifest_path(), &body)?;

        let enabled_ids = {
            let mut c = state.config.write().unwrap();
            let _ = merge_discovered_categories(&mut c, &manifest);
            c.last_dict_check_ms = now_ms();
            let _ = c.save_atomic(&state.config_path);
            c.enabled_dict_packs.clone()
        };

        let mut updated_count = 0usize;
        for pack in &manifest.packs {
            if !enabled_ids.iter().any(|id| id == &pack.id) {
                continue;
            }
            let local_path = pack_file_path(&pack.id);
            if !force && file_matches_sha256(&local_path, &pack.sha256) {
                continue;
            }
            *state.dict_downloading_id.write().unwrap() = Some(pack.id.clone());
            let dl_res = download_pack_bytes(&client, pack, &cfg.model_mirror_prefix);
            *state.dict_downloading_id.write().unwrap() = None;
            let bytes = dl_res?;
            write_atomic(&local_path, &bytes)?;
            updated_count += 1;
        }

        let loaded = rebuild_active_extra_dicts(state)?;
        let msg = if updated_count > 0 {
            format!("已更新 {updated_count} 个分类词库，当前生效 {loaded} 条扩展词")
        } else {
            format!("分类词库已是最新（共 {} 个可选分类，当前生效 {loaded} 条扩展词）", manifest.packs.len())
        };
        *state.dict_status.write().unwrap() = msg.clone();
        Ok(msg)
    })();

    *state.dict_downloading_id.write().unwrap() = None;
    state.dict_syncing.store(false, Ordering::SeqCst);
    if let Err(ref err) = result {
        *state.dict_status.write().unwrap() = format!("更新失败：{err}");
    }
    result
}

pub fn toggle_dict_pack(state: &Arc<AppState>, pack_id: &str, enabled: bool) -> Result<String, String> {
    let _op_guard = dict_op_lock()
        .lock()
        .map_err(|_| "分类词库操作锁异常".to_string())?;
    let (offline, mirror) = {
        let c = state.config.read().unwrap();
        (c.offline_privacy_mode, c.model_mirror_prefix.clone())
    };

    if enabled {
        let local_path = pack_file_path(pack_id);
        if !local_path.is_file() {
            if offline {
                return Err("离线隐私模式已开启，无法下载新分类词库".to_string());
            }
            let manifest = load_cached_manifest();
            let pack = manifest
                .packs
                .into_iter()
                .find(|p| p.id == pack_id)
                .ok_or_else(|| format!("未找到分类词库：{pack_id}"))?;
            let client = build_http_client()?;
            *state.dict_downloading_id.write().unwrap() = Some(pack.id.clone());
            let dl_res = download_pack_bytes(&client, &pack, &mirror);
            *state.dict_downloading_id.write().unwrap() = None;
            let bytes = dl_res?;
            write_atomic(&local_path, &bytes)?;
        }
    }

    {
        let mut c = state.config.write().unwrap();
        if !c.known_dict_pack_ids.iter().any(|id| id == pack_id) {
            c.known_dict_pack_ids.push(pack_id.to_string());
        }
        if enabled {
            if !c.enabled_dict_packs.iter().any(|id| id == pack_id) {
                c.enabled_dict_packs.push(pack_id.to_string());
            }
        } else {
            c.enabled_dict_packs.retain(|id| id != pack_id);
        }
        let _ = c.save_atomic(&state.config_path);
    }

    let loaded = rebuild_active_extra_dicts(state)?;
    let msg = if enabled {
        format!("已启用分类词库，当前生效 {loaded} 条扩展词")
    } else {
        format!("已关闭分类词库，当前生效 {loaded} 条扩展词")
    };
    *state.dict_status.write().unwrap() = msg.clone();
    Ok(msg)
}

pub fn should_auto_check_now(cfg: &AppConfig) -> bool {
    if !cfg.dict_auto_update || cfg.offline_privacy_mode {
        return false;
    }
    let any_missing = cfg
        .enabled_dict_packs
        .iter()
        .any(|id| !pack_file_path(id).is_file());
    if any_missing {
        return true;
    }
    now_ms().saturating_sub(cfg.last_dict_check_ms) >= DICT_CHECK_INTERVAL_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_discovered_categories_preserves_manual_opt_out() {
        let mut cfg = AppConfig::default();
        // 用户手动关闭了 hotwords
        cfg.enabled_dict_packs.clear();
        let manifest = seed_manifest();
        merge_discovered_categories(&mut cfg, &manifest);
        // hotwords 已在 known_dict_pack_ids 中，不应被强行重新开启
        assert!(!cfg.enabled_dict_packs.iter().any(|id| id == "hotwords"));
        assert!(cfg.known_dict_pack_ids.iter().any(|id| id == "tech_it"));
    }

    #[test]
    fn merge_enabled_packs_writes_combined_tsv() {
        let tmp = std::env::temp_dir().join(format!("echoime_dict_merge_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let packs_dir = tmp.join("packs");
        fs::create_dir_all(&packs_dir).unwrap();
        fs::write(packs_dir.join("hotwords.tsv"), "xian yan bao\t显眼包\t30000\n").unwrap();
        fs::write(packs_dir.join("tech_it.tsv"), "da mo xing\t大模型\t10000\n").unwrap();

        let out = tmp.join("extra_dicts.tsv");
        let n = merge_enabled_packs_to_file(
            &["hotwords".to_string()],
            &packs_dir,
            &out,
        )
        .unwrap();
        assert_eq!(n, 1);
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("显眼包"));
        assert!(!text.contains("大模型"));
        let _ = fs::remove_dir_all(&tmp);
    }
}
