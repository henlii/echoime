/*
 * SPDX-License-Identifier: GPL-3.0-or-later
 * SPDX-FileCopyrightText: Copyright 2026 EchoIME Contributors
 */
use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use echoime_sync_server::cleanup::run_cleanup_once;
use echoime_sync_server::config::ServerConfig;
use echoime_sync_server::events::ServerEvent;
use echoime_sync_server::{build_router, AppState};
use http_body_util::BodyExt;
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

fn temp_data_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "echoime_srv_test_{tag}_{}_{}",
        std::process::id(),
        rand::random::<u32>()
    ));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn make_state(dir: PathBuf) -> Arc<AppState> {
    let mut cfg = ServerConfig::default();
    cfg.data_dir = dir;
    cfg.username = "alice".to_string();
    cfg.password = "secret123".to_string();
    cfg.token = "tok-xyz-789".to_string();
    cfg.validate().unwrap();
    cfg.ensure_dirs().unwrap();
    AppState::new(cfg)
}

fn basic_hdr(u: &str, p: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{u}:{p}")))
}

#[tokio::test]
async fn auth_and_health() {
    let dir = temp_data_dir("auth");
    let app = build_router(make_state(dir.clone()));

    let r_unauth = app
        .clone()
        .oneshot(Request::get("/api/v1/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    let r_basic = app
        .clone()
        .oneshot(
            Request::get("/api/v1/health")
                .header(header::AUTHORIZATION, basic_hdr("alice", "secret123"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_basic.status(), StatusCode::OK);
    let body = r_basic.into_body().collect().await.unwrap().to_bytes();
    let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(v["server"], "echoime-sync-server");

    let r_bearer = app
        .oneshot(
            Request::get("/api/v1/health")
                .header(header::AUTHORIZATION, "Bearer tok-xyz-789")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bearer.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn clipboard_roundtrip_etag_and_sse() {
    let dir = temp_data_dir("clip");
    let state = make_state(dir.clone());
    let mut rx = state.events.subscribe();
    let app = build_router(state);
    let auth = basic_hdr("alice", "secret123");

    // Initially 404
    let r0 = app
        .clone()
        .oneshot(
            Request::get("/SyncClipboard.json")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r0.status(), StatusCode::NOT_FOUND);

    // Upload attachment file
    let r_file = app
        .clone()
        .oneshot(
            Request::put("/file/hello.txt")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::from("hello attachment"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_file.status(), StatusCode::CREATED);

    // Put SyncClipboard.json
    let payload = r#"{"type":"File","text":"hello.txt","hash":"ABC","hasData":true,"dataName":"hello.txt","size":16}"#;
    let r_put = app
        .clone()
        .oneshot(
            Request::put("/SyncClipboard.json")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::from(payload))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_put.status(), StatusCode::OK);
    let etag = r_put
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    // SSE event emitted
    let ev = rx.try_recv().unwrap();
    match ev {
        ServerEvent::Clipboard { hash, .. } => assert_eq!(hash, "ABC"),
        _ => panic!("expected clipboard event"),
    }

    // GET with If-None-Match -> 304
    let r_304 = app
        .clone()
        .oneshot(
            Request::get("/SyncClipboard.json")
                .header(header::AUTHORIZATION, &auth)
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_304.status(), StatusCode::NOT_MODIFIED);

    // Download attachment
    let r_dl = app
        .clone()
        .oneshot(
            Request::get("/file/hello.txt")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_dl.status(), StatusCode::OK);
    let bytes = r_dl.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&bytes[..], b"hello attachment");

    // Path traversal rejected
    let r_bad = app
        .oneshot(
            Request::get("/file/..%2Fsecret")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn webdav_lifecycle_isolation_and_transfer_sse() {
    let dir = temp_data_dir("dav");
    let state = make_state(dir.clone());
    let mut rx = state.events.subscribe();
    let app = build_router(state.clone());
    let auth = basic_hdr("alice", "secret123");

    // MKCOL device dir & transfer inbox
    for p in [
        "/dev-a",
        "/echoime-transfer",
        "/echoime-transfer/inbox",
        "/echoime-transfer/inbox/dev-b",
    ] {
        let r = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::from_bytes(b"MKCOL").unwrap())
                    .uri(p)
                    .header(header::AUTHORIZATION, &auth)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::CREATED);
    }

    // PUT Rime file & transfer file
    let r_rime = app
        .clone()
        .oneshot(
            Request::put("/dev-a/luna_pinyin.userdb.txt")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::from("0123456789"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rime.status(), StatusCode::CREATED);

    let r_tr = app
        .clone()
        .oneshot(
            Request::put("/echoime-transfer/inbox/dev-b/doc.pdf")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::from("pdf-data"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_tr.status(), StatusCode::CREATED);

    // Transfer SSE event emitted
    let ev = rx.try_recv().unwrap();
    match ev {
        ServerEvent::Transfer {
            target_node,
            file_name,
            bucket,
            ..
        } => {
            assert_eq!(target_node, "dev-b");
            assert_eq!(file_name, "doc.pdf");
            assert_eq!(bucket, "inbox");
        }
        _ => panic!("expected transfer event"),
    }

    // Range GET
    let r_range = app
        .clone()
        .oneshot(
            Request::get("/dev-a/luna_pinyin.userdb.txt")
                .header(header::AUTHORIZATION, &auth)
                .header(header::RANGE, "bytes=2-5")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_range.status(), StatusCode::PARTIAL_CONTENT);
    let rb = r_range.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(&rb[..], b"2345");

    // PROPFIND / does not expose clipboard
    let r_pf = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::from_bytes(b"PROPFIND").unwrap())
                .uri("/")
                .header(header::AUTHORIZATION, &auth)
                .header("Depth", "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_pf.status(), StatusCode::MULTI_STATUS);
    let xml = String::from_utf8(r_pf.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(xml.contains("/dev-a/"));
    assert!(!xml.contains("SyncClipboard.json"));

    // MOVE file
    let r_mv = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::from_bytes(b"MOVE").unwrap())
                .uri("/dev-a/luna_pinyin.userdb.txt")
                .header(header::AUTHORIZATION, &auth)
                .header("Destination", "http://127.0.0.1:5034/dev-a/moved.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_mv.status(), StatusCode::CREATED);

    // Self-MOVE must preserve file
    let r_self_mv = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::from_bytes(b"MOVE").unwrap())
                .uri("/dev-a/moved.txt")
                .header(header::AUTHORIZATION, &auth)
                .header("Destination", "http://127.0.0.1:5034/dev-a/moved.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_self_mv.status(), StatusCode::NO_CONTENT);
    assert!(dir.join("dav/dev-a/moved.txt").is_file());

    // Directory COPY must return 501 without deleting target
    let r_dir_cp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::from_bytes(b"COPY").unwrap())
                .uri("/dev-a")
                .header(header::AUTHORIZATION, &auth)
                .header("Destination", "http://127.0.0.1:5034/dev-a/moved.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_dir_cp.status(), StatusCode::NOT_IMPLEMENTED);
    assert!(dir.join("dav/dev-a/moved.txt").is_file());

    // Dangling symlink inside dav_dir must be rejected
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("/tmp/nonexistent_echoime_escape", dir.join("dav/dev-a/badlink")).unwrap();
        let r_sym = app
            .clone()
            .oneshot(
                Request::put("/dev-a/badlink")
                    .header(header::AUTHORIZATION, &auth)
                    .body(Body::from("x"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_sym.status(), StatusCode::FORBIDDEN);
    }

    // Cleanup preserves Rime files
    run_cleanup_once(&state.config).await;
    assert!(dir.join("dav/dev-a/moved.txt").is_file());

    // Traversal rejected
    let r_trav = app
        .oneshot(
            Request::get("/dev-a/..%2F..%2Fetc%2Fpasswd")
                .header(header::AUTHORIZATION, &auth)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_trav.status(), StatusCode::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(dir);
}
