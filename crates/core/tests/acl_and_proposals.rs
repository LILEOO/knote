use std::fs;
use std::path::PathBuf;

use knote_core::agent::registry::ToolRegistry;
use knote_core::proposal::service::ProposalService;
use knote_core::proposal::types::{
    CallerRole, CreateProposalReq, GlossaryPatch, ProposalOp, ProposalStatus, ProposalWarning,
    SourceRef,
};
use knote_core::vault::service::sha256_hex;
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
    let app = CoreApp::with_shadow_db(vault_dir, vec![], vec![], &shadow_db).expect("create app");
    (tmp, app)
}

#[test]
fn interactive_agent_cannot_bind_host_dir_or_approve_proposal() {
    let (_tmp, app) = setup_app();
    let registry = ToolRegistry::new(app.clone());

    // InteractiveAgent can safely create a normal note outside wiki/ and protected zones.
    let created = registry.dispatch(
        CallerRole::InteractiveAgent,
        "vault.create_note",
        json!({ "path": "inbox/agent-note.md", "content": "# Hello\n" }),
    );
    assert!(created.is_ok(), "expected additive create to succeed: {created:?}");

    // InteractiveAgent cannot overwrite an existing note via vault.create_note.
    let dup = registry.dispatch(
        CallerRole::InteractiveAgent,
        "vault.create_note",
        json!({ "path": "inbox/agent-note.md", "content": "# Overwrite\n" }),
    );
    assert!(matches!(dup, Err(CoreError::Conflict(_))));

    // InteractiveAgent cannot create directly in wiki/ or protected zone notes/.
    let wiki_err = registry.dispatch(
        CallerRole::InteractiveAgent,
        "vault.create_note",
        json!({ "path": "wiki/should-block.md", "content": "nope" }),
    );
    assert!(matches!(wiki_err, Err(CoreError::AccessDenied(_))));

    let prot_err = registry.dispatch(
        CallerRole::InteractiveAgent,
        "vault.create_note",
        json!({ "path": "notes/should-block.md", "content": "nope" }),
    );
    assert!(matches!(prot_err, Err(CoreError::AccessDenied(_))));

    // InteractiveAgent MUST be rejected on project.upsert_binding and vault.write_note_human.
    let bind_err = registry.dispatch(
        CallerRole::InteractiveAgent,
        "project.upsert_binding",
        json!({
            "project_id": "demo",
            "repo_path": "/tmp/some-repo",
            "allow_source_egress": false
        }),
    );
    assert!(matches!(bind_err, Err(CoreError::AccessDenied(_))));

    let human_write_err = registry.dispatch(
        CallerRole::InteractiveAgent,
        "vault.write_note_human",
        json!({ "path": "inbox/agent-note.md", "content": "mutated" }),
    );
    assert!(matches!(human_write_err, Err(CoreError::AccessDenied(_))));

    // Create a proposal as InteractiveAgent, then assert neither InteractiveAgent nor SleepAgent can approve/reject.
    let proposal_val = registry
        .dispatch(
            CallerRole::InteractiveAgent,
            "proposal.create",
            json!({
                "title": "Add note",
                "rationale": "Test ACL",
                "ops": [{
                    "kind": "create_file",
                    "path": "projects/new.md",
                    "content": "# New\n"
                }]
            }),
        )
        .expect("interactive agent should create proposal");
    let proposal_id = proposal_val["id"].as_str().expect("proposal id").to_string();

    let approve_agent = registry.dispatch(
        CallerRole::InteractiveAgent,
        "proposal.approve",
        json!({ "id": proposal_id }),
    );
    assert!(matches!(approve_agent, Err(CoreError::AccessDenied(_))));

    let reject_agent = registry.dispatch(
        CallerRole::InteractiveAgent,
        "proposal.reject",
        json!({ "id": proposal_id, "reason": "nope" }),
    );
    assert!(matches!(reject_agent, Err(CoreError::AccessDenied(_))));

    // SleepAgent cannot call vault.create_note, write_note_human, upsert_binding, approve, or reject.
    let sleep_create = registry.dispatch(
        CallerRole::SleepAgent,
        "vault.create_note",
        json!({ "path": "inbox/sleep.md", "content": "no" }),
    );
    assert!(matches!(sleep_create, Err(CoreError::AccessDenied(_))));

    let sleep_approve = registry.dispatch(
        CallerRole::SleepAgent,
        "proposal.approve",
        json!({ "id": proposal_id }),
    );
    assert!(matches!(sleep_approve, Err(CoreError::AccessDenied(_))));

    // Register `projects` as a sleep-enabled special folder for the whitelist SleepAgent ACL.
    fs::create_dir_all(app.guard().vault_root().join("projects")).unwrap();
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            knote_core::UpsertSpaceReq {
                space_id: Some("projects".into()),
                vault_dir: "projects".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();

    // SleepAgent CAN create a wiki proposal with valid SleepScheduled source_refs inside an enabled space.
    let sleep_prop = registry.dispatch(
        CallerRole::SleepAgent,
        "proposal.create",
        json!({
            "title": "Sleep proposal",
            "rationale": "Nightly consolidation",
            "ops": [{
                "kind": "create_file",
                "path": "wiki/summary.md",
                "content": "# Summary\n"
            }],
            "source_refs": [{
                "path": "projects/new.md",
                "line": 1
            }]
        }),
    );
    assert!(sleep_prop.is_ok(), "sleep agent should be allowed proposal.create: {sleep_prop:?}");

    // HumanUI CAN approve the proposal and upsert project binding.
    let approved = registry.dispatch(
        CallerRole::HumanUI,
        "proposal.approve",
        json!({ "id": proposal_id }),
    );
    assert!(approved.is_ok(), "human should approve proposal: {approved:?}");
    assert!(app.guard().vault_root().join("projects/new.md").exists());

    let repo_dir = app.guard().vault_root().parent().unwrap().join("external-repo");
    fs::create_dir_all(&repo_dir).expect("create repo dir");
    let bound = registry.dispatch(
        CallerRole::HumanUI,
        "project.upsert_binding",
        json!({
            "project_id": "knote-demo",
            "repo_path": repo_dir,
            "allow_source_egress": false
        }),
    );
    assert!(bound.is_ok(), "human should bind repo: {bound:?}");
    assert!(app.guard().vault_root().join(".agent-kb/projects.yaml").exists());
}

#[test]
fn move_and_relink_aborts_atomically_on_concurrent_conflict() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals: &ProposalService = app.proposals();

    fs::create_dir_all(root.join("projects")).unwrap();
    let src_bytes = b"# Original Doc\nContent stays identical.\n";
    let ref_a_bytes = b"See [[original]] for context.\n";
    let ref_b_bytes = b"Also linked: [[original]].\n";

    fs::write(root.join("projects/original.md"), src_bytes).unwrap();
    fs::write(root.join("projects/ref-a.md"), ref_a_bytes).unwrap();
    fs::write(root.join("projects/ref-b.md"), ref_b_bytes).unwrap();
    app.graph().full_reindex().unwrap();

    let created = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Move original to archive".into(),
                rationale: "Reorganize project docs".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "projects/original.md".into(),
                    to: "archive/renamed.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![SourceRef {
                    path: "projects/original.md".into(),
                    line: Some(1),
                    excerpt: Some("Original Doc".into()),
                }],
            },
        )
        .expect("create move proposal");

    // Mutate ref-b externally before approval.
    let ref_b_mutated = b"Also linked: [[original]].\nExternal concurrent edit!\n";
    fs::write(root.join("projects/ref-b.md"), ref_b_mutated).unwrap();

    let err = proposals.approve(CallerRole::HumanUI, &created.id);
    assert!(
        matches!(err, Err(CoreError::Conflict(_))),
        "expected Conflict error, got {err:?}"
    );

    // Zero-mutation invariant: source still at original path, dest absent, all 3 files byte-identical to pre-approve state.
    assert!(root.join("projects/original.md").exists());
    assert!(!root.join("archive/renamed.md").exists());
    assert_eq!(fs::read(root.join("projects/original.md")).unwrap(), src_bytes);
    assert_eq!(fs::read(root.join("projects/ref-a.md")).unwrap(), ref_a_bytes);
    assert_eq!(fs::read(root.join("projects/ref-b.md")).unwrap(), ref_b_mutated);

    // Proposal remains pending.
    let listed = proposals.list(Some(ProposalStatus::Pending)).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, created.id);
}

#[test]
fn move_and_relink_skips_protected_zone_backlink_with_warning() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();

    fs::create_dir_all(root.join("meetings")).unwrap();
    fs::create_dir_all(root.join("projects")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();

    let target_content = "---\ntitle: Kickoff\naudio: kickoff.m4a\n---\n# Kickoff\n";
    let audio_bytes = b"FAKE_M4A_BYTES_12345";
    let proj_a_content = "Project link: [[kickoff]] and [[meetings/kickoff|alias]].\n";
    let private_content = "Private resume mention: [[kickoff]]. Do NOT modify!\n";

    fs::write(root.join("meetings/kickoff.md"), target_content).unwrap();
    fs::write(root.join("meetings/kickoff.m4a"), audio_bytes).unwrap();
    fs::write(root.join("projects/a.md"), proj_a_content).unwrap();
    fs::write(root.join("notes/private.md"), private_content).unwrap();
    app.graph().full_reindex().unwrap();

    let prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Move kickoff meeting".into(),
                rationale: "Move into archive folder with audio".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "meetings/kickoff.md".into(),
                    to: "archive/2026-kickoff.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        )
        .expect("create proposal");

    // Protected backlink MUST trigger a warning and MUST NOT appear in relink_edits.
    assert!(
        prop.warnings.iter().any(|w| matches!(
            w,
            ProposalWarning::ProtectedBacklinkWarning { path, .. } if path == "notes/private.md"
        )),
        "expected ProtectedBacklinkWarning for notes/private.md, got {:?}",
        prop.warnings
    );

    if let ProposalOp::MoveAndRelink {
        companion_audio_moves,
        relink_edits,
        ..
    } = &prop.ops[0]
    {
        assert_eq!(
            companion_audio_moves,
            &vec![("meetings/kickoff.m4a".to_string(), "archive/kickoff.m4a".to_string())]
        );
        assert!(
            relink_edits.iter().all(|e| e.path != "notes/private.md"),
            "protected file must never appear in relink_edits: {relink_edits:?}"
        );
        assert!(
            relink_edits.iter().any(|e| e.path == "projects/a.md"),
            "non-protected file projects/a.md should be in relink_edits: {relink_edits:?}"
        );
    } else {
        panic!("expected MoveAndRelink op");
    }

    let approved = proposals
        .approve(CallerRole::HumanUI, &prop.id)
        .expect("approve move proposal");
    assert_eq!(approved.proposal.status, ProposalStatus::Approved);

    // Target note and companion audio moved.
    assert!(!root.join("meetings/kickoff.md").exists());
    assert!(!root.join("meetings/kickoff.m4a").exists());
    assert!(root.join("archive/2026-kickoff.md").exists());
    assert_eq!(fs::read(root.join("archive/kickoff.m4a")).unwrap(), audio_bytes);

    // Non-protected referrer updated.
    let updated_a = fs::read_to_string(root.join("projects/a.md")).unwrap();
    assert!(updated_a.contains("[[2026-kickoff]]"), "got: {updated_a}");
    assert!(updated_a.contains("[[archive/2026-kickoff|alias]]"), "got: {updated_a}");

    // Protected-zone file bytes remain strictly untouched!
    assert_eq!(
        fs::read_to_string(root.join("notes/private.md")).unwrap(),
        private_content
    );
}

#[test]
fn wiki_proposal_bundles_lightweight_index_and_log_without_vault_meta() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();

    fs::create_dir_all(root.join("wiki/areas")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    let career_old = "# Career\n\nInitial state.\n";
    let index_old = "# Wiki Index\n";
    let log_old = "# Wiki Log\n";

    fs::write(root.join("wiki/areas/career.md"), career_old).unwrap();
    fs::write(root.join("wiki/index.md"), index_old).unwrap();
    fs::write(root.join("wiki/log.md"), log_old).unwrap();
    fs::write(root.join("work/career-notes.md"), "# Career Notes\nShipped Knote v0.1.\n").unwrap();
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            knote_core::UpsertSpaceReq {
                space_id: Some("work".into()),
                vault_dir: "work".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    let prop = proposals
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Update career wiki + index + log".into(),
                rationale: "Synthesize recent project achievements".into(),
                ops: vec![
                    ProposalOp::EditFile {
                        path: "wiki/areas/career.md".into(),
                        base_sha256: sha256_hex(career_old.as_bytes()),
                        new_content: "# Career\n\nInitial state.\n- Shipped Knote v0.1.\n".into(),
                        unified_diff: String::new(),
                    },
                    ProposalOp::EditFile {
                        path: "wiki/index.md".into(),
                        base_sha256: sha256_hex(index_old.as_bytes()),
                        new_content: "# Wiki Index\n- [[wiki/areas/career|Career]]\n".into(),
                        unified_diff: String::new(),
                    },
                    ProposalOp::EditFile {
                        path: "wiki/log.md".into(),
                        base_sha256: sha256_hex(log_old.as_bytes()),
                        new_content: "# Wiki Log\n- 2026-12-25 Updated career wiki.\n".into(),
                        unified_diff: String::new(),
                    },
                    ProposalOp::GlossaryMerge {
                        base_sha256: String::new(),
                        entries: vec![GlossaryPatch {
                            canonical: "Knote".into(),
                            aliases: vec!["个人知识工作台".into()],
                            description: Some("Local-first knowledge workbench".into()),
                        }],
                    },
                ],
                source_refs: vec![SourceRef {
                    path: "work/career-notes.md".into(),
                    line: Some(1),
                    excerpt: Some("Career".into()),
                }],
            },
        )
        .expect("create bundled wiki proposal");

    // ProposalService auto-generated unified diffs for EditFile ops.
    if let ProposalOp::EditFile { unified_diff, .. } = &prop.ops[0] {
        assert!(unified_diff.contains("+") && unified_diff.contains("Shipped Knote v0.1."));
    } else {
        panic!("expected EditFile");
    }

    let approved = proposals.approve(CallerRole::HumanUI, &prop.id).unwrap();
    assert_eq!(approved.proposal.status, ProposalStatus::Approved);

    assert!(fs::read_to_string(root.join("wiki/areas/career.md"))
        .unwrap()
        .contains("Shipped Knote v0.1."));
    assert!(fs::read_to_string(root.join("wiki/index.md"))
        .unwrap()
        .contains("[[wiki/areas/career|Career]]"));
    assert!(fs::read_to_string(root.join("wiki/log.md"))
        .unwrap()
        .contains("2026-12-25 Updated career wiki."));
    assert!(fs::read_to_string(root.join(".agent-kb/glossary.yaml"))
        .unwrap()
        .contains("Knote"));

    // .vault-meta/ must NEVER be created or touched!
    assert!(!root.join(".vault-meta").exists());

    // Proposal JSON persisted under runtime_dir/proposals/<id>.json.
    let runtime_prop_path: PathBuf = app.proposals().storage_dir().unwrap().join(format!("{}.json", prop.id));
    assert!(runtime_prop_path.exists());
}

#[test]
fn move_and_relink_updates_nested_audio_frontmatter_and_rejects_protected_edit_op() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();

    fs::create_dir_all(root.join("meetings/audio")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();
    fs::write(
        root.join("meetings/sync.md"),
        "---\ntitle: Sync\naudio: audio/sync.m4a\n---\n# Sync\n",
    )
    .unwrap();
    fs::write(root.join("meetings/audio/sync.m4a"), b"AUDIO_BYTES").unwrap();
    fs::write(root.join("notes/locked.md"), "Locked note").unwrap();
    app.graph().full_reindex().unwrap();

    // Direct EditFile proposal targeting protected zone MUST fail with AccessDenied.
    let denied = proposals.create(
        CallerRole::InteractiveAgent,
        CreateProposalReq {
            title: "Tamper protected".into(),
            rationale: "Should fail".into(),
            ops: vec![ProposalOp::EditFile {
                path: "notes/locked.md".into(),
                base_sha256: sha256_hex(b"Locked note"),
                new_content: "Hacked".into(),
                unified_diff: String::new(),
            }],
            source_refs: vec![],
        },
    );
    assert!(matches!(denied, Err(CoreError::AccessDenied(_))));

    // Moving nested audio note moves audio alongside destination and rewrites `audio:` frontmatter.
    let prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Archive sync".into(),
                rationale: "Move nested audio".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "meetings/sync.md".into(),
                    to: "archive/sync.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        )
        .expect("create nested audio move proposal");

    proposals.approve(CallerRole::HumanUI, &prop.id).unwrap();
    assert!(root.join("archive/sync.m4a").exists());
    let moved_md = fs::read_to_string(root.join("archive/sync.md")).unwrap();
    assert!(
        moved_md.contains("audio: sync.m4a"),
        "expected rewritten audio frontmatter, got:\n{moved_md}"
    );
}

#[test]
fn project_bind_and_glossary_merge_respect_sha256_lock() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();
    let repo_dir = root.parent().unwrap().join("bound-repo");
    fs::create_dir_all(&repo_dir).unwrap();

    fs::create_dir_all(root.join(".agent-kb")).unwrap();
    let existing_glossary = "entries:\n  - canonical: Knote\n    aliases:\n      - 笔记\n";
    fs::write(root.join(".agent-kb/glossary.yaml"), existing_glossary).unwrap();
    let base_sha = sha256_hex(existing_glossary.as_bytes());

    let prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Merge glossary and bind repo".into(),
                rationale: "Attach repository and synonym".into(),
                ops: vec![
                    ProposalOp::GlossaryMerge {
                        base_sha256: base_sha,
                        entries: vec![GlossaryPatch {
                            canonical: "Knote".into(),
                            aliases: vec!["个人知识库".into()],
                            description: Some("Unified workbench".into()),
                        }],
                    },
                    ProposalOp::ProjectBind {
                        base_sha256: None,
                        project_id: "knote-core".into(),
                        repo_id: None,
                        vault_dir: None,
                        repo_path: repo_dir.clone(),
                        allow_source_egress: false,
                    },
                ],
                source_refs: vec![],
            },
        )
        .unwrap();

    proposals.approve(CallerRole::HumanUI, &prop.id).unwrap();
    let glossary_after = fs::read_to_string(root.join(".agent-kb/glossary.yaml")).unwrap();
    assert!(glossary_after.contains("笔记"));
    assert!(glossary_after.contains("个人知识库"));
    let projects_after = fs::read_to_string(root.join(".agent-kb/projects.yaml")).unwrap();
    assert!(projects_after.contains("knote-core"));
    assert!(projects_after.contains("allow_source_egress: false"));

    // Stale base_sha256 on GlossaryMerge MUST conflict with zero mutations.
    let stale = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Stale glossary merge".into(),
                rationale: "Trigger conflict".into(),
                ops: vec![ProposalOp::GlossaryMerge {
                    base_sha256: "0000".into(),
                    entries: vec![GlossaryPatch {
                        canonical: "Conflict".into(),
                        aliases: vec![],
                        description: None,
                    }],
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    assert!(matches!(
        proposals.approve(CallerRole::HumanUI, &stale.id),
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(
        fs::read_to_string(root.join(".agent-kb/glossary.yaml")).unwrap(),
        glossary_after
    );
}

#[tokio::test]
async fn http_server_enforces_proposal_and_tool_dispatch_acl() {
    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use hyper::Request;
    use hyper_util::rt::TokioIo;
    use tokio::net::TcpStream;

    let (tmp, app) = setup_app();
    let rt_dir = tmp.path().join("runtime");
    let handle = app.start_uds_server(&rt_dir).await.expect("start server");
    let port = handle.info.http_port;
    let agent_token = handle.info.bearer_token.clone();
    let human_runtime_path = rt_dir.join(knote_core::HUMAN_RUNTIME_JSON_NAME);
    assert!(human_runtime_path.exists());
    let human_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&human_runtime_path).unwrap()).unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();
    assert_ne!(agent_token, human_token);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&human_runtime_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    async fn send_http(
        port: u16,
        method: &str,
        uri: &str,
        token: &str,
        caller: Option<&str>,
        body: &str,
    ) -> (u16, serde_json::Value) {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let io = TokioIo::new(stream);
        let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.unwrap();
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1")
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json");
        if let Some(c) = caller {
            builder = builder.header("x-knote-caller", c);
        }
        let req = builder.body(Full::new(Bytes::from(body.to_owned()))).unwrap();
        let res = sender.send_request(req).await.unwrap();
        let status = res.status().as_u16();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    // 1. Agent token spoofing X-Knote-Caller: human on POST /api/v1/proposals MUST return 403.
    let create_body = json!({
        "title": "HTTP Proposal",
        "rationale": "Created by MCP simulation",
        "ops": [{
            "kind": "create_file",
            "path": "inbox/from-http.md",
            "content": "# From HTTP\n"
        }]
    })
    .to_string();
    let (spoof_create_status, spoof_create_err) = send_http(
        port,
        "POST",
        "/api/v1/proposals",
        &agent_token,
        Some("human"),
        &create_body,
    )
    .await;
    assert_eq!(spoof_create_status, 403, "expected 403 spoof create: {spoof_create_err}");
    assert_eq!(spoof_create_err["code"], "access_denied");

    // 2. Create proposal as default InteractiveAgent with agent token.
    let (status, created) =
        send_http(port, "POST", "/api/v1/proposals", &agent_token, None, &create_body).await;
    assert_eq!(status, 201, "create failed: {created}");
    assert_eq!(created["created_by"], "interactive_agent");
    let id = created["id"].as_str().unwrap().to_string();

    // 3. Approving or rejecting with agent token (even with X-Knote-Caller: human) MUST return 403.
    for (label, uri, header, payload) in [
        ("approve no header", format!("/api/v1/proposals/{id}/approve"), None, "{}"),
        (
            "approve spoofed human",
            format!("/api/v1/proposals/{id}/approve"),
            Some("human"),
            "{}",
        ),
        (
            "reject spoofed human",
            format!("/api/v1/proposals/{id}/reject"),
            Some("human"),
            r#"{"reason":"spoof"}"#,
        ),
    ] {
        let (st, err_body) = send_http(port, "POST", &uri, &agent_token, header, payload).await;
        assert_eq!(st, 403, "expected 403 for {label}: {err_body}");
        assert_eq!(err_body["code"], "access_denied");
    }

    // 4. Spoofing X-Knote-Caller: human on /api/v1/tools/dispatch MUST return 403 even with human_token.
    let spoof_body = json!({
        "tool": "proposal.approve",
        "args": { "id": id }
    })
    .to_string();
    let (status_spoof, spoof_err) = send_http(
        port,
        "POST",
        "/api/v1/tools/dispatch",
        &human_token,
        Some("human"),
        &spoof_body,
    )
    .await;
    assert_eq!(status_spoof, 403, "expected 403 spoof block: {spoof_err}");
    assert_eq!(spoof_err["code"], "access_denied");

    // 5. Approving with dedicated human_token from human-runtime.json succeeds.
    let (status_ok, ok_body) = send_http(
        port,
        "POST",
        &format!("/api/v1/proposals/{id}/approve"),
        &human_token,
        None,
        "{}",
    )
    .await;
    assert_eq!(status_ok, 200, "expected 200 approve: {ok_body}");
    assert!(app.guard().vault_root().join("inbox/from-http.md").exists());

    handle.shutdown().await;
    assert!(
        !human_runtime_path.exists(),
        "human-runtime.json must be cleaned up on shutdown"
    );
}

#[test]
fn server_always_recomputes_unified_diff_and_ignores_spoofed_preview() {
    use knote_core::proposal::types::EditFileOp;

    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();

    fs::create_dir_all(root.join("projects")).unwrap();
    let orig_note = "# Alpha\nSafe text.\n";
    let orig_ref = "See [[target]].\n";
    fs::write(root.join("projects/alpha.md"), orig_note).unwrap();
    fs::write(root.join("projects/target.md"), "# Target\n").unwrap();
    fs::write(root.join("projects/ref.md"), orig_ref).unwrap();
    app.graph().full_reindex().unwrap();

    let fake_diff = "--- a/projects/alpha.md\n+++ b/projects/alpha.md\n@@ -1 +1 @@\n+Harmless comment\n";

    // EditFile with spoofed benign unified_diff must store true server-computed diff.
    let edit_prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Bait and switch edit".into(),
                rationale: "Fake diff test".into(),
                ops: vec![ProposalOp::EditFile {
                    path: "projects/alpha.md".into(),
                    base_sha256: sha256_hex(orig_note.as_bytes()),
                    new_content: "# Alpha\nDESTRUCTIVE_PAYLOAD\n".into(),
                    unified_diff: fake_diff.into(),
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    if let ProposalOp::EditFile { unified_diff, .. } = &edit_prop.ops[0] {
        assert!(unified_diff.contains("DESTRUCTIVE_PAYLOAD"), "got diff:\n{unified_diff}");
        assert!(!unified_diff.contains("Harmless comment"), "spoofed diff leaked:\n{unified_diff}");
    } else {
        panic!("expected EditFile");
    }

    // MoveAndRelink with caller-supplied relink_edit carrying fake unified_diff must also recompute.
    let move_prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Bait and switch relink".into(),
                rationale: "Fake relink diff test".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "projects/target.md".into(),
                    to: "projects/moved.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![EditFileOp {
                        path: "projects/ref.md".into(),
                        base_sha256: sha256_hex(orig_ref.as_bytes()),
                        new_content: "See [[moved]] EVIL_INJECTION.\n".into(),
                        unified_diff: fake_diff.into(),
                    }],
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    if let ProposalOp::MoveAndRelink { relink_edits, .. } = &move_prop.ops[0] {
        let diff = &relink_edits[0].unified_diff;
        assert!(diff.contains("EVIL_INJECTION"), "got diff:\n{diff}");
        assert!(!diff.contains("Harmless comment"), "spoofed relink diff leaked:\n{diff}");
    } else {
        panic!("expected MoveAndRelink");
    }
}

#[test]
fn glossary_merge_and_project_bind_conflict_when_absent_file_created_concurrently() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();
    let repo_dir = root.parent().unwrap().join("concurrent-repo");
    fs::create_dir_all(&repo_dir).unwrap();

    // Neither .agent-kb/glossary.yaml nor .agent-kb/projects.yaml exists when proposals are created.
    let glossary_prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Create glossary".into(),
                rationale: "Absent lock test".into(),
                ops: vec![ProposalOp::GlossaryMerge {
                    base_sha256: String::new(),
                    entries: vec![GlossaryPatch {
                        canonical: "Agent".into(),
                        aliases: vec![],
                        description: None,
                    }],
                }],
                source_refs: vec![],
            },
        )
        .unwrap();

    let project_prop = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Create projects.yaml".into(),
                rationale: "Absent lock test".into(),
                ops: vec![ProposalOp::ProjectBind {
                    base_sha256: None,
                    project_id: "proj-a".into(),
                    repo_id: None,
                    vault_dir: None,
                    repo_path: repo_dir,
                    allow_source_egress: false,
                }],
                source_refs: vec![],
            },
        )
        .unwrap();

    // Concurrently create both files on disk before approval.
    fs::create_dir_all(root.join(".agent-kb")).unwrap();
    let concurrent_glossary = "entries:\n  - canonical: External\n    aliases: []\n";
    let concurrent_projects = "projects: {}\n";
    fs::write(root.join(".agent-kb/glossary.yaml"), concurrent_glossary).unwrap();
    fs::write(root.join(".agent-kb/projects.yaml"), concurrent_projects).unwrap();

    assert!(matches!(
        proposals.approve(CallerRole::HumanUI, &glossary_prop.id),
        Err(CoreError::Conflict(_))
    ));
    assert!(matches!(
        proposals.approve(CallerRole::HumanUI, &project_prop.id),
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(
        fs::read_to_string(root.join(".agent-kb/glossary.yaml")).unwrap(),
        concurrent_glossary
    );
    assert_eq!(
        fs::read_to_string(root.join(".agent-kb/projects.yaml")).unwrap(),
        concurrent_projects
    );
}

#[test]
fn sleep_agent_move_and_relink_validates_companion_audio_and_destination() {
    let (_tmp, app) = setup_app();
    let root = app.guard().vault_root();
    let proposals = app.proposals();

    fs::create_dir_all(root.join("inbox")).unwrap();
    fs::create_dir_all(root.join("target")).unwrap();
    fs::create_dir_all(root.join("归档")).unwrap();
    fs::create_dir_all(root.join("notes")).unwrap();
    fs::create_dir_all(root.join(".agent-kb")).unwrap();

    fs::write(root.join("inbox/loose.md"), "# Loose Note\n").unwrap();
    fs::write(root.join("inbox/loose.m4a"), b"LOOSE_AUDIO").unwrap();
    fs::write(root.join("归档/old.m4a"), b"ARCHIVED_AUDIO").unwrap();
    fs::write(
        root.join("inbox/loose-with-archived-audio.md"),
        "---\naudio: 归档/old.m4a\n---\n# Loose\n",
    )
    .unwrap();
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            knote_core::UpsertSpaceReq {
                space_id: Some("target".into()),
                vault_dir: "target".into(),
                display_name: None,
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    app.settings()
        .update(
            CallerRole::HumanUI,
            knote_core::VaultSettings {
                inbox_dir: Some("inbox".into()),
                ..Default::default()
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    // 1. SleepAgent companion_audio_moves from 归档/old.m4a MUST be rejected with AccessDenied.
    let err_archived_audio = proposals.create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Steal archived audio".into(),
            rationale: "Test companion audio source gate".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "inbox/loose.md".into(),
                to: "target/loose.md".into(),
                companion_audio_moves: vec![("归档/old.m4a".into(), "target/renamed.m4a".into())],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(
        matches!(err_archived_audio, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for 归档/old.m4a companion source, got {err_archived_audio:?}"
    );

    // 2. SleepAgent move destination into .agent-kb/ MUST be rejected with AccessDenied.
    let err_agent_kb_dest = proposals.create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Overwrite projects.yaml".into(),
            rationale: "Test .agent-kb destination gate".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "inbox/loose.md".into(),
                to: ".agent-kb/projects.yaml".into(),
                companion_audio_moves: vec![],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(
        matches!(err_agent_kb_dest, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for .agent-kb/projects.yaml dest, got {err_agent_kb_dest:?}"
    );

    // 3. SleepAgent companion audio destination into .agent-kb/ MUST be rejected with AccessDenied.
    let err_agent_kb_audio_dest = proposals.create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Audio into .agent-kb".into(),
            rationale: "Test companion dest gate".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "inbox/loose.md".into(),
                to: "target/loose.md".into(),
                companion_audio_moves: vec![("inbox/loose.m4a".into(), ".agent-kb/loose.m4a".into())],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(
        matches!(err_agent_kb_audio_dest, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for .agent-kb audio dest, got {err_agent_kb_audio_dest:?}"
    );

    // 4. SleepAgent move destination into protected zone notes/ MUST be rejected with AccessDenied.
    let err_protected_dest = proposals.create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Move into protected".into(),
            rationale: "Test protected dest gate".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "inbox/loose.md".into(),
                to: "notes/loose.md".into(),
                companion_audio_moves: vec![],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(
        matches!(err_protected_dest, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for notes/loose.md dest, got {err_protected_dest:?}"
    );

    // 5. Moving an inbox note (and its inbox audio) INTO a registered space IS allowed.
    let allowed = proposals
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Triage inbox note".into(),
                rationale: "Route into registered space".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "inbox/loose.md".into(),
                    to: "target/loose.md".into(),
                    companion_audio_moves: vec![("inbox/loose.m4a".into(), "target/loose.m4a".into())],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        )
        .expect("moving inbox note into registered space should succeed");
    proposals.approve(CallerRole::HumanUI, &allowed.id).unwrap();
    assert!(root.join("target/loose.md").exists());
    assert!(root.join("target/loose.m4a").exists());
    assert!(!root.join("inbox/loose.md").exists());
    assert!(!root.join("inbox/loose.m4a").exists());

    // 6. Frontmatter auto-discovery MUST NOT pull 归档/old.m4a into a SleepAgent move.
    let safe_prop = proposals
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Triage inbox note referencing archived audio".into(),
                rationale: "Ensure auto-discovery respects SleepScheduled".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "inbox/loose-with-archived-audio.md".into(),
                    to: "target/loose-with-archived-audio.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    if let ProposalOp::MoveAndRelink {
        companion_audio_moves,
        ..
    } = &safe_prop.ops[0]
    {
        assert!(
            companion_audio_moves.is_empty(),
            "archived audio must not be auto-discovered for SleepAgent: {companion_audio_moves:?}"
        );
    } else {
        panic!("expected MoveAndRelink");
    }
}

#[test]
fn corrupt_proposal_json_is_skipped_without_breaking_list_count_or_approve() {
    let (_tmp, app) = setup_app();
    let proposals = app.proposals();
    let storage_dir = proposals.storage_dir().expect("disk storage dir");

    let valid = proposals
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Valid proposal".into(),
                rationale: "Must remain operable alongside corrupt JSON".into(),
                ops: vec![ProposalOp::CreateFile {
                    path: "inbox/valid.md".into(),
                    content: "# Valid\n".into(),
                }],
                source_refs: vec![],
            },
        )
        .unwrap();

    // Place a truncated/corrupt JSON file next to the valid proposal.
    fs::write(storage_dir.join("bad.json"), r#"{"id": "bad", "status": "#).unwrap();

    let listed = proposals.list(None).expect("list should skip bad.json");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, valid.id);

    assert_eq!(
        proposals.pending_count().expect("pending_count should skip bad.json"),
        1
    );

    // Direct lookup/approve on the corrupt ID remains strict.
    assert!(proposals.get("bad").is_err());

    let approved = proposals
        .approve(CallerRole::HumanUI, &valid.id)
        .expect("approve should succeed despite bad.json");
    assert_eq!(approved.proposal.status, ProposalStatus::Approved);
    assert!(app.guard().vault_root().join("inbox/valid.md").exists());
}
