use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::{Method, Request, StatusCode};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use knote_core::{
    resolve_startup_vault_root, vault_id_for_root, vault_runtime_dir, AppConfig, AppConfigStore,
    CallerRole, CaptureMode, CoreApp, CoreError, CoreEvent, CoreHost, CreateProposalReq,
    MemorySecretStore, ProposalOp, RecordingState, UpsertSpaceReq, VaultSettings,
    HUMAN_RUNTIME_JSON_NAME, RUNTIME_JSON_NAME,
};
use tempfile::TempDir;

fn write_fake_audio_helper(dir: &std::path::Path) -> PathBuf {
    let script_path = dir.join("fake-audio-helper.sh");
    let script = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"cmd":"start"'*|*'"cmd": "start"'*)
      printf '%s\n' '{"event":"started","session_id":"test"}'
      ;;
    *'"cmd":"stop"'*|*'"cmd": "stop"'*)
      printf '%s\n' '{"event":"stopped","duration_sec":1.0}'
      exit 0
      ;;
    *'"cmd":"check_permissions"'*|*'"cmd": "check_permissions"'*)
      printf '%s\n' '{"event":"permissions","mic":"granted","system_audio":"granted"}'
      ;;
  esac
done
"#;
    fs::write(&script_path, script).unwrap();
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();
    script_path
}

async fn http_json(
    port: u16,
    method: Method,
    path: &str,
    token: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let client = Client::builder(TokioExecutor::new()).build_http();
    let uri = format!("http://127.0.0.1:{port}{path}");
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header("Authorization", format!("Bearer {token}"));
    let req = if let Some(b) = body {
        builder = builder.header("Content-Type", "application/json");
        builder
            .body(Full::new(Bytes::from(serde_json::to_vec(&b).unwrap())))
            .unwrap()
    } else {
        builder.body(Full::new(Bytes::new())).unwrap()
    };
    let resp = client.request(req).await.unwrap();
    let status = resp.status();
    let collected = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = serde_json::from_slice(&collected).unwrap_or_else(|_| serde_json::json!({}));
    (status, parsed)
}

#[test]
fn vault_settings_updates_path_guard_live_without_restart_and_blocks_agents() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    fs::create_dir_all(vault.join("custom-protected")).unwrap();
    fs::create_dir_all(vault.join("notes")).unwrap();
    fs::create_dir_all(vault.join("秘钥存储")).unwrap();
    fs::write(vault.join("custom-protected/secret-draft.md"), "# Draft\n").unwrap();
    fs::write(vault.join("notes/keep.md"), "# Keep\n").unwrap();
    fs::write(vault.join("秘钥存储/keys.md"), "TOP_SECRET").unwrap();

    let app = CoreApp::new(vault.clone(), vec![], vec![]).unwrap();

    // Initially InteractiveAgent can create/write inside custom-protected/
    let created = app
        .vault()
        .create_note_additive("custom-protected/agent-ok.md", "# Agent OK\n")
        .expect("agent write should succeed before adding protection");
    assert_eq!(created.path, "custom-protected/agent-ok.md");

    // Non-human callers may NEVER update settings.yaml
    let denied_update = app.settings().update(
        CallerRole::InteractiveAgent,
        VaultSettings {
            protected_paths: vec!["custom-protected".into()],
            ..VaultSettings::default()
        },
    );
    assert!(matches!(denied_update, Err(CoreError::AccessDenied(_))));

    // Human dynamically adds custom-protected/ WITHOUT restarting CoreApp
    let updated = app
        .settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                protected_paths: vec!["custom-protected".into()],
                ..VaultSettings::default()
            },
        )
        .unwrap();
    assert_eq!(updated.protected_paths, vec!["custom-protected".to_string()]);

    // InteractiveAgent is IMMEDIATELY blocked from writing inside custom-protected/
    let blocked = app
        .vault()
        .create_note_additive("custom-protected/agent-blocked.md", "# Blocked\n");
    assert!(
        matches!(blocked, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied after dynamic protected path update, got {blocked:?}"
    );

    // Human removes custom-protected/, agent write succeeds again
    app.settings()
        .update(CallerRole::HumanUI, VaultSettings::default())
        .unwrap();
    let restored = app
        .vault()
        .create_note_additive("custom-protected/agent-restored.md", "# Restored\n");
    assert!(restored.is_ok(), "expected agent write to recover after removal: {restored:?}");

    // Built-in notes/ and 秘钥存储/ can NEVER be removed even with empty settings.yaml
    let built_in_prot = app
        .vault()
        .create_note_additive("notes/should-fail.md", "# Nope\n");
    assert!(matches!(built_in_prot, Err(CoreError::AccessDenied(_))));
    let hard_deny = app.vault().read_note("秘钥存储/keys.md");
    assert!(matches!(hard_deny, Err(CoreError::AccessDenied(_))));

    // Dynamic extra_deny_paths blocks even HumanUI reads immediately, and clears on removal
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                extra_deny_paths: vec!["custom-protected".into()],
                ..VaultSettings::default()
            },
        )
        .unwrap();
    assert!(matches!(
        app.vault().read_note("custom-protected/secret-draft.md"),
        Err(CoreError::AccessDenied(_))
    ));
    app.settings()
        .update(CallerRole::HumanUI, VaultSettings::default())
        .unwrap();
    assert!(app
        .vault()
        .read_note("custom-protected/secret-draft.md")
        .is_ok());
}

#[test]
fn vault_runtime_dir_isolates_proposals_sleep_and_shadow_db_per_vault() {
    let tmp = TempDir::new().unwrap();
    let base_rt = tmp.path().join("runtime");
    let vault_a = tmp.path().join("pair-a/vault");
    let vault_b = tmp.path().join("pair-b/vault");
    fs::create_dir_all(&vault_a).unwrap();
    fs::create_dir_all(&vault_b).unwrap();

    // Seed legacy single-vault files directly at runtime root
    fs::create_dir_all(base_rt.join("proposals")).unwrap();
    fs::create_dir_all(base_rt.join("agent-sessions")).unwrap();
    fs::create_dir_all(base_rt.join("capture-jobs")).unwrap();
    fs::create_dir_all(base_rt.join("import-cache")).unwrap();
    fs::create_dir_all(base_rt.join("memsearch-data")).unwrap();
    fs::write(base_rt.join("shadow.sqlite"), b"legacy-shadow").unwrap();
    fs::write(base_rt.join("sleep-state.json"), br#"{"enabled":true}"#).unwrap();
    fs::write(base_rt.join("proposals/p-legacy.json"), br#"{"id":"p-legacy"}"#).unwrap();
    fs::write(base_rt.join("agent-sessions/s1.json"), br#"{"id":"s1"}"#).unwrap();
    fs::write(base_rt.join("capture-jobs/j1.json"), br#"{"id":"j1"}"#).unwrap();
    fs::write(base_rt.join("import-cache/c1.txt"), b"raw-cache").unwrap();
    fs::write(base_rt.join("memsearch-data/vec.bin"), b"vec").unwrap();

    // First access for vault A creates vaults/<hashA>/ and migrates legacy root files
    let rt_a = vault_runtime_dir(&base_rt, &vault_a).unwrap();
    let id_a = vault_id_for_root(&fs::canonicalize(&vault_a).unwrap());
    assert_eq!(id_a.len(), 16);
    assert_eq!(rt_a, base_rt.join("vaults").join(&id_a));
    assert_eq!(fs::read(rt_a.join("shadow.sqlite")).unwrap(), b"legacy-shadow");
    assert!(rt_a.join("proposals/p-legacy.json").is_file());
    assert!(rt_a.join("sleep-state.json").is_file());
    assert!(rt_a.join("agent-sessions/s1.json").is_file());
    assert!(rt_a.join("capture-jobs/j1.json").is_file());
    assert!(rt_a.join("import-cache/c1.txt").is_file());
    assert!(rt_a.join("memsearch-data/vec.bin").is_file());
    // Legacy root copies are moved away, not duplicated
    assert!(!base_rt.join("shadow.sqlite").exists());
    assert!(!base_rt.join("proposals").exists());
    assert!(!base_rt.join("sleep-state.json").exists());

    // Calling again for vault A is idempotent (preserves existing migrated data)
    fs::write(rt_a.join("proposals/p-new.json"), br#"{"id":"p-new"}"#).unwrap();
    let rt_a_again = vault_runtime_dir(&base_rt, &vault_a).unwrap();
    assert_eq!(rt_a_again, rt_a);
    assert!(rt_a.join("proposals/p-legacy.json").is_file());
    assert!(rt_a.join("proposals/p-new.json").is_file());

    // Vault B shares the exact same basename ("vault") yet gets a completely isolated dir
    let rt_b = vault_runtime_dir(&base_rt, &vault_b).unwrap();
    let id_b = vault_id_for_root(&fs::canonicalize(&vault_b).unwrap());
    assert_ne!(id_a, id_b);
    assert_ne!(rt_a, rt_b);
    assert!(!rt_b.join("shadow.sqlite").exists());
    assert!(!rt_b.join("proposals/p-legacy.json").exists());
    assert!(!rt_b.join("sleep-state.json").exists());
}

#[tokio::test]
async fn switch_vault_rejected_while_recording_active() {
    let tmp = TempDir::new().unwrap();
    let base_rt = tmp.path().join("runtime");
    let vault_a = tmp.path().join("vault-a");
    let vault_b = tmp.path().join("vault-b");
    fs::create_dir_all(vault_a.join("SpaceA")).unwrap();
    fs::create_dir_all(&vault_b).unwrap();
    fs::write(vault_a.join("SpaceA/a.md"), "# A\n").unwrap();
    fs::write(vault_b.join("b.md"), "# B\n").unwrap();

    let helper_bin = write_fake_audio_helper(tmp.path());
    let host = CoreHost::init_with_options(
        vault_a.clone(),
        base_rt.clone(),
        vec![],
        vec![],
        Arc::new(MemorySecretStore::new()),
        Some(helper_bin),
        true,
    )
    .await
    .unwrap();

    let active = host.active_app();
    let cfg_before = host.app_config().load().unwrap();
    let session = active
        .capture()
        .start_recording("SpaceA", CaptureMode::Both)
        .await
        .unwrap();
    assert_eq!(active.capture().recording_status().state, RecordingState::Recording);

    // Switching MUST be rejected with Conflict while recording is active
    let err = host
        .switch_vault(vault_b.clone())
        .await
        .expect_err("switch_vault must fail while recording");
    assert!(
        matches!(err, CoreError::Conflict(_)),
        "expected CoreError::Conflict, got {err:?}"
    );

    // Still pointing at Vault A with zero disruption AND app-config.json untouched
    assert_eq!(
        host.active_vault_root(),
        fs::canonicalize(&vault_a).unwrap()
    );
    let cfg_after_reject = host.app_config().load().unwrap();
    assert_eq!(cfg_after_reject.active_vault_root, cfg_before.active_vault_root);
    assert_eq!(cfg_after_reject.recent_vaults, cfg_before.recent_vaults);
    assert_eq!(
        host.active_app().capture().recording_status().state,
        RecordingState::Recording
    );

    // Stop recording (transcription fails cleanly without key), then switch succeeds
    let _ = active
        .capture()
        .stop_and_transcribe(&session.session_id, Some("gemini"))
        .await;
    assert_eq!(active.capture().recording_status().state, RecordingState::Idle);

    let switched = host.switch_vault(vault_b.clone()).await.unwrap();
    assert_eq!(switched.vault_name, "vault-b");
    host.shutdown().await;
}

#[tokio::test]
async fn switch_vault_hot_swaps_core_watcher_and_returns_zero_stale_data_from_previous_vault() {
    let tmp = TempDir::new().unwrap();
    let base_rt = tmp.path().join("runtime");
    let vault_a = tmp.path().join("pair-a/vault");
    let vault_b = tmp.path().join("pair-b/vault");
    fs::create_dir_all(vault_a.join("AlphaSpace")).unwrap();
    fs::create_dir_all(vault_b.join("BetaSpace")).unwrap();
    fs::write(vault_a.join("AlphaSpace/alpha.md"), "# Alpha ONLY_IN_A\n").unwrap();
    fs::write(vault_b.join("BetaSpace/beta.md"), "# Beta ONLY_IN_B\n").unwrap();

    let host = CoreHost::init(
        vault_a.clone(),
        base_rt.clone(),
        vec![],
        vec![],
        Arc::new(MemorySecretStore::new()),
    )
    .await
    .unwrap();

    // Seed space + proposal + LLM config in Vault A
    host.active_app()
        .projects()
        .upsert_space(
            CallerRole::HumanUI,
            UpsertSpaceReq {
                space_id: Some("alpha-space".into()),
                vault_dir: "AlphaSpace".into(),
                display_name: Some("Alpha".into()),
                sleep_enabled: Some(true),
                wiki_page: None,
            },
        )
        .unwrap();
    host.active_app()
        .proposals()
        .create(
            CallerRole::InteractiveAgent,
            CreateProposalReq {
                title: "Proposal A".into(),
                rationale: "Only belongs to Vault A".into(),
                ops: vec![ProposalOp::CreateFile {
                    path: "AlphaSpace/from-prop.md".into(),
                    content: "# Prop A\n".into(),
                }],
                source_refs: vec![],
            },
        )
        .unwrap();
    host.active_app()
        .llm()
        .update_config(
            None,
            Some("http://127.0.0.1:11434/v1".into()),
            Some("qwen-global-test".into()),
            None,
            None,
            None,
            None,
        )
        .unwrap();

    let rt_handle = host.start_uds_server_with_port(0).await.unwrap();
    let port = rt_handle.info.http_port;
    let human_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(base_rt.join(HUMAN_RUNTIME_JSON_NAME)).unwrap())
            .unwrap();
    let human_token = human_json["human_token"].as_str().unwrap().to_string();
    let agent_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(base_rt.join(RUNTIME_JSON_NAME)).unwrap()).unwrap();
    let agent_token = agent_json["bearer_token"].as_str().unwrap().to_string();

    // Verify new settings/app endpoints enforce HumanUI ACL strictly
    let (agent_vault_st, _) =
        http_json(port, Method::GET, "/api/v1/settings/vault", &agent_token, None).await;
    assert_eq!(agent_vault_st, StatusCode::FORBIDDEN);
    let (agent_app_st, _) =
        http_json(port, Method::GET, "/api/v1/settings/app", &agent_token, None).await;
    assert_eq!(agent_app_st, StatusCode::FORBIDDEN);
    let (agent_switch_st, _) = http_json(
        port,
        Method::POST,
        "/api/v1/app/switch-vault",
        &agent_token,
        Some(serde_json::json!({ "vault_root": vault_b.to_string_lossy() })),
    )
    .await;
    assert_eq!(agent_switch_st, StatusCode::FORBIDDEN);

    // Subscribe to persistent host event channel before switching
    let mut rx = host.subscribe_events();
    let id_a = vault_id_for_root(&fs::canonicalize(&vault_a).unwrap());
    let id_b = vault_id_for_root(&fs::canonicalize(&vault_b).unwrap());
    assert_ne!(id_a, id_b);

    // Hot-swap Vault A -> Vault B via HTTP endpoint
    let (switch_status, switch_body) = http_json(
        port,
        Method::POST,
        "/api/v1/app/switch-vault",
        &human_token,
        Some(serde_json::json!({ "vault_root": vault_b.to_string_lossy() })),
    )
    .await;
    assert_eq!(switch_status, StatusCode::OK, "switch body: {switch_body}");
    assert_eq!(switch_body["vault_id"].as_str(), Some(id_b.as_str()));

    // Verify VaultSwitched event was broadcast
    let mut saw_switched = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(evt)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            if let CoreEvent::VaultSwitched { vault_id, .. } = evt {
                if vault_id == id_b {
                    saw_switched = true;
                    break;
                }
            }
        }
    }
    assert!(saw_switched, "expected CoreEvent::VaultSwitched for Vault B");

    // Verify zero stale data from Vault A across health, tree, spaces, proposals, search
    let (_, health) = http_json(port, Method::GET, "/api/v1/health", &human_token, None).await;
    assert_eq!(health["vault_id"].as_str(), Some(id_b.as_str()));
    let (_, tree) = http_json(port, Method::GET, "/api/v1/vault/tree", &human_token, None).await;
    let tree_str = tree.to_string();
    assert!(tree_str.contains("BetaSpace"));
    assert!(!tree_str.contains("AlphaSpace"));

    let (_, projects) = http_json(port, Method::GET, "/api/v1/projects", &human_token, None).await;
    assert_eq!(projects["projects"].as_array().unwrap().len(), 0);

    let (_, proposals) =
        http_json(port, Method::GET, "/api/v1/proposals", &human_token, None).await;
    assert_eq!(proposals["proposals"].as_array().unwrap().len(), 0);

    let (_, search_a) = http_json(
        port,
        Method::GET,
        "/api/v1/vault/search?q=ONLY_IN_A",
        &human_token,
        None,
    )
    .await;
    assert_eq!(search_a["hits"].as_array().unwrap().len(), 0);

    // Global LLM config survives Vault switch
    let (_, llm_cfg) =
        http_json(port, Method::GET, "/api/v1/settings/llm", &human_token, None).await;
    assert_eq!(llm_cfg["openai_model"].as_str(), Some("qwen-global-test"));

    // Watcher for Vault B picks up live disk writes
    fs::write(vault_b.join("BetaSpace/live-b.md"), "# Live B LIVE_B_CANARY\n").unwrap();
    let mut indexed_b = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (_, search_live) = http_json(
            port,
            Method::GET,
            "/api/v1/vault/search?q=LIVE_B_CANARY",
            &human_token,
            None,
        )
        .await;
        if search_live["hits"].as_array().map(|a| !a.is_empty()).unwrap_or(false) {
            indexed_b = true;
            break;
        }
    }
    assert!(indexed_b, "expected Vault B watcher to index live-b.md");

    // Recent vaults recorded both Vault B (most recent) and Vault A
    let (_, app_cfg) =
        http_json(port, Method::GET, "/api/v1/settings/app", &human_token, None).await;
    let recents = app_cfg["recent_vaults"].as_array().unwrap();
    assert!(recents.len() >= 2);
    assert_eq!(recents[0]["vault_id"].as_str(), Some(id_b.as_str()));

    // Switch back to Vault A and confirm its spaces & proposals are intact
    let (back_st, _) = http_json(
        port,
        Method::POST,
        "/api/v1/app/switch-vault",
        &human_token,
        Some(serde_json::json!({ "vault_root": vault_a.to_string_lossy() })),
    )
    .await;
    assert_eq!(back_st, StatusCode::OK);
    let (_, props_a) = http_json(port, Method::GET, "/api/v1/proposals", &human_token, None).await;
    assert_eq!(props_a["proposals"].as_array().unwrap().len(), 1);
    let (_, spaces_a) = http_json(port, Method::GET, "/api/v1/projects", &human_token, None).await;
    assert_eq!(spaces_a["projects"].as_array().unwrap().len(), 1);

    rt_handle.shutdown().await;
    host.shutdown().await;
}

#[test]
fn env_knote_vault_root_takes_precedence_over_app_config_for_deterministic_tests() {
    let tmp = TempDir::new().unwrap();
    let base_rt = tmp.path().join("runtime");
    let cfg_vault = tmp.path().join("config-vault");
    let env_vault = tmp.path().join("env-vault");
    let fallback_vault = tmp.path().join("fallback-vault");
    fs::create_dir_all(&cfg_vault).unwrap();
    fs::create_dir_all(&env_vault).unwrap();

    let store = AppConfigStore::new(base_rt);
    store
        .save(&AppConfig {
            active_vault_root: Some(cfg_vault.to_string_lossy().into_owned()),
            recent_vaults: vec![],
            ui_preferences: serde_json::json!({ "fontSize": 17 }),
        })
        .unwrap();

    let loaded = store.load().unwrap();
    assert_eq!(
        loaded.active_vault_root.as_deref(),
        Some(cfg_vault.to_string_lossy().as_ref())
    );
    assert_eq!(loaded.ui_preferences["fontSize"].as_i64(), Some(17));

    // When KNOTE_VAULT_ROOT is set, it MUST beat app-config.json
    let resolved_with_env = resolve_startup_vault_root(
        &loaded,
        Some(env_vault.to_string_lossy().as_ref()),
        fallback_vault.clone(),
    );
    assert_eq!(resolved_with_env, env_vault);

    // When KNOTE_VAULT_ROOT is absent or blank, fall back to app-config.json active_vault_root
    let resolved_from_cfg = resolve_startup_vault_root(&loaded, Some("   "), fallback_vault.clone());
    assert_eq!(resolved_from_cfg, cfg_vault);

    // When app-config.json points to a deleted directory, fall back cleanly
    let deleted_cfg = AppConfig {
        active_vault_root: Some(tmp.path().join("does-not-exist").to_string_lossy().into_owned()),
        recent_vaults: vec![],
        ui_preferences: serde_json::json!({}),
    };
    let resolved_fallback = resolve_startup_vault_root(&deleted_cfg, None, fallback_vault.clone());
    assert_eq!(resolved_fallback, fallback_vault);
}

#[tokio::test]
async fn memsearch_global_binary_path_updates_and_clears_propagate_across_vaults() {
    let tmp = TempDir::new().unwrap();
    let base_rt = tmp.path().join("runtime");
    let vault_a = tmp.path().join("vault-a");
    let vault_b = tmp.path().join("vault-b");
    fs::create_dir_all(&vault_a).unwrap();
    fs::create_dir_all(&vault_b).unwrap();

    // Seed a legacy per-vault binary_path inside Vault A before global config exists
    let rt_a = vault_runtime_dir(&base_rt, &vault_a).unwrap();
    fs::write(
        rt_a.join("memsearch-config.json"),
        serde_json::json!({ "binary_path": "/legacy/vault-a/memsearch" }).to_string(),
    )
    .unwrap();

    let host = CoreHost::init(
        vault_a.clone(),
        base_rt.clone(),
        vec![],
        vec![],
        Arc::new(MemorySecretStore::new()),
    )
    .await
    .unwrap();

    // Migrated into global config on first init
    assert_eq!(
        host.active_app().memsearch().get_config().binary_path,
        Some(PathBuf::from("/legacy/vault-a/memsearch"))
    );

    // Switch A -> B: B inherits global binary_path
    host.switch_vault(vault_b.clone()).await.unwrap();
    assert_eq!(
        host.active_app().memsearch().get_config().binary_path,
        Some(PathBuf::from("/legacy/vault-a/memsearch"))
    );

    // Update binary_path in B -> switch back to A: A MUST see B's update, NOT stale per-vault A
    host.active_app()
        .memsearch()
        .set_binary_path(Some(PathBuf::from("/opt/homebrew/bin/memsearch-v2")))
        .unwrap();
    host.switch_vault(vault_a.clone()).await.unwrap();
    assert_eq!(
        host.active_app().memsearch().get_config().binary_path,
        Some(PathBuf::from("/opt/homebrew/bin/memsearch-v2"))
    );

    // Clear binary_path in B -> switch back to A: A MUST see None, NOT stale per-vault A
    host.switch_vault(vault_b.clone()).await.unwrap();
    host.active_app().memsearch().set_binary_path(None).unwrap();
    host.switch_vault(vault_a.clone()).await.unwrap();
    assert_eq!(host.active_app().memsearch().get_config().binary_path, None);

    host.shutdown().await;
}

#[test]
fn save_pasted_attachment_uses_configured_attachments_dir_and_blocks_agent_kb() {
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join("vault");
    fs::create_dir_all(vault.join("项目甲")).unwrap();
    fs::write(vault.join("项目甲/note.md"), "# Note\n").unwrap();

    let app = CoreApp::new(vault.clone(), vec![], vec![]).unwrap();

    // Custom configured directory with surrounding slashes & backslashes
    app.settings()
        .update(
            CallerRole::HumanUI,
            VaultSettings {
                attachments_dir: "/assets\\pasted/".into(),
                ..VaultSettings::default()
            },
        )
        .unwrap();

    let rel1 = app
        .vault()
        .save_pasted_attachment("项目甲/note.md", "shot.png", b"png-bytes-1")
        .unwrap();
    assert_eq!(rel1, "assets/pasted/shot.png");
    assert!(vault.join("assets/pasted/shot.png").exists());
    assert!(!vault.join("Attachments/shot.png").exists());

    // Collision with different bytes must also persist under configured attachments_dir
    let rel2 = app
        .vault()
        .save_pasted_attachment("项目甲/note.md", "shot.png", b"png-bytes-2")
        .unwrap();
    assert!(
        rel2.starts_with("assets/pasted/shot-"),
        "expected unique attachment under assets/pasted/, got {rel2}"
    );
    assert!(vault.join(&rel2).exists());

    // Hand-edited empty attachments_dir falls back to Attachments/
    fs::create_dir_all(vault.join(".agent-kb")).unwrap();
    fs::write(
        vault.join(".agent-kb/settings.yaml"),
        "attachments_dir: \"   \"\n",
    )
    .unwrap();
    app.settings().load().unwrap();
    let fallback_rel = app
        .vault()
        .save_pasted_attachment("项目甲/note.md", "fallback.png", b"png-bytes-3")
        .unwrap();
    assert_eq!(fallback_rel, "Attachments/fallback.png");

    // Hand-edited .agent-kb attachments_dir MUST be rejected
    fs::write(
        vault.join(".agent-kb/settings.yaml"),
        "attachments_dir: \".agent-kb/injected\"\n",
    )
    .unwrap();
    app.settings().load().unwrap();
    let denied = app
        .vault()
        .save_pasted_attachment("项目甲/note.md", "evil.png", b"evil");
    assert!(
        matches!(denied, Err(CoreError::AccessDenied(_))),
        "expected AccessDenied for .agent-kb attachments_dir, got {denied:?}"
    );
    assert!(!vault.join(".agent-kb/injected/evil.png").exists());
}

#[tokio::test]
async fn core_host_init_with_options_record_active_false_preserves_prior_active_vault() {
    let tmp = TempDir::new().unwrap();
    let base_rt = tmp.path().join("runtime");
    let vault_a = tmp.path().join("vault-a");
    let vault_b = tmp.path().join("vault-b");
    fs::create_dir_all(&vault_a).unwrap();
    fs::create_dir_all(&vault_b).unwrap();

    let canon_a = fs::canonicalize(&vault_a).unwrap();

    let host_a = CoreHost::init(
        vault_a.clone(),
        base_rt.clone(),
        vec![],
        vec![],
        Arc::new(MemorySecretStore::new()),
    )
    .await
    .unwrap();
    host_a.shutdown().await;

    let store = AppConfigStore::new(base_rt.clone());
    assert_eq!(
        store.load().unwrap().active_vault_root.as_deref(),
        Some(canon_a.to_string_lossy().as_ref())
    );

    // Launching against vault_b with record_as_active = false MUST preserve vault_a as active
    let host_b = CoreHost::init_with_options(
        vault_b.clone(),
        base_rt.clone(),
        vec![],
        vec![],
        Arc::new(MemorySecretStore::new()),
        None,
        false,
    )
    .await
    .unwrap();
    host_b.shutdown().await;

    let after = store.load().unwrap();
    assert_eq!(
        after.active_vault_root.as_deref(),
        Some(canon_a.to_string_lossy().as_ref()),
        "record_as_active=false must preserve prior active_vault_root"
    );
}
