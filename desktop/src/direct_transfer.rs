/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use crate::config::MAX_MANUAL_DOWNLOAD_BYTES;
use crate::sync_clipboard::{now_ms, sanitize_attachment_name};
use crate::transfer::SyncNetworkNode;
use crate::transfer_chat::{guess_mime_and_is_image, TransferChatMessage};
use base64::Engine as _;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_JSON_BODY_BYTES: usize = 256 * 1024;
const MAX_DIRECT_CONNS: usize = 16;

#[derive(Debug, Clone)]
pub struct DirectTransferInfo {
    pub port: u16,
    pub token: String,
    pub endpoints: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectConnectPayload {
    pub from_node_id: String,
    pub from_display_name: String,
    pub from_platform: String,
    #[serde(default)]
    pub from_endpoints: Vec<String>,
    #[serde(default)]
    pub from_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectFileMeta {
    pub id: String,
    pub from_node_id: String,
    pub from_display_name: String,
    pub kind: String,
    pub file_name: String,
    #[serde(default)]
    pub mime_type: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone)]
pub enum DirectIncomingEvent {
    PeerConnected(DirectConnectPayload),
    MessageReceived(TransferChatMessage),
}

fn fill_os_csprng(buf: &mut [u8]) -> bool {
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut std::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        #[link(name = "advapi32")]
        extern "system" {
            fn SystemFunction036(random_buffer: *mut u8, random_buffer_length: u32) -> u8;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let rc = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if rc == 0 {
            return true;
        }
        unsafe { SystemFunction036(buf.as_mut_ptr(), buf.len() as u32) != 0 }
    }
    #[cfg(not(windows))]
    {
        File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .is_ok()
    }
}

pub fn generate_random_token() -> String {
    let mut bytes = [0u8; 32];
    if !fill_os_csprng(&mut bytes) {
        panic!("OS CSPRNG unavailable for direct transfer token");
    }
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_usable_local_ipv4(ip: Ipv4Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() {
        return false;
    }
    let o = ip.octets();
    // RFC1918 LAN or CGNAT (100.64.0.0/10, e.g. overlay/Tailscale)
    o[0] == 10
        || (o[0] == 172 && (16..=31).contains(&o[1]))
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 100 && (64..=127).contains(&o[1]))
}

/// 运行时探测本机可用非回环 IPv4 地址（绝不硬编码任何私有地址）。
pub fn discover_local_ipv4s() -> Vec<Ipv4Addr> {
    let mut ips = Vec::new();
    // 1. UDP connect 探测默认路由出口 IP（不发包）
    for target in ["1.1.1.1:80", "100.100.100.100:53"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(addr) = sock.local_addr() {
                    if let IpAddr::V4(v4) = addr.ip() {
                        if is_usable_local_ipv4(v4) && !ips.contains(&v4) {
                            ips.push(v4);
                        }
                    }
                }
            }
        }
    }
    // 2. Windows 通过 ipconfig 补充多网卡地址（如同时有局域网与尾网）
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        if let Ok(out) = std::process::Command::new("ipconfig")
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if let Some(idx) = line.rfind(':') {
                    let cand = line[idx + 1..].trim();
                    if let Ok(v4) = cand.parse::<Ipv4Addr>() {
                        if is_usable_local_ipv4(v4) && !ips.contains(&v4) {
                            ips.push(v4);
                        }
                    }
                }
            }
        }
    }
    ips
}

pub fn start_direct_server<F>(
    self_node_id: String,
    self_display_name: String,
    downloads_dir: PathBuf,
    shutdown: Arc<AtomicBool>,
    on_event: F,
) -> Result<DirectTransferInfo, String>
where
    F: Fn(DirectIncomingEvent) + Send + Sync + 'static,
{
    let listener = TcpListener::bind("0.0.0.0:0")
        .map_err(|e| format!("启动直连监听失败：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("获取直连端口失败：{e}"))?
        .port();
    let _ = listener.set_nonblocking(true);

    let token = generate_random_token();
    let endpoints: Vec<String> = discover_local_ipv4s()
        .into_iter()
        .map(|ip| format!("http://{ip}:{port}"))
        .collect();

    let info = DirectTransferInfo {
        port,
        token: token.clone(),
        endpoints,
    };

    struct ConnGuard(Arc<AtomicUsize>);
    impl Drop for ConnGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::AcqRel);
        }
    }

    let active_conns = Arc::new(AtomicUsize::new(0));
    let cb = Arc::new(on_event);
    thread::spawn(move || {
        while !shutdown.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if active_conns
                        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |c| {
                            if c < MAX_DIRECT_CONNS {
                                Some(c + 1)
                            } else {
                                None
                            }
                        })
                        .is_err()
                    {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                        continue;
                    }
                    let guard = ConnGuard(active_conns.clone());
                    let tok = token.clone();
                    let sid = self_node_id.clone();
                    let sname = self_display_name.clone();
                    let ddir = downloads_dir.clone();
                    let cb_c = cb.clone();
                    thread::spawn(move || {
                        let _guard = guard;
                        let _ = handle_connection(stream, &tok, &sid, &sname, &ddir, &*cb_c);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(80));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(200));
                }
            }
        }
    });

    Ok(info)
}

fn write_http_json(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()
}

fn read_line_limited<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let mut line = String::new();
    let n = reader
        .by_ref()
        .take((max_bytes + 1) as u64)
        .read_line(&mut line)?;
    if n > max_bytes {
        return Ok(None);
    }
    Ok(Some(line))
}

fn handle_connection<F>(
    stream: TcpStream,
    expected_token: &str,
    self_node_id: &str,
    self_display_name: &str,
    downloads_dir: &Path,
    on_event: &F,
) -> std::io::Result<()>
where
    F: Fn(DirectIncomingEvent),
{
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let mut reader = BufReader::new(stream);
    let request_line = match read_line_limited(&mut reader, MAX_HEADER_BYTES)? {
        Some(line) => line,
        None => {
            return write_http_json(
                reader.get_mut(),
                "431 Request Header Fields Too Large",
                r#"{"ok":false}"#,
            );
        }
    };
    if request_line.is_empty() {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return write_http_json(reader.get_mut(), "400 Bad Request", r#"{"ok":false}"#);
    }
    let method = parts[0];
    let path = parts[1];

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut total_hdr = request_line.len();
    loop {
        let remaining = MAX_HEADER_BYTES.saturating_sub(total_hdr);
        let line = match read_line_limited(&mut reader, remaining)? {
            Some(l) => l,
            None => {
                return write_http_json(
                    reader.get_mut(),
                    "431 Request Header Fields Too Large",
                    r#"{"ok":false}"#,
                );
            }
        };
        let n = line.len();
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        total_hdr += n;
        if let Some(colon) = line.find(':') {
            let k = line[..colon].trim().to_ascii_lowercase();
            let v = line[colon + 1..].trim().to_string();
            headers.insert(k, v);
        }
    }

    let auth = headers.get("authorization").map(|s| s.as_str()).unwrap_or("");
    let bearer = auth.strip_prefix("Bearer ").unwrap_or("");
    if !constant_time_eq(bearer, expected_token) {
        return write_http_json(reader.get_mut(), "401 Unauthorized", r#"{"ok":false,"error":"unauthorized"}"#);
    }

    let content_len: u64 = headers
        .get("content-length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    match (method, path) {
        ("GET", "/echoime/v1/ping") => {
            let body = serde_json::json!({
                "ok": true,
                "nodeId": self_node_id,
                "displayName": self_display_name,
                "platform": if cfg!(windows) { "windows" } else { "linux" },
            })
            .to_string();
            write_http_json(reader.get_mut(), "200 OK", &body)
        }
        ("POST", "/echoime/v1/connect") => {
            if content_len > MAX_JSON_BODY_BYTES as u64 {
                return write_http_json(reader.get_mut(), "413 Payload Too Large", r#"{"ok":false}"#);
            }
            let mut buf = vec![0u8; content_len as usize];
            reader.read_exact(&mut buf)?;
            let Ok(payload) = serde_json::from_slice::<DirectConnectPayload>(&buf) else {
                return write_http_json(reader.get_mut(), "400 Bad Request", r#"{"ok":false}"#);
            };
            on_event(DirectIncomingEvent::PeerConnected(payload));
            let body = serde_json::json!({
                "ok": true,
                "accepted": true,
                "nodeId": self_node_id,
                "displayName": self_display_name,
            })
            .to_string();
            write_http_json(reader.get_mut(), "200 OK", &body)
        }
        ("POST", "/echoime/v1/message") => {
            if content_len > MAX_JSON_BODY_BYTES as u64 {
                return write_http_json(reader.get_mut(), "413 Payload Too Large", r#"{"ok":false}"#);
            }
            let mut buf = vec![0u8; content_len as usize];
            reader.read_exact(&mut buf)?;
            let Ok(mut msg) = serde_json::from_slice::<TransferChatMessage>(&buf) else {
                return write_http_json(reader.get_mut(), "400 Bad Request", r#"{"ok":false}"#);
            };
            msg.peer_node_id = msg.sender_node_id.clone();
            msg.direction = "in".to_string();
            msg.transport = "direct".to_string();
            msg.status = "received".to_string();
            if msg.timestamp_ms == 0 {
                msg.timestamp_ms = now_ms();
            }
            on_event(DirectIncomingEvent::MessageReceived(msg));
            write_http_json(reader.get_mut(), "200 OK", r#"{"ok":true}"#)
        }
        ("POST", "/echoime/v1/file") => {
            if content_len > MAX_MANUAL_DOWNLOAD_BYTES {
                return write_http_json(reader.get_mut(), "413 Payload Too Large", r#"{"ok":false}"#);
            }
            let meta_b64 = headers.get("x-echo-meta").map(|s| s.as_str()).unwrap_or("");
            let Ok(meta_bytes) = base64::engine::general_purpose::STANDARD.decode(meta_b64) else {
                return write_http_json(reader.get_mut(), "400 Bad Request", r#"{"ok":false,"error":"bad meta"}"#);
            };
            let Ok(meta) = serde_json::from_slice::<DirectFileMeta>(&meta_bytes) else {
                return write_http_json(reader.get_mut(), "400 Bad Request", r#"{"ok":false,"error":"bad meta json"}"#);
            };

            let safe_name = sanitize_attachment_name(&meta.file_name);
            let _ = fs::create_dir_all(downloads_dir);
            let mut target = downloads_dir.join(&safe_name);
            if target.exists() {
                let stem = Path::new(&safe_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file");
                let ext = Path::new(&safe_name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                let unique = if ext.is_empty() {
                    format!("{stem}_{}", now_ms())
                } else {
                    format!("{stem}_{}.{ext}", now_ms())
                };
                target = downloads_dir.join(unique);
            }
            let tmp = PathBuf::from(format!("{}.part", target.to_string_lossy()));
            let mut out = File::create(&tmp)?;
            let mut remaining = content_len;
            let mut chunk = [0u8; 64 * 1024];
            while remaining > 0 {
                let to_read = (remaining as usize).min(chunk.len());
                let n = reader.read(&mut chunk[..to_read])?;
                if n == 0 {
                    drop(out);
                    let _ = fs::remove_file(&tmp);
                    return write_http_json(reader.get_mut(), "400 Bad Request", r#"{"ok":false,"error":"truncated"}"#);
                }
                out.write_all(&chunk[..n])?;
                remaining -= n as u64;
            }
            out.flush()?;
            drop(out);
            fs::rename(&tmp, &target)?;

            let (guessed_mime, is_img) = guess_mime_and_is_image(&safe_name);
            let kind = if meta.kind == "image" || is_img {
                "image".to_string()
            } else {
                "file".to_string()
            };
            let msg = TransferChatMessage {
                id: meta.id,
                peer_node_id: meta.from_node_id.clone(),
                sender_node_id: meta.from_node_id,
                sender_name: meta.from_display_name,
                direction: "in".to_string(),
                kind,
                text: String::new(),
                file_name: safe_name,
                file_size: content_len,
                mime_type: if meta.mime_type.is_empty() {
                    guessed_mime
                } else {
                    meta.mime_type
                },
                local_path: target.to_string_lossy().to_string(),
                remote_path: String::new(),
                transport: "direct".to_string(),
                status: "received".to_string(),
                timestamp_ms: if meta.timestamp_ms == 0 { now_ms() } else { meta.timestamp_ms },
            };
            on_event(DirectIncomingEvent::MessageReceived(msg));
            write_http_json(reader.get_mut(), "200 OK", r#"{"ok":true}"#)
        }
        _ => write_http_json(reader.get_mut(), "404 Not Found", r#"{"ok":false}"#),
    }
}

fn validate_direct_endpoint(endpoint: &str) -> Result<String, String> {
    let trimmed = endpoint.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| "无效的直连地址".to_string())?;
    if parsed.scheme() != "http" {
        return Err("直连地址仅允许 http:// 协议".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("直连地址不允许包含认证信息".to_string());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() || !matches!(parsed.path(), "" | "/")
    {
        return Err("直连地址不允许包含路径或查询参数".to_string());
    }
    let ip = match parsed.host() {
        Some(url::Host::Ipv4(v4)) if is_usable_local_ipv4(v4) => v4,
        _ => return Err("直连地址主机必须是合法局域网或组网私网 IPv4".to_string()),
    };
    let port = parsed
        .port()
        .ok_or_else(|| "直连地址缺少端口号".to_string())?;
    Ok(format!("http://{ip}:{port}"))
}

fn direct_client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_millis(1500))
        .timeout(Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|e| format!("创建直连客户端失败：{e}"))
}

pub fn probe_and_connect_peer(
    peer: &SyncNetworkNode,
    self_payload: &DirectConnectPayload,
) -> Result<String, String> {
    if peer.direct_token.trim().is_empty() || peer.direct_endpoints.is_empty() {
        return Err("对端未上报直连地址".to_string());
    }
    let client = direct_client(4)?;
    let mut last_err = "对端直连不可达".to_string();
    for ep in &peer.direct_endpoints {
        let base = match validate_direct_endpoint(ep) {
            Ok(b) => b,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        let url = format!("{base}/echoime/v1/connect");
        match client
            .post(&url)
            .header("Authorization", format!("Bearer {}", peer.direct_token))
            .json(self_payload)
            .send()
        {
            Ok(resp) if resp.status().is_success() => return Ok(base),
            Ok(resp) => last_err = format!("HTTP {}", resp.status().as_u16()),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(last_err)
}

pub fn send_text_direct(
    endpoint: &str,
    token: &str,
    msg: &TransferChatMessage,
) -> Result<(), String> {
    let base = validate_direct_endpoint(endpoint)?;
    let client = direct_client(10)?;
    let url = format!("{base}/echoime/v1/message");
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {token}"))
        .json(msg)
        .send()
        .map_err(|e| format!("直连发送失败：{e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("直连发送返回 HTTP {}", resp.status().as_u16()))
    }
}

pub fn send_file_direct(
    endpoint: &str,
    token: &str,
    local_path: &Path,
    meta: &DirectFileMeta,
) -> Result<(), String> {
    let base = validate_direct_endpoint(endpoint)?;
    let file = File::open(local_path).map_err(|e| format!("打开本地文件失败：{e}"))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    if size > MAX_MANUAL_DOWNLOAD_BYTES {
        return Err("文件超过最大传输限制".to_string());
    }
    let meta_json = serde_json::to_vec(meta).map_err(|e| format!("序列化文件元数据失败：{e}"))?;
    let meta_b64 = base64::engine::general_purpose::STANDARD.encode(meta_json);

    let client = direct_client(300)?;
    let url = format!("{base}/echoime/v1/file");
    let resp = client
        .post(&url)
        .header("Authorization", format!("Bearer {token}"))
        .header("X-Echo-Meta", meta_b64)
        .header("Content-Length", size.to_string())
        .body(reqwest::blocking::Body::sized(file, size))
        .send()
        .map_err(|e| format!("直连发送文件失败：{e}"))?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("直连发送文件返回 HTTP {}", resp.status().as_u16()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn direct_endpoint_validation_blocks_ssrf_and_token_is_csprng_hex() {
        let t1 = generate_random_token();
        let t2 = generate_random_token();
        assert_eq!(t1.len(), 64);
        assert!(t1.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(t1, t2);

        assert!(validate_direct_endpoint("http://192.168.1.25:51234").is_ok());
        assert!(validate_direct_endpoint("http://10.0.0.8:9000").is_ok());
        assert!(validate_direct_endpoint("http://100.64.0.10:9000").is_ok());
        assert!(validate_direct_endpoint("http://127.0.0.1:9000").is_err());
        assert!(validate_direct_endpoint("http://169.254.169.254:80").is_err());
        assert!(validate_direct_endpoint("http://8.8.8.8:80").is_err());
        assert!(validate_direct_endpoint("https://192.168.1.25:51234").is_err());
        assert!(validate_direct_endpoint("http://example.com:80").is_err());
    }

    #[test]
    fn direct_server_connect_message_file_and_auth_check() {
        let base = std::env::temp_dir().join(format!(
            "echoime_direct_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let events = Arc::new(Mutex::new(Vec::<DirectIncomingEvent>::new()));
        let ev_clone = events.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let info = start_direct_server(
            "pc-recv".into(),
            "RecvPC".into(),
            base.clone(),
            shutdown.clone(),
            move |ev| {
                ev_clone.lock().unwrap().push(ev);
            },
        )
        .unwrap();

        let ep = format!("http://127.0.0.1:{}", info.port);
        let client = direct_client(4).unwrap();
        let hello = DirectConnectPayload {
            from_node_id: "phone-1".into(),
            from_display_name: "MyPhone".into(),
            from_platform: "android".into(),
            from_endpoints: vec![],
            from_token: String::new(),
        };
        // 0. 公开接口必须拦截 127.0.0.1 SSRF 地址
        let loopback_peer = SyncNetworkNode {
            node_id: "pc-recv".into(),
            display_name: "RecvPC".into(),
            platform: "windows".into(),
            app: "EchoIME".into(),
            last_seen_ms: 0,
            discovered_from_rime: false,
            direct_endpoints: vec![ep.clone()],
            direct_token: info.token.clone(),
            protocol_version: 2,
        };
        assert!(probe_and_connect_peer(&loopback_peer, &hello).is_err());

        // 1. 无效 Token 必须返回 401
        let bad_resp = client
            .post(format!("{ep}/echoime/v1/connect"))
            .header("Authorization", "Bearer wrong-token")
            .json(&hello)
            .send()
            .unwrap();
        assert_eq!(bad_resp.status().as_u16(), 401);

        // 2. 正确 Token 握手成功
        let ok_resp = client
            .post(format!("{ep}/echoime/v1/connect"))
            .header("Authorization", format!("Bearer {}", info.token))
            .json(&hello)
            .send()
            .unwrap();
        assert!(ok_resp.status().is_success());

        // 3. 发送文本消息
        let msg = TransferChatMessage {
            id: "msg-1".into(),
            peer_node_id: "pc-recv".into(),
            sender_node_id: "phone-1".into(),
            sender_name: "MyPhone".into(),
            direction: "out".into(),
            kind: "text".into(),
            text: "直连测试文本".into(),
            file_name: String::new(),
            file_size: 0,
            mime_type: String::new(),
            local_path: String::new(),
            remote_path: String::new(),
            transport: "direct".into(),
            status: "sent".into(),
            timestamp_ms: 12345,
        };
        let msg_resp = client
            .post(format!("{ep}/echoime/v1/message"))
            .header("Authorization", format!("Bearer {}", info.token))
            .json(&msg)
            .send()
            .unwrap();
        assert!(msg_resp.status().is_success());

        // 4. 发送文件（含路径穿越字符必须被清洗）
        let src = base.join("source.txt");
        fs::write(&src, b"hello direct transfer").unwrap();
        let meta = DirectFileMeta {
            id: "file-1".into(),
            from_node_id: "phone-1".into(),
            from_display_name: "MyPhone".into(),
            kind: "file".into(),
            file_name: "../../evil_note.txt".into(),
            mime_type: "text/plain".into(),
            timestamp_ms: 12346,
        };
        let meta_b64 = base64::engine::general_purpose::STANDARD
            .encode(serde_json::to_vec(&meta).unwrap());
        let file = File::open(&src).unwrap();
        let fsize = file.metadata().unwrap().len();
        let file_resp = client
            .post(format!("{ep}/echoime/v1/file"))
            .header("Authorization", format!("Bearer {}", info.token))
            .header("X-Echo-Meta", meta_b64)
            .header("Content-Length", fsize.to_string())
            .body(reqwest::blocking::Body::sized(file, fsize))
            .send()
            .unwrap();
        assert!(file_resp.status().is_success());

        let got = events.lock().unwrap();
        assert_eq!(got.len(), 3);
        match &got[2] {
            DirectIncomingEvent::MessageReceived(m) => {
                assert!(!m.file_name.contains(".."));
                assert_eq!(fs::read_to_string(&m.local_path).unwrap(), "hello direct transfer");
            }
            _ => panic!("expected file message"),
        }

        shutdown.store(true, Ordering::Relaxed);
        let _ = fs::remove_dir_all(&base);
    }
}
