/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

/// 单帧最大长度（256 KiB），防止畸形长度前缀导致内存分配异常。
pub const MAX_IPC_FRAME_BYTES: usize = 256 * 1024;

/// 命名管道名称后缀（按当前用户隔离）。
pub const ECHOIME_PIPE_SUFFIX: &str = "EchoIME_v1";

pub fn pipe_name_for_user(username: &str) -> String {
    let clean: String = username
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == '.')
        .collect();
    let user = if clean.is_empty() { "default" } else { &clean };
    format!(r"\\.\pipe\{user}\{ECHOIME_PIPE_SUFFIX}")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaretRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImeCandidate {
    pub text: String,
    #[serde(default)]
    pub comment: String,
    /// 在横排候选网格中的起始列（0-based）。
    #[serde(default)]
    pub col_start: usize,
    /// 在横排候选网格中占据的列数（1..=page_size；0 表示默认 1 列）。
    #[serde(default)]
    pub col_span: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpandedCandidateRow {
    pub page_no: usize,
    pub start_index: usize,
    #[serde(default)]
    pub candidates: Vec<ImeCandidate>,
    #[serde(default)]
    pub select_labels: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImeContext {
    #[serde(default)]
    pub preedit: String,
    #[serde(default)]
    pub caret_pos: usize,
    #[serde(default)]
    pub sel_start: usize,
    #[serde(default)]
    pub sel_end: usize,
    #[serde(default)]
    pub candidates: Vec<ImeCandidate>,
    #[serde(default)]
    pub highlighted_index: usize,
    #[serde(default)]
    pub page_no: usize,
    #[serde(default)]
    pub page_size: usize,
    #[serde(default)]
    pub is_last_page: bool,
    #[serde(default)]
    pub select_labels: Vec<String>,
    /// 横排展开时的多行窗口（最多 5 行，自然滚动；收起单行态为空）。
    #[serde(default)]
    pub expanded_rows: Vec<ExpandedCandidateRow>,
    /// 当前全部候选按动态列跨度划分的总行数。
    #[serde(default)]
    pub total_pages: usize,
    /// 展开态多行窗口的顶部起始行号（0-based，用于绘制右侧滚动条）。
    #[serde(default)]
    pub expanded_view_start: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImeStatus {
    #[serde(default)]
    pub schema_id: String,
    #[serde(default)]
    pub schema_name: String,
    #[serde(default)]
    pub is_disabled: bool,
    #[serde(default)]
    pub is_composing: bool,
    #[serde(default)]
    pub is_ascii_mode: bool,
    #[serde(default)]
    pub is_full_shape: bool,
    #[serde(default)]
    pub is_simplified: bool,
    #[serde(default)]
    pub is_ascii_punct: bool,
    #[serde(default)]
    pub is_caps_lock: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    StartSession {
        #[serde(default)]
        app_name: String,
    },
    EndSession {
        session_id: u64,
    },
    Echo {
        #[serde(default)]
        session_id: u64,
    },
    ProcessKey {
        session_id: u64,
        keycode: i32,
        mask: i32,
        #[serde(default)]
        has_surrounding: bool,
        #[serde(default)]
        left_context: String,
        #[serde(default)]
        right_context: String,
        #[serde(default)]
        no_learn: bool,
    },
    CommitComposition {
        session_id: u64,
    },
    ClearComposition {
        session_id: u64,
    },
    SelectCandidate {
        session_id: u64,
        index: usize,
    },
    HighlightCandidate {
        session_id: u64,
        index: usize,
    },
    ChangePage {
        session_id: u64,
        backward: bool,
    },
    FocusIn {
        session_id: u64,
        #[serde(default)]
        inline_preedit: bool,
    },
    FocusOut {
        session_id: u64,
    },
    UpdateCaret {
        session_id: u64,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    },
    SetOption {
        session_id: u64,
        option: String,
        value: bool,
    },
    ToggleOption {
        session_id: u64,
        option: String,
    },
    ShowContextMenu {
        #[serde(default)]
        session_id: u64,
        x: i32,
        y: i32,
    },
    GetStatus {
        session_id: u64,
    },
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    Ok,
    Alive {
        session_id: u64,
    },
    Session {
        session_id: u64,
        status: ImeStatus,
    },
    KeyResult {
        eaten: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
        #[serde(default, rename = "cursorDelta", skip_serializing_if = "is_zero_i32")]
        cursor_delta: i32,
        #[serde(default, rename = "deleteBefore", skip_serializing_if = "is_zero_u32")]
        delete_before: u32,
        #[serde(default, rename = "deleteNext", skip_serializing_if = "std::ops::Not::not")]
        delete_next: bool,
        context: ImeContext,
        status: ImeStatus,
    },
    State {
        context: ImeContext,
        status: ImeStatus,
    },
    Error {
        message: String,
    },
}

/// 将任意可序列化消息编码为「4 字节小端长度 + UTF-8 JSON」。
pub fn encode_frame<T: Serialize>(msg: &T) -> io::Result<Vec<u8>> {
    let payload = serde_json::to_vec(msg)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC 帧超限：{} > {MAX_IPC_FRAME_BYTES}", payload.len()),
        ));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> io::Result<()> {
    let bytes = encode_frame(msg)?;
    writer.write_all(&bytes)?;
    writer.flush()
}

pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> io::Result<T> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_IPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("非法 IPC 帧长度：{len}"),
        ));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    serde_json::from_slice(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_roundtrip_and_rejects_oversize_or_zero() {
        let req = IpcRequest::ProcessKey {
            session_id: 42,
            keycode: 0x61,
            mask: 0,
            has_surrounding: true,
            left_context: "我把".to_string(),
            right_context: "寄出去了".to_string(),
            no_learn: false,
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).unwrap();
        let mut cursor = Cursor::new(buf);
        let decoded: IpcRequest = read_frame(&mut cursor).unwrap();
        assert_eq!(req, decoded);

        let zero_frame = [0u8; 4];
        let mut c0 = Cursor::new(&zero_frame[..]);
        assert!(read_frame::<_, IpcRequest>(&mut c0).is_err());

        let huge_len = ((MAX_IPC_FRAME_BYTES + 1) as u32).to_le_bytes();
        let mut c_huge = Cursor::new(&huge_len[..]);
        assert!(read_frame::<_, IpcRequest>(&mut c_huge).is_err());

        let menu_req = IpcRequest::ShowContextMenu {
            session_id: 7,
            x: 1800,
            y: 1050,
        };
        let mut mbuf = Vec::new();
        write_frame(&mut mbuf, &menu_req).unwrap();
        let mut mc = Cursor::new(mbuf);
        assert_eq!(read_frame::<_, IpcRequest>(&mut mc).unwrap(), menu_req);
    }

    #[test]
    fn pipe_name_sanitizes_username() {
        assert_eq!(pipe_name_for_user("admin"), r"\\.\pipe\admin\EchoIME_v1");
        assert_eq!(pipe_name_for_user(r"..\bad/user"), r"\\.\pipe\..baduser\EchoIME_v1");
        assert_eq!(pipe_name_for_user(""), r"\\.\pipe\default\EchoIME_v1");
    }
}
