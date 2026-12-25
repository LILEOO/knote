use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{broadcast, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::capture::asr::{
    AsrProvider, CaptureJob, CaptureJobRunner, CaptureJobStatus, CaptureJobStore,
    GeminiAsrProvider, OpenAiCompatibleWhisperProvider, VolcengineStreamingAsrProvider,
};
use crate::capture::audio_host::{
    resolve_helper_binary, AudioCaptureHost, AudioEvent, CaptureMode, PermissionState,
};
use crate::capture::doubao::{
    clean_doubao_transcript, current_utc_stamp, DoubaoCleanOptions, GlossaryHint,
};
use crate::capture::slicer::MAX_CHUNK_SEC;
use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::project::glossary::GlossaryService;
use crate::secrets::keychain::SecretStore;
use crate::server::uds::CoreEvent;
use crate::vault::graph::MarkdownGraphEngine;
use crate::vault::service::{atomic_write_bytes, GitignoreStatus, VaultService};

pub const IMPORT_CACHE_DIR_NAME: &str = "import-cache";
pub const CAPTURE_JOBS_DIR_NAME: &str = "capture-jobs";
pub const IMPORT_CACHE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
pub const FLAT_PLACEMENT_MAX_FILES: usize = 5;
pub const AUDIO_SUBFOLDER_NAME: &str = "录音";

pub const SECRET_KEY_GEMINI_ASR: &str = "asr.gemini.api_key";
pub const SECRET_KEY_OPENAI_ASR: &str = "asr.openai.api_key";
pub const SECRET_KEY_OPENAI_ASR_BASE_URL: &str = "asr.openai.base_url";
pub const SECRET_KEY_VOLCENGINE_ASR: &str = "asr.volcengine.api_key";
pub const SECRET_KEY_VOLCENGINE_APP_ID: &str = "asr.volcengine.app_id";

pub type RecordingMode = CaptureMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingState {
    Idle,
    Recording,
    Stopping,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecordingSession {
    pub session_id: String,
    pub project_id: String,
    pub mode: CaptureMode,
    pub audio_rel_path: String,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AsrProviderStatus {
    pub id: String,
    pub label: String,
    pub configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecordingStatus {
    pub state: RecordingState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<RecordingSession>,
    pub active_job_count: usize,
    pub helper_available: bool,
    pub asr_providers: Vec<AsrProviderStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionStatus {
    pub mic: PermissionState,
    pub system_audio: PermissionState,
    pub helper_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportTranscriptReq {
    pub project_id: String,
    pub raw_text: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub apply_glossary: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranscriptPreview {
    pub suggested_title: String,
    pub target_rel_path: String,
    pub placement_in_subfolder: bool,
    pub cleaned_markdown: String,
    pub removed_duplicates: usize,
    pub block_count: usize,
    pub glossary_hints: Vec<GlossaryHint>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportResult {
    pub path: String,
    pub cache_id: String,
    pub suggested_title: String,
    pub placement_in_subfolder: bool,
    pub removed_duplicates: usize,
    pub block_count: usize,
    pub glossary_hints: Vec<GlossaryHint>,
    pub content: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CaptureDirPlacement {
    pub dir_rel: String,
    pub flat: bool,
    pub existing_file_count: usize,
}

pub trait AsrProviderFactory: Send + Sync {
    fn build(&self, provider: Option<&str>) -> CoreResult<Arc<dyn AsrProvider>>;
    fn configured_providers(&self) -> Vec<AsrProviderStatus>;
}

pub struct SecretStoreAsrFactory {
    secrets: Arc<dyn SecretStore>,
}

impl SecretStoreAsrFactory {
    pub fn new(secrets: Arc<dyn SecretStore>) -> Self {
        Self { secrets }
    }

    fn key_present(&self, key: &str) -> bool {
        self.secrets
            .get(key)
            .ok()
            .flatten()
            .is_some_and(|v| !v.trim().is_empty())
    }
}

impl AsrProviderFactory for SecretStoreAsrFactory {
    fn build(&self, provider: Option<&str>) -> CoreResult<Arc<dyn AsrProvider>> {
        let requested = provider
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());

        let selected = match requested.as_deref() {
            Some(p) => p.to_string(),
            None => {
                if self.key_present(SECRET_KEY_GEMINI_ASR) {
                    "gemini".to_string()
                } else if self.key_present(SECRET_KEY_OPENAI_ASR) {
                    "openai_whisper".to_string()
                } else if self.key_present(SECRET_KEY_VOLCENGINE_ASR) {
                    "volcengine".to_string()
                } else {
                    return Err(CoreError::InvalidInput(
                        "未配置 BYOK ASR API Key（请先在录音面板填写 Gemini / OpenAI Whisper / 火山引擎 API Key）".into(),
                    ));
                }
            }
        };

        match selected.as_str() {
            "gemini" => {
                let key = self
                    .secrets
                    .get(SECRET_KEY_GEMINI_ASR)?
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| {
                        CoreError::InvalidInput("Gemini ASR API Key 尚未配置".into())
                    })?;
                Ok(Arc::new(GeminiAsrProvider::new(key)))
            }
            "openai" | "openai_whisper" | "whisper" => {
                let key = self
                    .secrets
                    .get(SECRET_KEY_OPENAI_ASR)?
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| {
                        CoreError::InvalidInput("OpenAI / Groq Whisper API Key 尚未配置".into())
                    })?;
                let mut provider = OpenAiCompatibleWhisperProvider::new(key);
                if let Some(base_url) = self
                    .secrets
                    .get(SECRET_KEY_OPENAI_ASR_BASE_URL)
                    .ok()
                    .flatten()
                    .filter(|v| !v.trim().is_empty())
                {
                    provider = provider.with_base_url(base_url);
                }
                Ok(Arc::new(provider))
            }
            "volcengine" | "doubao" => {
                let key = self
                    .secrets
                    .get(SECRET_KEY_VOLCENGINE_ASR)?
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| {
                        CoreError::InvalidInput("火山引擎 / 豆包 ASR API Key 尚未配置".into())
                    })?;
                let app_id = self
                    .secrets
                    .get(SECRET_KEY_VOLCENGINE_APP_ID)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                if app_id.trim().is_empty() {
                    Ok(Arc::new(VolcengineStreamingAsrProvider::with_api_key(key)))
                } else {
                    Ok(Arc::new(VolcengineStreamingAsrProvider::new(app_id, key)))
                }
            }
            other => Err(CoreError::InvalidInput(format!(
                "unsupported ASR provider: {other}"
            ))),
        }
    }

    fn configured_providers(&self) -> Vec<AsrProviderStatus> {
        vec![
            AsrProviderStatus {
                id: "gemini".to_string(),
                label: "Google Gemini 音频".to_string(),
                configured: self.key_present(SECRET_KEY_GEMINI_ASR),
            },
            AsrProviderStatus {
                id: "openai_whisper".to_string(),
                label: "OpenAI / Groq Whisper".to_string(),
                configured: self.key_present(SECRET_KEY_OPENAI_ASR),
            },
            AsrProviderStatus {
                id: "volcengine".to_string(),
                label: "火山引擎 / 豆包直传".to_string(),
                configured: self.key_present(SECRET_KEY_VOLCENGINE_ASR),
            },
        ]
    }
}

struct ActiveRecording {
    session: RecordingSession,
    audio_abs_path: PathBuf,
    host: AudioCaptureHost,
    event_task: JoinHandle<()>,
}

#[derive(Clone)]
struct RecordingSnapshot {
    state: RecordingState,
    session: Option<RecordingSession>,
}

pub struct CaptureOrchestrator {
    guard: Arc<PathGuard>,
    vault: Arc<VaultService>,
    graph: Arc<MarkdownGraphEngine>,
    glossary: Arc<GlossaryService>,
    events: broadcast::Sender<CoreEvent>,
    runtime_dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
    helper_binary: Option<PathBuf>,
    embedded_index: Option<Arc<EmbeddedRepoIndex>>,
    asr_factory: Arc<dyn AsrProviderFactory>,
    snapshot: Arc<StdMutex<RecordingSnapshot>>,
    active: Arc<AsyncMutex<Option<ActiveRecording>>>,
}

impl CaptureOrchestrator {
    pub fn new(
        guard: Arc<PathGuard>,
        vault: Arc<VaultService>,
        graph: Arc<MarkdownGraphEngine>,
        glossary: Arc<GlossaryService>,
        events: broadcast::Sender<CoreEvent>,
        runtime_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        let asr_factory: Arc<dyn AsrProviderFactory> =
            Arc::new(SecretStoreAsrFactory::new(Arc::clone(&secrets)));
        Self {
            guard,
            vault,
            graph,
            glossary,
            events,
            runtime_dir,
            secrets,
            helper_binary: None,
            embedded_index: None,
            asr_factory,
            snapshot: Arc::new(StdMutex::new(RecordingSnapshot {
                state: RecordingState::Idle,
                session: None,
            })),
            active: Arc::new(AsyncMutex::new(None)),
        }
    }

    pub fn with_helper_binary(mut self, path: PathBuf) -> Self {
        self.helper_binary = Some(path);
        self
    }

    pub fn with_embedded_index(mut self, embedded_index: Arc<EmbeddedRepoIndex>) -> Self {
        self.embedded_index = Some(embedded_index);
        self
    }

    pub fn with_asr_factory(mut self, factory: Arc<dyn AsrProviderFactory>) -> Self {
        self.asr_factory = factory;
        self
    }

    pub fn import_cache_dir(&self) -> PathBuf {
        self.runtime_dir.join(IMPORT_CACHE_DIR_NAME)
    }

    pub fn jobs_store(&self) -> CaptureJobStore {
        CaptureJobStore::new(self.runtime_dir.join(CAPTURE_JOBS_DIR_NAME))
    }

    pub fn set_asr_secret(
        &self,
        provider: &str,
        api_key: &str,
        app_id: Option<&str>,
        base_url: Option<&str>,
    ) -> CoreResult<()> {
        let trimmed = api_key.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput("API Key 不能为空".into()));
        }
        match provider.trim().to_ascii_lowercase().as_str() {
            "gemini" => self.secrets.set(SECRET_KEY_GEMINI_ASR, trimmed),
            "openai" | "openai_whisper" | "whisper" => {
                self.secrets.set(SECRET_KEY_OPENAI_ASR, trimmed)?;
                if let Some(url) = base_url.map(str::trim) {
                    if url.is_empty() {
                        let _ = self.secrets.delete(SECRET_KEY_OPENAI_ASR_BASE_URL);
                    } else {
                        self.secrets.set(SECRET_KEY_OPENAI_ASR_BASE_URL, url)?;
                    }
                }
                Ok(())
            }
            "volcengine" | "doubao" => {
                self.secrets.set(SECRET_KEY_VOLCENGINE_ASR, trimmed)?;
                if let Some(id) = app_id.map(str::trim).filter(|s| !s.is_empty()) {
                    self.secrets.set(SECRET_KEY_VOLCENGINE_APP_ID, id)?;
                }
                Ok(())
            }
            other => Err(CoreError::InvalidInput(format!(
                "unsupported ASR provider: {other}"
            ))),
        }
    }

    /// Counts non-hidden files directly in `<project_dir>`:
    /// `<= 5` keeps audio & transcript flat; `> 5` places them under `<project_dir>/录音/`.
    pub fn resolve_capture_dir(&self, project_id: &str) -> CoreResult<CaptureDirPlacement> {
        let clean_project = sanitize_project_rel(project_id)?;
        let abs_dir = self
            .guard
            .resolve_vault_path(&clean_project, AccessMode::WriteAgent)?;
        let canonical_project = self.guard.relative_path(&abs_dir)?;
        if is_restricted_capture_root(&canonical_project) {
            return Err(CoreError::AccessDenied(format!(
                "capture target '{canonical_project}' is restricted"
            )));
        }
        if self
            .embedded_index
            .as_ref()
            .is_some_and(|idx| idx.is_embedded_repo_path(&canonical_project))
        {
            return Err(CoreError::AccessDenied(format!(
                "capture target '{canonical_project}' is inside an embedded code repository"
            )));
        }

        let mut file_count = 0usize;
        if abs_dir.is_dir() {
            for entry in fs::read_dir(&abs_dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                if entry.file_type().map(|ft| ft.is_file()).unwrap_or(false) {
                    file_count += 1;
                }
            }
        }

        if file_count <= FLAT_PLACEMENT_MAX_FILES {
            Ok(CaptureDirPlacement {
                dir_rel: canonical_project,
                flat: true,
                existing_file_count: file_count,
            })
        } else {
            let sub = format!("{canonical_project}/{AUDIO_SUBFOLDER_NAME}");
            let sub_abs = self.guard.resolve_vault_path(&sub, AccessMode::WriteAgent)?;
            let canonical_sub = self.guard.relative_path(&sub_abs)?;
            if self
                .embedded_index
                .as_ref()
                .is_some_and(|idx| idx.is_embedded_repo_path(&canonical_sub))
            {
                return Err(CoreError::AccessDenied(format!(
                    "capture target '{canonical_sub}' is inside an embedded code repository"
                )));
            }
            Ok(CaptureDirPlacement {
                dir_rel: canonical_sub,
                flat: false,
                existing_file_count: file_count,
            })
        }
    }

    /// Pure preview (zero disk writes): cleans raw Doubao/Yuanbao transcript and returns target path.
    pub fn preview_transcript(&self, req: &ImportTranscriptReq) -> CoreResult<TranscriptPreview> {
        if req.raw_text.trim().is_empty() {
            return Err(CoreError::InvalidInput("转写文本不能为空".into()));
        }
        let placement = self.resolve_capture_dir(&req.project_id)?;
        let cleaned = clean_doubao_transcript(
            &req.raw_text,
            &self.glossary,
            &DoubaoCleanOptions {
                title: req.title.clone(),
                apply_glossary: req.apply_glossary.unwrap_or(true),
                project_id: Some(req.project_id.clone()),
            },
        )?;
        let filename = sanitize_note_filename(&cleaned.suggested_title);
        let target_rel_path = self.pick_unique_rel_path(&placement.dir_rel, &filename, "md")?;

        Ok(TranscriptPreview {
            suggested_title: cleaned.suggested_title,
            target_rel_path,
            placement_in_subfolder: !placement.flat,
            cleaned_markdown: cleaned.markdown,
            removed_duplicates: cleaned.removed_duplicates,
            block_count: cleaned.block_count,
            glossary_hints: cleaned.glossary_hints,
        })
    }

    /// Commits a cleaned Doubao/Yuanbao transcript:
    /// 1. Purges `import-cache/` entries older than 7 days.
    /// 2. Persists raw paste to `<runtime_dir>/import-cache/<id>.txt` (`0600`).
    /// 3. Writes ONLY 1 clean `.md` into the resolved project directory (never overwrites).
    pub fn import_transcript(&self, req: ImportTranscriptReq) -> CoreResult<ImportResult> {
        if req.raw_text.trim().is_empty() {
            return Err(CoreError::InvalidInput("转写文本不能为空".into()));
        }
        let placement = self.resolve_capture_dir(&req.project_id)?;
        let cleaned = clean_doubao_transcript(
            &req.raw_text,
            &self.glossary,
            &DoubaoCleanOptions {
                title: req.title.clone(),
                apply_glossary: req.apply_glossary.unwrap_or(true),
                project_id: Some(req.project_id.clone()),
            },
        )?;

        let cache_id = Uuid::new_v4().to_string();
        self.purge_expired_import_cache()?;
        self.write_import_cache(&cache_id, &req.raw_text)?;

        let filename = sanitize_note_filename(&cleaned.suggested_title);
        let target_rel = self.pick_unique_rel_path(&placement.dir_rel, &filename, "md")?;
        let doc = self
            .vault
            .create_note_additive(&target_rel, &cleaned.markdown)?;

        if let Err(err) = self.graph.index_file(&doc.path) {
            tracing::warn!(path = %doc.path, error = %err, "failed to index imported transcript");
        }

        Ok(ImportResult {
            path: doc.path,
            cache_id,
            suggested_title: cleaned.suggested_title,
            placement_in_subfolder: !placement.flat,
            removed_duplicates: cleaned.removed_duplicates,
            block_count: cleaned.block_count,
            glossary_hints: cleaned.glossary_hints,
            content: doc.content,
            sha256: doc.sha256,
        })
    }

    pub fn recording_status(&self) -> RecordingStatus {
        let snap = self
            .snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or(RecordingSnapshot {
                state: RecordingState::Idle,
                session: None,
            });
        let active_job_count = self
            .jobs_store()
            .list()
            .map(|jobs| {
                jobs.into_iter()
                    .filter(|j| matches!(j.status, CaptureJobStatus::Pending | CaptureJobStatus::Running))
                    .count()
            })
            .unwrap_or(0);
        let helper_available = resolve_helper_binary(self.helper_binary.as_deref()).is_some();
        let asr_providers = self.asr_factory.configured_providers();

        RecordingStatus {
            state: snap.state,
            session: snap.session,
            active_job_count,
            helper_available,
            asr_providers,
        }
    }

    pub fn list_jobs(&self) -> CoreResult<Vec<CaptureJob>> {
        self.jobs_store().list()
    }

    pub async fn check_permissions(&self) -> CoreResult<PermissionStatus> {
        let Some(bin) = resolve_helper_binary(self.helper_binary.as_deref()) else {
            return Ok(PermissionStatus {
                mic: PermissionState::NotDetermined,
                system_audio: PermissionState::NotDetermined,
                helper_available: false,
                error: Some("未找到 knote-audio-capture 采集辅助进程".into()),
            });
        };

        let host = AudioCaptureHost::spawn(&bin)?;
        let mut rx = host.subscribe();
        host.check_permissions().await?;

        let outcome = tokio::time::timeout(Duration::from_secs(3), async move {
            loop {
                match rx.recv().await {
                    Ok(AudioEvent::Permissions { mic, system_audio }) => {
                        return PermissionStatus {
                            mic,
                            system_audio,
                            helper_available: true,
                            error: None,
                        };
                    }
                    Ok(AudioEvent::Error { code, message }) => {
                        return PermissionStatus {
                            mic: PermissionState::Denied,
                            system_audio: PermissionState::Denied,
                            helper_available: true,
                            error: Some(format!("{code}: {message}")),
                        };
                    }
                    Ok(_) => continue,
                    Err(_) => {
                        return PermissionStatus {
                            mic: PermissionState::NotDetermined,
                            system_audio: PermissionState::NotDetermined,
                            helper_available: true,
                            error: Some("权限检测响应超时".into()),
                        };
                    }
                }
            }
        })
        .await
        .unwrap_or(PermissionStatus {
            mic: PermissionState::NotDetermined,
            system_audio: PermissionState::NotDetermined,
            helper_available: true,
            error: Some("权限检测超时".into()),
        });

        host.shutdown().await;
        Ok(outcome)
    }

    pub async fn start_recording(
        &self,
        project_id: &str,
        mode: RecordingMode,
    ) -> CoreResult<RecordingSession> {
        let mut active_guard = self.active.lock().await;
        if active_guard.is_some() {
            return Err(CoreError::Conflict("已有录音正在进行中，请先停止当前录音".into()));
        }

        let placement = self.resolve_capture_dir(project_id)?;
        let dir_abs = self
            .guard
            .resolve_vault_path(&placement.dir_rel, AccessMode::WriteAgent)?;
        if !dir_abs.exists() {
            fs::create_dir_all(&dir_abs)?;
        }

        let session_id = Uuid::new_v4().to_string();
        let short = &session_id[..6];
        let audio_name = format!("recording-{}-{short}.m4a", current_utc_stamp());
        let audio_rel_path = format!("{}/{audio_name}", placement.dir_rel);
        let audio_abs_path = self
            .guard
            .resolve_vault_path(&audio_rel_path, AccessMode::WriteAgent)?;

        let bin = resolve_helper_binary(self.helper_binary.as_deref()).ok_or_else(|| {
            CoreError::NotFound("未找到 knote-audio-capture 音频采集侧车".into())
        })?;
        let host = AudioCaptureHost::spawn(&bin)?;
        let mut probe_rx = host.subscribe();

        if let Err(err) = host.start_recording(&audio_abs_path, mode).await {
            host.shutdown().await;
            return Err(err);
        }

        // Brief probe to surface immediate TCC permission denials synchronously.
        let probe = tokio::time::timeout(Duration::from_millis(250), async {
            loop {
                match probe_rx.recv().await {
                    Ok(AudioEvent::Error { code, message }) => return Some((code, message)),
                    Ok(AudioEvent::Level { .. }) => return None,
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        })
        .await;

        if let Ok(Some((code, message))) = probe {
            host.shutdown().await;
            if code.contains("denied") || code.contains("permission") {
                return Err(CoreError::AccessDenied(format!("{code}: {message}")));
            }
            return Err(CoreError::Internal(format!("{code}: {message}")));
        }

        let session = RecordingSession {
            session_id: session_id.clone(),
            project_id: project_id.to_string(),
            mode,
            audio_rel_path,
            started_at_ms: now_ms(),
        };

        let mut fwd_rx = host.subscribe();
        let mut exit_rx = host.subscribe_exit();
        let events_tx = self.events.clone();
        let snapshot_ref = Arc::clone(&self.snapshot);
        let active_ref = Arc::clone(&self.active);
        let sid = session_id.clone();
        let event_task = tokio::spawn(async move {
            let mut stopped_cleanly = false;
            loop {
                tokio::select! {
                    recv = fwd_rx.recv() => {
                        match recv {
                            Ok(AudioEvent::Level {
                                mic_db,
                                sys_db,
                                elapsed_sec,
                            }) => {
                                let _ = events_tx.send(CoreEvent::RecordingLevel {
                                    session_id: sid.clone(),
                                    mic_db,
                                    sys_db,
                                    elapsed_sec,
                                });
                            }
                            Ok(AudioEvent::Error { code, message }) => {
                                tracing::error!(code = %code, message = %message, "audio capture error");
                                break;
                            }
                            Ok(AudioEvent::Stopped { .. }) => {
                                stopped_cleanly = true;
                                break;
                            }
                            Ok(_) => {}
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    changed = exit_rx.changed() => {
                        if changed.is_err() || *exit_rx.borrow() {
                            break;
                        }
                    }
                }
            }

            if !stopped_cleanly {
                // Clear `self.active` ONLY if this session is still the active one, so a stale
                // task can never wipe out a newer recording or clobber a clean Stopping state.
                let removed = {
                    let mut guard = active_ref.lock().await;
                    if guard.as_ref().is_some_and(|a| a.session.session_id == sid) {
                        guard.take()
                    } else {
                        None
                    }
                };
                if let Some(stale) = removed {
                    stale.host.shutdown().await;
                    if let Ok(mut s) = snapshot_ref.lock() {
                        if s.session
                            .as_ref()
                            .is_some_and(|cur| cur.session_id == sid)
                        {
                            s.state = RecordingState::Idle;
                            s.session = None;
                        }
                    }
                    let _ = events_tx.send(CoreEvent::RecordingStateChanged {
                        state: RecordingState::Idle,
                        session: None,
                    });
                }
            }
        });

        self.set_snapshot(RecordingState::Recording, Some(session.clone()));
        *active_guard = Some(ActiveRecording {
            session: session.clone(),
            audio_abs_path,
            host,
            event_task,
        });

        Ok(session)
    }

    pub async fn stop_active_and_transcribe(&self, provider: Option<&str>) -> CoreResult<CaptureJob> {
        let session_id = {
            let guard = self.active.lock().await;
            let active = guard
                .as_ref()
                .ok_or_else(|| CoreError::NotFound("当前没有正在进行的录音".into()))?;
            active.session.session_id.clone()
        };
        self.stop_and_transcribe(&session_id, provider).await
    }

    /// Stops recording, flushes `.m4a` completely FIRST, ensures `.gitignore` ignores audio,
    /// and runs/persists BYOK ASR transcription. If ASR fails or isn't configured, the audio
    /// file stays untouched on disk and a `Failed` `CaptureJob` is returned for one-click retry.
    pub async fn stop_and_transcribe(
        &self,
        session_id: &str,
        provider: Option<&str>,
    ) -> CoreResult<CaptureJob> {
        let taken = {
            let mut active_guard = self.active.lock().await;
            let matches = active_guard
                .as_ref()
                .is_some_and(|a| a.session.session_id == session_id);
            if !matches {
                return Err(CoreError::NotFound(format!(
                    "recording session not found: {session_id}"
                )));
            }
            self.set_snapshot(
                RecordingState::Stopping,
                active_guard.as_ref().map(|a| a.session.clone()),
            );
            active_guard.take().unwrap()
        };

        // Always finalize/flush audio container BEFORE indexing or slicing!
        taken.host.shutdown().await;
        let _ = tokio::time::timeout(Duration::from_secs(1), taken.event_task).await;

        self.set_snapshot(RecordingState::Idle, None);
        let _ = self.events.send(CoreEvent::VaultChanged);

        // Read-only .gitignore check: never silently mutate `.gitignore` without explicit human confirmation.
        let gitignore_status = self.vault.ensure_audio_gitignore(false)?;

        if !taken.audio_abs_path.is_file() {
            return Err(CoreError::Internal(format!(
                "录音文件未能正确落盘：{}",
                taken.session.audio_rel_path
            )));
        }

        self.transcribe_audio_internal(
            &taken.session.audio_rel_path,
            provider,
            Some(format!("job-{}", &taken.session.session_id[..8])),
            Some(gitignore_status),
        )
        .await
    }

    pub async fn transcribe_audio(
        &self,
        audio_rel_path: &str,
        provider: Option<&str>,
    ) -> CoreResult<CaptureJob> {
        let gitignore_status = self.vault.ensure_audio_gitignore(false).ok();
        self.transcribe_audio_internal(audio_rel_path, provider, None, gitignore_status)
            .await
    }

    pub async fn retry_job(
        &self,
        job_id: &str,
        provider: Option<&str>,
    ) -> CoreResult<CaptureJob> {
        let store = self.jobs_store();
        let existing = store.load(job_id)?;
        let audio_rel = self.guard.relative_path(&existing.audio_path)?;
        let gitignore_status = self.vault.ensure_audio_gitignore(false).ok();
        self.run_or_record_job(
            &existing.id,
            &existing.audio_path,
            &audio_rel,
            provider,
            gitignore_status,
        )
        .await
    }

    async fn transcribe_audio_internal(
        &self,
        audio_rel_path: &str,
        provider: Option<&str>,
        fixed_job_id: Option<String>,
        gitignore_status: Option<GitignoreStatus>,
    ) -> CoreResult<CaptureJob> {
        let abs = self
            .guard
            .resolve_vault_path(audio_rel_path, AccessMode::Read)?;
        if !abs.is_file() {
            return Err(CoreError::NotFound(format!(
                "audio file not found: {audio_rel_path}"
            )));
        }
        let canonical_rel = self.guard.relative_path(&abs)?;
        let job_id = fixed_job_id.unwrap_or_else(|| format!("job-{}", &Uuid::new_v4().to_string()[..8]));
        self.run_or_record_job(&job_id, &abs, &canonical_rel, provider, gitignore_status)
            .await
    }

    async fn run_or_record_job(
        &self,
        job_id: &str,
        audio_abs: &Path,
        audio_rel: &str,
        provider: Option<&str>,
        gitignore_status: Option<GitignoreStatus>,
    ) -> CoreResult<CaptureJob> {
        let store = self.jobs_store();
        let filename = audio_abs
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("recording.m4a");
        let relative_audio_ref = format!("./{filename}");

        let asr = match self.asr_factory.build(provider) {
            Ok(p) => p,
            Err(err) => {
                let job = self.persist_failed_job(
                    &store,
                    job_id,
                    audio_abs,
                    &relative_audio_ref,
                    provider,
                    gitignore_status,
                    err.to_string(),
                )?;
                return Ok(job);
            }
        };

        let _ = self.events.send(CoreEvent::CaptureJobUpdated {
            job_id: job_id.to_string(),
            status: CaptureJobStatus::Running,
            transcript_path: None,
            last_error: None,
        });

        let project_scope = Path::new(audio_rel)
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .filter(|s| !s.is_empty());
        let glossary_hints = self.collect_glossary_hints(project_scope);
        match CaptureJobRunner::slice_and_run_or_resume(
            &store,
            job_id,
            audio_abs,
            &relative_audio_ref,
            MAX_CHUNK_SEC,
            asr.as_ref(),
            &glossary_hints,
        )
        .await
        {
            Ok(mut job) => {
                let markdown = job.markdown.clone().unwrap_or_default();
                let transcript_rel = self.write_paired_transcript(audio_rel, &markdown)?;
                job.transcript_path = Some(transcript_rel.clone());
                job.provider = Some(asr.name().to_string());
                job.gitignore_status = gitignore_status;
                store.save(&job)?;

                if let Err(err) = self.graph.index_file(&transcript_rel) {
                    tracing::warn!(path = %transcript_rel, error = %err, "failed to index transcript");
                }
                let _ = self.events.send(CoreEvent::VaultChanged);
                let _ = self.events.send(CoreEvent::CaptureJobUpdated {
                    job_id: job.id.clone(),
                    status: CaptureJobStatus::Completed,
                    transcript_path: Some(transcript_rel),
                    last_error: None,
                });
                Ok(job)
            }
            Err(err) => {
                let job = match store.load(job_id) {
                    Ok(mut saved) => {
                        saved.status = CaptureJobStatus::Failed;
                        saved.last_error = Some(err.to_string());
                        saved.provider = Some(asr.name().to_string());
                        saved.gitignore_status = gitignore_status;
                        saved.updated_at_ms = now_ms();
                        store.save(&saved)?;
                        saved
                    }
                    Err(_) => self.persist_failed_job(
                        &store,
                        job_id,
                        audio_abs,
                        &relative_audio_ref,
                        Some(asr.name()),
                        gitignore_status,
                        err.to_string(),
                    )?,
                };
                let _ = self.events.send(CoreEvent::CaptureJobUpdated {
                    job_id: job.id.clone(),
                    status: CaptureJobStatus::Failed,
                    transcript_path: None,
                    last_error: job.last_error.clone(),
                });
                Ok(job)
            }
        }
    }

    fn persist_failed_job(
        &self,
        store: &CaptureJobStore,
        job_id: &str,
        audio_abs: &Path,
        audio_rel_ref: &str,
        provider: Option<&str>,
        gitignore_status: Option<GitignoreStatus>,
        error_msg: String,
    ) -> CoreResult<CaptureJob> {
        let job = match store.load(job_id) {
            Ok(mut existing) => {
                existing.status = CaptureJobStatus::Failed;
                existing.last_error = Some(error_msg.clone());
                if provider.is_some() {
                    existing.provider = provider.map(str::to_string);
                }
                existing.updated_at_ms = now_ms();
                existing
            }
            Err(_) => {
                let sha = sha256_file_if_present(audio_abs);
                CaptureJob {
                    id: job_id.to_string(),
                    audio_path: audio_abs.to_path_buf(),
                    audio_rel_path: audio_rel_ref.to_string(),
                    audio_sha256: sha,
                    status: CaptureJobStatus::Failed,
                    chunks: vec![],
                    last_error: Some(error_msg.clone()),
                    markdown: None,
                    transcript_path: None,
                    provider: provider.map(str::to_string),
                    gitignore_status,
                    updated_at_ms: now_ms(),
                }
            }
        };
        store.save(&job)?;
        let _ = self.events.send(CoreEvent::CaptureJobUpdated {
            job_id: job.id.clone(),
            status: CaptureJobStatus::Failed,
            transcript_path: None,
            last_error: Some(error_msg),
        });
        Ok(job)
    }

    fn write_paired_transcript(&self, audio_rel: &str, markdown: &str) -> CoreResult<String> {
        let audio_path = Path::new(audio_rel);
        let dir = audio_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let stem = audio_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("recording");
        let target_rel = self.pick_unique_rel_path(&dir, stem, "md")?;
        let abs = self
            .guard
            .resolve_vault_path(&target_rel, AccessMode::WriteAgent)?;
        let parent = abs
            .parent()
            .ok_or_else(|| CoreError::Internal("transcript target has no parent".into()))?;
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }
        let _lock = self.vault.lock_write()?;
        atomic_write_bytes(parent, &abs, markdown.as_bytes())?;
        self.guard.relative_path(&abs)
    }

    fn collect_glossary_hints(&self, project_id: Option<&str>) -> Vec<String> {
        self.glossary
            .list(project_id)
            .map(|entries| {
                entries
                    .into_iter()
                    .map(|e| e.canonical)
                    .filter(|s| !s.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn pick_unique_rel_path(&self, dir_rel: &str, stem: &str, ext: &str) -> CoreResult<String> {
        for idx in 1..=999usize {
            let file_name = if idx == 1 {
                format!("{stem}.{ext}")
            } else {
                format!("{stem}-{idx}.{ext}")
            };
            let rel = if dir_rel.is_empty() {
                file_name
            } else {
                format!("{dir_rel}/{file_name}")
            };
            let abs = self.guard.resolve_vault_path(&rel, AccessMode::WriteAgent)?;
            if !abs.exists() {
                return Ok(self.guard.relative_path(&abs)?);
            }
        }
        Err(CoreError::Conflict(format!(
            "unable to allocate unique filename for '{stem}.{ext}'"
        )))
    }

    fn write_import_cache(&self, cache_id: &str, raw_text: &str) -> CoreResult<PathBuf> {
        let dir = self.import_cache_dir();
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        let target = dir.join(format!("{cache_id}.txt"));
        let tmp = dir.join(format!(".{cache_id}.{}.tmp", Uuid::new_v4()));
        {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(raw_text.as_bytes())?;
            file.sync_all()?;
        }
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        }
        fs::rename(&tmp, &target)?;
        Ok(target)
    }

    fn purge_expired_import_cache(&self) -> CoreResult<usize> {
        let dir = self.import_cache_dir();
        if !dir.is_dir() {
            return Ok(0);
        }
        let cutoff = SystemTime::now()
            .checked_sub(IMPORT_CACHE_TTL)
            .unwrap_or(UNIX_EPOCH);
        let mut removed = 0usize;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if let Ok(modified) = meta.modified() {
                if modified < cutoff && fs::remove_file(entry.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    fn set_snapshot(&self, state: RecordingState, session: Option<RecordingSession>) {
        if let Ok(mut s) = self.snapshot.lock() {
            s.state = state;
            s.session = session.clone();
        }
        let _ = self.events.send(CoreEvent::RecordingStateChanged { state, session });
    }
}

fn sanitize_project_rel(raw: &str) -> CoreResult<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Err(CoreError::InvalidInput("project_id 不能为空".into()));
    }
    if trimmed.contains('\0') || trimmed.starts_with('/') || trimmed.contains("..") {
        return Err(CoreError::AccessDenied(format!(
            "invalid project_id path: {raw}"
        )));
    }
    Ok(trimmed.to_string())
}

fn is_restricted_capture_root(rel: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let Some(first) = rel.split('/').find(|s| !s.is_empty()) else {
        return true;
    };
    let key: String = first.nfc().flat_map(char::to_lowercase).collect();
    key == "wiki" || key == ".agent-kb"
}

fn sanitize_note_filename(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim_matches('-').trim();
    if trimmed.is_empty() {
        format!("转写纪要-{}", current_utc_stamp())
    } else {
        trimmed.chars().take(72).collect()
    }
}

fn sha256_file_if_present(path: &Path) -> String {
    match fs::read(path) {
        Ok(bytes) => hex::encode(Sha256::digest(bytes)),
        Err(_) => String::new(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
