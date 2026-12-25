use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::Request;
use hyper_util::rt::TokioIo;
use knote_core::policy::path_guard::AccessMode;
use knote_core::policy::settings::VaultSettings;
use knote_core::project::registry::UpsertSpaceReq;
use knote_core::proposal::types::{CallerRole, ProposalWarning};
use knote_core::{CoreApp, CoreError, HUMAN_RUNTIME_JSON_NAME};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::UnixStream;

fn setup_app() -> (TempDir, CoreApp) {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let runtime_dir = tmp.path().join("runtime");
    fs::create_dir_all(&vault_dir).expect("create vault dir");
    fs::create_dir_all(&runtime_dir).expect("create runtime dir");
    let shadow_db = runtime_dir.join("shadow.sqlite");
    let app = CoreApp::with_shadow_db(vault_dir, vec![], vec![], &shadow_db).expect("create app");
    (tmp, app)
}

#[test]
fn create_folder_and_arbitrary_utf8_file_rejects_overwrite_and_hard_deny() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    // Create nested folder
    let created_dir = app.vault().create_folder("工作区/子目录").unwrap();
    assert_eq!(created_dir, "工作区/子目录");
    assert!(root.join("工作区/子目录").is_dir());

    // Creating an existing folder fails with Conflict
    let dup_dir = app.vault().create_folder("工作区/子目录");
    assert!(matches!(dup_dir, Err(CoreError::Conflict(_))), "got {dup_dir:?}");

    // Create arbitrary UTF-8 files (.json, .py, .md)
    let json_doc = app
        .vault()
        .create_file_human("工作区/子目录/config.json", "{\n  \"ok\": true\n}\n")
        .unwrap();
    assert_eq!(json_doc.path, "工作区/子目录/config.json");
    assert_eq!(
        fs::read_to_string(root.join("工作区/子目录/config.json")).unwrap(),
        "{\n  \"ok\": true\n}\n"
    );

    let md_doc = app
        .vault()
        .create_file_human("工作区/子目录/readme.md", "# Hello\n\nBody text.\n")
        .unwrap();
    assert_eq!(md_doc.path, "工作区/子目录/readme.md");
    assert!(!md_doc.sha256.is_empty());

    // Overwriting an existing file is rejected with Conflict
    let overwrite = app
        .vault()
        .create_file_human("工作区/子目录/config.json", "{}");
    assert!(matches!(overwrite, Err(CoreError::Conflict(_))), "got {overwrite:?}");

    // Hard-deny and .agent-kb and traversal paths are strictly rejected
    for bad in [
        "秘钥存储/leak",
        "秘钥存储/leak.txt",
        ".git/hooks/evil",
        ".obsidian/app.json",
        ".agent-kb/settings.yaml",
        "../outside",
    ] {
        assert!(
            matches!(
                app.vault().create_folder(bad),
                Err(CoreError::AccessDenied(_))
            ),
            "create_folder should deny '{bad}'"
        );
        assert!(
            matches!(
                app.vault().create_file_human(bad, "x"),
                Err(CoreError::AccessDenied(_))
            ),
            "create_file_human should deny '{bad}'"
        );
    }

    // Empty / "." rejected
    assert!(matches!(
        app.vault().create_folder(""),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        app.vault().create_folder("."),
        Err(CoreError::InvalidInput(_))
    ));
    assert!(matches!(
        app.vault().create_file_human("", "x"),
        Err(CoreError::InvalidInput(_))
    ));
}

#[test]
fn rename_note_relinks_backlinks_and_warns_without_editing_protected_zone() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    fs::create_dir_all(root.join("inbox")).unwrap();
    fs::create_dir_all(root.join("projects/alpha")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();

    fs::write(
        root.join("inbox/meeting.md"),
        "---\naudio: meeting.m4a\n---\n# 需求评审\n\n内容。\n",
    )
    .unwrap();
    fs::write(root.join("inbox/meeting.m4a"), b"fake-audio-bytes").unwrap();
    fs::write(
        root.join("projects/alpha/overview.md"),
        "# 总览\n\n参考 [[inbox/meeting|评审纪要]] 和 [[meeting]]。\n",
    )
    .unwrap();
    let protected_original = "# 保护区笔记\n\n这里引用了 [[inbox/meeting]]。\n";
    fs::write(root.join("notes/final.md"), protected_original).unwrap();

    app.graph().full_reindex().unwrap();

    let res = app
        .rename_or_move_human("inbox/meeting.md", "projects/alpha/需求评审纪要.md")
        .unwrap();

    assert_eq!(res.from, "inbox/meeting.md");
    assert_eq!(res.to, "projects/alpha/需求评审纪要.md");
    assert!(!root.join("inbox/meeting.md").exists());
    assert!(root.join("projects/alpha/需求评审纪要.md").exists());

    // Companion audio moved alongside note and frontmatter updated
    assert!(!root.join("inbox/meeting.m4a").exists());
    assert!(root.join("projects/alpha/meeting.m4a").exists());

    // Non-protected backlink rewritten automatically
    let overview = fs::read_to_string(root.join("projects/alpha/overview.md")).unwrap();
    assert!(
        overview.contains("[[projects/alpha/需求评审纪要|评审纪要]]"),
        "expected rewritten path link, got: {overview}"
    );
    assert!(
        overview.contains("[[需求评审纪要]]"),
        "expected rewritten stem link, got: {overview}"
    );
    assert!(res.relinked_files.contains(&"projects/alpha/overview.md".to_string()));

    // Protected backlink MUST remain untouched and produce explicit ProtectedBacklinkWarning
    let protected_after = fs::read_to_string(root.join("notes/final.md")).unwrap();
    assert_eq!(protected_after, protected_original);
    assert!(
        res.warnings.iter().any(|w| matches!(
            w,
            ProposalWarning::ProtectedBacklinkWarning { path, .. } if path == "notes/final.md"
        )),
        "expected ProtectedBacklinkWarning for notes/final.md, got {:?}",
        res.warnings
    );

    // Shadow index refreshed for the moved note
    let hits = app.graph().search_lexical("需求评审", None, &[]).unwrap();
    assert!(hits.iter().any(|h| h.path == "projects/alpha/需求评审纪要.md"));
    assert!(!hits.iter().any(|h| h.path == "inbox/meeting.md"));
}

#[test]
fn move_special_folder_updates_projects_yaml_and_nested_subspaces_atomically() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    fs::create_dir_all(root.join("简历文档库/2026年FDE项目")).unwrap();
    fs::write(
        root.join("简历文档库/2026年FDE项目/plan.md"),
        "# 计划\n\n细节。\n",
    )
    .unwrap();
    fs::write(
        root.join("outside.md"),
        "# 外部\n\n链接 [[简历文档库/2026年FDE项目/plan]]。\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("inbox")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(root.join("notes/memo.md"), "# 个人成品\n").unwrap();

    // Register parent & nested special folders
    let parent_space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("resume-root".into()),
                vault_dir: "简历文档库".into(),
                display_name: Some("简历库".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    let child_space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("fde-2026".into()),
                vault_dir: "简历文档库/2026年FDE项目".into(),
                display_name: Some("FDE项目".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    assert_eq!(parent_space.id, "resume-root");
    assert_eq!(child_space.id, "fde-2026");

    // Configure inbox_dir in settings.yaml
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("inbox".into()),
                ..VaultSettings::default()
            },
        )
        .unwrap();

    app.graph().full_reindex().unwrap();

    // Rename parent special folder -> both parent and nested child spaces migrate atomically
    let res = app
        .rename_or_move_human("简历文档库", "职业档案")
        .unwrap();
    assert_eq!(res.from, "简历文档库");
    assert_eq!(res.to, "职业档案");
    assert!(res.updated_spaces.contains(&"resume-root".to_string()));
    assert!(res.updated_spaces.contains(&"fde-2026".to_string()));
    assert_eq!(
        app.projects().get("resume-root").unwrap().vault_dir,
        "职业档案"
    );
    assert_eq!(
        app.projects().get("fde-2026").unwrap().vault_dir,
        "职业档案/2026年FDE项目"
    );
    let outside = fs::read_to_string(root.join("outside.md")).unwrap();
    assert!(
        outside.contains("[[职业档案/2026年FDE项目/plan]]"),
        "expected backlink rewrite after folder move, got: {outside}"
    );

    // Rename inbox -> settings.yaml inbox_dir migrates
    app.rename_or_move_human("inbox", "收件箱").unwrap();
    assert_eq!(
        app.settings().load().unwrap().inbox_dir.as_deref(),
        Some("收件箱")
    );

    // Rename built-in protected root `notes/` -> settings.yaml protected_paths records new path
    // AND PathGuard immediately keeps read-only protection enforced without restart!
    app.rename_or_move_human("notes", "个人成品").unwrap();
    let settings = app.settings().load().unwrap();
    assert!(
        settings.protected_paths.iter().any(|p| p == "个人成品"),
        "expected '个人成品' in protected_paths, got {:?}",
        settings.protected_paths
    );
    assert!(app.guard().is_protected_rel("个人成品/memo.md"));
    let doc = app.vault().read_note("个人成品/memo.md").unwrap();
    assert!(doc.readonly_protected);
    let agent_write = app
        .guard()
        .resolve_vault_path("个人成品/memo.md", AccessMode::WriteAgent);
    assert!(
        matches!(agent_write, Err(CoreError::AccessDenied(_))),
        "WriteAgent must remain blocked after renaming notes/ -> 个人成品/, got {agent_write:?}"
    );
}

#[test]
fn move_folder_rejects_self_nesting_existing_target_and_symlink_escape() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    fs::create_dir_all(root.join("a/sub")).unwrap();
    fs::write(root.join("a/sub/file.md"), "# file\n").unwrap();
    fs::create_dir_all(root.join("existing")).unwrap();
    fs::write(root.join("existing/keep.md"), "# keep\n").unwrap();
    fs::create_dir_all(root.join("秘钥存储")).unwrap();
    fs::write(root.join("秘钥存储/secret.txt"), "top-secret").unwrap();

    // 1. Self-nesting move: a -> a/b
    let self_nest = app.rename_or_move_human("a", "a/b");
    assert!(
        matches!(self_nest, Err(CoreError::InvalidInput(_))),
        "self-nesting a -> a/b must fail, got {self_nest:?}"
    );
    assert!(root.join("a/sub/file.md").exists());

    // 2. Overwriting existing target directory
    let overwrite = app.rename_or_move_human("a", "existing");
    assert!(
        matches!(overwrite, Err(CoreError::Conflict(_))),
        "overwriting existing target must fail, got {overwrite:?}"
    );
    assert!(root.join("existing/keep.md").exists());

    // 3. Same path move rejected
    let same = app.rename_or_move_human("a", "a");
    assert!(matches!(same, Err(CoreError::InvalidInput(_))));

    // 4. Symlink pointing into 秘钥存储/ (direct & nested inside folder)
    #[cfg(unix)]
    {
        symlink(root.join("秘钥存储"), root.join("link_to_secret")).unwrap();
        let direct_sym = app.rename_or_move_human("link_to_secret", "moved_secret");
        assert!(
            matches!(direct_sym, Err(CoreError::AccessDenied(_))),
            "direct symlink to hard-deny must be rejected, got {direct_sym:?}"
        );

        fs::create_dir_all(root.join("has_evil_link")).unwrap();
        symlink(
            root.join("秘钥存储/secret.txt"),
            root.join("has_evil_link/secret.txt"),
        )
        .unwrap();
        let nested_sym = app.rename_or_move_human("has_evil_link", "renamed_evil");
        assert!(
            matches!(nested_sym, Err(CoreError::AccessDenied(_))),
            "folder containing symlink to hard-deny must be rejected, got {nested_sym:?}"
        );

        let outside_dir = _tmp.path().join("outside");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("ext.txt"), "ext").unwrap();
        symlink(&outside_dir, root.join("link_outside")).unwrap();
        let escape_sym = app.rename_or_move_human("link_outside", "moved_out");
        assert!(
            matches!(escape_sym, Err(CoreError::AccessDenied(_))),
            "symlink escaping vault must be rejected, got {escape_sym:?}"
        );
    }

    // 5. Moving vault root or .agent-kb rejected
    assert!(app.rename_or_move_human("", "renamed_root").is_err());
    assert!(app.rename_or_move_human(".", "renamed_root").is_err());
    assert!(matches!(
        app.rename_or_move_human(".agent-kb", "kb-backup"),
        Err(CoreError::AccessDenied(_))
    ));
}

#[test]
fn trash_item_sends_to_trash_cleans_space_entry_and_blocks_vault_root_or_hard_deny() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    let unique_space_name = format!("knote-trash-test-{}", uuid::Uuid::new_v4().simple());
    fs::create_dir_all(root.join(&unique_space_name)).unwrap();
    fs::write(
        root.join(&unique_space_name).join("note.md"),
        "# 待移入废纸篓\nUNIQUE_TRASH_TOKEN\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("秘钥存储")).unwrap();
    fs::write(root.join("秘钥存储/key.pem"), "secret").unwrap();

    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("trash-space".into()),
                vault_dir: unique_space_name.clone(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    // Block vault root, hard-deny, and .agent-kb
    assert!(app.trash_item_human("").is_err());
    assert!(app.trash_item_human(".").is_err());
    assert!(matches!(
        app.trash_item_human("秘钥存储"),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        app.trash_item_human("秘钥存储/key.pem"),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        app.trash_item_human(".agent-kb"),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        app.trash_item_human(".agent-kb/projects.yaml"),
        Err(CoreError::AccessDenied(_))
    ));

    // Trash registered special folder via real trash::delete
    let result = app.trash_item_human(&unique_space_name).unwrap();
    assert_eq!(result.path, unique_space_name);
    assert_eq!(result.removed_spaces, vec!["trash-space".to_string()]);
    assert!(!root.join(&unique_space_name).exists());
    assert!(app.projects().list().unwrap().is_empty());

    // Removed from shadow index
    assert!(app
        .graph()
        .search_lexical("UNIQUE_TRASH_TOKEN", None, &[])
        .unwrap()
        .is_empty());

    // Best-effort cleanup of our unique test artifact in ~/.Trash if readable
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        let trashed = home.join(".Trash").join(&unique_space_name);
        if trashed.exists() {
            let _ = fs::remove_dir_all(&trashed);
        }
    }
}

#[tokio::test]
async fn non_human_caller_cannot_invoke_human_file_ops() {
    let (tmp, app) = setup_app();
    let rt_dir = tmp.path().join("uds_rt");
    let handle = app.start_uds_server(&rt_dir).await.unwrap();
    let socket_path = handle.info.socket_path.clone();
    let agent_token = handle.info.bearer_token.clone();
    let human_json: Value = serde_json::from_str(
        &fs::read_to_string(rt_dir.join(HUMAN_RUNTIME_JSON_NAME)).unwrap(),
    )
    .unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();

    async fn post_uds(
        socket_path: &std::path::Path,
        uri: &str,
        token: &str,
        caller_header: Option<&str>,
        body: Value,
    ) -> (u16, Value) {
        let stream = UnixStream::connect(socket_path).await.unwrap();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header("Host", "localhost")
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "application/json");
        if let Some(ch) = caller_header {
            builder = builder.header("X-Knote-Caller", ch);
        }
        let req = builder
            .body(Full::new(Bytes::from(serde_json::to_vec(&body).unwrap())))
            .unwrap();
        let res = sender.send_request(req).await.unwrap();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json)
    }

    let cases = [
        ("/api/v1/vault/folder", json!({ "path": "agent_dir" })),
        (
            "/api/v1/vault/file",
            json!({ "path": "agent_file.txt", "content": "nope" }),
        ),
        (
            "/api/v1/vault/move",
            json!({ "from": "a.md", "to": "b.md" }),
        ),
        ("/api/v1/vault/trash", json!({ "path": "a.md" })),
    ];

    for (uri, body) in &cases {
        let (status, _) = post_uds(&socket_path, uri, &agent_token, None, body.clone()).await;
        assert_eq!(status, 403, "agent token must be 403 on {uri}");

        let (spoof_status, _) =
            post_uds(&socket_path, uri, &agent_token, Some("human"), body.clone()).await;
        assert_eq!(
            spoof_status, 403,
            "agent token spoofing human header must be 403 on {uri}"
        );
    }

    // Human token succeeds for folder + file + move + trash
    let (s1, v1) = post_uds(
        &socket_path,
        "/api/v1/vault/folder",
        &human_token,
        Some("human"),
        json!({ "path": "human_dir" }),
    )
    .await;
    assert_eq!(s1, 200, "body={v1}");
    assert_eq!(v1["path"], "human_dir");

    let (s2, v2) = post_uds(
        &socket_path,
        "/api/v1/vault/file",
        &human_token,
        Some("human"),
        json!({ "path": "human_dir/hello.json", "content": "{\"hi\":1}" }),
    )
    .await;
    assert_eq!(s2, 200, "body={v2}");
    assert_eq!(v2["path"], "human_dir/hello.json");

    let (s3, v3) = post_uds(
        &socket_path,
        "/api/v1/vault/move",
        &human_token,
        Some("human"),
        json!({ "from": "human_dir/hello.json", "to": "human_dir/renamed.json" }),
    )
    .await;
    assert_eq!(s3, 200, "body={v3}");
    assert_eq!(v3["to"], "human_dir/renamed.json");

    let unique_trash_file = format!("human_dir/bye-{}.json", uuid::Uuid::new_v4().simple());
    post_uds(
        &socket_path,
        "/api/v1/vault/file",
        &human_token,
        Some("human"),
        json!({ "path": unique_trash_file, "content": "{}" }),
    )
    .await;
    let (s4, v4) = post_uds(
        &socket_path,
        "/api/v1/vault/trash",
        &human_token,
        Some("human"),
        json!({ "path": unique_trash_file }),
    )
    .await;
    assert_eq!(s4, 200, "body={v4}");
    assert_eq!(v4["path"], unique_trash_file);

    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        let base = std::path::Path::new(&unique_trash_file)
            .file_name()
            .unwrap();
        let trashed = home.join(".Trash").join(base);
        if trashed.exists() {
            let _ = fs::remove_file(&trashed);
        }
    }

    handle.shutdown().await;
}

#[test]
fn rename_note_supports_case_only_rename_on_apfs() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    fs::write(root.join("foo.md"), "# Foo Note\n\nBody.\n").unwrap();
    fs::write(root.join("ref.md"), "# Ref\n\nSee [[foo]].\n").unwrap();
    app.graph().full_reindex().unwrap();

    let res = app.rename_or_move_human("foo.md", "Foo.md").unwrap();
    assert_eq!(res.from, "foo.md");
    assert_eq!(res.to, "Foo.md");

    let names: Vec<String> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().any(|n| n == "Foo.md"),
        "expected exact on-disk casing 'Foo.md', got {names:?}"
    );
    assert!(
        !names.iter().any(|n| n == "foo.md"),
        "old lowercase entry 'foo.md' should not remain, got {names:?}"
    );
    assert_eq!(
        fs::read_to_string(root.join("Foo.md")).unwrap(),
        "# Foo Note\n\nBody.\n"
    );
    let ref_after = fs::read_to_string(root.join("ref.md")).unwrap();
    assert!(
        ref_after.contains("[[Foo]]"),
        "expected backlink casing updated to [[Foo]], got: {ref_after}"
    );

    // Case-only directory rename also succeeds
    fs::create_dir_all(root.join("drafts")).unwrap();
    let dir_res = app.rename_or_move_human("drafts", "Drafts").unwrap();
    assert_eq!(dir_res.to, "Drafts");
    let root_names: Vec<String> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(root_names.iter().any(|n| n == "Drafts"), "got {root_names:?}");
}

#[test]
fn move_rejects_dotdot_and_normalizes_redundant_slashes_and_dot_segments() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    fs::create_dir_all(root.join("a/sub")).unwrap();
    fs::write(root.join("a/sub/file.md"), "# sub\n").unwrap();
    fs::create_dir_all(root.join("dst")).unwrap();
    fs::write(root.join("b.md"), "# b\n").unwrap();
    fs::write(root.join("linker.md"), "Link to [[b]].\n").unwrap();

    // 1. `..` traversal in `to` (even targeting non-existent intermediate `a/newdir`) must be
    // rejected upfront without creating stray `a/newdir` directories.
    let dotdot_to = app.rename_or_move_human("a/sub", "a/newdir/../sub/nested");
    assert!(
        matches!(dotdot_to, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for '..' in move target, got {dotdot_to:?}"
    );
    assert!(
        !root.join("a/newdir").exists(),
        "stray intermediate directory a/newdir must not be created"
    );
    assert!(root.join("a/sub/file.md").exists());

    let dotdot_from = app.rename_or_move_human("a/newdir/../sub", "moved_sub");
    assert!(
        matches!(dotdot_from, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for '..' in move source, got {dotdot_from:?}"
    );

    // 2. Redundant slashes & `.` segments still trigger self-nesting detection
    let self_nest_norm = app.rename_or_move_human("a/sub", "a//./sub/nested");
    assert!(
        matches!(self_nest_norm, Err(CoreError::InvalidInput(_))),
        "expected self-nesting rejection for normalized 'a//./sub/nested', got {self_nest_norm:?}"
    );

    // 3. Valid move with redundant `/` and `.` returns lexically normalized paths everywhere
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("norm-space".into()),
                vault_dir: "a".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("a".into()),
                ..VaultSettings::default()
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    let file_res = app.rename_or_move_human("./b.md", "dst//./renamed.md").unwrap();
    assert_eq!(file_res.from, "b.md");
    assert_eq!(file_res.to, "dst/renamed.md");
    let linker = fs::read_to_string(root.join("linker.md")).unwrap();
    assert!(
        linker.contains("[[dst/renamed]]") || linker.contains("[[renamed]]"),
        "expected clean normalized wikilink rewrite, got: {linker}"
    );
    assert!(!linker.contains("//") && !linker.contains("/./"), "leaked unnormalized path: {linker}");

    let dir_res = app.rename_or_move_human("./a", "a_clean//.").unwrap();
    assert_eq!(dir_res.from, "a");
    assert_eq!(dir_res.to, "a_clean");
    assert_eq!(
        app.projects().get("norm-space").unwrap().vault_dir,
        "a_clean"
    );
    assert_eq!(
        app.settings().load().unwrap().inbox_dir.as_deref(),
        Some("a_clean")
    );
}

