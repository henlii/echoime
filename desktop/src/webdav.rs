/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::failover::{EndpointConfig, EndpointFailover, SyncError};
use quick_xml::events::Event;
use quick_xml::Reader;
use reqwest::blocking::{Body, Client};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavEntry {
    pub name: String,
    pub href: String,
    pub is_directory: bool,
    pub content_length: i64,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EndpointMeta {
    pub endpoint: String,
    pub used_backup: bool,
    pub http_code: u16,
}

#[derive(Debug, Clone)]
pub struct PropfindResult {
    pub entries: Vec<WebDavEntry>,
    pub endpoint: String,
    pub used_backup: bool,
    pub http_code: u16,
}

pub struct WebDavClient {
    failover: EndpointFailover,
    http: Client,
    transfer_http: Client,
}

impl WebDavClient {
    pub fn new(config: EndpointConfig) -> Result<Self, SyncError> {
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
        Ok(Self {
            failover: EndpointFailover::new(config),
            http,
            transfer_http,
        })
    }

    pub fn build_url(base: &str, relative: &str, trailing_slash: bool) -> Result<Url, SyncError> {
        let mut base_str = base.trim().to_string();
        if !base_str.ends_with('/') {
            base_str.push('/');
        }
        let mut url = Url::parse(&base_str)
            .map_err(|e| SyncError::NonRetryable(format!("WebDAV 地址无效：{e}")))?;
        {
            let mut segs = url
                .path_segments_mut()
                .map_err(|_| SyncError::NonRetryable("WebDAV 地址不支持路径拼接".to_string()))?;
            segs.pop_if_empty();
            for seg in relative.split('/').filter(|s| !s.is_empty()) {
                if seg == "." || seg == ".." {
                    return Err(SyncError::NonRetryable("非法相对路径段".to_string()));
                }
                segs.push(seg);
            }
            if trailing_slash {
                segs.push("");
            }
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

    pub fn test_connection(&self) -> Result<EndpointMeta, SyncError> {
        let res = self.propfind("", "0")?;
        if res.http_code != 200 && res.http_code != 207 {
            return Err(SyncError::NonRetryable(format!(
                "远端 WebDAV 目录不存在或不可访问（HTTP {}）",
                res.http_code
            )));
        }
        Ok(EndpointMeta {
            endpoint: res.endpoint,
            used_backup: res.used_backup,
            http_code: res.http_code,
        })
    }

    pub fn mkcol(&self, relative_dir: &str) -> Result<EndpointMeta, SyncError> {
        let method = Method::from_bytes(b"MKCOL").unwrap();
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_dir, true)?;
                self.apply_auth(self.http.request(method.clone(), url))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200 | 201 | 204 | 301 | 302 | 308 | 405 => Ok(EndpointMeta {
                        endpoint: endpoint.to_string(),
                        used_backup,
                        http_code: code,
                    }),
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 认证失败（HTTP {code}），请检查用户名与密码"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV MKCOL {relative_dir} 失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV MKCOL {relative_dir} 失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn propfind(&self, relative_dir: &str, depth: &str) -> Result<PropfindResult, SyncError> {
        let method = Method::from_bytes(b"PROPFIND").unwrap();
        let body = r#"<?xml version="1.0" encoding="utf-8"?><D:propfind xmlns:D="DAV:"><D:allprop/></D:propfind>"#;
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_dir, true)?;
                self.apply_auth(self.http.request(method.clone(), url))
                    .header("Depth", depth)
                    .header("Content-Type", "application/xml; charset=utf-8")
                    .body(body)
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    404 => Ok(PropfindResult {
                        entries: Vec::new(),
                        endpoint: endpoint.to_string(),
                        used_backup,
                        http_code: 404,
                    }),
                    200 | 207 => {
                        let req_url = Self::build_url(endpoint, relative_dir, true)?;
                        let text = resp
                            .text()
                            .map_err(|e| SyncError::Retryable(format!("读取 PROPFIND 响应失败：{e}")))?;
                        let entries = parse_propfind_xml(&text, req_url.path());
                        Ok(PropfindResult {
                            entries,
                            endpoint: endpoint.to_string(),
                            used_backup,
                            http_code: code,
                        })
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 认证失败（HTTP {code}）"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV PROPFIND 失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV PROPFIND 失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn put_bytes(
        &self,
        relative_path: &str,
        bytes: &[u8],
        content_type: &str,
    ) -> Result<EndpointMeta, SyncError> {
        let payload = bytes.to_vec();
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_path, false)?;
                self.apply_auth(self.http.put(url))
                    .header("Content-Type", content_type)
                    .body(payload.clone())
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200..=299 => Ok(EndpointMeta {
                        endpoint: endpoint.to_string(),
                        used_backup,
                        http_code: code,
                    }),
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 上传认证失败（HTTP {code}）"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV PUT {relative_path} 失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV PUT {relative_path} 失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn put_file(&self, relative_path: &str, local_path: &Path) -> Result<EndpointMeta, SyncError> {
        let meta = fs::metadata(local_path)
            .map_err(|e| SyncError::NonRetryable(format!("读取本地文件失败：{e}")))?;
        let file_len = meta.len();
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_path, false)?;
                let file = File::open(local_path)
                    .map_err(|e| SyncError::NonRetryable(format!("打开本地文件失败：{e}")))?;
                self.apply_auth(self.transfer_http.put(url))
                    .header("Content-Type", "application/octet-stream")
                    .body(Body::sized(file, file_len))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200..=299 => Ok(EndpointMeta {
                        endpoint: endpoint.to_string(),
                        used_backup,
                        http_code: code,
                    }),
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 上传认证失败（HTTP {code}）"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV PUT {relative_path} 失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV PUT {relative_path} 失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn get_bytes(&self, relative_path: &str, max_bytes: u64) -> Result<Vec<u8>, SyncError> {
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_path, false)?;
                self.apply_auth(self.http.get(url))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, _, _| {
                let code = resp.status().as_u16();
                match code {
                    200 => {
                        if let Some(len) = resp.content_length() {
                            if len > max_bytes {
                                return Err(SyncError::NonRetryable(format!(
                                    "远端文件体积超出限制（{len} > {max_bytes}）"
                                )));
                            }
                        }
                        let mut out = Vec::new();
                        let mut limited = resp.take(max_bytes + 1);
                        limited
                            .read_to_end(&mut out)
                            .map_err(|e| SyncError::Retryable(format!("读取远端数据失败：{e}")))?;
                        if out.len() as u64 > max_bytes {
                            return Err(SyncError::NonRetryable("远端响应超出大小上限".to_string()));
                        }
                        Ok(out)
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 认证失败（HTTP {code}）"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV GET {relative_path} 失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV GET {relative_path} 失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn download_to_file(
        &self,
        relative_path: &str,
        dest_path: &Path,
        max_bytes: u64,
    ) -> Result<(u64, EndpointMeta), SyncError> {
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| SyncError::NonRetryable(format!("创建目标目录失败：{e}")))?;
        }
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_path, false)?;
                self.apply_auth(self.transfer_http.get(url))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |mut resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200 => {
                        if let Some(len) = resp.content_length() {
                            if len > max_bytes {
                                return Err(SyncError::NonRetryable(format!(
                                    "远端文件超过下载上限（{len} > {max_bytes}）"
                                )));
                            }
                        }
                        let tmp = dest_path.with_extension("echoime_tmp");
                        let mut file = File::create(&tmp)
                            .map_err(|e| SyncError::NonRetryable(format!("创建临时文件失败：{e}")))?;
                        let mut total = 0u64;
                        let mut buf = [0u8; 32 * 1024];
                        loop {
                            let n = resp.read(&mut buf).map_err(|e| {
                                let _ = fs::remove_file(&tmp);
                                SyncError::Retryable(format!("下载中断：{e}"))
                            })?;
                            if n == 0 {
                                break;
                            }
                            total += n as u64;
                            if total > max_bytes {
                                let _ = fs::remove_file(&tmp);
                                return Err(SyncError::NonRetryable("文件超过最大下载限制".to_string()));
                            }
                            file.write_all(&buf[..n]).map_err(|e| {
                                let _ = fs::remove_file(&tmp);
                                SyncError::NonRetryable(format!("写入磁盘失败：{e}"))
                            })?;
                        }
                        file.flush()
                            .map_err(|e| SyncError::NonRetryable(format!("刷盘失败：{e}")))?;
                        drop(file);
                        if dest_path.exists() {
                            let _ = fs::remove_file(dest_path);
                        }
                        fs::rename(&tmp, dest_path).map_err(|e| {
                            let _ = fs::remove_file(&tmp);
                            SyncError::NonRetryable(format!("落盘重命名失败：{e}"))
                        })?;
                        Ok((
                            total,
                            EndpointMeta {
                                endpoint: endpoint.to_string(),
                                used_backup,
                                http_code: code,
                            },
                        ))
                    }
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 下载认证失败（HTTP {code}）"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 下载失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV 下载失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }

    pub fn delete(&self, relative_path: &str) -> Result<EndpointMeta, SyncError> {
        let attempt = self.failover.execute(
            |base| {
                let url = Self::build_url(base, relative_path, false)?;
                self.apply_auth(self.http.delete(url))
                    .send()
                    .map_err(|e| SyncError::Retryable(format!("连接 {base} 失败：{e}")))
            },
            |resp, endpoint, used_backup| {
                let code = resp.status().as_u16();
                match code {
                    200 | 202 | 204 | 404 => Ok(EndpointMeta {
                        endpoint: endpoint.to_string(),
                        used_backup,
                        http_code: code,
                    }),
                    401 | 403 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 删除认证失败（HTTP {code}）"
                    ))),
                    400..=499 => Err(SyncError::NonRetryable(format!(
                        "WebDAV 删除失败（HTTP {code}）"
                    ))),
                    _ => Err(SyncError::Retryable(format!(
                        "WebDAV 删除失败（HTTP {code}）"
                    ))),
                }
            },
        )?;
        Ok(attempt.value)
    }
}

fn local_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    match s.rsplit_once(':') {
        Some((_, tail)) => tail.to_ascii_lowercase(),
        None => s.to_ascii_lowercase(),
    }
}

fn decode_href_path(href: &str) -> String {
    let path_only = if href.starts_with("http://") || href.starts_with("https://") {
        Url::parse(href)
            .map(|u| u.path().to_string())
            .unwrap_or_else(|_| href.to_string())
    } else {
        href.split('?').next().unwrap_or(href).to_string()
    };
    percent_decode(&path_only)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn parse_propfind_xml(xml: &str, request_path: &str) -> Vec<WebDavEntry> {
    let norm_req = percent_decode(request_path).trim_end_matches('/').to_string();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut entries = Vec::new();

    let mut in_response = false;
    let mut current_tag = String::new();
    let mut href = String::new();
    let mut is_dir = false;
    let mut content_len: i64 = -1;
    let mut etag: Option<String> = None;
    let mut last_mod: Option<String> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = local_name(e.name().as_ref());
                if tag == "response" {
                    in_response = true;
                    href.clear();
                    is_dir = false;
                    content_len = -1;
                    etag = None;
                    last_mod = None;
                } else if in_response {
                    if tag == "collection" {
                        is_dir = true;
                    }
                    current_tag = tag;
                }
            }
            Ok(Event::Empty(e)) => {
                if in_response && local_name(e.name().as_ref()) == "collection" {
                    is_dir = true;
                }
            }
            Ok(Event::Text(t)) => {
                if in_response {
                    if let Ok(val) = t.unescape() {
                        let s = val.trim();
                        match current_tag.as_str() {
                            "href" => href.push_str(s),
                            "getcontentlength" => {
                                if let Ok(n) = s.parse::<i64>() {
                                    content_len = n;
                                }
                            }
                            "getetag" if !s.is_empty() => etag = Some(s.to_string()),
                            "getlastmodified" if !s.is_empty() => last_mod = Some(s.to_string()),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let tag = local_name(e.name().as_ref());
                if tag == "response" && in_response {
                    in_response = false;
                    let decoded = decode_href_path(&href);
                    let trimmed = decoded.trim_end_matches('/');
                    if trimmed != norm_req && !trimmed.is_empty() {
                        if let Some(name) = trimmed.rsplit('/').next() {
                            if !name.is_empty() && name != "." && name != ".." {
                                entries.push(WebDavEntry {
                                    name: name.to_string(),
                                    href: href.clone(),
                                    is_directory: is_dir || href.ends_with('/'),
                                    content_length: content_len,
                                    etag: etag.clone(),
                                    last_modified: last_mod.clone(),
                                });
                            }
                        }
                    }
                }
                current_tag.clear();
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dufs_propfind_with_chinese_names() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/echoime-transfer/shared/</D:href>
    <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
  </D:response>
  <D:response>
    <D:href>/echoime-transfer/shared/%E6%B5%8B%E8%AF%95%E6%96%87%E4%BB%B6.txt</D:href>
    <D:propstat><D:prop><D:getcontentlength>42</D:getcontentlength><D:getetag>"abc"</D:getetag></D:prop></D:propstat>
  </D:response>
</D:multistatus>"#;
        let list = parse_propfind_xml(xml, "/echoime-transfer/shared/");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "测试文件.txt");
        assert!(!list[0].is_directory);
        assert_eq!(list[0].content_length, 42);
    }
}
