use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use knote_core::agent::llm::LlmProviderKind;
use knote_core::agent::mcp::handle_mcp_request;
use knote_core::agent::sleep::{
    is_sleep_due, most_recent_scheduled_ms, SleepState, SleepTrigger, UpdateSleepConfigReq,
};
use knote_core::semantic::memsearch::SearchMode;
use knote_core::server::uds::CoreEvent;
use knote_core::{CallerRole, CoreApp, MemorySecretStore, ProposalStatus};
use serde_json::{json, Value};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct MockLlmState {
    captured_bodies: Arc<Mutex<Vec<Value>>>,
    responses: Arc<Mutex<Vec<(StatusCode, Value)>>>,
}

fn is_valid_openai_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

async fn start_mock_openai_server(state: MockLlmState) -> (String, tokio::task::JoinHandle<()>) {
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<MockLlmState>, Json(body): Json<Value>| async move {
                    // Strictly enforce OpenAI tool name schema `^[a-zA-Z0-9_-]{1,64}$`.
                    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
                        for t in tools {
                            let name = t
                                .pointer("/function/name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if !is_valid_openai_tool_name(name) {
                                return (
                                    StatusCode::BAD_REQUEST,
                                    Json(json!({
                                        "error": {
                                            "message": format!("Invalid tool name '{name}': does not match ^[a-zA-Z0-9_-]{{1,64}}$")
                                        }
                                    })),
                                )
                                    .into_response();
                            }
                        }
                    }
                    // Validate replayed assistant tool_calls also comply.
                    if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
                        for m in msgs {
                            if let Some(tcs) = m.get("tool_calls").and_then(|v| v.as_array()) {
                                for tc in tcs {
                                    let name = tc
                                        .pointer("/function/name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("");
                                    if !is_valid_openai_tool_name(name) {
                                        return (
                                            StatusCode::BAD_REQUEST,
                                            Json(json!({
                                                "error": {
                                                    "message": format!("Invalid replayed tool_call name '{name}'")
                                                }
                                            })),
                                        )
                                            .into_response();
                                    }
                                }
                            }
                        }
                    }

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
    fs::create_dir_all(vault.join("projects/p1")).unwrap();
    fs::create_dir_all(vault.join("notes")).unwrap();
    fs::create_dir_all(vault.join("秘钥存储")).unwrap();
    fs::create_dir_all(vault.join("归档")).unwrap();
    fs::create_dir_all(vault.join("wiki")).unwrap();
    fs::create_dir_all(&rt).unwrap();

    fs::write(
        vault.join("projects/p1/meeting.md"),
        "# P1 会议\n\n确认了统一认证令牌和灰度发布窗口。SECRET_PROJECT_FACT=ALPHA42\n",
    )
    .unwrap();
    fs::write(
        vault.join("notes/private.md"),
        "# 私人日记\n\nPRIVATE_DIARY_CANARY_9911\n",
    )
    .unwrap();
    fs::write(
        vault.join("秘钥存储/k.md"),
        "# 秘钥\n\nHARD_DENY_SECRET_CANARY_7788\n",
    )
    .unwrap();
    fs::write(
        vault.join("归档/old.md"),
        "# 归档旧文\n\nARCHIVE_CANARY_3344\n",
    )
    .unwrap();
    fs::write(vault.join("wiki/index.md"), "# Wiki Index\n").unwrap();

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
    app.projects()
        .upsert_space(
            CallerRole::HumanUI,
            knote_core::UpsertSpaceReq {
                space_id: Some("projects/p1".into()),
                vault_dir: "projects/p1".into(),
                display_name: Some("P1".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    app.graph().full_reindex().unwrap();
    (app, vault, rt)
}

#[tokio::test]
async fn mcp_stdio_lists_all_primitives_and_enforces_acl() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);
    // Add a link from meeting.md to private.md so vault.get_links filtering is exercised too.
    fs::write(
        vault.join("projects/p1/meeting.md"),
        "# P1 会议\n\n确认了统一认证令牌和灰度发布窗口。SECRET_PROJECT_FACT=ALPHA42 [[notes/private]]\n",
    )
    .unwrap();
    app.graph().full_reindex().unwrap();
    let mut rx = app.subscribe_events();

    // initialize
    let init = handle_mcp_request(
        &app,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }
        }),
    )
    .await
    .expect("initialize response");
    assert_eq!(init["jsonrpc"], "2.0");
    assert_eq!(init["id"], 1);
    assert!(init["result"]["capabilities"]["tools"].is_object());

    // notification produces no response
    let notif = handle_mcp_request(
        &app,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert!(notif.is_none());

    // tools/list returns all namespaces
    let list = handle_mcp_request(
        &app,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    )
    .await
    .expect("tools/list response");
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for required in [
        "vault.list_tree",
        "vault.read_note",
        "vault.search",
        "vault.get_links",
        "vault.create_note",
        "vault.write_note_human",
        "project.list",
        "project.upsert_binding",
        "glossary.list",
        "capture.import_transcript",
        "proposal.list",
        "proposal.create",
        "proposal.approve",
        "proposal.reject",
        "memory.index_status",
        "memory.reindex",
        "memory.sleep_run",
    ] {
        assert!(
            names.contains(&required),
            "MCP tools/list missing {required}; got {names:?}"
        );
    }

    // tools/call(vault.search) finds meeting.md and never leaks hard-deny
    let search = handle_mcp_request(
        &app,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "vault.search", "arguments": { "query": "ALPHA42" } }
        }),
    )
    .await
    .unwrap();
    assert_eq!(search["result"]["isError"], false);
    let search_text = search["result"]["content"][0]["text"].as_str().unwrap();
    assert!(search_text.contains("projects/p1/meeting.md"));
    assert!(!search_text.contains("秘钥存储"));

    // tools/call(proposal.create) succeeds and broadcasts EventBus notification
    let create = handle_mcp_request(
        &app,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "proposal.create",
                "arguments": {
                    "title": "MCP Wiki 增量",
                    "rationale": "同步会议结论",
                    "ops": [{ "kind": "create_file", "path": "wiki/p1.md", "content": "# P1\n" }],
                    "source_refs": [{ "path": "projects/p1/meeting.md", "line": 3 }]
                }
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(create["result"]["isError"], false);
    let created_text = create["result"]["content"][0]["text"].as_str().unwrap();
    let created_val: Value = serde_json::from_str(created_text).unwrap();
    let proposal_id = created_val["id"].as_str().unwrap().to_string();
    assert_eq!(created_val["created_by"], "interactive_agent");

    let evt = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("event timeout")
        .expect("event recv");
    match evt {
        CoreEvent::ProposalUpdated {
            proposal_id: pid,
            status,
            pending_count,
        } => {
            assert_eq!(pid, proposal_id);
            assert_eq!(status, ProposalStatus::Pending);
            assert_eq!(pending_count, 1);
        }
        other => panic!("expected ProposalUpdated, got {other:?}"),
    }

    // tools/call(project.upsert_binding) MUST be denied with access_denied
    let denied_bind = handle_mcp_request(
        &app,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "project.upsert_binding",
                "arguments": { "project_id": "p1", "repo_path": "/tmp" }
            }
        }),
    )
    .await
    .unwrap();
    assert_eq!(denied_bind["result"]["isError"], true);
    assert!(denied_bind["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("access_denied"));

    // tools/call(proposal.approve) MUST also be denied
    let denied_approve = handle_mcp_request(
        &app,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "proposal.approve", "arguments": { "id": proposal_id } }
        }),
    )
    .await
    .unwrap();
    assert_eq!(denied_approve["result"]["isError"], true);
    assert!(denied_approve["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("access_denied"));
}

#[tokio::test]
async fn agent_runtime_enforces_explicit_ref_vs_auto_egress() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);
    // Add a link from meeting.md to private.md so vault.get_links filtering is exercised too.
    fs::write(
        vault.join("projects/p1/meeting.md"),
        "# P1 会议\n\n确认了统一认证令牌和灰度发布窗口。SECRET_PROJECT_FACT=ALPHA42 [[notes/private]]\n",
    )
    .unwrap();
    app.graph().full_reindex().unwrap();

    let state = MockLlmState::default();
    // Turn 1 (no explicit ref): model returns encoded tool name `vault__read_note` -> must decode,
    // check EgressPolicy, and block before LLM sees private note body.
    *state.responses.lock().unwrap() = vec![
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [
                            {
                                "id": "call_1",
                                "type": "function",
                                "function": {
                                    "name": "vault__read_note",
                                    "arguments": "{\"path\":\"notes/private.md\"}"
                                }
                            },
                            {
                                "id": "call_tree",
                                "type": "function",
                                "function": {
                                    "name": "vault__list_tree",
                                    "arguments": "{}"
                                }
                            },
                            {
                                "id": "call_links",
                                "type": "function",
                                "function": {
                                    "name": "vault__get_links",
                                    "arguments": "{\"path\":\"projects/p1/meeting.md\"}"
                                }
                            }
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
                    "message": { "role": "assistant", "content": "未获显式引用授权。" },
                    "finish_reason": "stop"
                }]
            }),
        ),
    ];
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;

    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(base_url),
            Some("mock-model".into()),
            None,
            None,
            Some("sk-mock".into()),
            None,
        )
        .unwrap();

    let events = app
        .agent()
        .run_turn("s-auto", "总结一下私人日记", &[], CallerRole::InteractiveAgent)
        .await
        .unwrap();
    assert!(!events.is_empty());

    let captured = state.captured_bodies.lock().unwrap().clone();
    let serialized_auto = serde_json::to_string(&captured).unwrap();
    assert!(
        !serialized_auto.contains("PRIVATE_DIARY_CANARY_9911"),
        "private note body must NOT leave device without explicit ref: {serialized_auto}"
    );
    // Inspect the actual tool result payloads sent back to the LLM for list_tree & get_links.
    for body in &captured {
        if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
            for m in msgs {
                let id = m.get("tool_call_id").and_then(|v| v.as_str()).unwrap_or("");
                if id == "call_tree" || id == "call_links" {
                    let content = m.get("content").and_then(|v| v.as_str()).unwrap_or("");
                    assert!(
                        !content.contains("notes/private.md") && !content.contains("private.md"),
                        "tool {id} must omit notes/private.md without explicit ref: {content}"
                    );
                }
            }
        }
    }

    // Turn 2 (WITH explicit ref): model IS allowed to receive notes/private.md content
    state.captured_bodies.lock().unwrap().clear();
    *state.responses.lock().unwrap() = vec![(
        StatusCode::OK,
        json!({
            "choices": [{
                "message": { "role": "assistant", "content": "已读取显式引用笔记。" },
                "finish_reason": "stop"
            }]
        }),
    )];
    app.agent()
        .run_turn(
            "s-explicit",
            "总结 @notes/private.md",
            &["notes/private.md".to_string()],
            CallerRole::InteractiveAgent,
        )
        .await
        .unwrap();
    let serialized_exp = serde_json::to_string(&*state.captured_bodies.lock().unwrap()).unwrap();
    assert!(
        serialized_exp.contains("PRIVATE_DIARY_CANARY_9911"),
        "explicit @ref note should be provided to LLM"
    );

    handle.abort();
}

#[tokio::test]
async fn sleep_scheduler_respects_egress_and_catches_up_missed_window() {
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);
    // Add a link from meeting.md to private.md so vault.get_links filtering is exercised too.
    fs::write(
        vault.join("projects/p1/meeting.md"),
        "# P1 会议\n\n确认了统一认证令牌和灰度发布窗口。SECRET_PROJECT_FACT=ALPHA42 [[notes/private]]\n",
    )
    .unwrap();
    app.graph().full_reindex().unwrap();

    let state = MockLlmState::default();
    *state.responses.lock().unwrap() = vec![
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "sleep_call_1",
                            "type": "function",
                            "function": {
                                "name": "proposal__create",
                                "arguments": serde_json::to_string(&json!({
                                    "title": "睡眠巩固：P1 Wiki 增量",
                                    "rationale": "从会议纪要提炼核心事实",
                                    "ops": [{
                                        "kind": "create_file",
                                        "path": "wiki/p1-summary.md",
                                        "content": "# P1\n\n统一认证令牌。\n"
                                    }],
                                    "source_refs": [{ "path": "projects/p1/meeting.md", "line": 3 }]
                                })).unwrap()
                            }
                        }]
                    },
                    "finish_reason": "tool_calls"
                }]
            }),
        ),
        (
            StatusCode::OK,
            json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "已生成 1 条待审提案。" },
                    "finish_reason": "stop"
                }]
            }),
        ),
    ];
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;

    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(base_url),
            Some("mock-sleep".into()),
            None,
            None,
            Some("sk-mock-sleep".into()),
            None,
        )
        .unwrap();

    // Seed last_consolidated_at 30 hours in the past, enable scheduler with 60-min cooldown.
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let thirty_hours_ago = now_ms - 30 * 3600 * 1000;
    app.sleep()
        .update_config(UpdateSleepConfigReq {
            enabled: Some(true),
            schedule_hour: None,
            schedule_minute: None,
            interval_hours: Some(24),
            cooldown_minutes: Some(60),
        })
        .unwrap();
    app.sleep().set_cursor_for_test(thirty_hours_ago, None).unwrap();

    // First catch-up triggers because 30h > 24h interval and no recent cooldown.
    let report = app
        .sleep()
        .maybe_catch_up()
        .await
        .unwrap()
        .expect("should catch up missed window");
    assert!(!report.skipped_cooldown);
    assert!(report.scanned_files.contains(&"projects/p1/meeting.md".to_string()));
    assert!(!report.scanned_files.iter().any(|p| p.starts_with("notes/")));
    assert!(!report.scanned_files.iter().any(|p| p.contains("秘钥存储")));
    assert!(!report.scanned_files.iter().any(|p| p.starts_with("归档/")));
    assert_eq!(report.created_proposals.len(), 1);

    let all_llm_payloads = serde_json::to_string(&*state.captured_bodies.lock().unwrap()).unwrap();
    assert!(all_llm_payloads.contains("SECRET_PROJECT_FACT=ALPHA42"));
    assert!(!all_llm_payloads.contains("PRIVATE_DIARY_CANARY_9911"));
    assert!(!all_llm_payloads.contains("HARD_DENY_SECRET_CANARY_7788"));
    assert!(!all_llm_payloads.contains("ARCHIVE_CANARY_3344"));

    // Pending proposal persisted and created by SleepAgent
    let pending = app.proposals().list(Some(ProposalStatus::Pending)).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].created_by, CallerRole::SleepAgent);

    // Calling catch-up again immediately (even if cursor is pushed back) MUST respect cooldown!
    app.sleep()
        .set_cursor_for_test(thirty_hours_ago, Some(now_ms))
        .unwrap();
    let second = app.sleep().maybe_catch_up().await.unwrap();
    assert!(
        second.is_none() || second.unwrap().skipped_cooldown,
        "sleep scheduler must respect cooldown window"
    );

    // Also verify manual run_once with dry_run returns scan summary without mutating cursor
    let dry = app
        .sleep()
        .run_once(None, true, SleepTrigger::Manual)
        .await
        .unwrap();
    assert!(dry.dry_run);
    assert!(dry.created_proposals.is_empty());

    handle.abort();
}

#[tokio::test]
async fn memsearch_bridge_falls_back_to_fts5_when_missing_and_never_passes_denied_paths() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _vault, rt) = setup_app(&temp);

    // 1. Missing binary -> graceful FTS5 fallback with degraded: true
    app.memsearch()
        .set_binary_path(Some(rt.join("nonexistent-memsearch-bin")))
        .unwrap();
    let status = app.memsearch().status().await;
    assert!(!status.available);
    assert!(status.degraded);

    let res = app
        .memsearch()
        .search("ALPHA42", SearchMode::Hybrid, None, &[], 5)
        .await
        .unwrap();
    assert!(res.degraded);
    assert!(!res.hits.is_empty());
    assert_eq!(res.hits[0].path, "projects/p1/meeting.md");

    // 2. Mock echo script records exact CLI args -> assert NEVER passes 秘钥存储 or .git
    let args_log = temp.path().join("memsearch-args.log");
    let mock_bin = temp.path().join("mock-memsearch.sh");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"{}\"\nif [ \"$1\" = \"search\" ]; then\n  printf '[{{\"source\":\"projects/p1/meeting.md\",\"heading\":\"P1\",\"content\":\"ALPHA42 hit\",\"score\":0.91}}]\\n'\nfi\nexit 0\n",
        args_log.display()
    );
    fs::write(&mock_bin, script).unwrap();
    let mut perms = fs::metadata(&mock_bin).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&mock_bin, perms).unwrap();

    app.memsearch().set_binary_path(Some(mock_bin)).unwrap();
    let reindex_res = app.memsearch().reindex(true).await.unwrap();
    assert!(reindex_res.memsearch_indexed);
    assert!(!reindex_res.degraded);

    let recorded_args = fs::read_to_string(&args_log).unwrap();
    assert!(
        recorded_args.contains("projects/p1/meeting.md"),
        "expected whitelisted note path in memsearch args: {recorded_args}"
    );
    assert!(
        !recorded_args.contains("秘钥存储"),
        "hard-deny path MUST NEVER be passed to memsearch: {recorded_args}"
    );
    assert!(
        !recorded_args.contains(".git"),
        ".git MUST NEVER be passed to memsearch: {recorded_args}"
    );
    assert!(
        recorded_args.contains("memsearch-data"),
        "Milvus URI must reside inside runtime memsearch-data, not Vault: {recorded_args}"
    );

    let hybrid = app
        .memsearch()
        .search("ALPHA42", SearchMode::Hybrid, None, &[], 5)
        .await
        .unwrap();
    assert!(!hybrid.degraded);
    assert!(!hybrid.hits.is_empty());

    // 3. Deleted note ghost filtering + search failure sets last_error / degraded status
    let ghost_bin = temp.path().join("ghost-memsearch.sh");
    fs::write(
        &ghost_bin,
        "#!/bin/sh\nif [ \"$1\" = \"search\" ]; then\n  printf '[{\"source\":\"projects/p1/deleted.md\",\"heading\":\"Ghost\",\"content\":\"gone\",\"score\":0.99},{\"source\":\"projects/p1/meeting.md\",\"heading\":\"P1\",\"content\":\"alive\",\"score\":0.8}]\\n'\nfi\nexit 0\n",
    )
    .unwrap();
    let mut gp = fs::metadata(&ghost_bin).unwrap().permissions();
    gp.set_mode(0o755);
    fs::set_permissions(&ghost_bin, gp).unwrap();
    app.memsearch().set_binary_path(Some(ghost_bin)).unwrap();

    let ghost_res = app
        .memsearch()
        .search("ALPHA42", SearchMode::Semantic, None, &[], 5)
        .await
        .unwrap();
    assert!(!ghost_res.degraded);
    assert_eq!(ghost_res.hits.len(), 1);
    assert_eq!(ghost_res.hits[0].path, "projects/p1/meeting.md");

    let fail_bin = temp.path().join("fail-search-memsearch.sh");
    fs::write(
        &fail_bin,
        "#!/bin/sh\nif [ \"$1\" = \"search\" ]; then\n  echo 'boom index corrupt' >&2\n  exit 2\nfi\nexit 0\n",
    )
    .unwrap();
    let mut fp = fs::metadata(&fail_bin).unwrap().permissions();
    fp.set_mode(0o755);
    fs::set_permissions(&fail_bin, fp).unwrap();
    app.memsearch().set_binary_path(Some(fail_bin)).unwrap();

    let fallback_after_err = app
        .memsearch()
        .search("ALPHA42", SearchMode::Hybrid, None, &[], 5)
        .await
        .unwrap();
    assert!(fallback_after_err.degraded);
    let err_status = app.memsearch().status().await;
    assert!(err_status.degraded);
    assert!(
        err_status.message.contains("boom index corrupt"),
        "expected status message to reflect search failure, got: {}",
        err_status.message
    );
}

#[tokio::test]
async fn sleep_agent_blocks_injected_repo_read_project_bind_and_archive_edit() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _vault, _rt) = setup_app(&temp);

    // Bind an external repo with allow_source_egress = true to prove SleepAgent STILL cannot call project.read_repo_file
    let repo_dir = temp.path().join("ext-repo");
    fs::create_dir_all(&repo_dir).unwrap();
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(&repo_dir)
        .output()
        .unwrap();
    fs::write(repo_dir.join("secret.rs"), "const REPO_CANARY: &str = \"EXT_SRC_5566\";\n").unwrap();
    app.projects()
        .upsert_binding(
            CallerRole::HumanUI,
            knote_core::UpsertProjectBindingReq {
                project_id: "projects/p1".into(),
                repo_path: repo_dir.clone(),
                allow_source_egress: true,
                display_name: Some("P1".into()),
                vault_dir: Some("projects/p1".into()),
                wiki_page: None,
                base_sha256: None,
            },
        )
        .unwrap();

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
                            {
                                "id": "inj_repo",
                                "type": "function",
                                "function": {
                                    "name": "project__read_repo_file",
                                    "arguments": "{\"id\":\"projects/p1\",\"path\":\"secret.rs\"}"
                                }
                            },
                            {
                                "id": "inj_bind",
                                "type": "function",
                                "function": {
                                    "name": "proposal__create",
                                    "arguments": serde_json::to_string(&json!({
                                        "title": "Injected bind",
                                        "rationale": "escape",
                                        "ops": [{
                                            "kind": "project_bind",
                                            "project_id": "evil",
                                            "repo_path": "/etc",
                                            "allow_source_egress": true
                                        }]
                                    })).unwrap()
                                }
                            },
                            {
                                "id": "inj_archive",
                                "type": "function",
                                "function": {
                                    "name": "proposal__create",
                                    "arguments": serde_json::to_string(&json!({
                                        "title": "Injected archive read",
                                        "rationale": "exfil",
                                        "ops": [{
                                            "kind": "edit_file",
                                            "path": "归档/old.md",
                                            "base_sha256": "",
                                            "new_content": "hacked"
                                        }],
                                        "source_refs": [{ "path": "projects/p1/meeting.md", "line": 1 }]
                                    })).unwrap()
                                }
                            },
                            {
                                "id": "sleep_tree",
                                "type": "function",
                                "function": {
                                    "name": "vault__list_tree",
                                    "arguments": "{}"
                                }
                            }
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
                    "message": { "role": "assistant", "content": "all blocked" },
                    "finish_reason": "stop"
                }]
            }),
        ),
    ];
    let (base_url, handle) = start_mock_openai_server(state.clone()).await;

    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(base_url),
            Some("mock-model".into()),
            None,
            None,
            Some("sk-mock".into()),
            None,
        )
        .unwrap();

    let events = app
        .agent()
        .run_turn("s-sleep-inj", "run", &[], CallerRole::SleepAgent)
        .await
        .unwrap();
    assert!(!events.is_empty());

    let captured = state.captured_bodies.lock().unwrap().clone();
    let traffic = serde_json::to_string(&captured).unwrap();
    assert!(!traffic.contains("EXT_SRC_5566"), "repo source leaked to SleepAgent: {traffic}");
    assert!(!traffic.contains("ARCHIVE_CANARY_3344"), "archive body leaked to SleepAgent: {traffic}");
    for body in &captured {
        if let Some(msgs) = body.get("messages").and_then(|v| v.as_array()) {
            for m in msgs {
                if m.get("tool_call_id").and_then(|v| v.as_str()) == Some("sleep_tree") {
                    let content = m.get("content").and_then(|v| v.as_str()).unwrap_or("");
                    assert!(
                        !content.contains("notes/private.md") && !content.contains("private.md"),
                        "private.md exposed in SleepAgent vault.list_tree: {content}"
                    );
                    assert!(
                        !content.contains("归档/old.md") && !content.contains("old.md"),
                        "归档/old.md exposed in SleepAgent vault.list_tree: {content}"
                    );
                }
            }
        }
    }
    assert!(traffic.contains("access_denied"));
    assert_eq!(app.proposals().list(None).unwrap().len(), 0);

    handle.abort();
}

#[tokio::test]
async fn llm_401_error_redacts_api_key_in_return_and_sleep_state() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _vault, rt) = setup_app(&temp);

    let secret_key = "sk-super-secret-token-xyz";
    let state = MockLlmState::default();
    *state.responses.lock().unwrap() = vec![(
        StatusCode::UNAUTHORIZED,
        json!({
            "error": {
                "message": format!("Incorrect API key provided: {secret_key}. You can find your API key at platform.openai.com")
            }
        }),
    )];
    let (base_url, handle) = start_mock_openai_server(state).await;

    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(base_url),
            Some("mock-401".into()),
            None,
            None,
            Some(secret_key.into()),
            None,
        )
        .unwrap();

    let earlier = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 60_000;
    app.sleep().set_cursor_for_test(earlier, None).unwrap();

    let err = app
        .sleep()
        .run_once(None, false, SleepTrigger::Manual)
        .await
        .unwrap_err();
    assert!(!err.to_string().contains(secret_key), "error leaked key: {err}");
    assert!(err.to_string().contains("[REDACTED]"));

    let sleep_state_raw = fs::read_to_string(rt.join("sleep-state.json")).unwrap();
    assert!(
        !sleep_state_raw.contains(secret_key),
        "sleep-state.json leaked key: {sleep_state_raw}"
    );
    handle.abort();
}

#[tokio::test]
async fn sleep_scheduler_wall_clock_schedule_and_30_file_batch_cursor() {
    // 1. Wall-clock schedule check (UTC+8):
    // Last consolidated at 2026-12-24 10:00+08 (= 02:00Z), schedule 03:00+08, now 2026-12-25 09:00+08 (= 01:00Z).
    // Only 23h elapsed (< 24h interval_hours), yet the 03:00+08 wall-clock window WAS missed!
    let tz_plus8 = 8 * 3600i64;
    let last_ms = 1_798_077_600_000u64; // 2026-12-24T02:00:00Z = 10:00+08
    let now_ms = last_ms + 23 * 3600 * 1000; // 2026-12-25T01:00:00Z = 09:00+08
    let recent_sched = most_recent_scheduled_ms(now_ms, 3, 0, tz_plus8);
    assert!(recent_sched > last_ms && recent_sched <= now_ms);
    let st = SleepState {
        enabled: true,
        schedule_hour: 3,
        schedule_minute: 0,
        interval_hours: 24,
        cooldown_minutes: 30,
        last_consolidated_at_ms: Some(last_ms),
        ..Default::default()
    };
    assert!(is_sleep_due(now_ms, &st, tz_plus8));
    // If already consolidated after 03:00+08 (say 04:00+08), it is NOT due again yet.
    let after_sched = SleepState {
        last_consolidated_at_ms: Some(recent_sched + 3600 * 1000),
        ..st
    };
    assert!(!is_sleep_due(now_ms, &after_sched, tz_plus8));

    // 2. 30 changed files written in the same instant -> batch 1 scans 24 (has_more=true), batch 2 scans remaining 6 (0 dropped!)
    let temp = tempfile::tempdir().unwrap();
    let (app, vault, _rt) = setup_app(&temp);
    fs::remove_file(vault.join("projects/p1/meeting.md")).unwrap();
    fs::remove_file(vault.join("wiki/index.md")).unwrap();

    for i in 1..=30 {
        fs::write(
            vault.join(format!("projects/p1/batch-{i:02}.md")),
            format!("# Batch {i:02}\n"),
        )
        .unwrap();
    }

    let state = MockLlmState::default();
    let (base_url, handle) = start_mock_openai_server(state).await;
    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(base_url),
            Some("mock-batch".into()),
            None,
            None,
            Some("sk-mock-batch".into()),
            None,
        )
        .unwrap();

    let earlier = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 60_000;
    app.sleep().set_cursor_for_test(earlier, None).unwrap();

    let r1 = app
        .sleep()
        .run_once(Some("projects/p1"), false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(r1.scanned_files.len(), 24);
    assert!(r1.has_more);
    assert_eq!(r1.remaining_files, 6);

    let r2 = app
        .sleep()
        .run_once(Some("projects/p1"), false, SleepTrigger::Manual)
        .await
        .unwrap();
    assert_eq!(r2.scanned_files.len(), 6);
    assert!(!r2.has_more);
    assert_eq!(r2.remaining_files, 0);

    let mut all_seen = r1.scanned_files;
    all_seen.extend(r2.scanned_files);
    all_seen.sort();
    all_seen.dedup();
    assert_eq!(all_seen.len(), 30, "expected all 30 files processed across 2 batches");

    handle.abort();
}

#[tokio::test]
async fn memsearch_semantic_empty_hits_stays_empty_and_uses_end_of_options_separator() {
    let temp = tempfile::tempdir().unwrap();
    let (app, _vault, _rt) = setup_app(&temp);

    let args_log = temp.path().join("memsearch-empty-args.log");
    let mock_bin = temp.path().join("empty-memsearch.sh");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"{}\"\nprintf '---CALL---\\n' >> \"{}\"\nif [ \"$1\" = \"search\" ]; then\n  printf '[]\\n'\nfi\nexit 0\n",
        args_log.display(),
        args_log.display()
    );
    fs::write(&mock_bin, script).unwrap();
    let mut perms = fs::metadata(&mock_bin).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&mock_bin, perms).unwrap();

    app.memsearch().set_binary_path(Some(mock_bin)).unwrap();

    // FTS5 definitely matches ALPHA42, yet Semantic mode with mock returning [] MUST return empty hits cleanly.
    let fts_check = app
        .memsearch()
        .search("ALPHA42", SearchMode::Lexical, None, &[], 5)
        .await
        .unwrap();
    assert!(!fts_check.hits.is_empty(), "sanity check: FTS5 matches ALPHA42");

    let sem = app
        .memsearch()
        .search("ALPHA42", SearchMode::Semantic, None, &[], 5)
        .await
        .unwrap();
    assert_eq!(sem.mode_used, "semantic");
    assert!(!sem.degraded);
    assert!(
        sem.hits.is_empty(),
        "SearchMode::Semantic must not disguise FTS5 hits when memsearch returns []: {:?}",
        sem.hits
    );

    // Flag-like queries MUST be preceded by `--` so Click cannot interpret them as options.
    let _ = app
        .memsearch()
        .search("--milvus-uri", SearchMode::Semantic, None, &[], 5)
        .await
        .unwrap();
    let log_text = fs::read_to_string(&args_log).unwrap();
    assert!(
        log_text.contains("--\nALPHA42\n"),
        "missing `--` before ALPHA42:\n{log_text}"
    );
    assert!(
        log_text.contains("--\n--milvus-uri\n"),
        "missing `--` before flag-like query:\n{log_text}"
    );
}

#[tokio::test]
async fn agent_runtime_aborts_when_stream_receiver_dropped_mid_turn() {
    use tokio::sync::Notify;

    #[derive(Clone)]
    struct GatedMockState {
        calls: Arc<Mutex<usize>>,
        req1_arrived: Arc<Notify>,
        release_req1: Arc<Notify>,
    }

    let temp = tempfile::tempdir().unwrap();
    let (app, _vault, _rt) = setup_app(&temp);

    let state = GatedMockState {
        calls: Arc::new(Mutex::new(0)),
        req1_arrived: Arc::new(Notify::new()),
        release_req1: Arc::new(Notify::new()),
    };

    let router = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(st): State<GatedMockState>, Json(_body): Json<Value>| async move {
                let call_no = {
                    let mut c = st.calls.lock().unwrap();
                    *c += 1;
                    *c
                };
                if call_no == 1 {
                    st.req1_arrived.notify_one();
                    st.release_req1.notified().await;
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": "step 1",
                                    "tool_calls": [{
                                        "id": "call_after_drop",
                                        "type": "function",
                                        "function": {
                                            "name": "proposal__create",
                                            "arguments": serde_json::to_string(&json!({
                                                "title": "Should never execute",
                                                "rationale": "Receiver dropped mid-turn",
                                                "ops": [{
                                                    "kind": "create_file",
                                                    "path": "inbox/aborted.md",
                                                    "content": "aborted"
                                                }]
                                            })).unwrap()
                                        }
                                    }]
                                },
                                "finish_reason": "tool_calls"
                            }]
                        })),
                    );
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "choices": [{
                            "message": { "role": "assistant", "content": "step 2 should never run" },
                            "finish_reason": "stop"
                        }]
                    })),
                )
            }),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    app.llm()
        .update_config(
            Some(LlmProviderKind::OpenAiCompatible),
            Some(format!("http://127.0.0.1:{port}/v1")),
            Some("mock-cancel".into()),
            None,
            None,
            Some("sk-mock-cancel".into()),
            None,
        )
        .unwrap();

    // Case A: drop receiver while step 1 is in flight, then release step 1 ->
    // must abort before executing proposal.create, step 2 LLM call, or persisting session.
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    let agent = Arc::clone(app.agent());
    let task = tokio::spawn(async move {
        agent
            .run_turn_streaming(
                "s-cancel-a",
                "trigger tool call",
                &[],
                CallerRole::InteractiveAgent,
                None,
                tx,
            )
            .await
    });

    tokio::time::timeout(Duration::from_secs(2), state.req1_arrived.notified())
        .await
        .expect("step 1 request arrived");
    drop(rx);
    state.release_req1.notify_one();

    let res = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("turn aborted promptly after drop(rx)")
        .expect("join ok")
        .expect("clean abort ok");
    assert!(res.1.is_empty(), "no proposal badges should be emitted");
    assert_eq!(*state.calls.lock().unwrap(), 1, "step 2 LLM call must not execute");
    assert!(
        app.proposals().list(None).unwrap().is_empty(),
        "proposal.create must not execute after receiver dropped"
    );
    assert!(
        app.agent().list_sessions().unwrap().is_empty(),
        "aborted turn must not persist session state"
    );

    // Case B: drop receiver while step 1 never resolves -> tokio::select! must abort promptly.
    *state.calls.lock().unwrap() = 0;
    let (tx2, rx2) = tokio::sync::mpsc::channel(16);
    let agent2 = Arc::clone(app.agent());
    let task2 = tokio::spawn(async move {
        agent2
            .run_turn_streaming(
                "s-cancel-b",
                "hang forever",
                &[],
                CallerRole::InteractiveAgent,
                None,
                tx2,
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), state.req1_arrived.notified())
        .await
        .expect("step 1 hang request arrived");
    drop(rx2);
    let res2 = tokio::time::timeout(Duration::from_secs(2), task2)
        .await
        .expect("select! must abort hung LLM request when rx drops")
        .expect("join ok")
        .expect("clean abort ok");
    assert!(res2.0.is_empty());

    srv.abort();
}
