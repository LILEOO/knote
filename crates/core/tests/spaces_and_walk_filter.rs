use std::fs;

use knote_core::policy::settings::VaultSettings;
use knote_core::policy::walk_filter::{VaultWalkFilter, WalkPurpose};
use knote_core::project::embedded_index::EmbeddedRepoRef;
use knote_core::project::registry::{SpaceDirStatus, UpsertProjectBindingReq, UpsertSpaceReq};
use knote_core::proposal::types::CallerRole;
use knote_core::{CoreApp, CoreError, TreeEntry};
use tempfile::TempDir;
use unicode_normalization::UnicodeNormalization;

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

fn collect_tree_paths(entries: &[TreeEntry], out: &mut Vec<String>) {
    for entry in entries {
        out.push(entry.path.clone());
        if let Some(children) = &entry.children {
            collect_tree_paths(children, out);
        }
    }
}

#[test]
fn walk_filter_hides_omx_and_heavy_build_dirs_across_tree_and_index() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();

    fs::create_dir_all(root.join(".omx/tmp")).unwrap();
    fs::write(root.join(".omx/tmp/ch03_ocr.md"), "# OCR 脏稿\nUNIQUE_OCR_TOKEN\n").unwrap();

    fs::create_dir_all(root.join("proj/node_modules/pkg")).unwrap();
    fs::write(
        root.join("proj/node_modules/pkg/README.md"),
        "# dep readme\nUNIQUE_NODE_MODULES_TOKEN\n",
    )
    .unwrap();

    fs::create_dir_all(root.join("proj/target/debug")).unwrap();
    fs::write(root.join("proj/target/debug/out.md"), "# build artifact\n").unwrap();

    fs::write(root.join("proj/notes.md"), "# 正常笔记\nUNIQUE_VISIBLE_TOKEN\n").unwrap();

    // Unit-level VaultWalkFilter contract
    assert!(VaultWalkFilter::should_skip_entry(".omx", true, WalkPurpose::SidebarTree, false));
    assert!(!VaultWalkFilter::should_skip_entry(".omx", true, WalkPurpose::SidebarTree, true));
    assert!(VaultWalkFilter::should_skip_entry(".omx", true, WalkPurpose::IndexAndSleep, true));
    assert!(VaultWalkFilter::should_skip_entry(
        "node_modules",
        true,
        WalkPurpose::SidebarTree,
        true
    ));
    assert!(VaultWalkFilter::should_skip_entry(
        "target",
        true,
        WalkPurpose::IndexAndSleep,
        true
    ));
    assert!(VaultWalkFilter::should_skip_entry(".git", true, WalkPurpose::SidebarTree, true));
    assert!(VaultWalkFilter::should_skip_entry(
        "秘钥存储",
        true,
        WalkPurpose::SidebarTree,
        true
    ));
    assert!(VaultWalkFilter::should_skip_entry(
        ".agent-kb",
        true,
        WalkPurpose::SidebarTree,
        true
    ));

    // Default show_dotfiles = false: neither tree nor index sees .omx or node_modules.
    let tree = app.vault().list_tree(None).unwrap();
    let mut paths = Vec::new();
    collect_tree_paths(&tree, &mut paths);
    assert!(paths.iter().any(|p| p == "proj/notes.md"), "got {paths:?}");
    assert!(!paths.iter().any(|p| p.contains(".omx")), "got {paths:?}");
    assert!(!paths.iter().any(|p| p.contains("node_modules")), "got {paths:?}");
    assert!(!paths.iter().any(|p| p.contains("target")), "got {paths:?}");

    app.graph().full_reindex().unwrap();
    assert!(app
        .graph()
        .search_lexical("UNIQUE_VISIBLE_TOKEN", None, &[])
        .unwrap()
        .iter()
        .any(|h| h.path == "proj/notes.md"));
    assert!(app
        .graph()
        .search_lexical("UNIQUE_OCR_TOKEN", None, &[])
        .unwrap()
        .is_empty());
    assert!(app
        .graph()
        .search_lexical("UNIQUE_NODE_MODULES_TOKEN", None, &[])
        .unwrap()
        .is_empty());

    // show_dotfiles = true: SidebarTree sees .omx, IndexAndSleep STILL excludes .omx!
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                show_dotfiles: true,
                ..VaultSettings::default()
            },
        )
        .unwrap();

    let tree_with_dotfiles = app.vault().list_tree(None).unwrap();
    let mut dot_paths = Vec::new();
    collect_tree_paths(&tree_with_dotfiles, &mut dot_paths);
    assert!(
        dot_paths.iter().any(|p| p == ".omx/tmp/ch03_ocr.md"),
        "expected .omx visible in sidebar when show_dotfiles=true, got {dot_paths:?}"
    );
    assert!(
        !dot_paths.iter().any(|p| p.contains("node_modules")),
        "node_modules must remain hidden even when show_dotfiles=true, got {dot_paths:?}"
    );

    app.graph().full_reindex().unwrap();
    assert!(
        app.graph()
            .search_lexical("UNIQUE_OCR_TOKEN", None, &[])
            .unwrap()
            .is_empty(),
        "IndexAndSleep must still exclude .omx when show_dotfiles=true"
    );
}

#[test]
fn project_list_does_not_auto_promote_unbound_top_level_dirs() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("inbox")).unwrap();
    fs::create_dir_all(root.join("未命名")).unwrap();
    fs::create_dir_all(root.join("CSDN会议")).unwrap();
    fs::write(root.join("inbox/draft.md"), "# draft\n").unwrap();
    fs::write(root.join("CSDN会议/summary.md"), "# summary\n").unwrap();

    let listed = app.projects().list().expect("list projects");
    assert!(
        listed.is_empty(),
        "expected zero auto-promoted projects, got {listed:?}"
    );
}

#[test]
fn v1_projects_yaml_migrates_cleanly_to_v2_and_deduplicates_apfs_unicode_paths() {
    let (tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let repo_dir = tmp.path().join("legacy-repo");
    fs::create_dir_all(&repo_dir).unwrap();
    fs::create_dir_all(root.join("foo")).unwrap();
    fs::create_dir_all(root.join(".agent-kb")).unwrap();

    let legacy_yaml = format!(
        "projects:\n  foo:\n    repo_path: {}\n    allow_source_egress: false\n",
        repo_dir.display()
    );
    fs::write(root.join(".agent-kb/projects.yaml"), legacy_yaml).unwrap();

    let list = app.projects().list().expect("list migrated v1");
    assert_eq!(list.len(), 1);
    let foo = &list[0];
    assert_eq!(foo.id, "foo");
    assert_eq!(foo.vault_dir, "foo");
    assert_eq!(foo.dir_status, SpaceDirStatus::Ok);
    assert!(foo.sleep_enabled);
    assert_eq!(foo.repos.len(), 1);
    assert_eq!(foo.repos[0].path, repo_dir);
    assert!(!foo.repos[0].allow_source_egress);
    assert_eq!(foo.repo_path.as_deref(), Some(repo_dir.as_path()));
    assert!(!foo.allow_source_egress);

    // APFS NFC/NFD deduplication: registering same directory via NFC and NFD must reject duplicate.
    let nfc_name: String = "café项目".nfc().collect();
    let nfd_name: String = "café项目".nfd().collect();
    assert_ne!(nfc_name, nfd_name);
    fs::create_dir_all(root.join(&nfc_name)).unwrap();

    let created = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("cafe-nfc".into()),
                vault_dir: nfc_name.clone(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .expect("register NFC space");
    assert_eq!(created.id, "cafe-nfc");

    let dup_err = app.projects().upsert_space(
        CallerRole::HumanUI,
        UpsertSpaceReq {
            space_id: Some("cafe-nfd".into()),
            vault_dir: nfd_name,
            display_name: None,
            sleep_enabled: Some(true),
            wiki_page: None,
        },
    );
    assert!(
        matches!(dup_err, Err(CoreError::Conflict(_))),
        "expected Conflict on NFD/NFC duplicate space dir, got {dup_err:?}"
    );

    // Persisted YAML must be written in V2 shape (`version: 2`, `spaces:`).
    let persisted = fs::read_to_string(root.join(".agent-kb/projects.yaml")).unwrap();
    assert!(persisted.contains("version: 2"), "got:\n{persisted}");
    assert!(persisted.contains("spaces:"), "got:\n{persisted}");
}

#[test]
fn nested_special_folders_resolve_by_longest_prefix_match() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("简历文档库/2026年11月FDE驻场项目")).unwrap();
    fs::write(root.join("简历文档库/summary.md"), "# summary\n").unwrap();
    fs::write(
        root.join("简历文档库/2026年11月FDE驻场项目/note.md"),
        "# FDE note\n",
    )
    .unwrap();

    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("resume".into()),
                vault_dir: "简历文档库".into(),
                display_name: Some("简历文档库".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("fde-2026".into()),
                vault_dir: "简历文档库/2026年11月FDE驻场项目".into(),
                display_name: Some("2026年11月FDE驻场项目".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    let nested = app
        .projects()
        .space_for_path("简历文档库/2026年11月FDE驻场项目/note.md")
        .unwrap()
        .expect("should match nested child space");
    assert_eq!(nested.id, "fde-2026");

    let parent = app
        .projects()
        .space_for_path("简历文档库/summary.md")
        .unwrap()
        .expect("should match parent space");
    assert_eq!(parent.id, "resume");

    let none = app.projects().space_for_path("普通目录/other.md").unwrap();
    assert!(none.is_none());

    // Similar prefix name without slash boundary must NOT falsely match.
    let sibling = app
        .projects()
        .space_for_path("简历文档库2/file.md")
        .unwrap();
    assert!(sibling.is_none());
}

#[test]
fn externally_moved_special_folder_surfaces_missing_without_crashing() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let target = root.join("即将移动的空间");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("a.md"), "# a\n").unwrap();

    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("moving-space".into()),
                vault_dir: "即将移动的空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    fs::remove_dir_all(&target).unwrap();

    let list = app.projects().list().expect("list must not crash");
    let found = list
        .iter()
        .find(|p| p.id == "moving-space")
        .expect("missing space stays in manifest");
    assert_eq!(found.dir_status, SpaceDirStatus::Missing);

    // space_for_path ignores missing spaces gracefully.
    assert!(app
        .projects()
        .space_for_path("即将移动的空间/a.md")
        .unwrap()
        .is_none());
}

#[test]
fn settings_hot_reload_path_guard_and_embedded_index_matches_nfc_case_insensitively() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("custom-prot")).unwrap();
    fs::write(root.join("custom-prot/note.md"), "# protected\n").unwrap();
    fs::create_dir_all(root.join("secret-extra")).unwrap();
    fs::write(root.join("secret-extra/key.txt"), "topsecret").unwrap();

    // Non-HumanUI cannot modify settings.
    let denied = app
        .settings()
        .update(CallerRole::InteractiveAgent, VaultSettings::default());
    assert!(matches!(denied, Err(CoreError::AccessDenied(_))));

    // HumanUI updates settings -> PathGuard hot reloads without restart.
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                protected_paths: vec!["custom-prot".into()],
                extra_deny_paths: vec!["secret-extra".into()],
                inbox_dir: Some("inbox".into()),
                attachments_dir: "Attachments".into(),
                show_dotfiles: false,
            },
        )
        .unwrap();

    assert!(app.guard().is_protected_rel("custom-prot/note.md"));
    assert!(app.guard().is_protected_rel("notes/default.md"));
    assert!(app.guard().is_protected_rel("private/default.md"));
    assert!(app
        .vault()
        .read_note("secret-extra/key.txt")
        .is_err());

    // EmbeddedRepoIndex matches NFC + lowercase at segment boundaries and prunes indexing.
    let nfc_dir: String = "Space/CaféRepo".nfc().collect();
    let nfd_file: String = "space/caférepo/README.md".nfd().collect();
    fs::create_dir_all(root.join(&nfc_dir)).unwrap();
    fs::write(root.join(&nfc_dir).join("README.md"), "# EMBEDDED_ONLY_CANARY\n").unwrap();

    app.embedded_index().replace_entries(vec![EmbeddedRepoRef {
        space_id: "sp1".into(),
        repo_id: "r1".into(),
        root_rel: nfc_dir.clone(),
        allow_source_egress: false,
    }]);

    let matched = app
        .embedded_index()
        .is_in_embedded_repo(&nfd_file)
        .expect("NFC/NFD case-insensitive match");
    assert_eq!(matched.space_id, "sp1");
    assert_eq!(matched.repo_id, "r1");
    assert!(app.embedded_index().is_embedded_repo_path(&nfd_file));
    assert!(!app
        .embedded_index()
        .is_embedded_repo_path("Space/CaféRepo2/README.md"));

    app.graph().full_reindex().unwrap();
    assert!(app
        .graph()
        .search_lexical("EMBEDDED_ONLY_CANARY", None, &[])
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn http_spaces_upsert_and_remove_enforce_human_ui_acl() {
    let (tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("项目A/子空间")).unwrap();

    let rt_dir = tmp.path().join("rt-spaces");
    let handle = app.start_uds_server(&rt_dir).await.expect("start server");
    let human_raw = fs::read_to_string(rt_dir.join("human-runtime.json")).unwrap();
    let human_json: serde_json::Value = serde_json::from_str(&human_raw).unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();
    let agent_token = handle.info.bearer_token.clone();
    let base = format!("http://127.0.0.1:{}", handle.info.http_port);
    let client = reqwest::Client::new();

    // Agent token MUST be rejected even with spoofed X-Knote-Caller: human
    let denied = client
        .post(format!("{base}/api/v1/spaces/upsert"))
        .bearer_auth(&agent_token)
        .header("X-Knote-Caller", "human")
        .json(&serde_json::json!({ "vault_dir": "项目A/子空间" }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 403);

    // Human token registers nested space
    let created = client
        .post(format!("{base}/api/v1/spaces/upsert"))
        .bearer_auth(&human_token)
        .json(&serde_json::json!({ "vault_dir": "项目A/子空间" }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let body: serde_json::Value = created.json().await.unwrap();
    let space_id = body["id"].as_str().unwrap().to_string();
    assert_eq!(body["vault_dir"].as_str(), Some("项目A/子空间"));
    assert_eq!(body["dir_status"].as_str(), Some("ok"));

    // Agent token CANNOT remove space
    let denied_rm = client
        .post(format!("{base}/api/v1/spaces/remove"))
        .bearer_auth(&agent_token)
        .header("X-Knote-Caller", "human")
        .json(&serde_json::json!({ "space_id": space_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied_rm.status(), 403);

    // Human token removes space cleanly
    let removed = client
        .post(format!("{base}/api/v1/spaces/remove"))
        .bearer_auth(&human_token)
        .json(&serde_json::json!({ "space_id": space_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 200);
    assert!(app.projects().list().unwrap().is_empty());

    handle.shutdown().await;
}

#[test]
fn upsert_space_disambiguates_colliding_auto_ids_for_hyphen_and_nested_dirs() {
    let (tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("a-b")).unwrap();
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("wiki")).unwrap();
    fs::write(root.join("wiki/ab.md"), "# AB wiki\n").unwrap();
    fs::write(root.join("a-b/doc.md"), "# dash doc\n").unwrap();
    fs::write(root.join("a/b/doc.md"), "# nested doc\n").unwrap();

    let repo_dir = tmp.path().join("ab-repo");
    fs::create_dir_all(&repo_dir).unwrap();

    let dash_space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: None,
                vault_dir: "a-b".into(),
                display_name: Some("Dash Space".into()),
                sleep_enabled: Some(true),
                wiki_page: Some("wiki/ab.md".into()),
            },
        )
        .expect("register a-b");
    assert_eq!(dash_space.id, "a-b");

    app.projects()
        .upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "a-b".into(),
                repo_path: repo_dir.clone(),
                allow_source_egress: false,
                display_name: None,
                vault_dir: None,
                wiki_page: None,
                base_sha256: None,
            },
        )
        .expect("bind repo to a-b");

    // Register nested `a/b` with space_id: None — MUST NOT overwrite `a-b`!
    let nested_space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: None,
                vault_dir: "a/b".into(),
                display_name: Some("Nested Space".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .expect("register a/b");
    assert_ne!(
        nested_space.id, dash_space.id,
        "a/b must not collide with and overwrite a-b"
    );

    let all = app.projects().list().expect("list both spaces");
    assert_eq!(all.len(), 2, "expected 2 distinct spaces, got {all:?}");

    let reloaded_dash = app.projects().get("a-b").expect("get a-b");
    assert_eq!(reloaded_dash.vault_dir, "a-b");
    assert_eq!(reloaded_dash.display_name, "Dash Space");
    assert_eq!(reloaded_dash.wiki_page.as_deref(), Some("wiki/ab.md"));
    assert_eq!(reloaded_dash.repos.len(), 1);
    assert_eq!(reloaded_dash.repos[0].path, repo_dir);

    let reloaded_nested = app.projects().get(&nested_space.id).expect("get nested");
    assert_eq!(reloaded_nested.vault_dir, "a/b");
    assert_eq!(reloaded_nested.display_name, "Nested Space");
    assert_eq!(reloaded_nested.wiki_page, None);
    assert!(reloaded_nested.repos.is_empty());

    // Re-calling upsert_space with space_id: None on `a/b` updates it idempotently.
    let updated_nested = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: None,
                vault_dir: "a/b".into(),
                display_name: None,
                sleep_enabled: Some(false),
                wiki_page: None,
            },
        )
        .expect("update a/b idempotently");
    assert_eq!(updated_nested.id, nested_space.id);
    assert!(!updated_nested.sleep_enabled);
    assert_eq!(app.projects().list().unwrap().len(), 2);

    // space_for_path resolves each directory to its own distinct winner.
    assert_eq!(
        app.projects().space_for_path("a-b/doc.md").unwrap().unwrap().id,
        "a-b"
    );
    assert_eq!(
        app.projects().space_for_path("a/b/doc.md").unwrap().unwrap().id,
        nested_space.id
    );
}

#[test]
fn upsert_binding_deduplicates_apfs_unicode_vault_dirs_across_distinct_ids() {
    let (tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let nfc_dir: String = "café绑定".nfc().collect();
    let nfd_dir: String = "café绑定".nfd().collect();
    assert_ne!(nfc_dir, nfd_dir);
    fs::create_dir_all(root.join(&nfc_dir)).unwrap();

    let repo_dir = tmp.path().join("bind-repo");
    fs::create_dir_all(&repo_dir).unwrap();

    let first = app
        .projects()
        .upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "bind-nfc".into(),
                repo_path: repo_dir.clone(),
                allow_source_egress: false,
                display_name: None,
                vault_dir: Some(nfc_dir),
                wiki_page: None,
                base_sha256: None,
            },
        )
        .expect("first binding succeeds");
    assert_eq!(first.id, "bind-nfc");

    // Distinct project_id with explicit NFD vault_dir MUST return Conflict.
    let dup_explicit = app.projects().upsert_binding(
        CallerRole::HumanUI,
        UpsertProjectBindingReq {
            project_id: "bind-nfd".into(),
            repo_path: repo_dir.clone(),
            allow_source_egress: false,
            display_name: None,
            vault_dir: Some(nfd_dir.clone()),
            wiki_page: None,
            base_sha256: None,
        },
    );
    assert!(
        matches!(dup_explicit, Err(CoreError::Conflict(_))),
        "expected Conflict for NFD vault_dir in upsert_binding, got {dup_explicit:?}"
    );

    // Distinct project_id matching NFD directory with vault_dir: None MUST also return Conflict.
    let dup_implicit = app.projects().upsert_binding(
        CallerRole::HumanUI,
        UpsertProjectBindingReq {
            project_id: nfd_dir,
            repo_path: repo_dir,
            allow_source_egress: false,
            display_name: None,
            vault_dir: None,
            wiki_page: None,
            base_sha256: None,
        },
    );
    assert!(
        matches!(dup_implicit, Err(CoreError::Conflict(_))),
        "expected Conflict for implicit NFD vault_dir in upsert_binding, got {dup_implicit:?}"
    );

    let all = app.projects().list().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].id, "bind-nfc");
}
