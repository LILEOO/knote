use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::Arc;

use knote_core::{AccessMode, CoreError, PathGuard, TreeEntry, TreeEntryKind, VaultService};
use tempfile::TempDir;

fn make_fixture_vault() -> TempDir {
    let dir = TempDir::new().expect("create temp vault");
    let root = dir.path();

    fs::create_dir_all(root.join("秘钥存储")).unwrap();
    fs::write(root.join("秘钥存储/keys.md"), "SECRET_API_KEY=do-not-leak").unwrap();

    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/config"), "[core]\n").unwrap();

    fs::create_dir_all(root.join(".vault-meta")).unwrap();
    fs::write(root.join(".vault-meta/ledger.json"), "{}").unwrap();

    fs::create_dir_all(root.join(".obsidian")).unwrap();
    fs::write(root.join(".obsidian/app.json"), "{}").unwrap();

    fs::create_dir_all(root.join("proj")).unwrap();
    fs::write(root.join("proj/ok.md"), "# OK\nhello").unwrap();

    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(root.join("notes/private.md"), "personal note").unwrap();

    fs::create_dir_all(root.join("2026平台迁移")).unwrap();
    fs::write(
        root.join("2026平台迁移/4. 现场对接与陈工沟通录音.md"),
        "# 现场对接\r\n第一行\r\n第二行\r\n",
    )
    .unwrap();

    symlink(
        root.join("秘钥存储/keys.md"),
        root.join("proj/leak.md"),
    )
    .unwrap();
    symlink("/etc/hosts", root.join("proj/outside.md")).unwrap();

    // Broken symlink pointing into hard deny / outside vault
    symlink(
        root.join("秘钥存储/missing.md"),
        root.join("proj/broken-leak.md"),
    )
    .unwrap();
    symlink(
        PathBuf::from("/tmp/knote-nonexistent-outside-target.md"),
        root.join("proj/broken-outside.md"),
    )
    .unwrap();

    dir
}

fn collect_all_paths(entries: &[TreeEntry], out: &mut Vec<String>) {
    for e in entries {
        out.push(e.path.clone());
        if let Some(children) = &e.children {
            collect_all_paths(children, out);
        }
    }
}

#[test]
fn denies_secret_dir_and_symlink_escape() {
    let tmp = make_fixture_vault();
    let guard = PathGuard::new(tmp.path().to_path_buf(), vec![], vec![]).expect("init guard");

    assert!(matches!(
        guard.resolve_vault_path("秘钥存储/keys.md", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path(".git/config", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path(".vault-meta/ledger.json", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path(".obsidian/app.json", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("proj/leak.md", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("proj/outside.md", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("proj/broken-leak.md", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("proj/broken-outside.md", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("../etc/hosts", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("/etc/hosts", AccessMode::Read),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(guard.resolve_vault_path("proj/ok.md", AccessMode::Read).is_ok());

    // Read-only protected zone: readable and human-writable, but agent-write denied
    assert!(guard
        .resolve_vault_path("notes/private.md", AccessMode::Read)
        .is_ok());
    assert!(guard
        .resolve_vault_path("notes/private.md", AccessMode::WriteHuman)
        .is_ok());
    assert!(matches!(
        guard.resolve_vault_path("notes/private.md", AccessMode::WriteAgent),
        Err(CoreError::AccessDenied(_))
    ));
}

#[test]
fn denies_case_variants_of_hard_deny_and_protected_zones() {
    let tmp = make_fixture_vault();
    let guard = PathGuard::new(tmp.path().to_path_buf(), vec![], vec![]).expect("init guard");

    for denied in [
        ".GIT/config",
        ".OBSIDIAN/app.json",
        ".OBSIDIAN/new.json",
        ".VAULT-META/ledger.json",
        ".VAULT-META/new.json",
    ] {
        assert!(
            matches!(
                guard.resolve_vault_path(denied, AccessMode::Read),
                Err(CoreError::AccessDenied(_))
            ),
            "expected AccessDenied for Read on {denied}"
        );
        assert!(
            matches!(
                guard.resolve_vault_path(denied, AccessMode::WriteHuman),
                Err(CoreError::AccessDenied(_))
            ),
            "expected AccessDenied for WriteHuman on {denied}"
        );
    }

    assert!(matches!(
        guard.resolve_vault_path("NOTES/private.md", AccessMode::WriteAgent),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("NOTES/new.md", AccessMode::WriteAgent),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(guard
        .resolve_vault_path("NOTES/private.md", AccessMode::Read)
        .is_ok());
    assert!(guard
        .resolve_vault_path("NOTES/private.md", AccessMode::WriteHuman)
        .is_ok());
}

#[test]
fn list_tree_skips_cyclic_and_aliased_directory_symlinks() {
    let tmp = make_fixture_vault();
    let root = tmp.path();

    // Cyclic symlink pointing to vault root ancestor
    symlink("..", root.join("proj/self")).unwrap();
    // Non-cyclic internal symlink pointing to sibling directory
    symlink("../2026平台迁移", root.join("proj/symdir")).unwrap();

    let guard = Arc::new(PathGuard::new(root.to_path_buf(), vec![], vec![]).unwrap());
    let vault = VaultService::new(guard);

    let entries = vault.list_tree(None).expect("list tree must not overflow");
    let mut paths = Vec::new();
    collect_all_paths(&entries, &mut paths);

    assert!(!paths.iter().any(|p| p == "proj/self" || p.starts_with("proj/self/")));
    assert!(!paths.iter().any(|p| p == "proj/symdir" || p.starts_with("proj/symdir/")));
    assert!(paths
        .iter()
        .any(|p| p == "2026平台迁移/4. 现场对接与陈工沟通录音.md"));
}

#[test]
fn core_error_payload_preserves_structured_status_and_code() {
    let conflict = CoreError::Conflict("stale sha256".into()).to_payload();
    let conflict_json = serde_json::to_value(&conflict).unwrap();
    assert_eq!(conflict_json["status"], 409);
    assert_eq!(conflict_json["code"], "conflict");
    assert!(conflict_json["message"].as_str().unwrap().contains("stale sha256"));

    let denied = CoreError::AccessDenied("forbidden".into()).to_payload();
    let denied_json = serde_json::to_value(&denied).unwrap();
    assert_eq!(denied_json["status"], 403);
    assert_eq!(denied_json["code"], "access_denied");
    assert!(denied_json["message"].as_str().unwrap().contains("forbidden"));
}

#[test]
fn list_tree_omits_all_hard_deny_and_escaping_symlinks() {
    let tmp = make_fixture_vault();
    let guard = Arc::new(PathGuard::new(tmp.path().to_path_buf(), vec![], vec![]).unwrap());
    let vault = VaultService::new(guard);

    let entries = vault.list_tree(None).expect("list root tree");
    let mut paths = Vec::new();
    collect_all_paths(&entries, &mut paths);

    for forbidden in [
        "秘钥存储",
        ".git",
        ".vault-meta",
        ".obsidian",
        "proj/leak.md",
        "proj/outside.md",
        "proj/broken-leak.md",
        "proj/broken-outside.md",
    ] {
        assert!(
            !paths.iter().any(|p| p == forbidden || p.starts_with(&format!("{forbidden}/"))),
            "forbidden path leaked in tree: {forbidden} (all paths: {paths:?})"
        );
    }

    assert!(paths.iter().any(|p| p == "proj/ok.md"));
    assert!(paths
        .iter()
        .any(|p| p == "2026平台迁移/4. 现场对接与陈工沟通录音.md"));

    let proj_entry = entries.iter().find(|e| e.name == "proj").unwrap();
    assert_eq!(proj_entry.kind, TreeEntryKind::Dir);
}

#[test]
fn reads_and_atomically_writes_cjk_filename_with_sha256_lock() {
    let tmp = make_fixture_vault();
    let guard = Arc::new(PathGuard::new(tmp.path().to_path_buf(), vec![], vec![]).unwrap());
    let vault = VaultService::new(guard);
    let rel = "2026平台迁移/4. 现场对接与陈工沟通录音.md";

    let doc = vault.read_note(rel).expect("read cjk note");
    assert_eq!(doc.path, rel);
    assert_eq!(doc.content, "# 现场对接\r\n第一行\r\n第二行\r\n");
    assert!(!doc.readonly_protected);
    assert_eq!(doc.sha256.len(), 64);

    // Atomic write preserving CRLF and validating expected_sha256
    let updated_content = "# 现场对接\r\n第一行\r\n第二行\r\n新增备注：陈工确认\r\n";
    let saved = vault
        .write_note_human(rel, updated_content, Some(&doc.sha256))
        .expect("atomic write should succeed");
    assert_eq!(saved.content, updated_content);
    assert_ne!(saved.sha256, doc.sha256);

    // Stale expected_sha256 must fail with Conflict without overwriting
    let err = vault
        .write_note_human(rel, "OVERWRITTEN", Some(&doc.sha256))
        .expect_err("stale sha256 must conflict");
    assert!(matches!(err, CoreError::Conflict(_)));

    // Verify original persisted content intact & no leftover temp files
    let reread = vault.read_note(rel).unwrap();
    assert_eq!(reread.content, updated_content);
    assert_eq!(reread.sha256, saved.sha256);

    let dir_items: Vec<_> = fs::read_dir(tmp.path().join("2026平台迁移"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!dir_items.iter().any(|n| n.starts_with(".knote.tmp.")));
}

#[test]
fn rejects_malformed_utf8_without_panicking() {
    let tmp = make_fixture_vault();
    fs::write(tmp.path().join("proj/bad.md"), [0xff, 0xfe, 0x80]).unwrap();
    let guard = Arc::new(PathGuard::new(tmp.path().to_path_buf(), vec![], vec![]).unwrap());
    let vault = VaultService::new(guard);

    let err = vault
        .read_note("proj/bad.md")
        .expect_err("malformed utf-8 must return typed error");
    assert!(matches!(err, CoreError::InvalidInput(_)));
}

#[tokio::test]
async fn http_api_enforces_bearer_auth_and_sha256_conflict() {
    use http_body_util::{BodyExt, Empty, Full};
    use hyper::body::Bytes;
    use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
    use hyper::Request;
    use hyper_util::rt::TokioIo;
    use knote_core::CoreApp;
    use tokio::net::TcpStream;

    let vault_dir = make_fixture_vault();
    let runtime_dir = TempDir::new().unwrap();
    let app = CoreApp::new(vault_dir.path().to_path_buf(), vec![], vec![]).unwrap();
    let handle = app.start_uds_server(runtime_dir.path()).await.unwrap();
    let addr = format!("127.0.0.1:{}", handle.info.http_port);
    let agent_token = handle.info.bearer_token.clone();
    let human_json: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(runtime_dir.path().join(knote_core::HUMAN_RUNTIME_JSON_NAME)).unwrap(),
    )
    .unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();
    assert_ne!(agent_token, human_token);

    // Missing Bearer token -> 401
    let stream = TcpStream::connect(&addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let unauth_req = Request::builder()
        .method("GET")
        .uri("/api/v1/vault/tree")
        .header(HOST, &addr)
        .body(Empty::<Bytes>::new())
        .unwrap();
    let unauth_res = sender.send_request(unauth_req).await.unwrap();
    assert_eq!(unauth_res.status().as_u16(), 401);

    // Authorized GET /api/v1/vault/note with agent token
    let stream = TcpStream::connect(&addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let get_req = Request::builder()
        .method("GET")
        .uri("/api/v1/vault/note?path=proj/ok.md")
        .header(HOST, &addr)
        .header(AUTHORIZATION, format!("Bearer {agent_token}"))
        .body(Empty::<Bytes>::new())
        .unwrap();
    let get_res = sender.send_request(get_req).await.unwrap();
    assert_eq!(get_res.status().as_u16(), 200);
    let body = get_res.into_body().collect().await.unwrap().to_bytes();
    let doc: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let sha = doc["sha256"].as_str().unwrap().to_string();

    // PUT with agent token (even claiming X-Knote-Caller: human) -> 403 AccessDenied
    let stream = TcpStream::connect(&addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let agent_write_payload = serde_json::json!({
        "path": "proj/ok.md",
        "content": "agent spoofed human write",
        "expected_sha256": sha
    })
    .to_string();
    let agent_write_req = Request::builder()
        .method("PUT")
        .uri("/api/v1/vault/note")
        .header(HOST, &addr)
        .header(AUTHORIZATION, format!("Bearer {agent_token}"))
        .header("x-knote-caller", "human")
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(agent_write_payload)))
        .unwrap();
    let agent_write_res = sender.send_request(agent_write_req).await.unwrap();
    assert_eq!(agent_write_res.status().as_u16(), 403);

    // PUT with human token and stale sha256 -> 409 Conflict
    let stream = TcpStream::connect(&addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let stale_payload = serde_json::json!({
        "path": "proj/ok.md",
        "content": "stale update",
        "expected_sha256": "0000000000000000000000000000000000000000000000000000000000000000"
    })
    .to_string();
    let conflict_req = Request::builder()
        .method("PUT")
        .uri("/api/v1/vault/note")
        .header(HOST, &addr)
        .header(AUTHORIZATION, format!("Bearer {human_token}"))
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(stale_payload)))
        .unwrap();
    let conflict_res = sender.send_request(conflict_req).await.unwrap();
    assert_eq!(conflict_res.status().as_u16(), 409);

    // PUT with human token and valid sha256 -> 200 OK
    let stream = TcpStream::connect(&addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let ok_payload = serde_json::json!({
        "path": "proj/ok.md",
        "content": "# OK\nupdated via http",
        "expected_sha256": sha
    })
    .to_string();
    let ok_req = Request::builder()
        .method("PUT")
        .uri("/api/v1/vault/note")
        .header(HOST, &addr)
        .header(AUTHORIZATION, format!("Bearer {human_token}"))
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(ok_payload)))
        .unwrap();
    let ok_res = sender.send_request(ok_req).await.unwrap();
    assert_eq!(ok_res.status().as_u16(), 200);

    // Unauthorized WebSocket endpoint -> 401
    let stream = TcpStream::connect(&addr).await.unwrap();
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let ws_unauth_req = Request::builder()
        .method("GET")
        .uri("/api/v1/events")
        .header(HOST, &addr)
        .body(Empty::<Bytes>::new())
        .unwrap();
    let ws_unauth_res = sender.send_request(ws_unauth_req).await.unwrap();
    assert_eq!(ws_unauth_res.status().as_u16(), 401);

    handle.shutdown().await;
}

#[test]
fn parses_colon_separated_env_path_list_and_protects_private_zone() {
    let tmp = make_fixture_vault();
    fs::create_dir_all(tmp.path().join("private")).unwrap();
    fs::write(tmp.path().join("private/journal.md"), "private journal").unwrap();

    let key = "KNOTE_TEST_ENV_PATH_LIST_UNIQUE";
    // SAFETY: unique test-only env var accessed solely within this test.
    unsafe {
        std::env::set_var(key, "extra-protected::custom/file.md:");
    }
    let parsed = knote_core::parse_env_path_list(key);
    unsafe {
        std::env::remove_var(key);
    }
    assert_eq!(
        parsed,
        vec![PathBuf::from("extra-protected"), PathBuf::from("custom/file.md")]
    );

    let guard = PathGuard::new(tmp.path().to_path_buf(), vec![], parsed).unwrap();
    assert!(matches!(
        guard.resolve_vault_path("private/journal.md", AccessMode::WriteAgent),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(guard
        .resolve_vault_path("private/journal.md", AccessMode::WriteHuman)
        .is_ok());
    assert!(matches!(
        guard.resolve_vault_path("extra-protected/doc.md", AccessMode::WriteAgent),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        guard.resolve_vault_path("custom/file.md", AccessMode::WriteAgent),
        Err(CoreError::AccessDenied(_))
    ));
}
