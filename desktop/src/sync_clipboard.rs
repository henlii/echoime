/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::{DEFAULT_AUTO_SYNC_MAX_BYTES, MAX_MANUAL_DOWNLOAD_BYTES};
use crate::failover::{EndpointConfig, EndpointFailover, SyncError};
use crate::hash::{hash_file_from_content_hash, hash_text, sha256_hex_upper_bytes, sha256_hex_upper_file};
use reqwest::blocking::{Body, Client};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use url::Url;

pub const TYPE_TEXT: &str = "Text";
pub const TYPE_IMAGE: &str = "Image";
pub const TYPE_FILE: &str = "File";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncClipboardPayload {
    #[serde(rename = "type", alias = "Type", default = "default_type_text")]
    pub item_type: String,
    #[serde(rename = "text", alias = "Clipboard", default)]
    pub text: String,
    #[serde(default)]
    pub hash: String,
    #[serde(rename = "hasData", default)]
    pub has_data: bool,
    #[serde(rename = "dataName", alias = "File", default)]
    pub data_name: String,
    #[serde(default)]
    pub size: u64,
}

fn default_type_text() -> String {
    TYPE_TEXT.to_string()
}

impl SyncClipboardPayload {
    pub fn is_text(&self) -> bool {
        self.item_type.eq_ignore_ascii_case(TYPE_TEXT)
    }
    pub fn is_image(&self) -> bool {
        self.item_type.eq_ignore_ascii_case(TYPE_IMAGE)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingLargeAttachment {
    pub data_name: String,
    pub item_type: String,
    pub size: u64,
    pub hash: String,
    pub detected_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedAttachment {
    pub file_name: String,
    pub local_path: String,
    pub size: u64,
    pub is_image: bool,
    pub hash: String,
    pub updated_at_ms: u64,
}

#[derive(Debug)]
pub enum PullOutcome {
    NotModified {
        etag: Option<String>,
        endpoint: String,
        used_backup: bool,
    },
    Empty {
        endpoint: String,
        used_backup: bool,
    },
    Text {
        text: String,
        hash: String,
        etag: Option<String>,
        endpoint: String,
        used_backup: bool,
    },
    Attachment {
        payload: SyncClipboardPayload,
        local_file: PathBuf,
        hash: String,
        etag: Option<String>,
        endpoint: String,
        used_backup: bool,
    },
    SkippedByHash {
        hash: String,
        etag: Option<String>,
        endpoint: String,
        used_backup: bool,
    },
    SkippedOversize {
        pending: PendingLargeAttachment,
        etag: Option<String>,
        endpoint: String,
        used_backup: bool,
    },
}

#[derive(Debug, Clone)]
pub struct PushOutcome {
    pub hash: String,
    pub endpoint: String,
    pub used_backup: bool,
}

pub struct SyncClipboardClient {
    failover: EndpointFailover,
    http: Client,
    transfer_http: Client,
    auto_max_bytes: u64,
}

impl SyncClipboardClient {
    pub fn new(config: EndpointConfig, auto_max_bytes: u64) -> Result<Self, SyncError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|e| SyncError::NonRetryable(format!("初始化 HTTP 客户端失败：{e}")))?;
        let transfer_http = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(180))
            .build()
            .map_err(|e| SyncError::NonRetryable(format!("初始化传输客户端失败：{e}")))?;
        let cap = if auto_max_bytes == 0 {
            DEFAULT_AUTO_SYNC_MAX_BYTES
        } else {
            auto_max_bytes
        };
        Ok(Self {
            failover: EndpointFailover::new(config),
            http,
            transfer_http,
            auto_max_bytes: cap,
        })
    }

    fn build_json_url(base: &str) -> Result<Url, SyncError> {
        let mut s = base.trim().to_string();
        if !s.ends_with('/') {
            s.push('/');
        }
        Url::parse(&s)
            .and_then(|u| u.join("SyncClipboard.json"))
            .map_err(|e| SyncError::NonRetryable(format!("SyncClipboard 地址无效：{e}")))
    }

    fn build_file_url(base: &str, data_name: &str) -> Result<Url, SyncError> {
        let mut s = base.trim().to_string();
        if !s.ends_with('/') {
            s.push('/');
        }
        let mut url = Url::parse(&s)
            .map_err(|e| SyncError::NonRetryable(format!("SyncClipboard 地址无效：{e}")))?;
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|_| SyncError::NonRetryable("SyncClipboard 地址不支持路径拼接".to_string()))?;
            segs.pop_if_empty();
            segs.push("file");
            segs.push(data_name);
        }
        Ok(url)
    }

    fn apply_auth(
        &self,
        builder: reqwest::blocking::RequestBuilder,
    ) -> reqwest::blocking::RequestBuilder {
        if let Some(auth) = self.failover.config().basic_auth_header() {
            builder.header("Authorization", auth)
        } else {
            builder
        }
    }

    pub fn test_connection(&self) -> Result<(String, bool, u16), SyncError> {
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_json_url(base)?;
                self.apply_auth(self.http.get(url))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200 | 404 => Ok((endpoint.to_string(), used_backup, code)),
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "认证失败（HTTP {code}），请检查用户名与密码"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!("连接失败（HTTP {code}）"))),
                    _ => Err(SyncError::Retryable(format!("连接失败（HTTP {code}）"))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn push_text(&self, text: &str) -> Result<PushOutcome, SyncError> {
        let bytes = text.as_bytes();
        if bytes.len() as u64 > self.auto_max_bytes {
            return Err(SyncError::NonRetryable("文本超过 10 MB 剪贴板自动同步上限".to_string()));
        }
        let hash = sha256_hex_upper_bytes(bytes);
        let payload = SyncClipboardPayload {
            item_type: TYPE_TEXT.to_string(),
            text: text.to_string(),
            hash: hash.clone(),
            has_data: false,
            data_name: String::new(),
            size: bytes.len() as u64,
        };
        let body = serde_json::to_vec(&payload)
            .map_err(|e| SyncError::NonRetryable(format!("序列化失败：{e}")))?;
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_json_url(base)?;
                self.apply_auth(self.http.put(url))
                    .header("Content-Type", "application/json; charset=utf-8")
                    .body(body.clone())
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200..=299 => Ok(PushOutcome {
                        hash: hash.clone(),
                        endpoint: endpoint.to_string(),
                        used_backup,
                    }),
                    401 | 403 => Err(SyncError::NonRetryable(format!("认证失败（HTTP {code}）"))),
                    400..=499 => Err(SyncError::NonRetryable(format!("推送失败（HTTP {code}）"))),
                    _ => Err(SyncError::Retryable(format!("推送失败（HTTP {code}）"))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn push_file(
        &self,
        file_name: &str,
        local_path: &Path,
        is_image: bool,
    ) -> Result<PushOutcome, SyncError> {
        let meta = fs::metadata(local_path)
            .map_err(|e| SyncError::NonRetryable(format!("读取文件失败：{e}")))?;
        let size = meta.len();
        if size > self.auto_max_bytes {
            return Err(SyncError::NonRetryable("文件超过 10 MB 剪贴板自动同步上限".to_string()));
        }
        let safe_name = sanitize_attachment_name(file_name);
        let content_hash = sha256_hex_upper_file(local_path)
            .map_err(|e| SyncError::NonRetryable(format!("计算文件哈希失败：{e}")))?;
        let combined_hash = hash_file_from_content_hash(&safe_name, &content_hash);

        // 1) PUT /file/<safe_name>
        let _ = self.failover.execute(
            |base| {
                let url = Self::build_file_url(base, &safe_name)?;
                let f = File::open(local_path)
                    .map_err(|e| SyncError::NonRetryable(format!("打开本地文件失败：{e}")))?;
                self.apply_auth(self.transfer_http.put(url))
                    .header("Content-Type", "application/octet-stream")
                    .body(Body::sized(f, size))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, _, _| {
                let code = resp.status().as_u16();
                match code {
                    200..=299 => Ok(()),
                    401 | 403 => Err(SyncError::NonRetryable(format!("上传附件认证失败（HTTP {code}）"))),
                    400..=499 => Err(SyncError::NonRetryable(format!("上传附件失败（HTTP {code}）"))),
                    _ => Err(SyncError::Retryable(format!("上传附件失败（HTTP {code}）"))),
                }
            },
        )?;

        // 2) PUT /SyncClipboard.json
        let payload = SyncClipboardPayload {
            item_type: if is_image { TYPE_IMAGE } else { TYPE_FILE }.to_string(),
            text: safe_name.clone(),
            hash: combined_hash.clone(),
            has_data: true,
            data_name: safe_name,
            size,
        };
        let body = serde_json::to_vec(&payload)
            .map_err(|e| SyncError::NonRetryable(format!("序列化失败：{e}")))?;
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_json_url(base)?;
                self.apply_auth(self.http.put(url))
                    .header("Content-Type", "application/json; charset=utf-8")
                    .body(body.clone())
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200..=299 => Ok(PushOutcome {
                        hash: combined_hash.clone(),
                        endpoint: endpoint.to_string(),
                        used_backup,
                    }),
                    401 | 403 => Err(SyncError::NonRetryable(format!("认证失败（HTTP {code}）"))),
                    400..=499 => Err(SyncError::NonRetryable(format!("更新元数据失败（HTTP {code}）"))),
                    _ => Err(SyncError::Retryable(format!("更新元数据失败（HTTP {code}）"))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn pull(
        &self,
        last_etag: Option<&str>,
        download_files: bool,
        cache_dir: &Path,
        skip_hashes: &HashSet<String>,
        allow_oversize_manual: bool,
    ) -> Result<PullOutcome, SyncError> {
        let max_bytes = if allow_oversize_manual {
            MAX_MANUAL_DOWNLOAD_BYTES
        } else {
            self.auto_max_bytes
        };
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_json_url(base)?;
                let mut req = self.apply_auth(self.http.get(url));
                if let Some(etag) = last_etag {
                    if !etag.is_empty() && !allow_oversize_manual {
                        req = req.header("If-None-Match", etag);
                    }
                }
                req.send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                let etag = resp
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.to_string());
                match code {
                    304 => Ok(PullOutcome::NotModified {
                        etag: etag.or_else(|| last_etag.map(|s| s.to_string())),
                        endpoint: endpoint.to_string(),
                        used_backup,
                    }),
                    404 => Ok(PullOutcome::Empty {
                        endpoint: endpoint.to_string(),
                        used_backup,
                    }),
                    200 => {
                        let max_json = (max_bytes + 64 * 1024).max(2 * 1024 * 1024);
                        if let Some(cl) = resp.content_length() {
                            if cl > max_json && !allow_oversize_manual {
                                return Ok(PullOutcome::SkippedOversize {
                                    pending: PendingLargeAttachment {
                                        data_name: "SyncClipboard.json".to_string(),
                                        item_type: TYPE_TEXT.to_string(),
                                        size: cl,
                                        hash: hash_text(&format!("oversize-json|{}|{cl}", etag.as_deref().unwrap_or(""))),
                                        detected_at_ms: now_ms(),
                                    },
                                    etag,
                                    endpoint: endpoint.to_string(),
                                    used_backup,
                                });
                            }
                        }
                        let mut raw = Vec::new();
                        resp.take(max_json + 1)
                            .read_to_end(&mut raw)
                            .map_err(|e| SyncError::Retryable(format!("读取剪贴板响应失败：{e}")))?;
                        if raw.len() as u64 > max_json {
                            return Ok(PullOutcome::SkippedOversize {
                                pending: PendingLargeAttachment {
                                    data_name: "SyncClipboard.json".to_string(),
                                    item_type: TYPE_TEXT.to_string(),
                                    size: raw.len() as u64,
                                    hash: hash_text(&format!("oversize-json|{}", etag.as_deref().unwrap_or(""))),
                                    detected_at_ms: now_ms(),
                                },
                                etag,
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }
                        let text_body = String::from_utf8_lossy(&raw);
                        let cleaned = text_body.trim_start_matches('\u{FEFF}').trim();
                        if cleaned.is_empty() {
                            return Ok(PullOutcome::Empty {
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }
                        let payload: SyncClipboardPayload = serde_json::from_str(cleaned)
                            .map_err(|e| SyncError::NonRetryable(format!("解析 SyncClipboard.json 失败：{e}")))?;

                        if payload.is_text() && !payload.has_data {
                            let effective = if payload.hash.is_empty() {
                                hash_text(&payload.text)
                            } else {
                                payload.hash.to_ascii_uppercase()
                            };
                            if skip_hashes.contains(&effective) {
                                return Ok(PullOutcome::SkippedByHash {
                                    hash: effective,
                                    etag,
                                    endpoint: endpoint.to_string(),
                                    used_backup,
                                });
                            }
                            if payload.text.len() as u64 > max_bytes && !allow_oversize_manual {
                                return Ok(PullOutcome::SkippedOversize {
                                    pending: PendingLargeAttachment {
                                        data_name: "text.txt".to_string(),
                                        item_type: TYPE_TEXT.to_string(),
                                        size: payload.text.len() as u64,
                                        hash: effective,
                                        detected_at_ms: now_ms(),
                                    },
                                    etag,
                                    endpoint: endpoint.to_string(),
                                    used_backup,
                                });
                            }
                            return Ok(PullOutcome::Text {
                                text: payload.text,
                                hash: effective,
                                etag,
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }

                        // Attachment (Image / File)
                        let data_name = if !payload.data_name.is_empty() {
                            payload.data_name.clone()
                        } else {
                            payload.text.clone()
                        };
                        if data_name.is_empty() {
                            return Ok(PullOutcome::Empty {
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }
                        let meta_hash = if !payload.hash.is_empty() {
                            payload.hash.to_ascii_uppercase()
                        } else {
                            hash_text(&format!("meta|{}|{}|{}", data_name, payload.size, etag.as_deref().unwrap_or("")))
                        };
                        if !allow_oversize_manual && skip_hashes.contains(&meta_hash) {
                            return Ok(PullOutcome::SkippedByHash {
                                hash: meta_hash,
                                etag,
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }
                        if payload.size > max_bytes && !allow_oversize_manual {
                            return Ok(PullOutcome::SkippedOversize {
                                pending: PendingLargeAttachment {
                                    data_name,
                                    item_type: payload.item_type.clone(),
                                    size: payload.size,
                                    hash: meta_hash,
                                    detected_at_ms: now_ms(),
                                },
                                etag,
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }
                        if !download_files && !allow_oversize_manual {
                            return Ok(PullOutcome::SkippedByHash {
                                hash: meta_hash,
                                etag,
                                endpoint: endpoint.to_string(),
                                used_backup,
                            });
                        }

                        // Stream attachment directly from same endpoint
                        let file_url = Self::build_file_url(endpoint, &data_name)?;
                        let mut file_resp = self
                            .apply_auth(self.transfer_http.get(file_url))
                            .send()
                            .map_err(|e| SyncError::Retryable(format!("下载附件失败：{e}")))?;
                        let fcode = file_resp.status().as_u16();
                        if fcode != 200 {
                            return Err(SyncError::Retryable(format!("下载附件返回 HTTP {fcode}")));
                        }
                        if let Some(cl) = file_resp.content_length() {
                            if cl > max_bytes && !allow_oversize_manual {
                                return Ok(PullOutcome::SkippedOversize {
                                    pending: PendingLargeAttachment {
                                        data_name,
                                        item_type: payload.item_type.clone(),
                                        size: cl,
                                        hash: meta_hash,
                                        detected_at_ms: now_ms(),
                                    },
                                    etag,
                                    endpoint: endpoint.to_string(),
                                    used_backup,
                                });
                            }
                        }

                        fs::create_dir_all(cache_dir)
                            .map_err(|e| SyncError::NonRetryable(format!("创建缓存目录失败：{e}")))?;
                        let safe_name = sanitize_attachment_name(&data_name);
                        let tmp_path = cache_dir.join(format!(".tmp_{}", now_ms()));
                        let mut out_file = File::create(&tmp_path)
                            .map_err(|e| SyncError::NonRetryable(format!("创建临时文件失败：{e}")))?;
                        let mut total = 0u64;
                        let mut buf = [0u8; 32 * 1024];
                        loop {
                            let n = file_resp.read(&mut buf).map_err(|e| {
                                let _ = fs::remove_file(&tmp_path);
                                SyncError::Retryable(format!("读取附件流失败：{e}"))
                            })?;
                            if n == 0 {
                                break;
                            }
                            total += n as u64;
                            if total > max_bytes {
                                let _ = fs::remove_file(&tmp_path);
                                if !allow_oversize_manual {
                                    return Ok(PullOutcome::SkippedOversize {
                                        pending: PendingLargeAttachment {
                                            data_name,
                                            item_type: payload.item_type.clone(),
                                            size: total,
                                            hash: meta_hash,
                                            detected_at_ms: now_ms(),
                                        },
                                        etag,
                                        endpoint: endpoint.to_string(),
                                        used_backup,
                                    });
                                }
                                return Err(SyncError::NonRetryable("附件超过 100 MB 手动下载上限".to_string()));
                            }
                            out_file.write_all(&buf[..n]).map_err(|e| {
                                let _ = fs::remove_file(&tmp_path);
                                SyncError::NonRetryable(format!("写入缓存失败：{e}"))
                            })?;
                        }
                        out_file.flush().ok();
                        drop(out_file);

                        // Evict older cached files so only 1 latest attachment stays on disk
                        if let Ok(entries) = fs::read_dir(cache_dir) {
                            for entry in entries.flatten() {
                                let p = entry.path();
                                if p != tmp_path && p.is_file() {
                                    let _ = fs::remove_file(&p);
                                }
                            }
                        }
                        let final_path = cache_dir.join(&safe_name);
                        fs::rename(&tmp_path, &final_path).map_err(|e| {
                            let _ = fs::remove_file(&tmp_path);
                            SyncError::NonRetryable(format!("落盘失败：{e}"))
                        })?;

                        let computed_hash = if !payload.hash.is_empty() {
                            payload.hash.to_ascii_uppercase()
                        } else {
                            let csha = sha256_hex_upper_file(&final_path).unwrap_or_default();
                            hash_file_from_content_hash(&safe_name, &csha)
                        };

                        Ok(PullOutcome::Attachment {
                            payload,
                            local_file: final_path,
                            hash: computed_hash,
                            etag,
                            endpoint: endpoint.to_string(),
                            used_backup,
                        })
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!("认证失败（HTTP {code}）"))),
                    400..=499 => Err(SyncError::NonRetryable(format!("拉取失败（HTTP {code}）"))),
                    _ => Err(SyncError::Retryable(format!("拉取失败（HTTP {code}）"))),
                }
            },
        )?;
        Ok(attempt.value)
    }
}

pub fn sanitize_attachment_name(raw: &str) -> String {
    let base = raw
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("file.bin");
    let mut cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    cleaned = cleaned.trim().trim_matches('.').to_string();
    if cleaned.is_empty() {
        return "file.bin".to_string();
    }
    truncate_utf8_filename(&cleaned, 180)
}

pub fn truncate_utf8_filename(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(idx) if idx > 0 && name.len() - idx <= 16 => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    };
    let budget = max_bytes.saturating_sub(ext.len());
    let mut end = 0;
    for (i, ch) in stem.char_indices() {
        if i + ch.len_utf8() > budget {
            break;
        }
        end = i + ch.len_utf8();
    }
    format!("{}{}", &stem[..end], ext)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_both_pascal_and_camel_case_json() {
        let legacy = r#"{"Type":"Text","Clipboard":"你好","hash":"ABC","File":""}"#;
        let p1: SyncClipboardPayload = serde_json::from_str(legacy).unwrap();
        assert!(p1.is_text());
        assert_eq!(p1.text, "你好");

        let modern = r#"{"type":"Image","text":"pic.png","hasData":true,"dataName":"pic.png","size":1234,"hash":"DEF"}"#;
        let p2: SyncClipboardPayload = serde_json::from_str(modern).unwrap();
        assert!(p2.is_image());
        assert!(p2.has_data);
        assert_eq!(p2.data_name, "pic.png");
        assert_eq!(p2.size, 1234);
    }

    #[test]
    fn sanitizes_traversal_and_long_utf8_names() {
        assert_eq!(sanitize_attachment_name("../../evil:name?.txt"), "evil_name_.txt");
        let long_cn = format!("{}.pdf", "测试文件名".repeat(30));
        let truncated = sanitize_attachment_name(&long_cn);
        assert!(truncated.len() <= 180);
        assert!(truncated.ends_with(".pdf"));
    }
}
