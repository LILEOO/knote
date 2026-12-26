mod tray;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use knote_core::{
    resolve_startup_vault_root, AccessMode, AgentProposalBadge, AgentSession, AgentSessionSummary,
    AppConfig, AppConfigStore, ApproveResult, BindRepoReq, CallerRole, CaptureJob, CaptureMode,
    CoreError, CoreErrorPayload, CoreEvent, CoreHost, CreateProposalReq, GitSummary,
    GitignoreStatus, GlossaryEntry, ImportResult, ImportTranscriptReq, IndexStatus,
    KeychainSecretStore, LinkGraph, LlmProviderKind, LlmStatus, MemsearchConfig, MoveOpResult,
    NoteDocument, PermissionStatus, ProjectManifest, Proposal, ProposalStatus, RecordingSession,
    RecordingState, RecordingStatus, ReindexResult, RelatedNoteHit, RepoFileContent,
    RepoTreeEntry, RuntimeHandle, SearchHit, SearchMode, SleepRunReport, SleepState, SleepTrigger,
    TranscriptPreview, TrashOpResult, TreeEntry, UpdateSleepConfigReq, UpsertProjectBindingReq,
    UpsertSpaceReq, VaultSettings, VaultSwitchResult,
};
use serde::Serialize;
use tauri::{Emitter, Manager, RunEvent, State};
use tauri_plugin_opener::OpenerExt;

struct AppState {
    host: CoreHost,
    runtime_handle: Mutex<Option<RuntimeHandle>>,
}

#[derive(Serialize)]
struct HealthInfo {
    ok: bool,
    pid: u32,
    version: &'static str,
    vault_name: String,
    vault_root: String,
    vault_id: String,
}

#[derive(Serialize)]
struct AttachmentResponse {
    path: String,
    embed: String,
}

#[derive(Serialize)]
struct AssetBase64Response {
    path: String,
    mime_type: String,
    content_base64: String,
}

#[tauri::command]
fn core_health(state: State<'_, AppState>) -> HealthInfo {
    let info = state.host.active_info();
    HealthInfo {
        ok: true,
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION"),
        vault_name: info.vault_name,
        vault_root: info.vault_root,
        vault_id: info.vault_id,
    }
}

#[tauri::command]
fn app_prepare_relaunch(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<(), CoreErrorPayload> {
    if state.host.active_app().capture().recording_status().state != RecordingState::Idle {
        return Err(
            CoreError::Conflict("录音进行中，请先停止录音后再重启更新".to_string()).to_payload(),
        );
    }
    shutdown_runtime(&app);
    Ok(())
}

#[tauri::command]
fn vault_list_tree(
    state: State<'_, AppState>,
    dir: Option<String>,
) -> Result<Vec<TreeEntry>, CoreErrorPayload> {
    state
        .host
        .active_app()
        .vault()
        .list_tree(dir.as_deref())
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn vault_read_note(
    state: State<'_, AppState>,
    path: String,
) -> Result<NoteDocument, CoreErrorPayload> {
    state
        .host
        .active_app()
        .vault()
        .read_note(&path)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn vault_write_note_human(
    state: State<'_, AppState>,
    path: String,
    content: String,
    expected_sha256: Option<String>,
) -> Result<NoteDocument, CoreErrorPayload> {
    let core = state.host.active_app();
    let doc = core
        .vault()
        .write_note_human(&path, &content, expected_sha256.as_deref())
        .map_err(|e| e.to_payload())?;
    if let Err(err) = core.graph().index_file(&doc.path) {
        tracing::warn!(path = %doc.path, error = %err, "failed to refresh shadow index after save");
    }
    Ok(doc)
}

#[tauri::command]
async fn vault_create_folder(
    state: State<'_, AppState>,
    path: String,
) -> Result<String, CoreErrorPayload> {
    let vault = state.host.active_app().vault().clone();
    tauri::async_runtime::spawn_blocking(move || vault.create_folder(&path))
        .await
        .map_err(|e| {
            CoreError::Internal(format!("vault_create_folder task failed: {e}")).to_payload()
        })?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn vault_create_file_human(
    state: State<'_, AppState>,
    path: String,
    content: String,
) -> Result<NoteDocument, CoreErrorPayload> {
    let core = state.host.active_app();
    let vault = core.vault().clone();
    let graph = core.graph().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let doc = vault.create_file_human(&path, &content)?;
        if let Err(err) = graph.index_file(&doc.path) {
            tracing::warn!(path = %doc.path, error = %err, "failed to index created file");
        }
        Ok(doc)
    })
    .await
    .map_err(|e| {
        CoreError::Internal(format!("vault_create_file_human task failed: {e}")).to_payload()
    })?
    .map_err(|e: CoreError| e.to_payload())
}

#[tauri::command]
async fn vault_rename_or_move(
    state: State<'_, AppState>,
    from: String,
    to: String,
) -> Result<MoveOpResult, CoreErrorPayload> {
    let core = state.host.active_app();
    tauri::async_runtime::spawn_blocking(move || core.rename_or_move_human(&from, &to))
        .await
        .map_err(|e| {
            CoreError::Internal(format!("vault_rename_or_move task failed: {e}")).to_payload()
        })?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn vault_trash_item(
    state: State<'_, AppState>,
    path: String,
) -> Result<TrashOpResult, CoreErrorPayload> {
    let core = state.host.active_app();
    tauri::async_runtime::spawn_blocking(move || core.trash_item_human(&path))
        .await
        .map_err(|e| {
            CoreError::Internal(format!("vault_trash_item task failed: {e}")).to_payload()
        })?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn vault_reveal_in_finder(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), CoreErrorPayload> {
    let trimmed = path.trim();
    let core = state.host.active_app();
    let abs = if trimmed.is_empty() || trimmed == "." {
        core.guard()
            .resolve_vault_path(".", AccessMode::List)
            .map_err(|e| e.to_payload())?
    } else {
        core.guard()
            .resolve_vault_path(trimmed, AccessMode::Read)
            .map_err(|e| e.to_payload())?
    };
    if !abs.exists() {
        return Err(CoreError::NotFound(format!("path not found: {path}")).to_payload());
    }
    app.opener()
        .reveal_item_in_dir(&abs)
        .map_err(|e| CoreError::Internal(format!("failed to reveal in Finder: {e}")).to_payload())
}

#[tauri::command]
fn vault_open_external(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), CoreErrorPayload> {
    let abs = state
        .host
        .active_app()
        .guard()
        .resolve_vault_path(path.trim(), AccessMode::Read)
        .map_err(|e| e.to_payload())?;
    if !abs.exists() {
        return Err(CoreError::NotFound(format!("path not found: {path}")).to_payload());
    }
    let path_str = abs.to_string_lossy().into_owned();
    app.opener()
        .open_path(path_str, None::<&str>)
        .map_err(|e| CoreError::Internal(format!("failed to open with default app: {e}")).to_payload())
}

#[derive(Serialize)]
struct SearchPayload {
    hits: Vec<SearchHit>,
    mode_used: String,
    degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[tauri::command]
async fn vault_search(
    state: State<'_, AppState>,
    query: String,
    scope: Option<String>,
    synonyms: Option<Vec<String>>,
    mode: Option<String>,
) -> Result<SearchPayload, CoreErrorPayload> {
    let parsed_mode = mode
        .as_deref()
        .unwrap_or("lexical")
        .parse::<SearchMode>()
        .map_err(|e| CoreError::InvalidInput(e).to_payload())?;
    let resp = state
        .host
        .active_app()
        .memsearch()
        .search(
            &query,
            parsed_mode,
            scope.as_deref(),
            synonyms.as_deref().unwrap_or(&[]),
            50,
        )
        .await
        .map_err(|e| e.to_payload())?;
    Ok(SearchPayload {
        hits: resp.hits,
        mode_used: resp.mode_used,
        degraded: resp.degraded,
        message: resp.message,
    })
}

#[tauri::command]
async fn memory_index_status(state: State<'_, AppState>) -> Result<IndexStatus, CoreErrorPayload> {
    Ok(state.host.active_app().memsearch().status().await)
}

#[tauri::command]
async fn memory_reindex(
    state: State<'_, AppState>,
    force: Option<bool>,
) -> Result<ReindexResult, CoreErrorPayload> {
    state
        .host
        .active_app()
        .memsearch()
        .reindex(force.unwrap_or(false))
        .await
        .map_err(|e| e.to_payload())
}

#[derive(Serialize)]
struct RelatedPayload {
    hits: Vec<RelatedNoteHit>,
    degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[tauri::command]
async fn memory_related_notes(
    state: State<'_, AppState>,
    path: String,
    limit: Option<usize>,
) -> Result<RelatedPayload, CoreErrorPayload> {
    let (hits, degraded, message) = state
        .host
        .active_app()
        .memsearch()
        .related_notes(&path, limit.unwrap_or(6).clamp(1, 20))
        .await
        .map_err(|e| e.to_payload())?;
    Ok(RelatedPayload {
        hits,
        degraded,
        message,
    })
}

#[tauri::command]
fn memory_sleep_get(state: State<'_, AppState>) -> SleepState {
    state.host.active_app().sleep().get_state()
}

#[tauri::command]
fn memory_sleep_update(
    state: State<'_, AppState>,
    req: UpdateSleepConfigReq,
) -> Result<SleepState, CoreErrorPayload> {
    state
        .host
        .active_app()
        .sleep()
        .update_config(req)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn memory_sleep_run(
    state: State<'_, AppState>,
    scope: Option<String>,
    dry_run: Option<bool>,
) -> Result<SleepRunReport, CoreErrorPayload> {
    state
        .host
        .active_app()
        .sleep()
        .run_once(scope.as_deref(), dry_run.unwrap_or(false), SleepTrigger::Manual)
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn settings_llm_get(state: State<'_, AppState>) -> LlmStatus {
    state.host.active_app().llm().status()
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn settings_llm_update(
    state: State<'_, AppState>,
    active_provider: Option<LlmProviderKind>,
    openai_base_url: Option<String>,
    openai_model: Option<String>,
    gemini_base_url: Option<String>,
    gemini_model: Option<String>,
    openai_api_key: Option<String>,
    gemini_api_key: Option<String>,
) -> Result<LlmStatus, CoreErrorPayload> {
    state
        .host
        .active_app()
        .llm()
        .update_config(
            active_provider,
            openai_base_url,
            openai_model,
            gemini_base_url,
            gemini_model,
            openai_api_key,
            gemini_api_key,
        )
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn settings_memsearch_get(state: State<'_, AppState>) -> MemsearchConfig {
    state.host.active_app().memsearch().get_config()
}

#[tauri::command]
async fn settings_vault_get(state: State<'_, AppState>) -> Result<VaultSettings, CoreErrorPayload> {
    let core = state.host.active_app();
    tauri::async_runtime::spawn_blocking(move || core.settings().load())
        .await
        .map_err(|e| {
            CoreError::Internal(format!("settings_vault_get task failed: {e}")).to_payload()
        })?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn settings_vault_update(
    state: State<'_, AppState>,
    settings: VaultSettings,
) -> Result<VaultSettings, CoreErrorPayload> {
    let core = state.host.active_app();
    tauri::async_runtime::spawn_blocking(move || core.update_vault_settings_human(settings))
        .await
        .map_err(|e| {
            CoreError::Internal(format!("settings_vault_update task failed: {e}")).to_payload()
        })?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn settings_app_get(state: State<'_, AppState>) -> Result<AppConfig, CoreErrorPayload> {
    let mut cfg = state.host.app_config().load().map_err(|e| e.to_payload())?;
    if cfg.active_vault_root.is_none() {
        cfg.active_vault_root = Some(state.host.active_info().vault_root);
    }
    Ok(cfg)
}

#[tauri::command]
fn settings_app_update(
    state: State<'_, AppState>,
    ui_preferences: serde_json::Value,
) -> Result<AppConfig, CoreErrorPayload> {
    state
        .host
        .app_config()
        .update_preferences(CallerRole::HumanUI, ui_preferences)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn app_switch_vault(
    state: State<'_, AppState>,
    vault_root: String,
) -> Result<VaultSwitchResult, CoreErrorPayload> {
    state
        .host
        .switch_vault(PathBuf::from(vault_root))
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn app_pick_vault_folder() -> Result<Option<String>, CoreErrorPayload> {
    #[cfg(target_os = "macos")]
    {
        let res = tauri::async_runtime::spawn_blocking(|| {
            let output = std::process::Command::new("osascript")
                .args([
                    "-e",
                    "POSIX path of (choose folder with prompt \"选择要打开的 Vault 目录\")",
                ])
                .output()
                .map_err(|e| CoreError::Internal(format!("failed to open folder picker: {e}")))?;
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let cleaned = raw.trim_end_matches('/').to_string();
                if cleaned.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(cleaned))
                }
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if stderr.contains("-128") || stderr.to_lowercase().contains("cancel") {
                    Ok(None)
                } else {
                    Err(CoreError::Internal(format!(
                        "folder picker error: {}",
                        stderr.trim()
                    )))
                }
            }
        })
        .await
        .map_err(|e| CoreError::Internal(format!("folder picker task failed: {e}")).to_payload())?;
        res.map_err(|e| e.to_payload())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(None)
    }
}

#[tauri::command]
async fn settings_memsearch_update(
    state: State<'_, AppState>,
    binary_path: Option<String>,
) -> Result<IndexStatus, CoreErrorPayload> {
    let path_opt = binary_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    state
        .host
        .active_app()
        .memsearch()
        .set_binary_path(path_opt)
        .map_err(|e| e.to_payload())?;
    Ok(state.host.active_app().memsearch().status().await)
}

#[tauri::command]
fn agent_list_sessions(
    state: State<'_, AppState>,
) -> Result<Vec<AgentSessionSummary>, CoreErrorPayload> {
    state
        .host
        .active_app()
        .agent()
        .list_sessions()
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn agent_get_session(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<AgentSession, CoreErrorPayload> {
    state
        .host
        .active_app()
        .agent()
        .get_session(&session_id)
        .map_err(|e| e.to_payload())
}

#[derive(Serialize)]
struct AgentChatTurnResult {
    final_text: String,
    proposals: Vec<AgentProposalBadge>,
}

#[tauri::command]
async fn agent_chat_turn(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: String,
    prompt: String,
    explicit_refs: Option<Vec<String>>,
) -> Result<AgentChatTurnResult, CoreErrorPayload> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    let forward = tauri::async_runtime::spawn(async move {
        while let Some(evt) = rx.recv().await {
            let _ = app.emit("knote-agent-event", &evt);
        }
    });
    let res = state
        .host
        .active_app()
        .agent()
        .run_turn_streaming(
            &session_id,
            &prompt,
            explicit_refs.as_deref().unwrap_or(&[]),
            CallerRole::InteractiveAgent,
            None,
            tx,
        )
        .await;
    let _ = forward.await;
    let (final_text, proposals) = res.map_err(|e| e.to_payload())?;
    Ok(AgentChatTurnResult {
        final_text,
        proposals,
    })
}

#[tauri::command]
fn vault_get_links(
    state: State<'_, AppState>,
    path: String,
) -> Result<LinkGraph, CoreErrorPayload> {
    state
        .host
        .active_app()
        .graph()
        .get_links(&path)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn vault_resolve_link(
    state: State<'_, AppState>,
    target: String,
    from: Option<String>,
) -> Result<Option<String>, CoreErrorPayload> {
    state
        .host
        .active_app()
        .graph()
        .resolve_link(&target, from.as_deref())
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn vault_save_attachment(
    state: State<'_, AppState>,
    note_path: String,
    filename: String,
    content_base64: String,
) -> Result<AttachmentResponse, CoreErrorPayload> {
    let bytes = BASE64_STANDARD
        .decode(content_base64.trim())
        .map_err(|e| CoreError::InvalidInput(format!("invalid base64 payload: {e}")).to_payload())?;
    let rel = state
        .host
        .active_app()
        .vault()
        .save_pasted_attachment(&note_path, &filename, &bytes)
        .map_err(|e| e.to_payload())?;
    if let Err(err) = state.host.active_app().graph().index_file(&rel) {
        tracing::warn!(path = %rel, error = %err, "failed to index saved attachment");
    }
    Ok(AttachmentResponse {
        embed: format!("![[{rel}]]"),
        path: rel,
    })
}

#[tauri::command]
fn vault_read_asset(
    state: State<'_, AppState>,
    path: String,
) -> Result<AssetBase64Response, CoreErrorPayload> {
    let asset = state
        .host
        .active_app()
        .vault()
        .read_asset(&path)
        .map_err(|e| e.to_payload())?;
    Ok(AssetBase64Response {
        path: asset.path,
        mime_type: asset.mime_type,
        content_base64: BASE64_STANDARD.encode(asset.bytes),
    })
}

#[derive(Serialize)]
struct ProposalListPayload {
    proposals: Vec<Proposal>,
    pending_count: usize,
}

#[tauri::command]
fn proposal_list(
    state: State<'_, AppState>,
    status: Option<String>,
) -> Result<ProposalListPayload, CoreErrorPayload> {
    let parsed_status = match status.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(
            raw.parse::<ProposalStatus>()
                .map_err(|e| CoreError::InvalidInput(e).to_payload())?,
        ),
        _ => None,
    };
    let proposals = state
        .host
        .active_app()
        .proposals()
        .list(parsed_status)
        .map_err(|e| e.to_payload())?;
    let pending_count = state
        .host
        .active_app()
        .proposals()
        .pending_count()
        .map_err(|e| e.to_payload())?;
    Ok(ProposalListPayload {
        proposals,
        pending_count,
    })
}

#[tauri::command]
fn proposal_create(
    state: State<'_, AppState>,
    req: CreateProposalReq,
) -> Result<Proposal, CoreErrorPayload> {
    state
        .host
        .active_app()
        .proposals()
        .create(CallerRole::HumanUI, req)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn proposal_approve(
    state: State<'_, AppState>,
    id: String,
) -> Result<ApproveResult, CoreErrorPayload> {
    state
        .host
        .active_app()
        .proposals()
        .approve(CallerRole::HumanUI, &id)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn proposal_reject(
    state: State<'_, AppState>,
    id: String,
    reason: Option<String>,
) -> Result<Proposal, CoreErrorPayload> {
    state
        .host
        .active_app()
        .proposals()
        .reject(CallerRole::HumanUI, &id, reason)
        .map_err(|e| e.to_payload())
}

#[derive(Serialize)]
struct GlossaryListPayload {
    entries: Vec<GlossaryEntry>,
    sha256: Option<String>,
}

#[tauri::command]
async fn project_list(state: State<'_, AppState>) -> Result<Vec<ProjectManifest>, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || projects.list())
        .await
        .map_err(|e| CoreError::Internal(format!("project_list task failed: {e}")).to_payload())?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn project_get(
    state: State<'_, AppState>,
    id: String,
) -> Result<ProjectManifest, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || projects.get(&id))
        .await
        .map_err(|e| CoreError::Internal(format!("project_get task failed: {e}")).to_payload())?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn space_upsert(
    state: State<'_, AppState>,
    req: UpsertSpaceReq,
) -> Result<ProjectManifest, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || projects.upsert_space(CallerRole::HumanUI, req))
        .await
        .map_err(|e| CoreError::Internal(format!("space_upsert task failed: {e}")).to_payload())?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn space_remove(
    state: State<'_, AppState>,
    space_id: String,
) -> Result<(), CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || projects.remove_space(CallerRole::HumanUI, &space_id))
        .await
        .map_err(|e| CoreError::Internal(format!("space_remove task failed: {e}")).to_payload())?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn space_bind_repo(
    state: State<'_, AppState>,
    req: BindRepoReq,
) -> Result<ProjectManifest, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || projects.bind_repo(CallerRole::HumanUI, req))
        .await
        .map_err(|e| CoreError::Internal(format!("space_bind_repo task failed: {e}")).to_payload())?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn space_unbind_repo(
    state: State<'_, AppState>,
    space_id: String,
    repo_id: String,
) -> Result<ProjectManifest, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || {
        projects.unbind_repo(CallerRole::HumanUI, &space_id, &repo_id)
    })
    .await
    .map_err(|e| CoreError::Internal(format!("space_unbind_repo task failed: {e}")).to_payload())?
    .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn space_set_embedded_code_dir(
    state: State<'_, AppState>,
    space_id: String,
    rel_dir: String,
    enabled: bool,
) -> Result<ProjectManifest, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || {
        projects.set_embedded_code_dir(CallerRole::HumanUI, &space_id, &rel_dir, enabled)
    })
    .await
    .map_err(|e| {
        CoreError::Internal(format!("space_set_embedded_code_dir task failed: {e}")).to_payload()
    })?
    .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn space_backfill_sleep(
    state: State<'_, AppState>,
    id: String,
    dry_run: Option<bool>,
) -> Result<SleepRunReport, CoreErrorPayload> {
    state
        .host
        .active_app()
        .sleep()
        .backfill_space(&id, dry_run.unwrap_or(false))
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn project_upsert_binding(
    state: State<'_, AppState>,
    req: UpsertProjectBindingReq,
) -> Result<ProjectManifest, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || projects.upsert_binding(CallerRole::HumanUI, req))
        .await
        .map_err(|e| {
            CoreError::Internal(format!("project_upsert_binding task failed: {e}")).to_payload()
        })?
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn project_git_summary(
    state: State<'_, AppState>,
    id: String,
    repo_id: Option<String>,
    since: Option<String>,
) -> Result<GitSummary, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || {
        projects.git_summary(&id, repo_id.as_deref(), since.as_deref())
    })
    .await
    .map_err(|e| {
        CoreError::Internal(format!("project_git_summary task failed: {e}")).to_payload()
    })?
    .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn project_list_repo_tree(
    state: State<'_, AppState>,
    id: String,
    repo_id: Option<String>,
    dir: Option<String>,
) -> Result<Vec<RepoTreeEntry>, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || {
        projects.list_repo_tree(&id, repo_id.as_deref(), dir.as_deref())
    })
    .await
    .map_err(|e| {
        CoreError::Internal(format!("project_list_repo_tree task failed: {e}")).to_payload()
    })?
    .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn project_read_repo_file(
    state: State<'_, AppState>,
    id: String,
    repo_id: Option<String>,
    path: String,
) -> Result<RepoFileContent, CoreErrorPayload> {
    let projects = state.host.active_app().projects().clone();
    tauri::async_runtime::spawn_blocking(move || {
        projects.read_repo_file(&id, repo_id.as_deref(), &path)
    })
    .await
    .map_err(|e| {
        CoreError::Internal(format!("project_read_repo_file task failed: {e}")).to_payload()
    })?
    .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn project_pick_repo_folder() -> Result<Option<String>, CoreErrorPayload> {
    #[cfg(target_os = "macos")]
    {
        let res = tauri::async_runtime::spawn_blocking(|| {
            let output = std::process::Command::new("osascript")
                .args([
                    "-e",
                    "POSIX path of (choose folder with prompt \"选择外部只读代码仓目录\")",
                ])
                .output()
                .map_err(|e| CoreError::Internal(format!("failed to open folder picker: {e}")))?;
            if output.status.success() {
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let cleaned = raw.trim_end_matches('/').to_string();
                if cleaned.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(cleaned))
                }
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                if stderr.contains("-128") || stderr.to_lowercase().contains("cancel") {
                    Ok(None)
                } else {
                    Err(CoreError::Internal(format!(
                        "folder picker error: {}",
                        stderr.trim()
                    )))
                }
            }
        })
        .await
        .map_err(|e| CoreError::Internal(format!("folder picker task failed: {e}")).to_payload())?;
        res.map_err(|e| e.to_payload())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(None)
    }
}

#[tauri::command]
fn glossary_list(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<GlossaryListPayload, CoreErrorPayload> {
    let (file, sha256) = state.host.active_app().glossary().load_file().map_err(|e| e.to_payload())?;
    let entries = match project_id.as_deref() {
        Some(pid) if !pid.trim().is_empty() => state
            .host
            .active_app()
            .glossary()
            .list(Some(pid))
            .map_err(|e| e.to_payload())?,
        _ => file.entries,
    };
    Ok(GlossaryListPayload { entries, sha256 })
}

#[tauri::command]
fn glossary_lookup(
    state: State<'_, AppState>,
    text: String,
) -> Result<Vec<GlossaryEntry>, CoreErrorPayload> {
    state
        .host
        .active_app()
        .glossary()
        .lookup(&text)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_gitignore_status(
    state: State<'_, AppState>,
) -> Result<GitignoreStatus, CoreErrorPayload> {
    state
        .host
        .active_app()
        .vault()
        .ensure_audio_gitignore(false)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_ensure_gitignore(
    state: State<'_, AppState>,
    confirm: bool,
) -> Result<GitignoreStatus, CoreErrorPayload> {
    state
        .host
        .active_app()
        .vault()
        .ensure_audio_gitignore(confirm)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_preview_transcript(
    state: State<'_, AppState>,
    req: ImportTranscriptReq,
) -> Result<TranscriptPreview, CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .preview_transcript(&req)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_import_transcript(
    state: State<'_, AppState>,
    req: ImportTranscriptReq,
) -> Result<ImportResult, CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .import_transcript(req)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_recording_status(state: State<'_, AppState>) -> RecordingStatus {
    state.host.active_app().capture().recording_status()
}

#[tauri::command]
async fn capture_check_permissions(
    state: State<'_, AppState>,
) -> Result<PermissionStatus, CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .check_permissions()
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn capture_recording_start(
    state: State<'_, AppState>,
    project_id: String,
    mode: CaptureMode,
) -> Result<RecordingSession, CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .start_recording(&project_id, mode)
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
async fn capture_recording_stop(
    state: State<'_, AppState>,
    session_id: String,
    provider: Option<String>,
) -> Result<CaptureJob, CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .stop_and_transcribe(&session_id, provider.as_deref())
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_list_jobs(state: State<'_, AppState>) -> Result<Vec<CaptureJob>, CoreErrorPayload> {
    state.host.active_app().capture().list_jobs().map_err(|e| e.to_payload())
}

#[tauri::command]
async fn capture_retry_job(
    state: State<'_, AppState>,
    job_id: String,
    provider: Option<String>,
) -> Result<CaptureJob, CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .retry_job(&job_id, provider.as_deref())
        .await
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_set_asr_secret(
    state: State<'_, AppState>,
    provider: String,
    api_key: String,
    app_id: Option<String>,
    base_url: Option<String>,
) -> Result<(), CoreErrorPayload> {
    state
        .host
        .active_app()
        .capture()
        .set_asr_secret(
            &provider,
            &api_key,
            app_id.as_deref(),
            base_url.as_deref(),
        )
        .map_err(|e| e.to_payload())
}

#[tauri::command]
fn capture_open_privacy_settings(target: String) -> Result<(), CoreErrorPayload> {
    #[cfg(target_os = "macos")]
    {
        let pane = if target == "system_audio" {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AudioCapture"
        } else {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        };
        std::process::Command::new("open")
            .arg(pane)
            .spawn()
            .map_err(|e| CoreError::Internal(format!("failed to open System Settings: {e}")).to_payload())?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target;
        Ok(())
    }
}

pub(crate) fn shutdown_runtime(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    tauri::async_runtime::block_on(state.host.shutdown());
    let taken = state
        .runtime_handle
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    drop(taken);
}

fn resolve_runtime_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("KNOTE_RUNTIME_DIR") {
        if !env_dir.trim().is_empty() {
            return PathBuf::from(env_dir);
        }
    }
    dirs::data_dir()
        .map(|d| d.join("Knote"))
        .unwrap_or_else(|| PathBuf::from("/tmp/knote-runtime"))
}

fn default_vault_root() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join("Documents/KnoteVault"))
        .unwrap_or_else(|| PathBuf::from("/tmp/knote-vault"))
}

pub fn run() {
    let runtime_dir = resolve_runtime_dir();
    let app_cfg = AppConfigStore::new(runtime_dir.clone()).load().unwrap_or_default();
    let env_vault = std::env::var("KNOTE_VAULT_ROOT").ok();
    let env_vault_active = env_vault.as_deref().is_some_and(|s| !s.trim().is_empty());
    let vault_root = resolve_startup_vault_root(&app_cfg, env_vault.as_deref(), default_vault_root());
    if !vault_root.exists() {
        let _ = std::fs::create_dir_all(&vault_root);
    }
    let http_port = std::env::var("KNOTE_HTTP_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);

    let extra_deny = knote_core::parse_env_path_list("KNOTE_EXTRA_DENY_PATHS");
    let extra_protected = knote_core::parse_env_path_list("KNOTE_PROTECTED_PATHS");

    let host = tauri::async_runtime::block_on(CoreHost::init_with_options(
        vault_root,
        runtime_dir,
        extra_deny,
        extra_protected,
        Arc::new(KeychainSecretStore::new()),
        None,
        !env_vault_active,
    ))
    .expect("failed to initialize Knote CoreHost");

    let host_for_server = host.clone();
    let state = AppState {
        host,
        runtime_handle: Mutex::new(None),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(state)
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            if let Some(window) = app.get_webview_window("main") {
                use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
                let _ = apply_vibrancy(&window, NSVisualEffectMaterial::Sidebar, None, None);
            }

            if let Err(err) = tray::setup_tray(app.handle()) {
                eprintln!("warning: failed to setup menu-bar tray: {err}");
            }
            tray::attach_hide_on_close(app.handle());

            let background_mode = std::env::args().any(|arg| arg == "--background");
            if background_mode {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }

            let handle_app = app.handle().clone();
            let mut event_rx = host_for_server.subscribe_events();
            let event_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match event_rx.recv().await {
                        Ok(evt) => {
                            match &evt {
                                CoreEvent::RecordingLevel { elapsed_sec, .. } => {
                                    tray::update_recording_tray(
                                        &event_app,
                                        RecordingState::Recording,
                                        Some(*elapsed_sec),
                                    );
                                }
                                CoreEvent::RecordingStateChanged { state, .. } => {
                                    tray::update_recording_tray(&event_app, *state, None);
                                }
                                _ => {}
                            }
                            let _ = event_app.emit("knote-core-event", &evt);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            tauri::async_runtime::spawn(async move {
                match host_for_server.start_uds_server_with_port(http_port).await {
                    Ok(rt) => {
                        let st = handle_app.state::<AppState>();
                        if let Ok(mut slot) = st.runtime_handle.lock() {
                            *slot = Some(rt);
                        };
                    }
                    Err(e) => {
                        eprintln!("error: failed to start Knote UDS server: {e}");
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            core_health,
            vault_list_tree,
            vault_read_note,
            vault_write_note_human,
            vault_create_folder,
            vault_create_file_human,
            vault_rename_or_move,
            vault_trash_item,
            vault_reveal_in_finder,
            vault_open_external,
            vault_search,
            vault_get_links,
            vault_resolve_link,
            vault_save_attachment,
            vault_read_asset,
            proposal_list,
            proposal_create,
            proposal_approve,
            proposal_reject,
            project_list,
            project_get,
            space_upsert,
            space_remove,
            space_bind_repo,
            space_unbind_repo,
            space_set_embedded_code_dir,
            space_backfill_sleep,
            project_upsert_binding,
            project_git_summary,
            project_list_repo_tree,
            project_read_repo_file,
            project_pick_repo_folder,
            glossary_list,
            glossary_lookup,
            capture_gitignore_status,
            capture_ensure_gitignore,
            capture_preview_transcript,
            capture_import_transcript,
            capture_recording_status,
            capture_check_permissions,
            capture_recording_start,
            capture_recording_stop,
            capture_list_jobs,
            capture_retry_job,
            capture_set_asr_secret,
            capture_open_privacy_settings,
            memory_index_status,
            memory_reindex,
            memory_related_notes,
            memory_sleep_get,
            memory_sleep_update,
            memory_sleep_run,
            settings_llm_get,
            settings_llm_update,
            settings_memsearch_get,
            settings_memsearch_update,
            settings_vault_get,
            settings_vault_update,
            settings_app_get,
            settings_app_update,
            app_switch_vault,
            app_pick_vault_folder,
            app_prepare_relaunch,
            agent_list_sessions,
            agent_get_session,
            agent_chat_turn
        ])
        .build(tauri::generate_context!())
        .expect("error while building Knote desktop host")
        .run(|app_handle, event| {
            if let RunEvent::Exit = event {
                shutdown_runtime(app_handle);
            }
        });
}
