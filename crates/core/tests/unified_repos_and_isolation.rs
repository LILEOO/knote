use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use knote_core::agent::registry::ToolRegistry;
use knote_core::project::registry::{BindRepoReq, RepoStatus, UpsertSpaceReq};
use knote_core::proposal::types::{
    CallerRole, CreateProposalReq, ProposalOp, ProposalStatus, RepoKind,
};
use knote_core::{CoreApp, CoreError};
use serde_json::json;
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

fn init_temp_git_repo(repo_dir: &Path, marker: &str) {
    fs::create_dir_all(repo_dir.join("src")).expect("create repo src");
    let run = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(repo_dir)
            .env("GIT_AUTHOR_NAME", "Knote Test")
            .env("GIT_AUTHOR_EMAIL", "test@knote.local")
            .env("GIT_COMMITTER_NAME", "Knote Test")
            .env("GIT_COMMITTER_EMAIL", "test@knote.local")
            .status()
            .expect("spawn git");
        assert!(status.success(), "git {:?} failed: {status}", args);
    };

    run(&["init", "-b", "main"]);
    fs::write(
        repo_dir.join("README.md"),
        format!("# {marker}\n\nembedded_or_external_token_{marker}\n"),
    )
    .expect("write README");
    run(&["add", "README.md"]);
    run(&["commit", "-m", &format!("chore: init {marker}")]);

    fs::write(
        repo_dir.join("src/lib.rs"),
        format!("pub fn id() -> &'static str {{ \"{marker}\" }}\n"),
    )
    .expect("write src/lib.rs");
    run(&["add", "src/lib.rs"]);
    run(&["commit", "-m", &format!("feat: add {marker} lib")]);
}

#[test]
fn space_supports_zero_one_and_multiple_external_repos_with_independent_egress() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("多仓项目")).unwrap();
    fs::write(vault_root.join("多仓项目/overview.md"), "# 多仓项目\n").unwrap();

    let repo_a = tmp.path().join("repo-frontend");
    let repo_b = tmp.path().join("repo-backend");
    init_temp_git_repo(&repo_a, "frontend");
    init_temp_git_repo(&repo_b, "backend");

    // 0 repos initially.
    let space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("multi".into()),
                vault_dir: "多仓项目".into(),
                display_name: Some("多仓项目".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    assert!(space.repos.is_empty());
    assert_eq!(space.repo_status, RepoStatus::Unbound);

    // Non-Human callers cannot bind or unbind repos directly.
    assert!(matches!(
        app.projects().bind_repo(
            CallerRole::InteractiveAgent,
            BindRepoReq {
                space_id: "multi".into(),
                repo_id: Some("frontend".into()),
                kind: Some(RepoKind::External),
                path: repo_a.clone(),
                label: Some("前端仓".into()),
                allow_source_egress: false,
                focus_paths: Some(vec!["src".into()]),
            },
        ),
        Err(CoreError::AccessDenied(_))
    ));

    // Bind 1st external repo (allow_source_egress = false).
    let one = app
        .projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "multi".into(),
                repo_id: Some("frontend".into()),
                kind: Some(RepoKind::External),
                path: repo_a.clone(),
                label: Some("前端仓".into()),
                allow_source_egress: false,
                focus_paths: Some(vec!["src".into(), "README.md".into()]),
            },
        )
        .unwrap();
    assert_eq!(one.repos.len(), 1);
    assert_eq!(one.repos[0].id, "frontend");
    assert_eq!(one.repos[0].repo_status, RepoStatus::Connected);
    assert!(!one.repos[0].allow_source_egress);

    // Bind 2nd external repo (allow_source_egress = true).
    let two = app
        .projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "multi".into(),
                repo_id: Some("backend".into()),
                kind: Some(RepoKind::External),
                path: repo_b.clone(),
                label: Some("后端仓".into()),
                allow_source_egress: true,
                focus_paths: Some(vec!["src/lib.rs".into()]),
            },
        )
        .unwrap();
    assert_eq!(two.repos.len(), 2);

    // Independent metadata & egress checks per repo_id.
    let sum_a = app.projects().git_summary("multi", Some("frontend"), None).unwrap();
    assert_eq!(sum_a.branch.as_deref(), Some("main"));
    assert_eq!(sum_a.commits.len(), 2);
    assert!(sum_a.commits[0].subject.contains("frontend"));

    let sum_b = app.projects().git_summary("multi", Some("backend"), None).unwrap();
    assert_eq!(sum_b.branch.as_deref(), Some("main"));
    assert!(sum_b.commits[0].subject.contains("backend"));

    assert!(matches!(
        app.projects().read_repo_file("multi", Some("frontend"), "src/lib.rs"),
        Err(CoreError::EgressDenied(_))
    ));
    let content_b = app
        .projects()
        .read_repo_file("multi", Some("backend"), "src/lib.rs")
        .unwrap();
    assert!(content_b.content.contains("backend"));

    // Unbind repo A leaves repo B intact.
    assert!(matches!(
        app.projects().unbind_repo(CallerRole::InteractiveAgent, "multi", "frontend"),
        Err(CoreError::AccessDenied(_))
    ));
    let after_unbind = app
        .projects()
        .unbind_repo(CallerRole::HumanUI, "multi", "frontend")
        .unwrap();
    assert_eq!(after_unbind.repos.len(), 1);
    assert_eq!(after_unbind.repos[0].id, "backend");
    assert!(after_unbind.repos[0].allow_source_egress);
}

#[test]
fn non_git_external_and_manual_embedded_dirs_return_directory_connected_and_respect_ignore() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("交付空间/code-drop/src")).unwrap();
    fs::create_dir_all(vault_root.join("交付空间/code-drop/node_modules/pkg")).unwrap();
    fs::create_dir_all(vault_root.join("交付空间/code-drop/dist")).unwrap();
    fs::create_dir_all(vault_root.join("交付空间/code-drop/target/debug")).unwrap();
    fs::write(vault_root.join("交付空间/code-drop/.gitignore"), "dist/\n").unwrap();
    fs::write(vault_root.join("交付空间/code-drop/src/app.ts"), "export const ok = true;\n").unwrap();
    fs::write(
        vault_root.join("交付空间/code-drop/node_modules/pkg/README.md"),
        "node_modules_noise\n",
    )
    .unwrap();
    fs::write(vault_root.join("交付空间/code-drop/dist/bundle.js"), "/* dist */").unwrap();
    fs::write(vault_root.join("交付空间/code-drop/target/debug/bin"), "bin").unwrap();

    let ext_plain = tmp.path().join("ext-scripts");
    fs::create_dir_all(ext_plain.join("node_modules/dep")).unwrap();
    fs::create_dir_all(ext_plain.join("build")).unwrap();
    fs::write(ext_plain.join(".gitignore"), "build/\n").unwrap();
    fs::write(ext_plain.join("run.py"), "print('hi')\n").unwrap();
    fs::write(ext_plain.join("node_modules/dep/index.js"), "").unwrap();
    fs::write(ext_plain.join("build/out.txt"), "ignored").unwrap();

    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("delivery".into()),
                vault_dir: "交付空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    // External non-git dir -> DirectoryConnected.
    let with_ext = app
        .projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "delivery".into(),
                repo_id: Some("scripts".into()),
                kind: Some(RepoKind::External),
                path: ext_plain.clone(),
                label: Some("外部脚本".into()),
                allow_source_egress: true,
                focus_paths: None,
            },
        )
        .unwrap();
    let ext_repo = with_ext.repos.iter().find(|r| r.id == "scripts").unwrap();
    assert_eq!(ext_repo.repo_status, RepoStatus::DirectoryConnected);
    assert_eq!(ext_repo.kind, RepoKind::External);

    let ext_sum = app.projects().git_summary("delivery", Some("scripts"), None).unwrap();
    assert_eq!(ext_sum.repo_status, RepoStatus::DirectoryConnected);
    assert_eq!(ext_sum.branch, None);
    assert!(ext_sum.commits.is_empty());

    let ext_tree = app.projects().list_repo_tree("delivery", Some("scripts"), None).unwrap();
    assert!(ext_tree.iter().any(|e| e.path == "run.py"));
    assert!(ext_tree.iter().all(|e| e.name != "node_modules" && e.name != "build"));
    assert!(
        app.projects()
            .read_repo_file("delivery", Some("scripts"), "run.py")
            .unwrap()
            .content
            .contains("print('hi')")
    );

    // Manually mark embedded non-git dir -> DirectoryConnected, default egress false.
    let with_emb = app
        .projects()
        .set_embedded_code_dir(CallerRole::HumanUI, "delivery", "交付空间/code-drop", true)
        .unwrap();
    let emb_repo = with_emb
        .repos
        .iter()
        .find(|r| r.kind == RepoKind::Embedded)
        .expect("embedded repo entry");
    assert_eq!(emb_repo.repo_status, RepoStatus::DirectoryConnected);
    assert!(!emb_repo.allow_source_egress);
    assert!(!emb_repo.auto_detected);

    let emb_tree = app
        .projects()
        .list_repo_tree("delivery", Some(&emb_repo.id), None)
        .unwrap();
    assert!(emb_tree.iter().any(|e| e.path == "src"));
    assert!(emb_tree
        .iter()
        .all(|e| e.name != "node_modules" && e.name != "dist" && e.name != "target"));

    // Source read blocked until allow_source_egress enabled for this embedded repo.
    assert!(matches!(
        app.projects()
            .read_repo_file("delivery", Some(&emb_repo.id), "src/app.ts"),
        Err(CoreError::EgressDenied(_))
    ));
}

#[test]
fn embedded_git_subdir_auto_detected_up_to_depth_3_and_can_be_ignored() {
    let (_tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    let space_dir = vault_root.join("工程集");
    let depth1 = space_dir.join("web");
    let depth3 = space_dir.join("a/b/svc");
    let depth4 = space_dir.join("x/y/z/too-deep");
    let in_build = space_dir.join("node_modules/fake-repo");
    fs::create_dir_all(&depth1).unwrap();
    fs::create_dir_all(&depth3).unwrap();
    fs::create_dir_all(&depth4).unwrap();
    fs::create_dir_all(&in_build).unwrap();
    init_temp_git_repo(&depth1, "web");
    init_temp_git_repo(&depth3, "svc");
    init_temp_git_repo(&depth4, "too-deep");
    init_temp_git_repo(&in_build, "fake");

    let space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("eng".into()),
                vault_dir: "工程集".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    let paths: Vec<String> = space
        .repos
        .iter()
        .map(|r| r.path.to_string_lossy().into_owned())
        .collect();
    assert!(paths.contains(&"工程集/web".to_string()), "got {paths:?}");
    assert!(paths.contains(&"工程集/a/b/svc".to_string()), "got {paths:?}");
    assert!(!paths.contains(&"工程集/x/y/z/too-deep".to_string()), "depth 4 must not be auto-detected: {paths:?}");
    assert!(!paths.iter().any(|p| p.contains("node_modules")), "build dir must not be auto-detected: {paths:?}");

    let web_repo = space.repos.iter().find(|r| r.path.to_string_lossy() == "工程集/web").unwrap();
    assert_eq!(web_repo.kind, RepoKind::Embedded);
    assert!(web_repo.auto_detected);
    assert!(!web_repo.allow_source_egress);
    assert_eq!(web_repo.repo_status, RepoStatus::Connected);
    assert!(app.embedded_index().is_embedded_repo_path("工程集/web/README.md"));
    assert!(app.embedded_index().is_embedded_repo_path("工程集/a/b/svc/src/lib.rs"));

    // Ignore the auto-detected depth-1 repo -> disappears and removed from EmbeddedRepoIndex.
    let updated = app
        .projects()
        .set_embedded_code_dir(CallerRole::HumanUI, "eng", "工程集/web", false)
        .unwrap();
    assert!(updated
        .repos
        .iter()
        .all(|r| r.path.to_string_lossy() != "工程集/web"));
    assert!(!app.embedded_index().is_embedded_repo_path("工程集/web/README.md"));
    assert!(app.embedded_index().is_embedded_repo_path("工程集/a/b/svc/src/lib.rs"));
}

#[test]
fn embedded_repo_files_including_readme_excluded_from_fts5_and_blocked_for_non_human_vault_tools() {
    let (_tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("空间甲/app")).unwrap();
    fs::write(
        vault_root.join("空间甲/项目笔记.md"),
        "# 项目笔记\n\n普通文档正文 UNIQUE_SPACE_NOTE。\n参见 [[app/README]]。\n",
    )
    .unwrap();
    init_temp_git_repo(&vault_root.join("空间甲/app"), "EMBSECRET");

    let space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("alpha".into()),
                vault_dir: "空间甲".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    let emb_repo_id = space.repos[0].id.clone();

    app.graph().full_reindex().unwrap();

    // Embedded README.md MUST NOT appear in Vault FTS5 search or memsearch whitelist.
    let hits = app.graph().search_lexical("EMBSECRET", None, &[]).unwrap();
    assert!(hits.is_empty(), "embedded repo README leaked into FTS5: {hits:?}");
    let whitelist = app.memsearch().collect_whitelisted_markdown_files();
    assert!(
        whitelist
            .iter()
            .all(|p| !p.to_string_lossy().contains("空间甲/app")),
        "embedded repo leaked into memsearch whitelist: {whitelist:?}"
    );

    // Non-Human callers (InteractiveAgent / MCP & SleepAgent) MUST be blocked on vault.* tools.
    let tools = ToolRegistry::new(app.clone());
    for role in [CallerRole::InteractiveAgent, CallerRole::SleepAgent] {
        assert!(
            matches!(
                tools.dispatch(role, "vault.read_note", json!({ "path": "空间甲/app/README.md" })),
                Err(CoreError::AccessDenied(_))
            ),
            "{role:?} must be denied vault.read_note on embedded repo"
        );
        assert!(
            matches!(
                tools.dispatch(role, "vault.read_note", json!({ "path": "空间甲/app/src/lib.rs" })),
                Err(CoreError::AccessDenied(_))
            ),
            "{role:?} must be denied vault.read_note on embedded source"
        );
        assert!(
            matches!(
                tools.dispatch(role, "vault.get_links", json!({ "path": "空间甲/app/README.md" })),
                Err(CoreError::AccessDenied(_))
            ),
            "{role:?} must be denied vault.get_links on embedded repo"
        );
        assert!(
            matches!(
                tools.dispatch(role, "vault.list_tree", json!({ "dir": "空间甲/app" })),
                Err(CoreError::AccessDenied(_))
            ),
            "{role:?} must be denied vault.list_tree into embedded repo"
        );
        // Listing parent dir omits embedded repo subtree for non-Human callers.
        let parent_tree = tools
            .dispatch(role, "vault.list_tree", json!({ "dir": "空间甲" }))
            .unwrap();
        let entries = parent_tree["entries"].as_array().unwrap();
        assert!(
            entries.iter().all(|e| e["name"].as_str() != Some("app")),
            "{role:?} must not see embedded repo subtree in vault.list_tree: {entries:?}"
        );

        let search_res = tools
            .dispatch(role, "vault.search", json!({ "query": "EMBSECRET" }))
            .unwrap();
        assert!(search_res["hits"].as_array().unwrap().is_empty());
    }

    // InteractiveAgent cannot create notes or propose edits inside embedded repo.
    assert!(matches!(
        tools.dispatch(
            CallerRole::InteractiveAgent,
            "vault.create_note",
            json!({ "path": "空间甲/app/injected.md", "content": "nope" })
        ),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        app.proposals().create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "edit embedded".into(),
                rationale: "should fail".into(),
                ops: vec![ProposalOp::CreateFile {
                    path: "空间甲/app/hack.md".into(),
                    content: "bad".into(),
                }],
                source_refs: vec![],
            },
        ),
        Err(CoreError::AccessDenied(_))
    ));

    // Must go through project.read_repo_file gated by allow_source_egress.
    assert!(matches!(
        tools.dispatch(
            CallerRole::InteractiveAgent,
            "project.read_repo_file",
            json!({ "id": "alpha", "repo_id": emb_repo_id, "path": "README.md" })
        ),
        Err(CoreError::EgressDenied(_))
    ));
    // Metadata summary works while egress is off.
    let meta = tools
        .dispatch(
            CallerRole::InteractiveAgent,
            "project.git_summary",
            json!({ "id": "alpha", "repo_id": emb_repo_id }),
        )
        .unwrap();
    assert_eq!(meta["branch"].as_str(), Some("main"));

    // Enable egress for this embedded repo -> project.read_repo_file now succeeds.
    app.projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "alpha".into(),
                repo_id: Some(emb_repo_id.clone()),
                kind: Some(RepoKind::Embedded),
                path: "空间甲/app".into(),
                label: Some("本地应用".into()),
                allow_source_egress: true,
                focus_paths: None,
            },
        )
        .unwrap();
    let read_ok = tools
        .dispatch(
            CallerRole::InteractiveAgent,
            "project.read_repo_file",
            json!({ "id": "alpha", "repo_id": emb_repo_id, "path": "README.md" }),
        )
        .unwrap();
    assert!(read_ok["content"].as_str().unwrap().contains("EMBSECRET"));
    // Even with allow_source_egress = true, non-Human vault.read_note MUST remain blocked.
    assert!(matches!(
        tools.dispatch(
            CallerRole::InteractiveAgent,
            "vault.read_note",
            json!({ "path": "空间甲/app/README.md" })
        ),
        Err(CoreError::AccessDenied(_))
    ));
}

#[test]
fn human_ui_can_read_embedded_repo_note_with_in_embedded_repo_flag_true() {
    let (_tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("空间乙/repo")).unwrap();
    fs::write(vault_root.join("空间乙/普通笔记.md"), "# 普通笔记\n").unwrap();
    init_temp_git_repo(&vault_root.join("空间乙/repo"), "HUMANOK");

    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("beta".into()),
                vault_dir: "空间乙".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    let normal_doc = app
        .vault()
        .read_note_for_caller(CallerRole::HumanUI, "空间乙/普通笔记.md")
        .unwrap();
    assert!(!normal_doc.in_embedded_repo);

    let embedded_doc = app
        .vault()
        .read_note_for_caller(CallerRole::HumanUI, "空间乙/repo/README.md")
        .unwrap();
    assert!(embedded_doc.in_embedded_repo);
    assert!(embedded_doc.content.contains("HUMANOK"));

    let embedded_src = app
        .vault()
        .read_note_for_caller(CallerRole::HumanUI, "空间乙/repo/src/lib.rs")
        .unwrap();
    assert!(embedded_src.in_embedded_repo);
    assert!(embedded_src.content.contains("HUMANOK"));
}

#[test]
fn embedded_repo_rejects_hard_deny_protected_and_symlink_escapes() {
    let (_tmp, app) = setup_app();
    let vault_root = app.guard().vault_root().to_path_buf();
    fs::create_dir_all(vault_root.join("秘钥存储")).unwrap();
    fs::write(vault_root.join("秘钥存储/api.key"), "TOP_SECRET_KEY").unwrap();
    fs::create_dir_all(vault_root.join("notes/secret-notes")).unwrap();
    fs::write(vault_root.join("notes/secret-notes/diary.md"), "private diary").unwrap();
    fs::create_dir_all(vault_root.join("安全空间/repo")).unwrap();
    init_temp_git_repo(&vault_root.join("安全空间/repo"), "SAFE");

    // Symlink inside space pointing to 秘钥存储.
    symlink(vault_root.join("秘钥存储"), vault_root.join("安全空间/sneaky-link")).unwrap();
    // Symlink inside embedded repo pointing to 秘钥存储.
    symlink(
        vault_root.join("秘钥存储/api.key"),
        vault_root.join("安全空间/repo/escape-secret"),
    )
    .unwrap();
    // NFD representation of 秘钥存储.
    let nfd_secret: String = "秘钥存储".nfd().collect();
    // NFD representation of 安全空间/repo.
    let nfd_repo: String = "安全空间/repo".nfd().collect();

    let space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("sec".into()),
                vault_dir: "安全空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    // Auto-detect must NOT pick up sneaky-link to 秘钥存储.
    assert!(space
        .repos
        .iter()
        .all(|r| !r.path.to_string_lossy().contains("sneaky-link")));

    // Marking hard-deny (NFC & NFD), symlink-to-secret, or protected zone as embedded MUST fail with AccessDenied.
    for bad_rel in [
        "秘钥存储".to_string(),
        nfd_secret,
        "安全空间/sneaky-link".to_string(),
        "notes/secret-notes".to_string(),
    ] {
        let res = app
            .projects()
            .set_embedded_code_dir(CallerRole::HumanUI, "sec", &bad_rel, true);
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for embedded dir '{bad_rel}', got {res:?}"
        );
    }

    // Enable egress on SAFE repo; symlink inside it pointing to 秘钥存储 MUST STILL return AccessDenied.
    let repo_id = space.repos[0].id.clone();
    app.projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "sec".into(),
                repo_id: Some(repo_id.clone()),
                kind: Some(RepoKind::Embedded),
                path: nfd_repo.into(),
                label: None,
                allow_source_egress: true,
                focus_paths: None,
            },
        )
        .unwrap();

    let esc = app
        .projects()
        .read_repo_file("sec", Some(&repo_id), "escape-secret");
    assert!(
        matches!(esc, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for symlink to 秘钥存储 inside embedded repo, got {esc:?}"
    );
}

#[test]
fn proposal_project_bind_v2_allowed_for_interactive_agent_and_denied_for_sleep_agent() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("巢穴/子空间")).unwrap();
    let ext_repo = tmp.path().join("v2-ext-repo");
    init_temp_git_repo(&ext_repo, "v2ext");

    // SleepAgent MUST be strictly denied ProposalOp::ProjectBind V2.
    let sleep_res = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "sleep bind".into(),
            rationale: "must be rejected".into(),
            ops: vec![ProposalOp::ProjectBind {
                base_sha256: None,
                project_id: "nested-space".into(),
                repo_id: Some("api".into()),
                vault_dir: Some("巢穴/子空间".into()),
                repo_path: ext_repo.clone(),
                allow_source_egress: false,
            }],
            source_refs: vec![],
        },
    );
    assert!(matches!(sleep_res, Err(CoreError::AccessDenied(_))));

    // InteractiveAgent MAY propose ProjectBind V2 with optional repo_id and vault_dir.
    let prop = app
        .proposals()
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Bind api repo to nested space".into(),
                rationale: "Detected external api repo".into(),
                ops: vec![ProposalOp::ProjectBind {
                    base_sha256: None,
                    project_id: "nested-space".into(),
                    repo_id: Some("api".into()),
                    vault_dir: Some("巢穴/子空间".into()),
                    repo_path: ext_repo.clone(),
                    allow_source_egress: false,
                }],
                source_refs: vec![],
            },
        )
        .expect("interactive agent should create ProjectBind V2 proposal");

    let approved = app
        .proposals()
        .approve(CallerRole::HumanUI, &prop.id)
        .expect("human approve ProjectBind V2");
    assert_eq!(approved.proposal.status, ProposalStatus::Approved);

    let space = app.projects().get("nested-space").unwrap();
    assert_eq!(space.vault_dir, "巢穴/子空间");
    assert_eq!(space.repos.len(), 1);
    assert_eq!(space.repos[0].id, "api");
    assert_eq!(space.repos[0].repo_status, RepoStatus::Connected);
    assert!(!space.repos[0].allow_source_egress);
}

#[tokio::test]
async fn agent_token_cannot_read_embedded_repo_via_vault_asset_full_or_range() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("资源空间/app")).unwrap();
    fs::write(vault_root.join("资源空间/public.txt"), "PUBLIC_OK_BYTES").unwrap();
    init_temp_git_repo(&vault_root.join("资源空间/app"), "ASSETSECRET");

    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("res".into()),
                vault_dir: "资源空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    let rt_dir = tmp.path().join("rt-asset");
    let handle = app.start_uds_server(&rt_dir).await.expect("start server");
    let human_raw = fs::read_to_string(rt_dir.join("human-runtime.json")).unwrap();
    let human_json: serde_json::Value = serde_json::from_str(&human_raw).unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();
    let agent_token = handle.info.bearer_token.clone();
    let base = format!("http://127.0.0.1:{}", handle.info.http_port);
    let client = reqwest::Client::new();

    // Agent token MUST get 403 access_denied on full GET /api/v1/vault/asset for embedded repo file.
    let agent_full = client
        .get(format!("{base}/api/v1/vault/asset"))
        .query(&[("path", "资源空间/app/src/lib.rs")])
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(agent_full.status(), 403, "expected 403 on full embedded asset read");
    let full_json: serde_json::Value = agent_full.json().await.unwrap();
    assert_eq!(full_json["code"], "access_denied");

    // Agent token MUST get 403 access_denied on Range GET /api/v1/vault/asset for embedded repo file.
    let agent_range = client
        .get(format!("{base}/api/v1/vault/asset"))
        .query(&[("path", "资源空间/app/README.md")])
        .header("Range", "bytes=0-10")
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(agent_range.status(), 403, "expected 403 on ranged embedded asset read");
    let range_json: serde_json::Value = agent_range.json().await.unwrap();
    assert_eq!(range_json["code"], "access_denied");

    // Agent token spoofing X-Knote-Caller: human MUST still be rejected.
    let agent_spoof = client
        .get(format!("{base}/api/v1/vault/asset"))
        .query(&[("path", "资源空间/app/README.md")])
        .bearer_auth(&agent_token)
        .header("X-Knote-Caller", "human")
        .send()
        .await
        .unwrap();
    assert_eq!(agent_spoof.status(), 403);

    // Human token succeeds for both full (200) and Range (206) requests.
    let human_full = client
        .get(format!("{base}/api/v1/vault/asset"))
        .query(&[("path", "资源空间/app/README.md")])
        .bearer_auth(&human_token)
        .send()
        .await
        .unwrap();
    assert_eq!(human_full.status(), 200);
    assert!(human_full.text().await.unwrap().contains("ASSETSECRET"));

    let human_range = client
        .get(format!("{base}/api/v1/vault/asset"))
        .query(&[("path", "资源空间/app/README.md")])
        .header("Range", "bytes=0-4")
        .bearer_auth(&human_token)
        .send()
        .await
        .unwrap();
    assert_eq!(human_range.status(), 206);

    // Agent token reading a non-embedded asset still succeeds.
    let public_ok = client
        .get(format!("{base}/api/v1/vault/asset"))
        .query(&[("path", "资源空间/public.txt")])
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(public_ok.status(), 200);
    assert_eq!(public_ok.text().await.unwrap(), "PUBLIC_OK_BYTES");

    handle.shutdown().await;
}

#[test]
fn sleep_agent_proposal_rejects_source_refs_inside_embedded_repo() {
    let (_tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("睡眠空间/app")).unwrap();
    fs::create_dir_all(vault_root.join("wiki")).unwrap();
    fs::write(vault_root.join("睡眠空间/note.md"), "# 正常笔记\n").unwrap();
    init_temp_git_repo(&vault_root.join("睡眠空间/app"), "SLEEPEGRESS");

    let space = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("slp".into()),
                vault_dir: "睡眠空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    let emb_id = space.repos[0].id.clone();

    // Even if allow_source_egress is ON for interactive reads, SleepScheduled MUST skip embedded repos.
    app.projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "slp".into(),
                repo_id: Some(emb_id),
                kind: Some(RepoKind::Embedded),
                path: "睡眠空间/app".into(),
                label: None,
                allow_source_egress: true,
                focus_paths: None,
            },
        )
        .unwrap();

    let denied = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "wiki from embedded".into(),
            rationale: "should be denied".into(),
            ops: vec![ProposalOp::CreateFile {
                path: "wiki/from-embedded.md".into(),
                content: "# bad\n".into(),
            }],
            source_refs: vec![knote_core::proposal::types::SourceRef {
                path: "睡眠空间/app/README.md".into(),
                line: Some(1),
                excerpt: None,
            }],
        },
    );
    assert!(
        matches!(denied, Err(CoreError::AccessDenied(_))),
        "expected SleepAgent AccessDenied for embedded repo source_ref, got {denied:?}"
    );

    // Normal space doc source_ref remains allowed.
    let ok = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "wiki from normal note".into(),
            rationale: "valid source".into(),
            ops: vec![ProposalOp::CreateFile {
                path: "wiki/from-note.md".into(),
                content: "# good\n".into(),
            }],
            source_refs: vec![knote_core::proposal::types::SourceRef {
                path: "睡眠空间/note.md".into(),
                line: Some(1),
                excerpt: None,
            }],
        },
    );
    assert!(ok.is_ok(), "expected SleepAgent proposal with normal note to pass, got {ok:?}");
}

#[test]
fn bind_repo_auto_id_avoids_colliding_with_auto_detected_embedded_repo() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("同名空间/web")).unwrap();
    init_temp_git_repo(&vault_root.join("同名空间/web"), "embedded-web");

    let ext_web = tmp.path().join("web");
    init_temp_git_repo(&ext_web, "external-web");

    let created = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("dup-id".into()),
                vault_dir: "同名空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    assert_eq!(created.repos.len(), 1);
    assert_eq!(created.repos[0].id, "web");
    assert_eq!(created.repos[0].kind, RepoKind::Embedded);
    assert!(created.repos[0].auto_detected);

    // Bind external /.../web WITHOUT explicit repo_id -> must NOT steal "web" from auto-detected embedded repo!
    let updated = app
        .projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "dup-id".into(),
                repo_id: None,
                kind: Some(RepoKind::External),
                path: ext_web.clone(),
                label: Some("外部 Web".into()),
                allow_source_egress: false,
                focus_paths: None,
            },
        )
        .unwrap();
    assert_eq!(updated.repos.len(), 2);

    let emb = updated
        .repos
        .iter()
        .find(|r| r.kind == RepoKind::Embedded)
        .expect("embedded repo");
    let ext = updated
        .repos
        .iter()
        .find(|r| r.kind == RepoKind::External)
        .expect("external repo");
    assert_eq!(emb.id, "web", "auto-detected embedded repo id must stay stable");
    assert_eq!(ext.id, "web-2", "external repo must receive disambiguated id 'web-2'");
}

#[test]
fn bind_repo_and_set_embedded_dir_keep_auto_detected_embedded_repo_id() {
    let (_tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("自冲突空间/web")).unwrap();
    fs::create_dir_all(vault_root.join("自冲突空间/mini-app")).unwrap();
    init_temp_git_repo(&vault_root.join("自冲突空间/web"), "web-self");
    init_temp_git_repo(&vault_root.join("自冲突空间/mini-app"), "mini-self");

    let initial = app
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("self-id".into()),
                vault_dir: "自冲突空间".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    assert!(initial.repos.iter().any(|r| r.id == "web" && r.auto_detected));
    assert!(initial.repos.iter().any(|r| r.id == "mini-app" && r.auto_detected));

    // 1. set_embedded_code_dir(..., true) on auto-detected "web" must keep id == "web".
    let after_set = app
        .projects()
        .set_embedded_code_dir(CallerRole::HumanUI, "self-id", "自冲突空间/web", true)
        .unwrap();
    let web_repo = after_set
        .repos
        .iter()
        .find(|r| r.path.to_string_lossy() == "自冲突空间/web")
        .expect("web repo");
    assert_eq!(
        web_repo.id, "web",
        "set_embedded_code_dir must not self-collide and rename 'web' to 'web-2'"
    );

    // 2. bind_repo(Embedded, repo_id: None) on auto-detected "mini-app" must keep id == "mini-app".
    let after_bind = app
        .projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "self-id".into(),
                repo_id: None,
                kind: Some(RepoKind::Embedded),
                path: "自冲突空间/mini-app".into(),
                label: Some("本地小程序".into()),
                allow_source_egress: true,
                focus_paths: None,
            },
        )
        .unwrap();
    let mini_repo = after_bind
        .repos
        .iter()
        .find(|r| r.path.to_string_lossy() == "自冲突空间/mini-app")
        .expect("mini-app repo");
    assert_eq!(
        mini_repo.id, "mini-app",
        "bind_repo(Embedded, repo_id: None) must not self-collide and rename 'mini-app' to 'mini-app-2'"
    );
    assert!(mini_repo.allow_source_egress);
}
