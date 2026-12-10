/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CustomPhrase {
    pub id: String,
    pub code: String,
    pub text: String,
    #[serde(default = "default_phrase_weight")]
    pub weight: i32,
}

fn default_phrase_weight() -> i32 {
    100
}

fn sanitize_table_field(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ").trim().to_string()
}

fn default_table_header(db_name: &str) -> String {
    format!(
        "# Rime table\n\
         # coding: utf-8\n\
         #@/db_name\t{db_name}\n\
         #@/db_type\ttabledb\n\
         # 此行之后不能写注释\n"
    )
}

/// 将用户自定义常用语同步写入 Rime 的 `custom_phrase.txt` 与 `custom_phrase_double.txt`，
/// 首次写入时自动备份原雾凇内置表为 `custom_phrase.builtin.txt`，确保不丢失原内置项且不破坏 Rime 表头格式。
pub fn sync_custom_phrases_to_rime(
    rime_dir: &Path,
    phrases: &[CustomPhrase],
) -> Result<(), String> {
    fs::create_dir_all(rime_dir).map_err(|e| format!("创建 Rime 目录失败：{e}"))?;

    let main_path = rime_dir.join("custom_phrase.txt");
    let builtin_backup = rime_dir.join("custom_phrase.builtin.txt");
    if !builtin_backup.is_file() && main_path.is_file() {
        let _ = fs::copy(&main_path, &builtin_backup);
    }

    let builtin_content = if builtin_backup.is_file() {
        fs::read_to_string(&builtin_backup).unwrap_or_else(|_| default_table_header("custom_phrase.txt"))
    } else {
        default_table_header("custom_phrase.txt")
    };

    let mut existing_pairs: HashSet<(String, String)> = HashSet::new();
    for line in builtin_content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split('\t');
        if let (Some(t), Some(c)) = (parts.next(), parts.next()) {
            existing_pairs.insert((t.trim().to_string(), c.trim().to_string()));
        }
    }

    let mut sorted: Vec<CustomPhrase> = phrases
        .iter()
        .filter_map(|p| {
            let text = sanitize_table_field(&p.text);
            let code = sanitize_table_field(&p.code).to_ascii_lowercase();
            if text.is_empty() || code.is_empty() {
                return None;
            }
            Some(CustomPhrase {
                id: p.id.clone(),
                code,
                text,
                weight: p.weight.clamp(1, 99999),
            })
        })
        .collect();
    sorted.sort_by(|a, b| b.weight.cmp(&a.weight).then_with(|| a.code.cmp(&b.code)));

    let mut user_lines = String::new();
    let mut seen_user: HashSet<(String, String)> = HashSet::new();
    for p in &sorted {
        let key = (p.text.clone(), p.code.clone());
        if existing_pairs.contains(&key) || !seen_user.insert(key) {
            continue;
        }
        user_lines.push_str(&format!("{}\t{}\t{}\n", p.text, p.code, p.weight));
    }

    let mut final_main = builtin_content;
    if !final_main.ends_with('\n') {
        final_main.push('\n');
    }
    final_main.push_str(&user_lines);
    write_atomic(&main_path, final_main.as_bytes())?;

    // 同时生成/更新双拼专用的 custom_phrase_double.txt（同样备份并保留可能已存在的内置项，且去重）
    let double_path = rime_dir.join("custom_phrase_double.txt");
    let double_backup = rime_dir.join("custom_phrase_double.builtin.txt");
    if !double_backup.is_file() && double_path.is_file() {
        let _ = fs::copy(&double_path, &double_backup);
    }
    let mut double_body = if double_backup.is_file() {
        fs::read_to_string(&double_backup)
            .unwrap_or_else(|_| default_table_header("custom_phrase_double.txt"))
    } else {
        default_table_header("custom_phrase_double.txt")
    };
    if !double_body.ends_with('\n') {
        double_body.push('\n');
    }
    double_body.push_str(&user_lines);
    write_atomic(&double_path, double_body.as_bytes())?;
    Ok(())
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("txt.tmp");
    fs::write(&tmp, data).map_err(|e| format!("写入 {} 失败：{e}", tmp.display()))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("替换 {} 失败：{e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_preserves_builtin_and_writes_double_pinyin_table() {
        let dir = std::env::temp_dir().join(format!(
            "echoime_phrase_test_{}_{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        fs::create_dir_all(&dir).unwrap();
        let builtin = "# Rime table\n# coding: utf-8\n#@/db_name\tcustom_phrase.txt\n#@/db_type\ttabledb\n# 此行之后不能写注释\nAmazon\tamazon\t1\n";
        fs::write(dir.join("custom_phrase.txt"), builtin).unwrap();

        let phrases = vec![
            CustomPhrase {
                id: "p1".into(),
                code: "yx".into(),
                text: "user@example.com".into(),
                weight: 100,
            },
            CustomPhrase {
                id: "p2".into(),
                code: "dz\t\n".into(),
                text: "北京市\t朝阳区".into(),
                weight: 200,
            },
        ];
        sync_custom_phrases_to_rime(&dir, &phrases).unwrap();

        let main_txt = fs::read_to_string(dir.join("custom_phrase.txt")).unwrap();
        assert!(main_txt.contains("Amazon\tamazon\t1"));
        assert!(main_txt.contains("user@example.com\tyx\t100"));
        assert!(main_txt.contains("北京市 朝阳区\tdz\t200"));

        let double_txt = fs::read_to_string(dir.join("custom_phrase_double.txt")).unwrap();
        assert!(double_txt.contains("#@/db_name\tcustom_phrase_double.txt"));
        assert!(double_txt.contains("user@example.com\tyx\t100"));

        // 删除后应只保留内置项
        sync_custom_phrases_to_rime(&dir, &[]).unwrap();
        let after_del = fs::read_to_string(dir.join("custom_phrase.txt")).unwrap();
        assert!(after_del.contains("Amazon\tamazon\t1"));
        assert!(!after_del.contains("user@example.com"));

        let _ = fs::remove_dir_all(&dir);
    }
}
