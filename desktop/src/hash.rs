/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub fn to_hex_upper(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

pub fn sha256_hex_upper_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    to_hex_upper(&hasher.finalize())
}

pub fn sha256_hex_upper_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(to_hex_upper(&hasher.finalize()))
}

pub fn hash_text(text: &str) -> String {
    sha256_hex_upper_bytes(text.as_bytes())
}

pub fn hash_file_from_content_hash(file_name: &str, content_sha256_upper: &str) -> String {
    sha256_hex_upper_bytes(format!("{file_name}|{content_sha256_upper}").as_bytes())
}

pub fn hash_file(file_name: &str, path: &Path) -> io::Result<String> {
    let content_hash = sha256_hex_upper_file(path)?;
    Ok(hash_file_from_content_hash(file_name, &content_hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_file_hash_match_android() {
        assert_eq!(
            hash_text("hello"),
            "2CF24DBA5FB0A30E26E83B2AC5B9E29E1B161E5C1FA7425E73043362938B9824"
        );
        let content_hash = sha256_hex_upper_bytes(b"abc");
        let combined = hash_file_from_content_hash("demo.txt", &content_hash);
        assert_eq!(combined.len(), 64);
        assert!(combined.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }
}
