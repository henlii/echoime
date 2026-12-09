/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=webui/dist/index.html");
    println!("cargo:rerun-if-changed=assets/echoime.rc");
    println!("cargo:rerun-if-changed=assets/echoime.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
        let res_obj = out_dir.join("echoime_res.o");
        let windres = if Command::new("x86_64-w64-mingw32-windres")
            .arg("--version")
            .output()
            .is_ok()
        {
            "x86_64-w64-mingw32-windres"
        } else {
            "windres"
        };
        let status = Command::new(windres)
            .args(["-I", "assets", "-i", "assets/echoime.rc", "-O", "coff", "-o"])
            .arg(&res_obj)
            .status()
            .expect("failed to run windres for echoime.rc");
        assert!(status.success(), "windres failed compiling assets/echoime.rc");
        println!("cargo:rustc-link-arg={}", res_obj.display());
    }
}
