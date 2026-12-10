/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
//! 基于开源 `chinese-ime-lm`（Apache-2.0）的纯 Rust 上下文神经候选重排模块。
//!
//! 遵循上游在 6,317 条上下文评测集上验证过的门控规则：
//! - 绝不覆盖引擎对整个输入键的精确词典命中（`trusted_dictionary_hit == true`）；
//! - 仅比较同样覆盖整个当前输入分段的候选（`answers_key == true`）；
//! - 仅在模型认为其他整句候选更符合前文上下文时，将其提至首选位。

use chinese_ime_lm::{CandidateFacts, Reranker, SentenceModel};
use std::path::Path;
use std::sync::Arc;

/// 官方 `model-v1` 4M 轻量整句重排模型（4.5 MB，Apache-2.0）的预期 SHA-256。
pub const RERANKER_4M_SHA256: &str =
    "86ac529510cb3b4968a5e6ade83ec8080f5b34a0a681e75c362accbbd387d1c1";

/// `echoime_meta.lua` 在候选 comment 末尾附加的不可见分隔符（ASCII Unit Separator）。
const META_SEP: char = '\x1f';

/// 剥离 `echoime_meta.lua` 附加的 `\x1f<ans><dict>` 隐藏元数据，确保控制字符绝不泄露到候选界面。
///
/// 返回 `(清洗后的注释文本, Option<(answers_key, trusted_dictionary_hit)>)`。
pub fn strip_echoime_meta(comment: &str) -> (String, Option<(bool, bool)>) {
    if let Some(pos) = comment.rfind(META_SEP) {
        let tail = &comment[pos + META_SEP.len_utf8()..];
        let clean = comment[..pos].to_string();
        if tail.len() == 2 {
            let b = tail.as_bytes();
            if (b[0] == b'0' || b[0] == b'1') && (b[1] == b'0' || b[1] == b'1') {
                return (clean, Some((b[0] == b'1', b[1] == b'1')));
            }
        }
        return (clean, None);
    }
    (comment.to_string(), None)
}

#[derive(Clone)]
pub struct RerankerModel {
    inner: Arc<SentenceModel>,
}

impl RerankerModel {
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("读取重排模型 {} 失败：{e}", path.display()))?;
        let model = SentenceModel::load(&bytes)
            .map_err(|e| format!("加载 chinese-ime-lm 权重失败：{e}"))?;
        Ok(Self {
            inner: Arc::new(model),
        })
    }

    pub fn license(&self) -> &str {
        self.inner.license()
    }

    pub fn attribution(&self) -> &str {
        self.inner.attribution()
    }

    pub fn new_session(&self) -> SessionReranker {
        SessionReranker {
            reranker: Reranker::new(Arc::clone(&self.inner)),
            committed_context: String::new(),
        }
    }
}

pub struct SessionReranker {
    reranker: Reranker,
    committed_context: String,
}

impl SessionReranker {
    /// 追加刚上屏的文本，仅保留最近 64 个字符作为上下文。
    pub fn push_commit(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.committed_context.push_str(text);
        let char_count = self.committed_context.chars().count();
        if char_count > 64 {
            let skip = char_count - 64;
            self.committed_context = self.committed_context.chars().skip(skip).collect();
        }
    }

    pub fn clear_context(&mut self) {
        self.committed_context.clear();
    }

    pub fn context(&self) -> &str {
        &self.committed_context
    }

    /// 按 `chinese-ime-lm` 门控规则计算是否应将某个候选提升至首位；
    /// 返回 `Some(idx)`（`idx > 0`）表示提升第 `idx` 条候选，返回 `None` 表示保持引擎原序。
    pub fn best_promotion(&mut self, candidates: &[(String, bool, bool)]) -> Option<usize> {
        if candidates.len() < 2 {
            return None;
        }
        let texts: Vec<&str> = candidates.iter().map(|(t, _, _)| t.as_str()).collect();
        let idx = self
            .reranker
            .best_where(&self.committed_context, &texts, |i| CandidateFacts {
                answers_key: candidates[i].1,
                trusted_dictionary_hit: candidates[i].2,
            });
        idx.filter(|&i| i > 0 && i < candidates.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_meta_removes_hidden_tag_cleanly() {
        assert_eq!(
            strip_echoime_meta("［jiu cuo］\x1f11"),
            ("［jiu cuo］".to_string(), Some((true, true)))
        );
        assert_eq!(
            strip_echoime_meta("\x1f10"),
            (String::new(), Some((true, false)))
        );
        assert_eq!(
            strip_echoime_meta("normal comment"),
            ("normal comment".to_string(), None)
        );
    }
}
