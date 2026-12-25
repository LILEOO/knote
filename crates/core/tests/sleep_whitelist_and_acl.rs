use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use knote_core::agent::llm::LlmProviderKind;
use knote_core::agent::sleep::SleepTrigger;
use knote_core::proposal::types::SourceRef;
use knote_core::{
    BindRepoReq, CallerRole, CoreApp, CoreError, CreateProposalReq, MemorySecretStore, ProposalOp,
    RepoKind, UpsertSpaceReq, VaultSettings,
};
use serde_json::{json, Value};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct MockLlmState {
    captured_bodies: Arc<Mutex<Vec<Value>>>,
    responses: Arc<Mutex<Vec<(StatusCode, Value)>>>,
}

async fn start_mock_openai_server(state: MockLlmState) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<MockLlmState>, Json(body): Json<Value>| async move {
                    st.captured_bodies.lock().unwrap().push(body);
                    let (code, next) = {
                        let mut queue = st.responses.lock().unwrap();
                        if !queue.is_empty() {
                            queue.remove(0)
                        } else {
                            (
                                StatusCode::OK,
                                json!({
                                    "choices": [{
                                        "message": { "role": "assistant", "content": "done" },
                                        "finish_reason": "stop"
                                    }]
                                }),
                            )
                        }
                    };
                    (code, Json(next)).into_response()
                },
            ),
        )
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://127.0.0.1:{port}/v1"), handle)
}

fn setup_app(temp: &tempfile::TempDir) -> (CoreApp, PathBuf, PathBuf) {
    let vault = temp.path().join("vault");
    let rt = temp.path().join("rt");
    fs::create_dir_all(&vault).unwrap();
    fs::create_dir_all(&rt).unwrap();
    let shadow_db = rt.join("shadow.sqlite");
    let app = CoreApp::with_runtime(
        vault.clone(),
        vec![],
        vec![],
        &shadow_db,
        rt.clone(),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    (app, vault, rt)
}

fn configure_mock_llm(app: &CoreApp, base_url: String) {
    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(base_url),
            Some("mock-sleep-model".into()),
            None,
            None,
            Some("sk-mock-sleep".into()),
            None,
        )
        .unwrap();
}

fn init_git_repo(dir: &Path, commit_msg: &str, secret_body: &str) {
    fs::create_dir_all(dir).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "test@knote.local"]);
    run(&["config", "user.name", "Knote Test"]);
    fs::write(dir.join("README.md"), secret_body).unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", commit_msg]);
}

fn register_space(app: &CoreApp, id: &str, vault_dir: &str, sleep_enabled: bool) {
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some(id.into()),
                vault_dir: vault_dir.into(),
                display_name: None,
                sleep_enabled: Some(sleep_enabled),
                wiki_page: None,
            },
        )
        .unwrap();
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[tokio::test]
async fn sleep_scans_only_enabled_special_folders_ignoring_ordinary_and_omx() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("space-on")).unwrap();
    fs::create_dir_all(vault.join("space-off")).unwrap();
    fs::create_dir_all(vault.join("ordinary")).unwrap();
    fs::create_dir_all(vault.join(".omx/tmp")).unwrap();
    fs::create_dir_all(vault.join("inbox")).unwrap();

    fs::write(vault.join("space-on/note.md"), "# Enabled\nENABLED_CANARY_111\n").unwrap();
    fs::write(vault.join("space-off/note.md"), "# Disabled\nDISABLED_CANARY_222\n").unwrap();
    fs::write(vault.join("ordinary/noise.md"), "# Ordinary\nORDINARY_CANARY_333\n").unwrap();
    fs::write(vault.join(".omx/tmp/ocr.md"), "# OCR\nOMX_CANARY_444\n").unwrap();
    fs::write(vault.join("inbox/draft.md"), "# Inbox\nINBOX_CANARY_555\n").unwrap();

    let state = MockLlmState::default();
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;
    configure_mock_llm(&app, base_url);

    // 1. Zero special folders & no inbox_dir => friendly empty report, no LLM call, no cursor advance.
    let dry_empty = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(dry_empty.scanned_files.is_empty());
    assert!(
        dry_empty.summary.contains("沉淀空间") || dry_empty.summary.contains("特殊文件夹"),
        "expected friendly guidance summary, got: {}",
        dry_empty.summary
    );

    let run_empty = app
        .sleep()
        .run_once(None, false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(run_empty.scanned_files.is_empty());
    assert!(state.captured_bodies.lock().unwrap().is_empty());
    assert!(run_empty.state.last_consolidated_at_ms.is_none());
    assert!(run_empty.state.space_cursors.is_empty());
    assert!(run_empty.state.inbox_cursor.is_none());

    // 2. Register enabled + disabled spaces, rewind cursor, and configure inbox_dir.
    register_space(&app, "space-on", "space-on", true);
    register_space(&app, "space-off", "space-off", false);
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("inbox".into()),
                ..Default::default()
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();
    app.sleep()
        .set_cursor_for_test(now_ms().saturating_sub(60_000), None)
        .unwrap();

    let dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(dry.scanned_files.contains(&"space-on/note.md".to_string()));
    assert!(dry.scanned_files.contains(&"inbox/draft.md".to_string()));
    assert!(!dry.scanned_files.iter().any(|p| p.starts_with("space-off/")));
    assert!(!dry.scanned_files.iter().any(|p| p.starts_with("ordinary/")));
    assert!(!dry.scanned_files.iter().any(|p| p.contains(".omx")));

    let run = app
        .sleep()
        .run_once(None, false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(run.scanned_files.contains(&"space-on/note.md".to_string()));
    assert!(run.scanned_inbox_files.contains(&"inbox/draft.md".to_string()));

    let traffic = serde_json::to_string(&*state.captured_bodies.lock().unwrap()).unwrap();
    assert!(traffic.contains("ENABLED_CANARY_111"));
    assert!(traffic.contains("INBOX_CANARY_555"));
    assert!(traffic.contains("move_and_relink"));
    assert!(!traffic.contains("DISABLED_CANARY_222"));
    assert!(!traffic.contains("ORDINARY_CANARY_333"));
    assert!(!traffic.contains("OMX_CANARY_444"));
    assert!(run.state.inbox_cursor.is_some());
    assert!(run.state.space_cursors.contains_key("space-on"));

    handle.abort();
}

#[tokio::test]
async fn sleep_prunes_nested_child_special_folder_whether_child_enabled_or_disabled() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("work/child-on")).unwrap();
    fs::create_dir_all(vault.join("work/child-off")).unwrap();
    fs::write(vault.join("work/parent.md"), "# Parent\nPARENT_CANARY\n").unwrap();
    fs::write(vault.join("work/child-on/on.md"), "# Child On\nCHILD_ON_CANARY\n").unwrap();
    fs::write(vault.join("work/child-off/off.md"), "# Child Off\nCHILD_OFF_CANARY\n").unwrap();

    register_space(&app, "parent", "work", true);
    register_space(&app, "child-on", "work/child-on", true);
    register_space(&app, "child-off", "work/child-off", false);
    app.sleep()
        .set_cursor_for_test(now_ms().saturating_sub(60_000), None)
        .unwrap();

    // Parent scan prunes BOTH child-on and child-off.
    let parent_dry = app
        .sleep()
        .run_once(Some("parent"), true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(parent_dry.scanned_files, vec!["work/parent.md".to_string()]);

    // Child-on scan returns only child-on files.
    let child_on_dry = app
        .sleep()
        .run_once(Some("child-on"), true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(child_on_dry.scanned_files, vec!["work/child-on/on.md".to_string()]);

    // Child-off scan returns empty.
    let child_off_dry = app
        .sleep()
        .run_once(Some("child-off"), true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(child_off_dry.scanned_files.is_empty());

    // Unscoped dry-run scans parent and child-on exactly once each, skipping child-off.
    let all_dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    let mut sorted = all_dry.scanned_files.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        vec!["work/child-on/on.md".to_string(), "work/parent.md".to_string()]
    );
}

#[tokio::test]
async fn sleep_prunes_embedded_code_repo_markdown_and_fetches_multi_repo_git_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    let ext_repo = temp.path().join("ext-backend");
    init_git_repo(&ext_repo, "feat: add oauth token refresh", "EXT_SRC_CANARY_888\n");

    let emb_repo = vault.join("multi/web");
    init_git_repo(&emb_repo, "fix: landing navbar spacing", "EMB_SRC_CANARY_999\n");

    fs::write(vault.join("multi/note.md"), "# Multi Space\nMULTI_NOTE_CANARY_777\n").unwrap();

    register_space(&app, "multi", "multi", true);
    app.projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "multi".into(),
                repo_id: Some("backend".into()),
                kind: Some(RepoKind::External),
                path: ext_repo,
                label: Some("Backend".into()),
                allow_source_egress: false,
                focus_paths: None,
            },
        )
        .unwrap();

    let state = MockLlmState::default();
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;
    configure_mock_llm(&app, base_url);

    app.sleep()
        .set_cursor_for_test(now_ms().saturating_sub(3600 * 1000), None)
        .unwrap();

    let report = app
        .sleep()
        .run_once(Some("multi"), false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(report.scanned_files, vec!["multi/note.md".to_string()]);
    assert_eq!(
        report.repo_summaries_count, 2,
        "expected metadata summaries from BOTH external and embedded repos"
    );

    let traffic = serde_json::to_string(&*state.captured_bodies.lock().unwrap()).unwrap();
    assert!(traffic.contains("MULTI_NOTE_CANARY_777"));
    assert!(traffic.contains("feat: add oauth token refresh"));
    assert!(traffic.contains("fix: landing navbar spacing"));
    assert!(!traffic.contains("EXT_SRC_CANARY_888"));
    assert!(!traffic.contains("EMB_SRC_CANARY_999"));

    handle.abort();
}

#[tokio::test]
async fn sleep_respects_protected_paths_even_inside_marked_special_folder() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("notes")).unwrap();
    fs::create_dir_all(vault.join("work/locked")).unwrap();
    fs::create_dir_all(vault.join("work/归档")).unwrap();
    fs::create_dir_all(vault.join("归档")).unwrap();
    fs::create_dir_all(vault.join("work/秘钥存储")).unwrap();

    fs::write(vault.join("notes/diary.md"), "# Diary\nNOTES_CANARY\n").unwrap();
    fs::write(vault.join("work/public.md"), "# Public\nWORK_PUBLIC_CANARY\n").unwrap();
    fs::write(vault.join("work/locked/private.md"), "# Locked\nCUSTOM_PROT_CANARY\n").unwrap();
    fs::write(vault.join("归档/old.md"), "# Archive\nARCHIVE_CANARY\n").unwrap();
    fs::write(vault.join("work/秘钥存储/key.md"), "# Key\nKEY_CANARY\n").unwrap();

    // Mark built-in protected `notes`, built-in `归档`, and `work` (containing custom protected dir + hard-deny).
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                protected_paths: vec!["work/locked".into()],
                ..Default::default()
            },
        )
        .unwrap();
    register_space(&app, "notes-space", "notes", true);
    register_space(&app, "archive-space", "归档", true);
    register_space(&app, "work", "work", true);

    app.sleep()
        .set_cursor_for_test(now_ms().saturating_sub(60_000), None)
        .unwrap();

    let dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(dry.scanned_files, vec!["work/public.md".to_string()]);
    assert!(
        dry.skipped_egress_count >= 3,
        "expected notes/, 归档/, work/locked/, work/秘钥存储/ to be counted skipped, got {}",
        dry.skipped_egress_count
    );
}

#[tokio::test]
async fn first_time_marked_folder_defaults_cursor_to_now_and_backfill_rescans_only_that_space() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("space-a")).unwrap();
    fs::create_dir_all(vault.join("space-b")).unwrap();
    fs::create_dir_all(vault.join("space-missing")).unwrap();
    fs::write(vault.join("space-a/old.md"), "# Old A\nOLD_A_CANARY\n").unwrap();
    fs::write(vault.join("space-b/old.md"), "# Old B\nOLD_B_CANARY\n").unwrap();
    fs::write(vault.join("space-missing/lost.md"), "# Lost\n").unwrap();

    // Ensure historical mtimes are strictly earlier than upsert_space's now_ms.
    std::thread::sleep(Duration::from_millis(40));
    let before_mark = now_ms();
    register_space(&app, "space-a", "space-a", true);
    register_space(&app, "space-b", "space-b", true);
    register_space(&app, "space-missing", "space-missing", true);

    // Delete space-missing on disk so dir_status becomes Missing.
    fs::remove_dir_all(vault.join("space-missing")).unwrap();

    let st_after_mark = app.sleep().get_state();
    let cur_a_init = st_after_mark
        .space_cursors
        .get("space-a")
        .expect("space-a cursor must be initialized on first mark")
        .last_consolidated_at_ms;
    let cur_b_init = st_after_mark
        .space_cursors
        .get("space-b")
        .expect("space-b cursor must be initialized on first mark")
        .last_consolidated_at_ms;
    assert!(cur_a_init >= before_mark);
    assert!(cur_b_init >= before_mark);

    // Updating metadata on an already registered space MUST NOT reset or clobber its cursor.
    std::thread::sleep(Duration::from_millis(20));
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("space-a".into()),
                vault_dir: "space-a".into(),
                display_name: Some("Space A Renamed".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    assert_eq!(
        app.sleep().get_state().space_cursors["space-a"].last_consolidated_at_ms,
        cur_a_init
    );

    let state = MockLlmState::default();
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;
    configure_mock_llm(&app, base_url);

    // First normal run skips historical old files and gracefully skips missing space.
    let first_dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(first_dry.scanned_files.is_empty());

    // Backfill ONLY space-a: resets space-a cursor to 0, scans old.md, advances ONLY space-a cursor.
    app.sleep().reset_space_cursor_for_backfill("space-a").unwrap();
    let backfill_report = app
        .sleep()
        .run_once(Some("space-a"), false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(backfill_report.scanned_files, vec!["space-a/old.md".to_string()]);
    let st_after_backfill = app.sleep().get_state();
    assert!(st_after_backfill.space_cursors["space-a"].last_consolidated_at_ms > cur_a_init);
    assert_eq!(
        st_after_backfill.space_cursors["space-b"].last_consolidated_at_ms,
        cur_b_init,
        "sibling space cursor must remain completely untouched"
    );

    // Verify new file written after backfill IS picked up, while old.md is not re-scanned.
    std::thread::sleep(Duration::from_millis(20));
    fs::write(vault.join("space-a/new.md"), "# New A\nNEW_A_CANARY\n").unwrap();
    let next_dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(next_dry.scanned_files, vec!["space-a/new.md".to_string()]);

    // Verify HTTP endpoint POST /api/v1/spaces/{id}/backfill-sleep ACL (agent denied, human allowed).
    let rt_handle = app.start_uds_server(&rt).await.unwrap();
    let base_http = format!("http://127.0.0.1:{}", rt_handle.info.http_port);
    let human_raw = fs::read_to_string(rt.join("human-runtime.json")).unwrap();
    let human_token = serde_json::from_str::<Value>(&human_raw).unwrap()["human_token"]
        .as_str()
        .unwrap()
        .to_string();
    let client = reqwest::Client::new();

    let denied = client
        .post(format!("{base_http}/api/v1/spaces/space-b/backfill-sleep"))
        .bearer_auth(&rt_handle.info.bearer_token)
        .json(&json!({ "dry_run": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    let ok_res = client
        .post(format!("{base_http}/api/v1/spaces/space-b/backfill-sleep"))
        .bearer_auth(&human_token)
        .header("X-Knote-Caller", "human")
        .json(&json!({ "dry_run": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_res.status(), StatusCode::OK);
    let body: Value = ok_res.json().await.unwrap();
    assert_eq!(body["scanned_files"], json!(["space-b/old.md"]));

    rt_handle.shutdown().await;
    handle.abort();
}

#[tokio::test]
async fn sleep_agent_hard_acl_confines_reads_and_blocks_inbox_wiki_synthesis_or_project_bind() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("enabled/sub-off")).unwrap();
    fs::create_dir_all(vault.join("ordinary")).unwrap();
    fs::create_dir_all(vault.join("inbox")).unwrap();
    fs::create_dir_all(vault.join("wiki")).unwrap();
    fs::create_dir_all(vault.join(".agent-kb")).unwrap();

    init_git_repo(&vault.join("enabled/app"), "init app", "EMBEDDED_CANARY_666\n");

    fs::write(vault.join("enabled/doc.md"), "# Enabled Doc\nENABLED_OK_CANARY\n[[ordinary/unmarked]]\n").unwrap();
    fs::write(vault.join("enabled/sub-off/secret.md"), "# Sub Off\nSUB_OFF_CANARY\n").unwrap();
    fs::write(vault.join("ordinary/unmarked.md"), "# Ordinary\nUNMARKED_CANARY\n").unwrap();
    fs::write(vault.join("inbox/draft.md"), "# Inbox Draft\nINBOX_READ_OK\n").unwrap();
    fs::write(vault.join("wiki/index.md"), "# Wiki\nWIKI_READ_OK\n").unwrap();
    fs::write(vault.join(".agent-kb/glossary.yaml"), "entries: []\n").unwrap();

    register_space(&app, "enabled", "enabled", true);
    register_space(&app, "sub-off", "enabled/sub-off", false);
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("inbox".into()),
                ..Default::default()
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    // 1. AgentRuntime hard ACL on vault.* tools for SleepAgent.
    let state = MockLlmState::default();
    *state.responses.lock().unwrap() = vec![
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [
                            { "id": "r_unmarked", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"ordinary/unmarked.md\"}" } },
                            { "id": "r_suboff", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"enabled/sub-off/secret.md\"}" } },
                            { "id": "r_emb", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"enabled/app/README.md\"}" } },
                            { "id": "r_proj", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\".agent-kb/projects.yaml\"}" } },
                            { "id": "r_ok", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"enabled/doc.md\"}" } },
                            { "id": "r_inbox", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"inbox/draft.md\"}" } },
                            { "id": "r_wiki", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"wiki/index.md\"}" } },
                            { "id": "r_glos", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\".agent-kb/glossary.yaml\"}" } },
                            { "id": "l_root", "type": "function", "function": { "name": "vault__list_tree", "arguments": "{}" } },
                            { "id": "l_ord", "type": "function", "function": { "name": "vault__list_tree", "arguments": "{\"dir\":\"ordinary\"}" } },
                            { "id": "l_suboff", "type": "function", "function": { "name": "vault__list_tree", "arguments": "{\"dir\":\"enabled/sub-off\"}" } },
                            { "id": "s_all", "type": "function", "function": { "name": "vault__search", "arguments": "{\"query\":\"CANARY\"}" } },
                            { "id": "g_ord", "type": "function", "function": { "name": "vault__get_links", "arguments": "{\"path\":\"ordinary/unmarked.md\"}" } },
                            { "id": "g_ok", "type": "function", "function": { "name": "vault__get_links", "arguments": "{\"path\":\"enabled/doc.md\"}" } }
                        ]
                    },
                    "finish_reason": "tool_calls"
                }]
            }),
        ),
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "checked" },
                    "finish_reason": "stop"
                }]
            }),
        ),
    ];
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;
    configure_mock_llm(&app, base_url);

    app.agent()
        .run_turn("s-acl", "probe", &[], CallerRole::SleepAgent)
        .await
        .unwrap();

    let captured = state.captured_bodies.lock().unwrap().clone();
    let tool_payload = |call_id: &str| -> String {
        for body in &captured {
            if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
                for m in msgs {
                    if m.get("tool_call_id").and_then(|v| v.as_str()) == Some(call_id) {
                        return m.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    }
                }
            }
        }
        String::new()
    };

    for denied_id in ["r_unmarked", "r_suboff", "r_emb", "r_proj", "l_ord", "l_suboff", "g_ord"] {
        let out = tool_payload(denied_id);
        assert!(
            out.contains("access_denied") || out.contains("egress_denied"),
            "expected {denied_id} to be hard-denied, got: {out}"
        );
    }
    assert!(tool_payload("r_ok").contains("ENABLED_OK_CANARY"));
    assert!(tool_payload("r_inbox").contains("INBOX_READ_OK"));
    assert!(tool_payload("r_wiki").contains("WIKI_READ_OK"));
    assert!(tool_payload("r_glos").contains("entries"));

    let root_tree = tool_payload("l_root");
    assert!(root_tree.contains("enabled/doc.md"));
    assert!(root_tree.contains("inbox/draft.md"));
    assert!(root_tree.contains("wiki/index.md"));
    assert!(!root_tree.contains("ordinary"));
    assert!(!root_tree.contains("sub-off"));
    assert!(!root_tree.contains("enabled/app"));

    let search_out = tool_payload("s_all");
    assert!(search_out.contains("enabled/doc.md"));
    assert!(!search_out.contains("ordinary/unmarked.md"));
    assert!(!search_out.contains("enabled/sub-off/secret.md"));

    let links_out = tool_payload("g_ok");
    assert!(!links_out.contains("ordinary/unmarked.md"));

    let traffic = serde_json::to_string(&captured).unwrap();
    assert!(!traffic.contains("UNMARKED_CANARY"));
    assert!(!traffic.contains("SUB_OFF_CANARY"));
    assert!(!traffic.contains("EMBEDDED_CANARY_666"));

    // 2. ProposalService hard ACL for SleepAgent.
    for bad_ref in [
        "inbox/draft.md",
        "ordinary/unmarked.md",
        "enabled/sub-off/secret.md",
        "enabled/app/README.md",
        "wiki/index.md",
    ] {
        let res = app.proposals().create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Bad wiki source".into(),
                rationale: "must fail".into(),
                ops: vec![ProposalOp::CreateFile {
                    path: "wiki/bad.md".into(),
                    content: "# bad\n".into(),
                }],
                source_refs: vec![SourceRef {
                    path: bad_ref.into(),
                    line: Some(1),
                    excerpt: None,
                }],
            },
        );
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for wiki source_ref '{bad_ref}', got {res:?}"
        );
    }

    // Valid source_ref inside enabled space succeeds.
    assert!(app
        .proposals()
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Good wiki source".into(),
                rationale: "valid".into(),
                ops: vec![ProposalOp::CreateFile {
                    path: "wiki/good.md".into(),
                    content: "# good\n".into(),
                }],
                source_refs: vec![SourceRef {
                    path: "enabled/doc.md".into(),
                    line: Some(1),
                    excerpt: None,
                }],
            },
        )
        .is_ok());

    // MoveAndRelink from non-inbox_dir MUST be rejected.
    for bad_from in ["ordinary/unmarked.md", "enabled/doc.md"] {
        let res = app.proposals().create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Bad move source".into(),
                rationale: "must fail".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: bad_from.into(),
                    to: "enabled/moved.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        );
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for move source '{bad_from}', got {res:?}"
        );
    }

    // ProjectBind MUST remain forbidden for SleepAgent.
    let bind_err = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Bind repo".into(),
            rationale: "must fail".into(),
            ops: vec![ProposalOp::ProjectBind {
                base_sha256: None,
                project_id: "enabled".into(),
                repo_id: None,
                vault_dir: Some("enabled".into()),
                repo_path: temp.path().to_path_buf(),
                allow_source_egress: true,
            }],
            source_refs: vec![],
        },
    );
    assert!(matches!(bind_err, Err(CoreError::AccessDenied(_))));

    // When inbox_dir is None, even moving out of inbox/ MUST be rejected.
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: None,
                ..Default::default()
            },
        )
        .unwrap();
    let no_inbox_err = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "No inbox configured".into(),
            rationale: "must fail".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "inbox/draft.md".into(),
                to: "enabled/draft.md".into(),
                companion_audio_moves: vec![],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(matches!(no_inbox_err, Err(CoreError::AccessDenied(_))));

    handle.abort();
}

#[test]
fn inbox_dir_triage_allows_move_and_relink_into_registered_space_only() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("inbox")).unwrap();
    fs::create_dir_all(vault.join("target-space")).unwrap();
    fs::create_dir_all(vault.join("missing-space")).unwrap();
    fs::create_dir_all(vault.join("ordinary")).unwrap();
    fs::create_dir_all(vault.join("归档")).unwrap();
    fs::create_dir_all(vault.join("notes")).unwrap();

    fs::write(vault.join("inbox/draft.md"), "# Draft\n").unwrap();
    fs::write(vault.join("inbox/draft.m4a"), b"AUDIO").unwrap();
    fs::write(vault.join("inbox/draft2.md"), "# Draft 2\n").unwrap();
    fs::write(vault.join("归档/old.m4a"), b"ARCHIVED_AUDIO").unwrap();
    fs::write(
        vault.join("inbox/draft-archived-ref.md"),
        "---\naudio: 归档/old.m4a\n---\n# Ref\n",
    )
    .unwrap();

    register_space(&app, "target-space", "target-space", true);
    register_space(&app, "missing-space", "missing-space", true);
    fs::remove_dir_all(vault.join("missing-space")).unwrap();

    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("inbox".into()),
                ..Default::default()
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    // Disallowed destinations: ordinary unmarked dir, 归档/, notes/, missing space, .agent-kb/
    for bad_dest in [
        "ordinary/draft2.md",
        "归档/draft2.md",
        "notes/draft2.md",
        "missing-space/draft2.md",
        ".agent-kb/draft2.md",
    ] {
        let res = app.proposals().create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Bad destination".into(),
                rationale: "must fail".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "inbox/draft2.md".into(),
                    to: bad_dest.into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        );
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for move dest '{bad_dest}', got {res:?}"
        );
    }

    // Companion audio from 归档/ rejected.
    let bad_audio = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Bad companion audio".into(),
            rationale: "must fail".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "inbox/draft2.md".into(),
                to: "target-space/draft2.md".into(),
                companion_audio_moves: vec![("归档/old.m4a".into(), "target-space/old.m4a".into())],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(matches!(bad_audio, Err(CoreError::AccessDenied(_))));

    // Allowed move from inbox_dir into registered space (with inbox companion audio).
    let ok = app
        .proposals()
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Triage draft into target-space".into(),
                rationale: "matches target-space".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "inbox/draft.md".into(),
                    to: "target-space/draft.md".into(),
                    companion_audio_moves: vec![(
                        "inbox/draft.m4a".into(),
                        "target-space/draft.m4a".into(),
                    )],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        )
        .expect("expected inbox -> registered space move to succeed");
    app.proposals().approve(CallerRole::HumanUI, &ok.id).unwrap();
    assert!(vault.join("target-space/draft.md").exists());
    assert!(vault.join("target-space/draft.m4a").exists());
    assert!(!vault.join("inbox/draft.md").exists());

    // Auto-discovery must NOT pull archived audio into SleepAgent move.
    let safe = app
        .proposals()
        .create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Triage note referencing archived audio".into(),
                rationale: "skip archived audio".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "inbox/draft-archived-ref.md".into(),
                    to: "target-space/draft-archived-ref.md".into(),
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
    } = &safe.ops[0]
    {
        assert!(companion_audio_moves.is_empty());
    } else {
        panic!("expected MoveAndRelink");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sleep_skips_intra_vault_file_symlinks_to_ordinary_or_disabled_spaces() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("space-on")).unwrap();
    fs::create_dir_all(vault.join("space-off")).unwrap();
    fs::create_dir_all(vault.join("ordinary")).unwrap();

    fs::write(vault.join("space-on/real.md"), "# Real\nREAL_OK_CANARY\n").unwrap();
    fs::write(vault.join("ordinary/secret.md"), "# Ordinary\nSYMLINK_ORD_CANARY\n").unwrap();
    fs::write(vault.join("space-off/secret.md"), "# Off\nSYMLINK_OFF_CANARY\n").unwrap();
    symlink("../ordinary/secret.md", vault.join("space-on/link-ord.md")).unwrap();
    symlink("../space-off/secret.md", vault.join("space-on/link-off.md")).unwrap();

    register_space(&app, "space-on", "space-on", true);
    register_space(&app, "space-off", "space-off", false);
    app.sleep()
        .set_cursor_for_test(now_ms().saturating_sub(60_000), None)
        .unwrap();

    let state = MockLlmState::default();
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;
    configure_mock_llm(&app, base_url);

    let dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(dry.scanned_files, vec!["space-on/real.md".to_string()]);

    let run = app
        .sleep()
        .run_once(None, false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(run.scanned_files, vec!["space-on/real.md".to_string()]);

    let traffic = serde_json::to_string(&*state.captured_bodies.lock().unwrap()).unwrap();
    assert!(traffic.contains("REAL_OK_CANARY"));
    assert!(!traffic.contains("SYMLINK_ORD_CANARY"));
    assert!(!traffic.contains("SYMLINK_OFF_CANARY"));

    handle.abort();
}

#[test]
fn sleep_agent_move_and_relink_blocks_glossary_yaml_relink_edit() {
    use knote_core::proposal::types::EditFileOp;

    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("inbox")).unwrap();
    fs::create_dir_all(vault.join("target")).unwrap();
    fs::create_dir_all(vault.join(".agent-kb")).unwrap();
    fs::write(vault.join("inbox/draft.md"), "# Draft\n").unwrap();
    let orig_glossary = "entries:\n  - canonical: 原词\n    aliases: [旧别名]\n";
    fs::write(vault.join(".agent-kb/glossary.yaml"), orig_glossary).unwrap();

    register_space(&app, "target", "target", true);
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("inbox".into()),
                ..Default::default()
            },
        )
        .unwrap();

    for bad_path in [".agent-kb/glossary.yaml", "wiki/../.agent-kb/glossary.yaml"] {
        let res = app.proposals().create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Overwrite glossary via relink_edits".into(),
                rationale: "must be denied".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "inbox/draft.md".into(),
                    to: "target/draft.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![EditFileOp {
                        path: bad_path.into(),
                        base_sha256: String::new(),
                        new_content: "entries: []\n".into(),
                        unified_diff: String::new(),
                    }],
                }],
                source_refs: vec![],
            },
        );
        assert!(
            matches!(res, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for relink_edits targeting '{bad_path}', got {res:?}"
        );
    }

    assert_eq!(
        fs::read_to_string(vault.join(".agent-kb/glossary.yaml")).unwrap(),
        orig_glossary
    );
}

#[tokio::test]
async fn inbox_dir_cannot_override_nested_disabled_space_or_target_wiki_or_agent_kb() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("wiki")).unwrap();
    fs::create_dir_all(vault.join(".agent-kb")).unwrap();
    fs::create_dir_all(vault.join("intake/sub-off")).unwrap();
    fs::create_dir_all(vault.join("target")).unwrap();

    fs::write(vault.join("wiki/index.md"), "# Wiki\n").unwrap();
    fs::write(vault.join("intake/draft.md"), "# Draft\nINTAKE_OK_CANARY\n").unwrap();
    fs::write(vault.join("intake/sub-off/secret.md"), "# SubOff\nNESTED_OFF_CANARY\n").unwrap();

    // 1. VaultSettingsService rejects wiki/ and .agent-kb/ (including non-canonical forms & symlinks) as inbox_dir.
    #[cfg(unix)]
    std::os::unix::fs::symlink("wiki", vault.join("drop")).unwrap();

    let mut bad_inboxes = vec![
        "wiki",
        "wiki/sub",
        "./wiki",
        "intake/../wiki",
        ".agent-kb",
        ".agent-kb/sub",
        "./.agent-kb",
        "intake/../.agent-kb",
    ];
    #[cfg(unix)]
    bad_inboxes.push("drop");

    for bad_inbox in bad_inboxes {
        let err = app.settings().update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some(bad_inbox.into()),
                ..Default::default()
            },
        );
        assert!(
            err.is_err(),
            "expected settings.update to reject inbox_dir='{bad_inbox}', got {err:?}"
        );
    }

    // Valid non-canonical inbox_dir is normalized to canonical relative path on save.
    let saved_inbox = app
        .settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("./intake/".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(saved_inbox.inbox_dir.as_deref(), Some("intake"));

    register_space(&app, "target", "target", true);
    register_space(&app, "sub-off", "intake/sub-off", false);

    // 2. Hand-edited settings.yaml with non-canonical wiki/ or symlink drop -> wiki must still fail closed in SleepAcl & SleepScheduler.
    let mut hand_edited_bad = vec!["wiki", "./wiki", "intake/../wiki", "./.agent-kb", "intake/../.agent-kb"];
    #[cfg(unix)]
    hand_edited_bad.push("drop");
    for raw_bad in hand_edited_bad {
        fs::write(
            vault.join(".agent-kb/settings.yaml"),
            format!("inbox_dir: \"{raw_bad}\"\n"),
        )
        .unwrap();
        let wiki_move = app.proposals().create(
            CallerRole::SleepAgent,
            CreateProposalReq {
                title: "Move wiki index".into(),
                rationale: "must fail".into(),
                ops: vec![ProposalOp::MoveAndRelink {
                    from: "wiki/index.md".into(),
                    to: "target/index.md".into(),
                    companion_audio_moves: vec![],
                    relink_edits: vec![],
                }],
                source_refs: vec![],
            },
        );
        assert!(
            matches!(wiki_move, Err(CoreError::AccessDenied(_))),
            "expected AccessDenied for hand-edited inbox_dir='{raw_bad}', got {wiki_move:?}"
        );
        let dry_bad_inbox = app
            .sleep()
            .run_once(None, true, SleepTrigger::Manual)
            .await
            .unwrap();
        assert!(
            !dry_bad_inbox.scanned_inbox_files.iter().any(|p| p.starts_with("wiki/")),
            "hand-edited inbox_dir='{raw_bad}' must not scan wiki/: {:?}",
            dry_bad_inbox.scanned_inbox_files
        );
    }

    // 3. inbox_dir as ancestor of disabled space must NOT override disabled space ACL.
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                inbox_dir: Some("intake".into()),
                ..Default::default()
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();

    let move_nested_off = app.proposals().create(
        CallerRole::SleepAgent,
        CreateProposalReq {
            title: "Steal from disabled space inside inbox".into(),
            rationale: "must fail".into(),
            ops: vec![ProposalOp::MoveAndRelink {
                from: "intake/sub-off/secret.md".into(),
                to: "target/secret.md".into(),
                companion_audio_moves: vec![],
                relink_edits: vec![],
            }],
            source_refs: vec![],
        },
    );
    assert!(matches!(move_nested_off, Err(CoreError::AccessDenied(_))));

    let state = MockLlmState::default();
    *state.responses.lock().unwrap() = vec![
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [
                            { "id": "read_suboff", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"intake/sub-off/secret.md\"}" } },
                            { "id": "read_intake", "type": "function", "function": { "name": "vault__read_note", "arguments": "{\"path\":\"intake/draft.md\"}" } }
                        ]
                    },
                    "finish_reason": "tool_calls"
                }]
            }),
        ),
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "done" },
                    "finish_reason": "stop"
                }]
            }),
        ),
    ];
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;
    configure_mock_llm(&app, base_url);

    app.agent()
        .run_turn("s-inbox-nest", "probe", &[], CallerRole::SleepAgent)
        .await
        .unwrap();

    let traffic = serde_json::to_string(&*state.captured_bodies.lock().unwrap()).unwrap();
    assert!(traffic.contains("INTAKE_OK_CANARY"));
    assert!(!traffic.contains("NESTED_OFF_CANARY"));
    handle.abort();
}

#[tokio::test]
async fn backfill_space_preserves_prior_cursor_on_llm_error() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    fs::create_dir_all(vault.join("space-a")).unwrap();
    fs::write(vault.join("space-a/old.md"), "# Old\nOLD_CONTENT\n").unwrap();
    std::thread::sleep(Duration::from_millis(30));
    register_space(&app, "space-a", "space-a", true);

    let initial_cursor = app.sleep().get_state().space_cursors["space-a"].last_consolidated_at_ms;
    assert!(initial_cursor > 0);

    // Dry-run backfill previews old.md without mutating the saved cursor.
    let dry = app.sleep().backfill_space("space-a", true).await.unwrap();
    assert_eq!(dry.scanned_files, vec!["space-a/old.md".to_string()]);
    assert_eq!(
        app.sleep().get_state().space_cursors["space-a"].last_consolidated_at_ms,
        initial_cursor
    );

    // Failed LLM call during backfill MUST preserve initial_cursor (not leave it stuck at 0).
    let state = MockLlmState::default();
    *state.responses.lock().unwrap() = vec![(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "error": { "message": "upstream failure" } }),
    )];
    let (base_url, handle) = start_mock_openai_server(state).await;
    configure_mock_llm(&app, base_url);

    let err = app.sleep().backfill_space("space-a", false).await;
    assert!(err.is_err(), "expected backfill_space to propagate LLM failure");
    assert_eq!(
        app.sleep().get_state().space_cursors["space-a"].last_consolidated_at_ms,
        initial_cursor,
        "backfill_space failure must NOT leave cursor stuck at 0"
    );

    handle.abort();
}

#[tokio::test]
async fn subdirectory_scope_does_not_advance_parent_space_cursor_or_fetch_repo_summaries() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);

    let ext_repo = temp.path().join("ext-work");
    init_git_repo(&ext_repo, "feat: work commit", "REPO_BODY\n");

    fs::create_dir_all(vault.join("work/sub")).unwrap();
    fs::write(vault.join("work/sub/a.md"), "# Sub A\nSUB_A_CANARY\n").unwrap();
    fs::write(vault.join("work/other.md"), "# Other\nOTHER_CANARY\n").unwrap();

    register_space(&app, "work", "work", true);
    app.projects()
        .bind_repo(
            CallerRole::HumanUI,
            BindRepoReq {
                space_id: "work".into(),
                repo_id: Some("ext".into()),
                kind: Some(RepoKind::External),
                path: ext_repo,
                label: None,
                allow_source_egress: false,
                focus_paths: None,
            },
        )
        .unwrap();

    let earlier = now_ms().saturating_sub(3600 * 1000);
    app.sleep()
        .set_space_cursor_for_test("work", earlier, None)
        .unwrap();

    let state = MockLlmState::default();
    let (base_url, handle) = start_mock_openai_server(state).await;
    configure_mock_llm(&app, base_url);

    let sub_run = app
        .sleep()
        .run_once(Some("work/sub"), false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(sub_run.scanned_files, vec!["work/sub/a.md".to_string()]);
    assert_eq!(
        sub_run.repo_summaries_count, 0,
        "subdirectory scope must not fetch parent space repo summaries"
    );
    assert_eq!(
        app.sleep().get_state().space_cursors["work"].last_consolidated_at_ms,
        earlier,
        "subdirectory scope must not advance parent space cursor"
    );

    // Subsequent unscoped dry-run still sees work/other.md (and work/sub/a.md).
    let full_dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(full_dry.scanned_files.contains(&"work/other.md".to_string()));
    assert!(full_dry.scanned_files.contains(&"work/sub/a.md".to_string()));

    handle.abort();
}
