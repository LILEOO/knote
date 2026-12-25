use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Extension, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use futures_util::stream;
use serde::{Deserialize, Serialize};
use tokio::net::{TcpListener, UnixListener};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tower_http::cors::{AllowOrigin, CorsLayer};
use uuid::Uuid;

use crate::agent::llm::{LlmProviderKind, LlmStatus};
use crate::agent::mcp::handle_mcp_request;
use crate::agent::runtime::{AgentSession, AgentSessionSummary, AgentStreamEvent};
use crate::agent::sleep::{SleepRunReport, SleepState, SleepTrigger, UpdateSleepConfigReq};
use crate::semantic::memsearch::{IndexStatus, MemsearchConfig, ReindexResult, RelatedNoteHit, SearchMode};
use crate::capture::asr::{CaptureJob, CaptureJobStatus};
use crate::capture::audio_host::CaptureMode;
use crate::capture::orchestrator::{
    ImportResult, ImportTranscriptReq, PermissionStatus, RecordingSession, RecordingState,
    RecordingStatus, TranscriptPreview,
};
use crate::error::{CoreError, CoreResult};
use crate::host::{CoreHost, VaultSwitchResult};
use crate::policy::settings::{AppConfig, VaultSettings};
use crate::project::registry::{
    BindRepoReq, GitSummary, ProjectManifest, RepoFileContent, RepoTreeEntry,
    UpsertProjectBindingReq, UpsertSpaceReq,
};
use crate::proposal::types::{
    ApproveResult, CallerRole, CreateProposalReq, GlossaryEntry, Proposal, ProposalStatus,
};
use crate::vault::graph::{LinkGraph, SearchHit};
use crate::vault::service::{GitignoreStatus, MoveOpResult, NoteDocument, TrashOpResult, TreeEntry};
use crate::CoreApp;

pub const RUNTIME_JSON_NAME: &str = "runtime.json";
pub const HUMAN_RUNTIME_JSON_NAME: &str = "human-runtime.json";
pub const SOCKET_FILE_NAME: &str = "knote.sock";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthScope {
    Agent,
    Human,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreEvent {
    Ready { version: String },
    NoteUpdated { path: String, sha256: String },
    VaultChanged,
    ProposalUpdated {
        proposal_id: String,
        status: ProposalStatus,
        pending_count: usize,
    },
    RecordingLevel {
        session_id: String,
        mic_db: f32,
        sys_db: f32,
        elapsed_sec: f64,
    },
    RecordingStateChanged {
        state: RecordingState,
        session: Option<RecordingSession>,
    },
    CaptureJobUpdated {
        job_id: String,
        status: CaptureJobStatus,
        #[serde(skip_serializing_if = "Option::is_none")]
        transcript_path: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        last_error: Option<String>,
    },
    AgentEvent {
        event: AgentStreamEvent,
    },
    SleepStatusChanged {
        state: SleepState,
    },
    VaultSwitched {
        vault_root: String,
        vault_name: String,
        vault_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeInfo {
    pub socket_path: PathBuf,
    pub http_port: u16,
    pub bearer_token: String,
    pub pid: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanRuntimeInfo {
    pub socket_path: PathBuf,
    pub http_port: u16,
    pub human_token: String,
    pub pid: u32,
}

#[derive(Clone)]
struct ServerState {
    host: CoreHost,
    events: broadcast::Sender<CoreEvent>,
    bearer_token: Arc<str>,
    human_token: Arc<str>,
}

impl ServerState {
    fn app(&self) -> CoreApp {
        self.host.active_app()
    }
}

pub struct RuntimeHandle {
    pub info: RuntimeInfo,
    runtime_json_path: PathBuf,
    human_runtime_json_path: PathBuf,
    http_shutdown: Option<oneshot::Sender<()>>,
    uds_shutdown: Option<oneshot::Sender<()>>,
    http_task: Option<JoinHandle<()>>,
    uds_task: Option<JoinHandle<()>>,
    cleaned: bool,
}

impl RuntimeHandle {
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.http_shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.uds_shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.http_task.take() {
            let _ = task.await;
        }
        if let Some(task) = self.uds_task.take() {
            let _ = task.await;
        }
        self.cleanup_files();
    }

    fn cleanup_files(&mut self) {
        if self.cleaned {
            return;
        }
        self.cleaned = true;
        if let Ok(raw) = fs::read_to_string(&self.runtime_json_path) {
            if let Ok(existing) = serde_json::from_str::<RuntimeInfo>(&raw) {
                if existing.pid == std::process::id() {
                    let _ = fs::remove_file(&self.runtime_json_path);
                    let _ = fs::remove_file(&self.info.socket_path);
                }
            }
        }
        if let Ok(raw) = fs::read_to_string(&self.human_runtime_json_path) {
            if let Ok(existing) = serde_json::from_str::<HumanRuntimeInfo>(&raw) {
                if existing.pid == std::process::id() {
                    let _ = fs::remove_file(&self.human_runtime_json_path);
                }
            }
        }
    }
}

impl Drop for RuntimeHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.http_shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(tx) = self.uds_shutdown.take() {
            let _ = tx.send(());
        }
        self.cleanup_files();
    }
}

pub async fn start_server(
    app: &CoreApp,
    runtime_dir: &Path,
    http_port: u16,
) -> CoreResult<RuntimeHandle> {
    let host = CoreHost::from_single_app(app.clone(), runtime_dir.to_path_buf());
    start_host_server(&host, runtime_dir, http_port).await
}

pub async fn start_host_server(
    host: &CoreHost,
    runtime_dir: &Path,
    http_port: u16,
) -> CoreResult<RuntimeHandle> {
    fs::create_dir_all(runtime_dir)?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700));
    }

    let socket_path = runtime_dir.join(SOCKET_FILE_NAME);
    if socket_path.exists() {
        let _ = fs::remove_file(&socket_path);
    }

    let bearer_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let human_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

    let state = ServerState {
        host: host.clone(),
        events: host.events().clone(),
        bearer_token: Arc::from(bearer_token.as_str()),
        human_token: Arc::from(human_token.as_str()),
    };

    let router = build_router(state);

    let tcp_addr = SocketAddr::from(([127, 0, 0, 1], http_port));
    let tcp_listener = TcpListener::bind(tcp_addr).await?;
    let bound_port = tcp_listener.local_addr()?.port();

    let unix_listener = UnixListener::bind(&socket_path).map_err(|e| {
        CoreError::Io(std::io::Error::new(
            e.kind(),
            format!("failed to bind UDS '{}': {e}", socket_path.display()),
        ))
    })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600));
    }

    let info = RuntimeInfo {
        socket_path: socket_path.clone(),
        http_port: bound_port,
        bearer_token,
        pid: std::process::id(),
    };
    let human_info = HumanRuntimeInfo {
        socket_path: socket_path.clone(),
        http_port: bound_port,
        human_token,
        pid: std::process::id(),
    };

    let runtime_json_path = runtime_dir.join(RUNTIME_JSON_NAME);
    let human_runtime_json_path = runtime_dir.join(HUMAN_RUNTIME_JSON_NAME);
    write_json_0600(&runtime_json_path, &info)?;
    write_json_0600(&human_runtime_json_path, &human_info)?;

    let (http_tx, http_rx) = oneshot::channel::<()>();
    let (uds_tx, uds_rx) = oneshot::channel::<()>();

    let http_router = router.clone();
    let http_task = tokio::spawn(async move {
        let _ = axum::serve(tcp_listener, http_router)
            .with_graceful_shutdown(async move {
                let _ = http_rx.await;
            })
            .await;
    });

    let uds_task = tokio::spawn(async move {
        let _ = axum::serve(unix_listener, router)
            .with_graceful_shutdown(async move {
                let _ = uds_rx.await;
            })
            .await;
    });

    Ok(RuntimeHandle {
        info,
        runtime_json_path,
        human_runtime_json_path,
        http_shutdown: Some(http_tx),
        uds_shutdown: Some(uds_tx),
        http_task: Some(http_task),
        uds_task: Some(uds_task),
        cleaned: false,
    })
}

fn write_json_0600<T: Serialize>(path: &Path, info: &T) -> CoreResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| CoreError::Internal("runtime.json has no parent directory".into()))?;
    let tmp_path = parent.join(format!(".runtime.json.tmp.{}", Uuid::new_v4()));
    let payload = serde_json::to_vec_pretty(info)?;

    let res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut file = opts.open(&tmp_path)?;
        file.write_all(&payload)?;
        file.sync_all()?;
        drop(file);
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600))?;
        fs::rename(&tmp_path, path)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    })();

    if let Err(e) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(e));
    }
    Ok(())
}

fn build_router(state: ServerState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(|origin: &HeaderValue, _parts| {
            let Ok(s) = origin.to_str() else {
                return false;
            };
            is_allowed_local_origin(s)
        }))
        .allow_methods([Method::GET, Method::PUT, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            HeaderName::from_static("x-knote-caller"),
        ]);

    let rest_routes = Router::new()
        .route("/api/v1/health", get(health_handler))
        .route("/api/v1/vault/tree", get(vault_tree_handler))
        .route("/api/v1/vault/note", get(vault_read_note_handler))
        .route("/api/v1/vault/note", put(vault_write_note_handler))
        .route("/api/v1/vault/folder", post(vault_create_folder_handler))
        .route("/api/v1/vault/file", post(vault_create_file_handler))
        .route("/api/v1/vault/move", post(vault_move_handler))
        .route("/api/v1/vault/trash", post(vault_trash_handler))
        .route("/api/v1/vault/search", get(vault_search_handler))
        .route("/api/v1/vault/links", get(vault_links_handler))
        .route("/api/v1/vault/resolve", get(vault_resolve_link_handler))
        .route(
            "/api/v1/vault/attachment",
            post(vault_save_attachment_handler).layer(DefaultBodyLimit::max(40 * 1024 * 1024)),
        )
        .route("/api/v1/vault/asset", get(vault_read_asset_handler))
        .route("/api/v1/projects", get(projects_list_handler))
        .route("/api/v1/spaces/upsert", post(spaces_upsert_handler))
        .route("/api/v1/spaces/remove", post(spaces_remove_handler))
        .route("/api/v1/spaces/repos/bind", post(spaces_bind_repo_handler))
        .route("/api/v1/spaces/repos/unbind", post(spaces_unbind_repo_handler))
        .route(
            "/api/v1/spaces/embedded-code-dir",
            post(spaces_set_embedded_code_dir_handler),
        )
        .route(
            "/api/v1/spaces/{id}/backfill-sleep",
            post(spaces_backfill_sleep_handler),
        )
        .route("/api/v1/projects/{id}", get(projects_get_handler))
        .route(
            "/api/v1/projects/{id}/binding",
            put(projects_upsert_binding_handler),
        )
        .route(
            "/api/v1/projects/{id}/git-summary",
            get(projects_git_summary_handler),
        )
        .route(
            "/api/v1/projects/{id}/repo-tree",
            get(projects_repo_tree_handler),
        )
        .route(
            "/api/v1/projects/{id}/repo-file",
            get(projects_repo_file_handler),
        )
        .route("/api/v1/glossary", get(glossary_list_handler))
        .route("/api/v1/glossary/lookup", get(glossary_lookup_handler))
        .route(
            "/api/v1/proposals",
            get(proposals_list_handler).post(proposals_create_handler),
        )
        .route("/api/v1/proposals/{id}", get(proposals_get_handler))
        .route(
            "/api/v1/proposals/{id}/approve",
            post(proposals_approve_handler),
        )
        .route(
            "/api/v1/proposals/{id}/reject",
            post(proposals_reject_handler),
        )
        .route(
            "/api/v1/capture/gitignore",
            get(capture_gitignore_get_handler).post(capture_gitignore_post_handler),
        )
        .route(
            "/api/v1/capture/transcript/preview",
            post(capture_preview_transcript_handler),
        )
        .route(
            "/api/v1/capture/transcript/import",
            post(capture_import_transcript_handler),
        )
        .route(
            "/api/v1/capture/recording/status",
            get(capture_recording_status_handler),
        )
        .route(
            "/api/v1/capture/permissions",
            get(capture_permissions_handler),
        )
        .route(
            "/api/v1/capture/recording/start",
            post(capture_recording_start_handler),
        )
        .route(
            "/api/v1/capture/recording/stop",
            post(capture_recording_stop_handler),
        )
        .route("/api/v1/capture/jobs", get(capture_jobs_list_handler))
        .route(
            "/api/v1/capture/jobs/{id}/retry",
            post(capture_job_retry_handler),
        )
        .route(
            "/api/v1/capture/secrets",
            post(capture_set_secret_handler),
        )
        .route("/api/v1/tools/dispatch", post(tools_dispatch_handler))
        .route("/api/v1/mcp", post(mcp_handler))
        .route("/api/v1/memory/index-status", get(memory_index_status_handler))
        .route("/api/v1/memory/reindex", post(memory_reindex_handler))
        .route("/api/v1/memory/related", get(memory_related_handler))
        .route(
            "/api/v1/memory/sleep",
            get(memory_sleep_get_handler).put(memory_sleep_put_handler),
        )
        .route("/api/v1/memory/sleep/run", post(memory_sleep_run_handler))
        .route(
            "/api/v1/settings/llm",
            get(settings_llm_get_handler).put(settings_llm_put_handler),
        )
        .route(
            "/api/v1/settings/memsearch",
            get(settings_memsearch_get_handler).put(settings_memsearch_put_handler),
        )
        .route(
            "/api/v1/settings/vault",
            get(settings_vault_get_handler).put(settings_vault_put_handler),
        )
        .route(
            "/api/v1/settings/app",
            get(settings_app_get_handler).put(settings_app_put_handler),
        )
        .route("/api/v1/app/switch-vault", post(app_switch_vault_handler))
        .route("/api/v1/agent/sessions", get(agent_sessions_list_handler))
        .route("/api/v1/agent/sessions/{id}", get(agent_session_get_handler))
        .route("/api/v1/agent/chat", post(agent_chat_sse_handler))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_bearer_auth,
        ));

    let ws_routes = Router::new()
        .route("/api/v1/events", get(events_ws_handler))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_bearer_or_query_auth,
        ));

    Router::new()
        .merge(rest_routes)
        .merge(ws_routes)
        .layer(cors)
        .with_state(state)
}

fn is_allowed_local_origin(origin: &str) -> bool {
    origin == "tauri://localhost"
        || origin == "http://tauri.localhost"
        || origin.starts_with("http://localhost:")
        || origin == "http://localhost"
        || origin.starts_with("http://127.0.0.1:")
        || origin == "http://127.0.0.1"
}

fn resolve_token_scope(state: &ServerState, candidate: &str) -> Option<AuthScope> {
    if constant_time_eq(candidate.as_bytes(), state.human_token.as_bytes()) {
        Some(AuthScope::Human)
    } else if constant_time_eq(candidate.as_bytes(), state.bearer_token.as_bytes()) {
        Some(AuthScope::Agent)
    } else {
        None
    }
}

async fn require_bearer_auth(
    State(state): State<ServerState>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Some(scope) = extract_bearer_header(&req).and_then(|tok| resolve_token_scope(&state, tok))
    {
        req.extensions_mut().insert(scope);
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "unauthorized",
                "message": "missing or invalid bearer token"
            })),
        )
            .into_response()
    }
}

fn extract_bearer_header(req: &Request) -> Option<&str> {
    let val = req.headers().get(header::AUTHORIZATION)?.to_str().ok()?;
    val.strip_prefix("Bearer ")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Serialize)]
struct HealthResponse {
    ok: bool,
    pid: u32,
    version: &'static str,
    vault_name: String,
    vault_root: String,
    vault_id: String,
}

async fn health_handler(State(state): State<ServerState>) -> Json<HealthResponse> {
    let info = state.host.active_info();
    Json(HealthResponse {
        ok: true,
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION"),
        vault_name: info.vault_name,
        vault_root: info.vault_root,
        vault_id: info.vault_id,
    })
}

#[derive(Deserialize)]
struct TreeQuery {
    dir: Option<String>,
}

#[derive(Serialize)]
struct TreeResponse {
    entries: Vec<TreeEntry>,
}

async fn vault_tree_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Query(query): Query<TreeQuery>,
) -> Result<Json<TreeResponse>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let entries = state
        .app()
        .vault()
        .list_tree_for_caller(caller, query.dir.as_deref())?;
    Ok(Json(TreeResponse { entries }))
}

#[derive(Deserialize)]
struct ReadNoteQuery {
    path: String,
}

async fn vault_read_note_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Query(query): Query<ReadNoteQuery>,
) -> Result<Json<NoteDocument>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let doc = state.app().vault().read_note_for_caller(caller, &query.path)?;
    Ok(Json(doc))
}

#[derive(Deserialize)]
struct WriteNoteRequest {
    path: String,
    content: String,
    expected_sha256: Option<String>,
}

async fn vault_write_note_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<WriteNoteRequest>,
) -> Result<Json<NoteDocument>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke PUT /api/v1/vault/note".into(),
        )
        .into());
    }
    let app = state.app();
    let doc = app
        .vault()
        .write_note_human(&req.path, &req.content, req.expected_sha256.as_deref())?;
    if let Err(err) = app.graph().index_file(&doc.path) {
        tracing::warn!(path = %doc.path, error = %err, "failed to refresh shadow index after save");
    }
    Ok(Json(doc))
}

#[derive(Deserialize)]
struct CreateFolderRequest {
    path: String,
}

#[derive(Serialize)]
struct CreateFolderResponse {
    path: String,
}

async fn vault_create_folder_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<CreateFolderRequest>,
) -> Result<Json<CreateFolderResponse>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/vault/folder".into(),
        )
        .into());
    }
    let vault = Arc::clone(state.app().vault());
    let path = req.path;
    let created = run_blocking(move || vault.create_folder(&path)).await?;
    Ok(Json(CreateFolderResponse { path: created }))
}

#[derive(Deserialize)]
struct CreateFileRequest {
    path: String,
    #[serde(default)]
    content: String,
}

async fn vault_create_file_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<CreateFileRequest>,
) -> Result<Json<NoteDocument>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/vault/file".into(),
        )
        .into());
    }
    let app = state.app();
    let vault = Arc::clone(app.vault());
    let graph = Arc::clone(app.graph());
    let path = req.path;
    let content = req.content;
    let doc = run_blocking(move || {
        let doc = vault.create_file_human(&path, &content)?;
        if let Err(err) = graph.index_file(&doc.path) {
            tracing::warn!(path = %doc.path, error = %err, "failed to index created file");
        }
        Ok(doc)
    })
    .await?;
    Ok(Json(doc))
}

#[derive(Deserialize)]
struct MoveItemRequest {
    from: String,
    to: String,
}

async fn vault_move_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<MoveItemRequest>,
) -> Result<Json<MoveOpResult>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/vault/move".into(),
        )
        .into());
    }
    let app = state.app();
    let from = req.from;
    let to = req.to;
    let res = run_blocking(move || app.rename_or_move_human(&from, &to)).await?;
    Ok(Json(res))
}

#[derive(Deserialize)]
struct TrashItemRequest {
    path: String,
}

async fn vault_trash_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<TrashItemRequest>,
) -> Result<Json<TrashOpResult>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/vault/trash".into(),
        )
        .into());
    }
    let app = state.app();
    let path = req.path;
    let res = run_blocking(move || app.trash_item_human(&path)).await?;
    Ok(Json(res))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    scope: Option<String>,
    synonyms: Option<String>,
    mode: Option<String>,
    top_k: Option<usize>,
}

#[derive(Serialize)]
struct SearchResponse {
    hits: Vec<SearchHit>,
    mode_used: String,
    degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

async fn vault_search_handler(
    State(state): State<ServerState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, ApiError> {
    let extra: Vec<String> = query
        .synonyms
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let mode = query
        .mode
        .as_deref()
        .unwrap_or("lexical")
        .parse::<SearchMode>()
        .map_err(CoreError::InvalidInput)?;
    let resp = state
        .app()
        .memsearch()
        .search(
            &query.q,
            mode,
            query.scope.as_deref(),
            &extra,
            query.top_k.unwrap_or(50),
        )
        .await?;
    Ok(Json(SearchResponse {
        hits: resp.hits,
        mode_used: resp.mode_used,
        degraded: resp.degraded,
        message: resp.message,
    }))
}

#[derive(Deserialize)]
struct LinksQuery {
    path: String,
}

async fn vault_links_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Query(query): Query<LinksQuery>,
) -> Result<Json<LinkGraph>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let graph = state.app().graph().get_links_for_caller(caller, &query.path)?;
    Ok(Json(graph))
}

#[derive(Deserialize)]
struct ResolveLinkQuery {
    target: String,
    from: Option<String>,
}

#[derive(Serialize)]
struct ResolveLinkResponse {
    resolved_path: Option<String>,
}

async fn vault_resolve_link_handler(
    State(state): State<ServerState>,
    Query(query): Query<ResolveLinkQuery>,
) -> Result<Json<ResolveLinkResponse>, ApiError> {
    let resolved_path = state
        .app()
        .graph()
        .resolve_link(&query.target, query.from.as_deref())?;
    Ok(Json(ResolveLinkResponse { resolved_path }))
}

#[derive(Deserialize)]
struct SaveAttachmentRequest {
    note_path: String,
    filename: String,
    content_base64: String,
}

#[derive(Serialize)]
struct SaveAttachmentResponse {
    path: String,
    embed: String,
}

async fn vault_save_attachment_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<SaveAttachmentRequest>,
) -> Result<Json<SaveAttachmentResponse>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/vault/attachment".into(),
        )
        .into());
    }
    let bytes = BASE64_STANDARD
        .decode(req.content_base64.trim())
        .map_err(|e| CoreError::InvalidInput(format!("invalid base64 attachment payload: {e}")))?;
    let app = state.app();
    let rel_path = app
        .vault()
        .save_pasted_attachment(&req.note_path, &req.filename, &bytes)?;
    if let Err(err) = app.graph().index_file(&rel_path) {
        tracing::warn!(path = %rel_path, error = %err, "failed to index saved attachment");
    }
    let embed = format!("![[{rel_path}]]");
    Ok(Json(SaveAttachmentResponse {
        path: rel_path,
        embed,
    }))
}

#[derive(Deserialize)]
struct ReadAssetQuery {
    path: String,
}

async fn vault_read_asset_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Query(query): Query<ReadAssetQuery>,
) -> Result<Response, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let app = state.app();
    if let Some(range_raw) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        let vault_meta = Arc::clone(app.vault());
        let path_meta = query.path.clone();
        let meta =
            run_blocking(move || vault_meta.inspect_asset_meta_for_caller(caller, &path_meta))
                .await?;
        let total = meta.total_size;
        let Some((start, end)) = parse_single_byte_range(range_raw, total) else {
            let mut res = (StatusCode::RANGE_NOT_SATISFIABLE, Vec::<u8>::new()).into_response();
            if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total}")) {
                res.headers_mut().insert(header::CONTENT_RANGE, val);
            }
            return Ok(res);
        };

        let vault_range = Arc::clone(app.vault());
        let path_range = query.path;
        let ranged = run_blocking(move || {
            vault_range.read_asset_range_for_caller(caller, &path_range, start, end)
        })
        .await?;
        let content_type = HeaderValue::from_str(&ranged.mime_type)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
        let mut res = (StatusCode::PARTIAL_CONTENT, ranged.bytes).into_response();
        let h = res.headers_mut();
        h.insert(header::CONTENT_TYPE, content_type);
        h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        if let Ok(val) = HeaderValue::from_str(&format!(
            "bytes {}-{}/{}",
            ranged.start, ranged.end_inclusive, ranged.total_size
        )) {
            h.insert(header::CONTENT_RANGE, val);
        }
        if let Ok(val) = HeaderValue::from_str(
            &(ranged.end_inclusive - ranged.start + 1).to_string(),
        ) {
            h.insert(header::CONTENT_LENGTH, val);
        }
        h.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Ok(res);
    }

    let vault = Arc::clone(app.vault());
    let path = query.path;
    let asset = run_blocking(move || vault.read_asset_for_caller(caller, &path)).await?;
    let total = asset.bytes.len();
    let content_type = HeaderValue::from_str(&asset.mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    let mut res = (StatusCode::OK, asset.bytes).into_response();
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(val) = HeaderValue::from_str(&total.to_string()) {
        headers.insert(header::CONTENT_LENGTH, val);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    Ok(res)
}

fn parse_single_byte_range(header_val: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header_val.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || total == 0 {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let len = suffix.min(total);
        Some((total - len, total - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        if start >= total {
            return None;
        }
        let end = if end_s.is_empty() {
            total - 1
        } else {
            end_s.parse::<u64>().ok()?.min(total - 1)
        };
        if start > end {
            return None;
        }
        Some((start, end))
    }
}

#[derive(Deserialize)]
struct EventsQuery {
    token: Option<String>,
}

async fn require_bearer_or_query_auth(
    State(state): State<ServerState>,
    Query(query): Query<EventsQuery>,
    mut req: Request,
    next: Next,
) -> Response {
    let scope = extract_bearer_header(&req)
        .and_then(|tok| resolve_token_scope(&state, tok))
        .or_else(|| {
            query
                .token
                .as_deref()
                .and_then(|tok| resolve_token_scope(&state, tok))
        });
    if let Some(s) = scope {
        req.extensions_mut().insert(s);
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "unauthorized",
                "message": "missing or invalid bearer token"
            })),
        )
            .into_response()
    }
}

async fn events_ws_handler(
    State(state): State<ServerState>,
    ws: WebSocketUpgrade,
) -> Response {
    let mut rx = state.events.subscribe();
    ws.on_upgrade(move |mut socket: WebSocket| async move {
        let ready = CoreEvent::Ready {
            version: env!("CARGO_PKG_VERSION").to_string(),
        };
        if let Ok(json) = serde_json::to_string(&ready) {
            if socket.send(Message::Text(json.into())).await.is_err() {
                return;
            }
        }

        loop {
            tokio::select! {
                evt = rx.recv() => {
                    match evt {
                        Ok(event) => {
                            if let Ok(json) = serde_json::to_string(&event) {
                                if socket.send(Message::Text(json.into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                incoming = socket.recv() => {
                    match incoming {
                        Some(Ok(Message::Ping(p))) => {
                            if socket.send(Message::Pong(p)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                        _ => {}
                    }
                }
            }
        }
    })
}

struct ApiError(CoreError);

fn resolve_caller_for_scope(
    scope: AuthScope,
    headers: &HeaderMap,
    human_default: CallerRole,
) -> CoreResult<CallerRole> {
    let requested = match headers.get("x-knote-caller") {
        Some(val) => {
            let s = val.to_str().map_err(|_| {
                CoreError::InvalidInput("invalid X-Knote-Caller header encoding".into())
            })?;
            Some(s.parse::<CallerRole>().map_err(CoreError::InvalidInput)?)
        }
        None => None,
    };

    match scope {
        AuthScope::Agent => match requested {
            Some(CallerRole::HumanUI) => Err(CoreError::AccessDenied(
                "agent-scoped token from runtime.json may not assume HumanUI role".into(),
            )),
            Some(CallerRole::SleepAgent) => Ok(CallerRole::SleepAgent),
            Some(CallerRole::InteractiveAgent) | None => Ok(CallerRole::InteractiveAgent),
        },
        AuthScope::Human => Ok(requested.unwrap_or(human_default)),
    }
}

#[derive(Serialize)]
struct ProjectsListResponse {
    projects: Vec<ProjectManifest>,
}

async fn run_blocking<F, T>(f: F) -> Result<T, ApiError>
where
    F: FnOnce() -> CoreResult<T> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::Internal(format!("blocking task failed: {e}")))?
        .map_err(ApiError::from)
}

async fn projects_list_handler(
    State(state): State<ServerState>,
) -> Result<Json<ProjectsListResponse>, ApiError> {
    let projects_svc = Arc::clone(state.app().projects());
    let projects = run_blocking(move || projects_svc.list()).await?;
    Ok(Json(ProjectsListResponse { projects }))
}

async fn spaces_upsert_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<UpsertSpaceReq>,
) -> Result<Json<ProjectManifest>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/spaces/upsert".into(),
        )
        .into());
    }
    let projects_svc = Arc::clone(state.app().projects());
    let manifest = run_blocking(move || projects_svc.upsert_space(caller, req)).await?;
    Ok(Json(manifest))
}

#[derive(Deserialize)]
struct RemoveSpaceBody {
    space_id: String,
}

async fn spaces_remove_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<RemoveSpaceBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/spaces/remove".into(),
        )
        .into());
    }
    let projects_svc = Arc::clone(state.app().projects());
    let space_id = body.space_id;
    run_blocking(move || projects_svc.remove_space(caller, &space_id)).await?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn spaces_bind_repo_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<BindRepoReq>,
) -> Result<Json<ProjectManifest>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/spaces/repos/bind".into(),
        )
        .into());
    }
    let projects_svc = Arc::clone(state.app().projects());
    let manifest = run_blocking(move || projects_svc.bind_repo(caller, req)).await?;
    Ok(Json(manifest))
}

#[derive(Deserialize)]
struct UnbindRepoBody {
    space_id: String,
    repo_id: String,
}

async fn spaces_unbind_repo_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<UnbindRepoBody>,
) -> Result<Json<ProjectManifest>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/spaces/repos/unbind".into(),
        )
        .into());
    }
    let projects_svc = Arc::clone(state.app().projects());
    let manifest =
        run_blocking(move || projects_svc.unbind_repo(caller, &body.space_id, &body.repo_id))
            .await?;
    Ok(Json(manifest))
}

#[derive(Deserialize)]
struct SetEmbeddedCodeDirBody {
    space_id: String,
    rel_dir: String,
    enabled: bool,
}

async fn spaces_set_embedded_code_dir_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<SetEmbeddedCodeDirBody>,
) -> Result<Json<ProjectManifest>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/spaces/embedded-code-dir".into(),
        )
        .into());
    }
    let projects_svc = Arc::clone(state.app().projects());
    let manifest = run_blocking(move || {
        projects_svc.set_embedded_code_dir(caller, &body.space_id, &body.rel_dir, body.enabled)
    })
    .await?;
    Ok(Json(manifest))
}

#[derive(Deserialize, Default)]
struct BackfillSleepBody {
    #[serde(default)]
    dry_run: bool,
}

async fn spaces_backfill_sleep_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<BackfillSleepBody>>,
) -> Result<Json<SleepRunReport>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may invoke POST /api/v1/spaces/{id}/backfill-sleep".into(),
        )
        .into());
    }
    let dry_run = body.map(|Json(b)| b.dry_run).unwrap_or(false);
    let report = state.app().sleep().backfill_space(&id, dry_run).await?;
    Ok(Json(report))
}

async fn projects_get_handler(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ProjectManifest>, ApiError> {
    let projects_svc = Arc::clone(state.app().projects());
    let manifest = run_blocking(move || projects_svc.get(&id)).await?;
    Ok(Json(manifest))
}

#[derive(Deserialize)]
struct UpsertBindingBody {
    repo_path: PathBuf,
    #[serde(default)]
    allow_source_egress: bool,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    vault_dir: Option<String>,
    #[serde(default)]
    wiki_page: Option<String>,
    #[serde(default)]
    base_sha256: Option<String>,
}

async fn projects_upsert_binding_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<UpsertBindingBody>,
) -> Result<Json<ProjectManifest>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let projects_svc = Arc::clone(state.app().projects());
    let req = UpsertProjectBindingReq {
        project_id: id,
        repo_path: body.repo_path,
        allow_source_egress: body.allow_source_egress,
        display_name: body.display_name,
        vault_dir: body.vault_dir,
        wiki_page: body.wiki_page,
        base_sha256: body.base_sha256,
    };
    let manifest = run_blocking(move || projects_svc.upsert_binding(caller, req)).await?;
    Ok(Json(manifest))
}

#[derive(Deserialize)]
struct GitSummaryQuery {
    repo_id: Option<String>,
    since: Option<String>,
}

async fn projects_git_summary_handler(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<GitSummaryQuery>,
) -> Result<Json<GitSummary>, ApiError> {
    let projects_svc = Arc::clone(state.app().projects());
    let repo_id = query.repo_id;
    let since = query.since;
    let summary =
        run_blocking(move || projects_svc.git_summary(&id, repo_id.as_deref(), since.as_deref()))
            .await?;
    Ok(Json(summary))
}

#[derive(Deserialize)]
struct RepoTreeQuery {
    repo_id: Option<String>,
    dir: Option<String>,
}

#[derive(Serialize)]
struct RepoTreeResponse {
    entries: Vec<RepoTreeEntry>,
}

async fn projects_repo_tree_handler(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RepoTreeQuery>,
) -> Result<Json<RepoTreeResponse>, ApiError> {
    let projects_svc = Arc::clone(state.app().projects());
    let repo_id = query.repo_id;
    let dir = query.dir;
    let entries =
        run_blocking(move || projects_svc.list_repo_tree(&id, repo_id.as_deref(), dir.as_deref()))
            .await?;
    Ok(Json(RepoTreeResponse { entries }))
}

#[derive(Deserialize)]
struct RepoFileQuery {
    repo_id: Option<String>,
    path: String,
}

async fn projects_repo_file_handler(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<RepoFileQuery>,
) -> Result<Json<RepoFileContent>, ApiError> {
    let projects_svc = Arc::clone(state.app().projects());
    let repo_id = query.repo_id;
    let path = query.path;
    let content =
        run_blocking(move || projects_svc.read_repo_file(&id, repo_id.as_deref(), &path)).await?;
    Ok(Json(content))
}

#[derive(Deserialize)]
struct GlossaryQuery {
    project_id: Option<String>,
}

#[derive(Serialize)]
struct GlossaryListResponse {
    entries: Vec<GlossaryEntry>,
    sha256: Option<String>,
}

async fn glossary_list_handler(
    State(state): State<ServerState>,
    Query(query): Query<GlossaryQuery>,
) -> Result<Json<GlossaryListResponse>, ApiError> {
    let app = state.app();
    let (file, sha256) = app.glossary().load_file()?;
    let entries = match query.project_id.as_deref() {
        Some(pid) if !pid.trim().is_empty() => app.glossary().list(Some(pid))?,
        _ => file.entries,
    };
    Ok(Json(GlossaryListResponse { entries, sha256 }))
}

#[derive(Deserialize)]
struct GlossaryLookupQuery {
    text: String,
}

#[derive(Serialize)]
struct GlossaryLookupResponse {
    matches: Vec<GlossaryEntry>,
}

async fn glossary_lookup_handler(
    State(state): State<ServerState>,
    Query(query): Query<GlossaryLookupQuery>,
) -> Result<Json<GlossaryLookupResponse>, ApiError> {
    let matches = state.app().glossary().lookup(&query.text)?;
    Ok(Json(GlossaryLookupResponse { matches }))
}

#[derive(Deserialize)]
struct ProposalsQuery {
    status: Option<String>,
}

#[derive(Serialize)]
struct ProposalsListResponse {
    proposals: Vec<Proposal>,
    pending_count: usize,
}

async fn proposals_list_handler(
    State(state): State<ServerState>,
    Query(query): Query<ProposalsQuery>,
) -> Result<Json<ProposalsListResponse>, ApiError> {
    let status = match query.status.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            Some(raw.parse::<ProposalStatus>().map_err(CoreError::InvalidInput)?)
        }
        _ => None,
    };
    let app = state.app();
    let proposals = app.proposals().list(status)?;
    let pending_count = app.proposals().pending_count()?;
    Ok(Json(ProposalsListResponse {
        proposals,
        pending_count,
    }))
}

async fn proposals_get_handler(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Proposal>, ApiError> {
    Ok(Json(state.app().proposals().get(&id)?))
}

async fn proposals_create_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<CreateProposalReq>,
) -> Result<(StatusCode, Json<Proposal>), ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let created = state.app().proposals().create(caller, req)?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn proposals_approve_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ApproveResult>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let result = state.app().proposals().approve(caller, &id)?;
    Ok(Json(result))
}

#[derive(Deserialize, Default)]
struct RejectProposalRequest {
    reason: Option<String>,
}

async fn proposals_reject_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<RejectProposalRequest>>,
) -> Result<Json<Proposal>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    let reason = body.and_then(|Json(b)| b.reason);
    let updated = state.app().proposals().reject(caller, &id, reason)?;
    Ok(Json(updated))
}

#[derive(Deserialize)]
struct ToolDispatchRequest {
    tool: String,
    #[serde(default)]
    args: serde_json::Value,
}

async fn capture_gitignore_get_handler(
    State(state): State<ServerState>,
) -> Result<Json<GitignoreStatus>, ApiError> {
    let vault = Arc::clone(state.app().vault());
    let status = run_blocking(move || vault.ensure_audio_gitignore(false)).await?;
    Ok(Json(status))
}

#[derive(Deserialize)]
struct GitignoreConfirmBody {
    confirm: bool,
}

async fn capture_gitignore_post_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<GitignoreConfirmBody>,
) -> Result<Json<GitignoreStatus>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update .gitignore".into(),
        )
        .into());
    }
    let vault = Arc::clone(state.app().vault());
    let confirm = body.confirm;
    let status = run_blocking(move || vault.ensure_audio_gitignore(confirm)).await?;
    Ok(Json(status))
}

async fn capture_preview_transcript_handler(
    State(state): State<ServerState>,
    Json(req): Json<ImportTranscriptReq>,
) -> Result<Json<TranscriptPreview>, ApiError> {
    let capture = Arc::clone(state.app().capture());
    let preview = run_blocking(move || capture.preview_transcript(&req)).await?;
    Ok(Json(preview))
}

async fn capture_import_transcript_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<ImportTranscriptReq>,
) -> Result<(StatusCode, Json<ImportResult>), ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(
            "SleepAgent may only write via proposal.create".into(),
        )
        .into());
    }
    let capture = Arc::clone(state.app().capture());
    let result = run_blocking(move || capture.import_transcript(req)).await?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn capture_recording_status_handler(
    State(state): State<ServerState>,
) -> Json<RecordingStatus> {
    Json(state.app().capture().recording_status())
}

async fn capture_permissions_handler(
    State(state): State<ServerState>,
) -> Result<Json<PermissionStatus>, ApiError> {
    Ok(Json(state.app().capture().check_permissions().await?))
}

fn default_capture_mode() -> CaptureMode {
    CaptureMode::Both
}

#[derive(Deserialize)]
struct RecordingStartBody {
    project_id: String,
    #[serde(default = "default_capture_mode")]
    mode: CaptureMode,
}

async fn capture_recording_start_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<RecordingStartBody>,
) -> Result<Json<RecordingSession>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(
            "SleepAgent may not start recording".into(),
        )
        .into());
    }
    let session = state
        .app()
        .capture()
        .start_recording(&body.project_id, body.mode)
        .await?;
    Ok(Json(session))
}

#[derive(Deserialize)]
struct RecordingStopBody {
    session_id: String,
    #[serde(default)]
    provider: Option<String>,
}

async fn capture_recording_stop_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<RecordingStopBody>,
) -> Result<Json<CaptureJob>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(
            "SleepAgent may not stop recording".into(),
        )
        .into());
    }
    let job = state
        .app()
        .capture()
        .stop_and_transcribe(&body.session_id, body.provider.as_deref())
        .await?;
    Ok(Json(job))
}

#[derive(Serialize)]
struct CaptureJobsResponse {
    jobs: Vec<CaptureJob>,
}

async fn capture_jobs_list_handler(
    State(state): State<ServerState>,
) -> Result<Json<CaptureJobsResponse>, ApiError> {
    let jobs = state.app().capture().list_jobs()?;
    Ok(Json(CaptureJobsResponse { jobs }))
}

#[derive(Deserialize, Default)]
struct RetryJobBody {
    #[serde(default)]
    provider: Option<String>,
}

async fn capture_job_retry_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<RetryJobBody>>,
) -> Result<Json<CaptureJob>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(
            "SleepAgent may not retry transcription jobs".into(),
        )
        .into());
    }
    let provider = body.and_then(|Json(b)| b.provider);
    let job = state
        .app()
        .capture()
        .retry_job(&id, provider.as_deref())
        .await?;
    Ok(Json(job))
}

#[derive(Deserialize)]
struct SetAsrSecretBody {
    provider: String,
    api_key: String,
    #[serde(default)]
    app_id: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
}

async fn capture_set_secret_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<SetAsrSecretBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update ASR credentials".into(),
        )
        .into());
    }
    state.app().capture().set_asr_secret(
        &body.provider,
        &body.api_key,
        body.app_id.as_deref(),
        body.base_url.as_deref(),
    )?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

async fn tools_dispatch_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<ToolDispatchRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    // External HTTP/UDS tool dispatch may never escalate to HumanUI regardless of token.
    if caller == CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "HumanUI role is not allowed on /api/v1/tools/dispatch".into(),
        )
        .into());
    }
    let result = state
        .app()
        .tools()
        .dispatch_async(caller, &req.tool, req.args)
        .await?;
    Ok(Json(result))
}

async fn mcp_handler(
    State(state): State<ServerState>,
    Json(body): Json<serde_json::Value>,
) -> Response {
    // MCP endpoint strictly executes under CallerRole::InteractiveAgent inside handle_mcp_request.
    let app = state.app();
    match handle_mcp_request(&app, body).await {
        Some(resp) => (StatusCode::OK, Json(resp)).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn memory_index_status_handler(
    State(state): State<ServerState>,
) -> Json<IndexStatus> {
    Json(state.app().memsearch().status().await)
}

#[derive(Deserialize, Default)]
struct ReindexBody {
    #[serde(default)]
    force: bool,
}

async fn memory_reindex_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    body: Option<Json<ReindexBody>>,
) -> Result<Json<ReindexResult>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied("SleepAgent may not trigger reindex".into()).into());
    }
    let force = body.map(|Json(b)| b.force).unwrap_or(false);
    Ok(Json(state.app().memsearch().reindex(force).await?))
}

#[derive(Deserialize)]
struct RelatedQuery {
    path: String,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct RelatedResponse {
    hits: Vec<RelatedNoteHit>,
    degraded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

async fn memory_related_handler(
    State(state): State<ServerState>,
    Query(query): Query<RelatedQuery>,
) -> Result<Json<RelatedResponse>, ApiError> {
    let (hits, degraded, message) = state
        .app()
        .memsearch()
        .related_notes(&query.path, query.limit.unwrap_or(6).clamp(1, 20))
        .await?;
    Ok(Json(RelatedResponse {
        hits,
        degraded,
        message,
    }))
}

async fn memory_sleep_get_handler(State(state): State<ServerState>) -> Json<SleepState> {
    Json(state.app().sleep().get_state())
}

async fn memory_sleep_put_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(req): Json<UpdateSleepConfigReq>,
) -> Result<Json<SleepState>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update sleep schedule".into(),
        )
        .into());
    }
    Ok(Json(state.app().sleep().update_config(req)?))
}

#[derive(Deserialize, Default)]
struct SleepRunBody {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

async fn memory_sleep_run_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    body: Option<Json<SleepRunBody>>,
) -> Result<Json<SleepRunReport>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(
            "SleepAgent may not recursively invoke sleep_run".into(),
        )
        .into());
    }
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let report = state
        .app()
        .sleep()
        .run_once(req.scope.as_deref(), req.dry_run, SleepTrigger::Manual)
        .await?;
    Ok(Json(report))
}

async fn settings_llm_get_handler(State(state): State<ServerState>) -> Json<LlmStatus> {
    Json(state.app().llm().status())
}

#[derive(Deserialize, Default)]
struct UpdateLlmSettingsBody {
    #[serde(default)]
    active_provider: Option<LlmProviderKind>,
    #[serde(default)]
    openai_base_url: Option<String>,
    #[serde(default)]
    openai_model: Option<String>,
    #[serde(default)]
    gemini_base_url: Option<String>,
    #[serde(default)]
    gemini_model: Option<String>,
    #[serde(default)]
    openai_api_key: Option<String>,
    #[serde(default)]
    gemini_api_key: Option<String>,
}

async fn settings_llm_put_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<UpdateLlmSettingsBody>,
) -> Result<Json<LlmStatus>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update LLM settings".into(),
        )
        .into());
    }
    let status = state.app().llm().update_config(
        body.active_provider,
        body.openai_base_url,
        body.openai_model,
        body.gemini_base_url,
        body.gemini_model,
        body.openai_api_key,
        body.gemini_api_key,
    )?;
    Ok(Json(status))
}

async fn settings_memsearch_get_handler(
    State(state): State<ServerState>,
) -> Json<MemsearchConfig> {
    Json(state.app().memsearch().get_config())
}

#[derive(Deserialize, Default)]
struct UpdateMemsearchBody {
    #[serde(default)]
    binary_path: Option<PathBuf>,
}

async fn settings_memsearch_put_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<UpdateMemsearchBody>,
) -> Result<Json<IndexStatus>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update memsearch settings".into(),
        )
        .into());
    }
    let app = state.app();
    app.memsearch().set_binary_path(body.binary_path)?;
    Ok(Json(app.memsearch().status().await))
}

async fn settings_vault_get_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
) -> Result<Json<VaultSettings>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may read vault settings".into(),
        )
        .into());
    }
    Ok(Json(state.app().settings().load()?))
}

async fn settings_vault_put_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<VaultSettings>,
) -> Result<Json<VaultSettings>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update vault settings".into(),
        )
        .into());
    }
    let app = state.app();
    let updated = run_blocking(move || app.update_vault_settings_human(body)).await?;
    Ok(Json(updated))
}

async fn settings_app_get_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
) -> Result<Json<AppConfig>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may read app settings".into(),
        )
        .into());
    }
    let mut cfg = state.host.app_config().load()?;
    if cfg.active_vault_root.is_none() {
        cfg.active_vault_root = Some(state.host.active_info().vault_root);
    }
    Ok(Json(cfg))
}

#[derive(Deserialize)]
struct UpdateAppSettingsBody {
    ui_preferences: serde_json::Value,
}

async fn settings_app_put_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<UpdateAppSettingsBody>,
) -> Result<Json<AppConfig>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may update app settings".into(),
        )
        .into());
    }
    let updated = state
        .host
        .app_config()
        .update_preferences(caller, body.ui_preferences)?;
    Ok(Json(updated))
}

#[derive(Deserialize)]
struct SwitchVaultBody {
    vault_root: PathBuf,
}

async fn app_switch_vault_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<SwitchVaultBody>,
) -> Result<Json<VaultSwitchResult>, ApiError> {
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::HumanUI)?;
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(
            "only HumanUI token may switch vault".into(),
        )
        .into());
    }
    let res = state.host.switch_vault(body.vault_root).await?;
    Ok(Json(res))
}

#[derive(Serialize)]
struct AgentSessionsResponse {
    sessions: Vec<AgentSessionSummary>,
}

async fn agent_sessions_list_handler(
    State(state): State<ServerState>,
) -> Result<Json<AgentSessionsResponse>, ApiError> {
    let sessions = state.app().agent().list_sessions()?;
    Ok(Json(AgentSessionsResponse { sessions }))
}

async fn agent_session_get_handler(
    State(state): State<ServerState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentSession>, ApiError> {
    Ok(Json(state.app().agent().get_session(&id)?))
}

#[derive(Deserialize)]
struct AgentChatBody {
    session_id: String,
    prompt: String,
    #[serde(default)]
    explicit_refs: Vec<String>,
}

async fn agent_chat_sse_handler(
    State(state): State<ServerState>,
    Extension(scope): Extension<AuthScope>,
    headers: HeaderMap,
    Json(body): Json<AgentChatBody>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<SseEvent, std::convert::Infallible>>>, ApiError>
{
    let caller = resolve_caller_for_scope(scope, &headers, CallerRole::InteractiveAgent)?;
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(
            "SleepAgent may not access interactive chat".into(),
        )
        .into());
    }
    // Always run built-in Agent under CallerRole::InteractiveAgent (even from HumanUI token).
    let (tx, rx) = mpsc::channel::<AgentStreamEvent>(64);
    let agent = Arc::clone(state.app().agent());
    let session_id = body.session_id;
    let prompt = body.prompt;
    let explicit_refs = body.explicit_refs;

    tokio::spawn(async move {
        let _ = agent
            .run_turn_streaming(
                &session_id,
                &prompt,
                &explicit_refs,
                CallerRole::InteractiveAgent,
                None,
                tx,
            )
            .await;
    });

    let event_stream = stream::unfold(rx, |mut rx| async move {
        let evt = rx.recv().await?;
        let data = serde_json::to_string(&evt).unwrap_or_else(|_| "{}".into());
        Some((Ok(SseEvent::default().data(data)), rx))
    });

    Ok(Sse::new(event_stream).keep_alive(KeepAlive::default()))
}

impl From<CoreError> for ApiError {
    fn from(value: CoreError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let payload = self.0.to_payload();
        let status =
            StatusCode::from_u16(payload.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (
            status,
            Json(serde_json::json!({
                "status": payload.status,
                "code": payload.code,
                "error": payload.code,
                "message": payload.message,
            })),
        )
            .into_response()
    }
}
