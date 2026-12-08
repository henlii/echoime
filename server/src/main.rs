/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use echoime_sync_server::cleanup::run_cleanup_once;
use echoime_sync_server::config::ServerConfig;
use echoime_sync_server::{build_router, AppState};
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut config_path: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--config" | "-c" if i + 1 < args.len() => {
                config_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--version" | "-V" => {
                println!("echoime-sync-server {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            _ => i += 1,
        }
    }

    let cfg = match ServerConfig::load(config_path.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = cfg.ensure_dirs() {
        eprintln!("{e}");
        std::process::exit(1);
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cfg.worker_threads)
        .enable_all()
        .build()
        .expect("创建 Tokio 运行时失败");

    rt.block_on(async move {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let state = AppState::new_with_shutdown(cfg.clone(), shutdown_rx.clone());
        let app = build_router(state.clone());

        // 后台定时清理任务（每小时运行一次）
        {
            let cleanup_cfg = cfg.clone();
            let mut rx = shutdown_rx.clone();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(3600));
                ticker.tick().await;
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {
                            run_cleanup_once(&cleanup_cfg).await;
                        }
                        _ = rx.changed() => break,
                    }
                }
            });
        }

        let mut handles = Vec::new();
        for addr in &cfg.bind {
            let listener = match TcpListener::bind(addr).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("绑定监听地址 {addr} 失败：{e}");
                    std::process::exit(1);
                }
            };
            eprintln!("echoime-sync-server 已监听 http://{addr}");
            let router = app.clone();
            let mut rx = shutdown_rx.clone();
            handles.push(tokio::spawn(async move {
                let _ = axum::serve(listener, router)
                    .with_graceful_shutdown(async move {
                        let _ = rx.changed().await;
                    })
                    .await;
            }));
        }

        wait_shutdown_signal().await;
        eprintln!("收到退出信号，正在优雅关闭…");
        let _ = shutdown_tx.send(true);
        for h in handles {
            let _ = h.await;
        }
    });
}

async fn wait_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
