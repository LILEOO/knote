use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::Command;

use knote_core::agent::registry::ToolRegistry;
use knote_core::policy::egress::{EgressContext, EgressDecision, EgressPolicy, RepoReadKind};
use knote_core::project::registry::{RepoStatus, UpsertProjectBindingReq};
use knote_core::proposal::types::{
    CallerRole, CreateProposalReq, GlossaryPatch, ProposalOp, ProposalStatus,
};
use knote_core::{CoreApp, CoreError};
use serde_json::json;
use tempfile::TempDir;

fn setup_app() -> (TempDir, CoreApp) {
    let tmp = TempDir::new().expect("tempdir");
    let vault_dir = tmp.path().join("vault");
    let runtime_dir = tmp.path().join("runtime");
    fs::create_dir_all(&vault_dir).expect("create vault dir");
    fs::create_dir_all(&runtime_dir).expect("create runtime dir");
    let shadow_db = runtime_dir.join("shadow.sqlite");
    let app = CoreApp::with_shadow_db(
        vault_dir,
        vec![],
        vec!["custom-protected.md".into()],
        &shadow_db,
    )
    .expect("create app");
    (tmp, app)
}

fn init_temp_git_repo(repo_dir: &Path) {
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
    fs::write(repo_dir.join("README.md"), "# Demo Repo\n").expect("write README");
    run(&["add", "README.md"]);
    run(&["commit", "-m", "chore: initial commit"]);

    fs::write(
        repo_dir.join("src/main.rs"),
        "fn main() { println!(\"secret-source\"); }\n",
    )
    .expect("write src/main.rs");
    run(&["add", "src/main.rs"]);
    run(&["commit", "-m", "feat: add main entry point"]);
}

#[test]
fn egress_policy_enforces_two_axis_vault_and_repo_rules() {
    let (_tmp, app) = setup_app();
    let egress = EgressPolicy::new(app.guard().clone());

    // Hard-deny paths are ALWAYS denied regardless of EgressContext.
    for mode in [
        EgressContext::InteractiveExplicit,
        EgressContext::InteractiveAuto,
        EgressContext::SleepScheduled,
    ] {
        assert_eq!(
            egress.check_vault_path("秘钥存储/k.md", mode).unwrap(),
            EgressDecision::Deny,
            "秘钥存储 must always be denied for {mode:?}"
        );
        assert_eq!(
            egress.check_vault_path(".git/config", mode).unwrap(),
            EgressDecision::Deny,
            ".git must always be denied for {mode:?}"
        );
        assert_eq!(
            egress.check_vault_path(".vault-meta/ledger.json", mode).unwrap(),
            EgressDecision::Deny,
            ".vault-meta must always be denied for {mode:?}"
        );
    }

    // Read-only personal protected zones (default + configured extra): skipped unless InteractiveExplicit.
    for prot in ["notes/x.md", "private/a.md", "custom-protected.md"] {
        assert_eq!(
            egress
                .check_vault_path(prot, EgressContext::SleepScheduled)
                .unwrap(),
            EgressDecision::Skip,
            "{prot} must skip under SleepScheduled"
        );
        assert_eq!(
            egress
                .check_vault_path(prot, EgressContext::InteractiveAuto)
                .unwrap(),
            EgressDecision::Skip,
            "{prot} must skip under InteractiveAuto"
        );
        assert_eq!(
            egress
                .check_vault_path(prot, EgressContext::InteractiveExplicit)
                .unwrap(),
            EgressDecision::Allow,
            "{prot} must allow under InteractiveExplicit"
        );
    }

    // Archive: skipped under SleepScheduled, allowed on interactive queries.
    assert_eq!(
        egress
            .check_vault_path("归档/old.md", EgressContext::SleepScheduled)
            .unwrap(),
        EgressDecision::Skip
    );
    assert_eq!(
        egress
            .check_vault_path("归档/old.md", EgressContext::InteractiveAuto)
            .unwrap(),
        EgressDecision::Allow
    );
    assert_eq!(
        egress
            .check_vault_path("归档/old.md", EgressContext::InteractiveExplicit)
            .unwrap(),
        EgressDecision::Allow
    );

    // Normal project and wiki files are allowed.
    assert_eq!(
        egress
            .check_vault_path("星辰平台/doc.md", EgressContext::SleepScheduled)
            .unwrap(),
        EgressDecision::Allow
    );
    assert_eq!(
        egress
            .check_vault_path("wiki/index.md", EgressContext::SleepScheduled)
            .unwrap(),
        EgressDecision::Allow
    );
}

#[test]
fn project_registry_gates_repo_egress_blocks_escapes_and_handles_missing_repo() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root();
    fs::create_dir_all(vault_root.join("星辰平台")).unwrap();
    fs::create_dir_all(vault_root.join("wiki/projects")).unwrap();
    fs::write(vault_root.join("星辰平台/README.md"), "# 星辰平台资料\n").unwrap();
    fs::write(vault_root.join("星辰平台/sync.m4a"), b"FAKE_M4A").unwrap();
    fs::write(vault_root.join("wiki/projects/星辰.md"), "# 星辰沉淀\n").unwrap();

    let repo_dir = tmp.path().join("external-repo");
    init_temp_git_repo(&repo_dir);
    // Add an escaping symlink inside the external repo pointing to /etc/passwd.
    symlink("/etc/passwd", repo_dir.join("escape-link")).expect("create escape symlink");

    let projects = app.projects();
    let egress = app.egress();

    // Agents may NOT call upsert_binding directly.
    let agent_bind = projects.upsert_binding(
        CallerRole::InteractiveAgent,
        UpsertProjectBindingReq {
            project_id: "demo".into(),
            repo_path: repo_dir.clone(),
            allow_source_egress: false,
            display_name: Some("星辰平台".into()),
            vault_dir: Some("星辰平台".into()),
            wiki_page: Some("wiki/projects/星辰.md".into()),
            base_sha256: None,
        },
    );
    assert!(matches!(agent_bind, Err(CoreError::AccessDenied(_))));

    // HumanUI binds repo with default allow_source_egress = false.
    let bound = projects
        .upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "demo".into(),
                repo_path: repo_dir.clone(),
                allow_source_egress: false,
                display_name: Some("星辰平台".into()),
                vault_dir: Some("星辰平台".into()),
                wiki_page: Some("wiki/projects/星辰.md".into()),
                base_sha256: None,
            },
        )
        .expect("human bind should succeed");
    assert_eq!(bound.repo_status, RepoStatus::Connected);
    assert!(!bound.allow_source_egress);
    assert_eq!(bound.doc_count, 1);
    assert_eq!(bound.audio_count, 1);
    assert!(bound.wiki_exists);

    // Metadata reads succeed while allow_source_egress == false.
    assert!(egress.check_repo_read(&bound, RepoReadKind::Metadata).is_ok());
    assert!(matches!(
        egress.check_repo_read(&bound, RepoReadKind::SourceOrDiff),
        Err(CoreError::EgressDenied(_))
    ));

    let summary = projects.git_summary("demo", None, None).expect("git_summary");
    assert_eq!(summary.repo_status, RepoStatus::Connected);
    assert_eq!(summary.branch.as_deref(), Some("main"));
    assert_eq!(summary.commits.len(), 2);
    assert!(summary.commits[0].subject.contains("add main entry point"));

    let tree = projects.list_repo_tree("demo", None, None).expect("list_repo_tree");
    assert!(tree.iter().any(|e| e.path == "README.md"));
    assert!(tree.iter().any(|e| e.path == "src"));
    assert!(tree.iter().all(|e| !e.path.starts_with(".git")));

    // Source read MUST fail with EgressDenied when allow_source_egress == false.
    let denied_src = projects.read_repo_file("demo", None, "src/main.rs");
    assert!(
        matches!(denied_src, Err(CoreError::EgressDenied(_))),
        "expected EgressDenied, got {denied_src:?}"
    );

    // ProposalOp::ProjectBind toggles egress ON on approve while preserving metadata fields.
    let bind_prop = app
        .proposals()
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Enable source egress for demo".into(),
                rationale: "Need code review context".into(),
                ops: vec![ProposalOp::ProjectBind {
                    base_sha256: None,
                    project_id: "demo".into(),
                    repo_id: None,
                    vault_dir: None,
                    repo_path: repo_dir.clone(),
                    allow_source_egress: true,
                }],
                source_refs: vec![],
            },
        )
        .expect("create ProjectBind proposal");
    let approved = app
        .proposals()
        .approve(CallerRole::HumanUI, &bind_prop.id)
        .expect("approve ProjectBind");
    assert_eq!(approved.proposal.status, ProposalStatus::Approved);

    let updated = projects.get("demo").expect("reload demo project");
    assert!(updated.allow_source_egress);
    assert_eq!(updated.display_name, "星辰平台");
    assert_eq!(updated.wiki_page.as_deref(), Some("wiki/projects/星辰.md"));

    // Source read now succeeds for legitimate repo files.
    let file = projects
        .read_repo_file("demo", None, "src/main.rs")
        .expect("source read allowed after toggle");
    assert!(file.content.contains("secret-source"));

    // Symlink escape, traversal, and .git reads MUST STILL return AccessDenied!
    let sym_err = projects.read_repo_file("demo", None, "escape-link");
    assert!(
        matches!(sym_err, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for symlink escape, got {sym_err:?}"
    );
    let trav_err = projects.read_repo_file("demo", None, "../vault/星辰平台/README.md");
    assert!(matches!(trav_err, Err(CoreError::AccessDenied(_))));
    let git_err = projects.read_repo_file("demo", None, ".git/HEAD");
    assert!(matches!(git_err, Err(CoreError::AccessDenied(_))));

    // Moving/removing external repo produces graceful RepoStatus::Missing without breaking Vault reads.
    let moved_dir = tmp.path().join("external-repo-moved");
    fs::rename(&repo_dir, &moved_dir).unwrap();

    let missing_manifest = projects.get("demo").expect("missing repo must not error");
    assert_eq!(missing_manifest.repo_status, RepoStatus::Missing);
    let missing_summary = projects
        .git_summary("demo", None, None)
        .expect("git_summary on missing repo must return graceful status");
    assert_eq!(missing_summary.repo_status, RepoStatus::Missing);
    assert!(missing_summary.commits.is_empty());

    // Vault note reading stays completely healthy.
    let note = app.vault().read_note("星辰平台/README.md").unwrap();
    assert!(note.content.contains("星辰平台资料"));
}

#[test]
fn glossary_service_expands_synonyms_in_vault_search_and_tool_dispatch() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("星辰平台")).unwrap();
    fs::create_dir_all(root.join(".agent-kb")).unwrap();
    fs::write(
        root.join("星辰平台/交接.md"),
        "# 星辰平台交接\n\n确认后台与 Jira 看板同步。\n",
    )
    .unwrap();
    fs::write(
        root.join(".agent-kb/glossary.yaml"),
        r#"entries:
  - canonical: 星辰
    aliases:
      - 星尘
    description: 星辰项目标准名称
    project_id: 星辰平台
    kind: term
  - canonical: Jira
    aliases:
      - java
    description: ASR 常见误听词
"#,
    )
    .unwrap();
    app.graph().full_reindex().unwrap();

    // Verify expand_search_terms works bidirectionally.
    let expanded_q = app.glossary().expand_search_terms("星尘").unwrap();
    assert!(
        expanded_q.iter().any(|t| t == "星辰"),
        "expected '星辰' in {expanded_q:?}"
    );
    let expanded_j = app.glossary().expand_search_terms("java").unwrap();
    assert!(
        expanded_j.iter().any(|t| t == "Jira"),
        "expected 'Jira' in {expanded_j:?}"
    );

    // CoreApp::search_with_glossary finds "星辰" note when querying "星尘".
    let hits = app.search_with_glossary("星尘", None, &[]).unwrap();
    assert!(
        hits.iter().any(|h| h.path == "星辰平台/交接.md"),
        "expected glossary hit for '星尘', got {hits:?}"
    );

    // ToolRegistry vault.search automatically applies GlossaryService expansion.
    let registry = ToolRegistry::new(app.clone());
    let tool_res = registry
        .dispatch(
            CallerRole::InteractiveAgent,
            "vault.search",
            json!({ "query": "java" }),
        )
        .expect("vault.search tool dispatch");
    let tool_hits = tool_res["hits"].as_array().expect("hits array");
    assert!(
        tool_hits
            .iter()
            .any(|h| h["path"].as_str() == Some("星辰平台/交接.md")),
        "expected tool vault.search hit for 'java' -> 'Jira', got {tool_hits:?}"
    );

    // Project filtering keeps global terms + matching project terms.
    let proj_list = app.glossary().list(Some("星辰平台")).unwrap();
    assert_eq!(proj_list.len(), 2);
    let other_list = app.glossary().list(Some("其他项目")).unwrap();
    assert_eq!(other_list.len(), 1);
    assert_eq!(other_list[0].canonical, "Jira");

    // Lookup finds matching glossary entries inside transcript/free text.
    let matches = app
        .glossary()
        .lookup("今天复盘星尘项目的java任务流")
        .unwrap();
    assert_eq!(matches.len(), 2);

    // ProposalOp::GlossaryMerge preserves existing project_id/kind when merging aliases.
    let prop = app
        .proposals()
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Add alias for 星辰".into(),
                rationale: "New ASR misrecognition".into(),
                ops: vec![ProposalOp::GlossaryMerge {
                    base_sha256: String::new(),
                    entries: vec![GlossaryPatch {
                        canonical: "星辰".into(),
                        aliases: vec!["星晨".into()],
                        description: None,
                    }],
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    app.proposals().approve(CallerRole::HumanUI, &prop.id).unwrap();
    let updated = app.glossary().list(Some("星辰平台")).unwrap();
    let star_entry = updated.iter().find(|e| e.canonical == "星辰").unwrap();
    assert!(star_entry.aliases.contains(&"星尘".to_string()));
    assert!(star_entry.aliases.contains(&"星晨".to_string()));
    assert_eq!(star_entry.project_id.as_deref(), Some("星辰平台"));
    assert_eq!(star_entry.kind.as_deref(), Some("term"));
}

#[tokio::test]
async fn http_server_enforces_project_binding_acl_egress_denied_and_glossary_search() {
    let (tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join("星辰平台")).unwrap();
    fs::create_dir_all(root.join(".agent-kb")).unwrap();
    fs::write(root.join("星辰平台/doc.md"), "# 星辰平台架构\n").unwrap();
    fs::write(
        root.join(".agent-kb/glossary.yaml"),
        "entries:\n  - canonical: 星辰\n    aliases: [星尘]\n",
    )
    .unwrap();
    app.graph().full_reindex().unwrap();

    let repo_dir = tmp.path().join("http-repo");
    init_temp_git_repo(&repo_dir);
    symlink("/etc/passwd", repo_dir.join("escape-link")).unwrap();

    let rt_dir = tmp.path().join("rt-http");
    let handle = app.start_uds_server(&rt_dir).await.expect("start server");
    let human_raw = fs::read_to_string(rt_dir.join("human-runtime.json")).unwrap();
    let human_json: serde_json::Value = serde_json::from_str(&human_raw).unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();
    let agent_token = handle.info.bearer_token.clone();
    let base = format!("http://127.0.0.1:{}", handle.info.http_port);
    let client = reqwest::Client::new();

    // Agent token MUST get 403 on PUT /api/v1/projects/demo/binding even if spoofing X-Knote-Caller.
    let agent_put = client
        .put(format!("{base}/api/v1/projects/demo/binding"))
        .bearer_auth(&agent_token)
        .header("X-Knote-Caller", "human")
        .json(&json!({
            "repo_path": repo_dir,
            "allow_source_egress": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(agent_put.status(), 403);

    // Human token binds repo with allow_source_egress = false.
    let human_put = client
        .put(format!("{base}/api/v1/projects/demo/binding"))
        .bearer_auth(&human_token)
        .json(&json!({
            "repo_path": repo_dir,
            "allow_source_egress": false,
            "display_name": "星辰平台",
            "vault_dir": "星辰平台"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(human_put.status(), 200);

    // Metadata git-summary succeeds with allow_source_egress = false.
    let summary_res = client
        .get(format!("{base}/api/v1/projects/demo/git-summary"))
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(summary_res.status(), 200);
    let summary_json: serde_json::Value = summary_res.json().await.unwrap();
    assert_eq!(summary_json["commits"].as_array().unwrap().len(), 2);

    // Source file read returns 403 egress_denied while allow_source_egress = false.
    let src_denied = client
        .get(format!("{base}/api/v1/projects/demo/repo-file?path=src/main.rs"))
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(src_denied.status(), 403);
    let denied_json: serde_json::Value = src_denied.json().await.unwrap();
    assert_eq!(denied_json["code"], "egress_denied");

    // Escaping symlink returns 403 access_denied.
    let esc_denied = client
        .get(format!("{base}/api/v1/projects/demo/repo-file?path=escape-link"))
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(esc_denied.status(), 403);
    let esc_json: serde_json::Value = esc_denied.json().await.unwrap();
    assert_eq!(esc_json["code"], "access_denied");

    // Vault search expands "星尘" -> "星辰".
    let search_res = client
        .get(format!("{base}/api/v1/vault/search"))
        .query(&[("q", "星尘")])
        .bearer_auth(&agent_token)
        .send()
        .await
        .unwrap();
    assert_eq!(search_res.status(), 200);
    let search_json: serde_json::Value = search_res.json().await.unwrap();
    let hits = search_json["hits"].as_array().unwrap();
    assert!(hits
        .iter()
        .any(|h| h["path"].as_str() == Some("星辰平台/doc.md")));

    handle.shutdown().await;
}

#[test]
fn rejects_overlapping_vault_repo_bindings_and_non_git_dirs_and_clears_wiki_page() {
    let (tmp, app) = setup_app();
    let vault_root = app.guard().vault_root().to_path_buf();
    let secret_dir = vault_root.join("秘钥存储");
    let nested_dir = vault_root.join("nested-repo");
    fs::create_dir_all(&secret_dir).unwrap();
    fs::create_dir_all(&nested_dir).unwrap();
    fs::write(secret_dir.join("k.md"), "TOP_SECRET").unwrap();
    fs::create_dir_all(vault_root.join("wiki")).unwrap();
    fs::write(vault_root.join("wiki/p.md"), "# P\n").unwrap();

    // Initialize nested git repo INSIDE vault_root to ensure overlap check blocks even valid git repos.
    init_temp_git_repo(&nested_dir);

    let parent_of_vault = vault_root.parent().unwrap().to_path_buf();
    let symlink_to_secret = tmp.path().join("sneaky-secret-link");
    symlink(&secret_dir, &symlink_to_secret).unwrap();

    // 1. Direct HumanUI upsert_binding MUST reject equal, nested, secret, parent, and symlink-to-secret paths.
    for bad_path in [
        vault_root.clone(),
        nested_dir.clone(),
        secret_dir.clone(),
        parent_of_vault.clone(),
        symlink_to_secret.clone(),
    ] {
        let res = app.projects().upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "bad".into(),
                repo_path: bad_path.clone(),
                allow_source_egress: true,
                display_name: None,
                vault_dir: None,
                wiki_page: None,
                base_sha256: None,
            },
        );
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for overlapping path '{}', got {res:?}",
            bad_path.display()
        );
    }

    // 2. ProposalOp::ProjectBind MUST also reject overlapping paths at create time.
    for bad_path in [vault_root.clone(), secret_dir.clone(), parent_of_vault.clone()] {
        let res = app.proposals().create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Sneaky bind".into(),
                rationale: "Attempt bypass".into(),
                ops: vec![ProposalOp::ProjectBind {
                    base_sha256: None,
                    project_id: "bad".into(),
                    repo_id: None,
                    vault_dir: None,
                    repo_path: bad_path.clone(),
                    allow_source_egress: true,
                }],
                source_refs: vec![],
            },
        );
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected proposal create AccessDenied for '{}', got {res:?}",
            bad_path.display()
        );
    }

    // 3. Hand-edited projects.yaml pointing at <vault>/秘钥存储 MUST be blocked on read/tree/git_summary.
    fs::create_dir_all(vault_root.join(".agent-kb")).unwrap();
    fs::write(
        vault_root.join(".agent-kb/projects.yaml"),
        format!(
            "projects:\n  sneaky:\n    repo_path: {}\n    allow_source_egress: true\n",
            secret_dir.display()
        ),
    )
    .unwrap();
    assert!(matches!(
        app.projects().git_summary("sneaky", None, None),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        app.projects().list_repo_tree("sneaky", None, None),
        Err(CoreError::AccessDenied(_))
    ));
    assert!(matches!(
        app.projects().read_repo_file("sneaky", None, "k.md"),
        Err(CoreError::AccessDenied(_))
    ));

    // 4. Non-git directory outside vault now returns RepoStatus::DirectoryConnected and supports tree/file read.
    let plain_dir = tmp.path().join("plain-not-git");
    fs::create_dir_all(&plain_dir).unwrap();
    fs::write(plain_dir.join("hello.txt"), "not a git repo").unwrap();
    let plain = app
        .projects()
        .upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "plain".into(),
                repo_path: plain_dir.clone(),
                allow_source_egress: true,
                display_name: Some("Plain".into()),
                vault_dir: None,
                wiki_page: Some("wiki/p.md".into()),
                base_sha256: None,
            },
        )
        .unwrap();
    assert_eq!(plain.repo_status, RepoStatus::DirectoryConnected);
    assert_eq!(plain.wiki_page.as_deref(), Some("wiki/p.md"));
    let plain_summary = app.projects().git_summary("plain", None, None).unwrap();
    assert_eq!(plain_summary.repo_status, RepoStatus::DirectoryConnected);
    assert!(plain_summary.commits.is_empty());
    let plain_tree = app.projects().list_repo_tree("plain", None, None).unwrap();
    assert!(plain_tree.iter().any(|e| e.path == "hello.txt"));
    let plain_file = app
        .projects()
        .read_repo_file("plain", None, "hello.txt")
        .unwrap();
    assert_eq!(plain_file.content, "not a git repo");

    // 5. Tri-state wiki_page: None preserves existing, Some("") clears it from projects.yaml.
    let preserved = app
        .projects()
        .upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "plain".into(),
                repo_path: plain_dir.clone(),
                allow_source_egress: false,
                display_name: None,
                vault_dir: None,
                wiki_page: None,
                base_sha256: None,
            },
        )
        .unwrap();
    assert_eq!(preserved.wiki_page.as_deref(), Some("wiki/p.md"));

    let cleared = app
        .projects()
        .upsert_binding(
            CallerRole::HumanUI,
            UpsertProjectBindingReq {
                project_id: "plain".into(),
                repo_path: plain_dir,
                allow_source_egress: false,
                display_name: None,
                vault_dir: None,
                wiki_page: Some(String::new()),
                base_sha256: None,
            },
        )
        .unwrap();
    assert_eq!(cleared.wiki_page, None);
    let raw_yaml = fs::read_to_string(vault_root.join(".agent-kb/projects.yaml")).unwrap();
    assert!(!raw_yaml.contains("wiki_page:"), "expected wiki_page removed, got:\n{raw_yaml}");

    // 6. Verify direct ProposalService::build_commit_plan overlap guard if proposal JSON existed on disk.
    let bad_dir = tmp.path().join("bad-later");
    let prop_ok = app
        .proposals()
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Later symlink swap".into(),
                rationale: "Test commit-time overlap defense".into(),
                ops: vec![ProposalOp::ProjectBind {
                    base_sha256: None,
                    project_id: "swap".into(),
                    repo_id: None,
                    vault_dir: None,
                    repo_path: bad_dir.clone(),
                    allow_source_egress: true,
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    symlink(&vault_root, &bad_dir).unwrap();
    assert!(matches!(
        app.proposals().approve(CallerRole::HumanUI, &prop_ok.id),
        Err(CoreError::AccessDenied(_))
    ));
}

#[test]
fn glossary_enforces_ascii_word_boundaries_while_keeping_cjk_substrings() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    fs::create_dir_all(root.join(".agent-kb")).unwrap();
    fs::write(
        root.join(".agent-kb/glossary.yaml"),
        r#"entries:
  - canonical: 星辰
    aliases:
      - 星尘
  - canonical: Jira
    aliases:
      - java
"#,
    )
    .unwrap();

    // ASCII alias "java" MUST NOT match inside "javascript".
    assert!(app.glossary().lookup("javascript 入门教程").unwrap().is_empty());
    assert!(app
        .glossary()
        .expand_search_terms("javascript")
        .unwrap()
        .is_empty());

    // ASCII alias "java" MUST match standalone / punctuated word tokens.
    let java_lookup = app.glossary().lookup("java 报错排查").unwrap();
    assert_eq!(java_lookup.len(), 1);
    assert_eq!(java_lookup[0].canonical, "Jira");
    let java_expand = app.glossary().expand_search_terms("java 报错").unwrap();
    assert!(java_expand.iter().any(|t| t == "Jira"), "got {java_expand:?}");
    assert!(
        java_expand.iter().any(|t| t == "Jira 报错"),
        "got {java_expand:?}"
    );

    // CJK alias "星尘" keeps substring matching inside compounds like "星尘大会".
    let cjk_lookup = app.glossary().lookup("本周复盘星尘大会").unwrap();
    assert_eq!(cjk_lookup.len(), 1);
    assert_eq!(cjk_lookup[0].canonical, "星辰");
    let cjk_expand = app.glossary().expand_search_terms("星尘大会").unwrap();
    assert!(cjk_expand.iter().any(|t| t == "星辰"), "got {cjk_expand:?}");
    assert!(
        cjk_expand.iter().any(|t| t == "星辰大会"),
        "got {cjk_expand:?}"
    );
}
