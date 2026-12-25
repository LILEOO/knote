use std::path::PathBuf;
use std::sync::{Arc, OnceLock, Weak};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::agent::sleep::{SleepScheduler, SleepTrigger};
use crate::capture::audio_host::CaptureMode;
use crate::capture::orchestrator::{CaptureOrchestrator, ImportTranscriptReq};
use crate::error::{CoreError, CoreResult};
use crate::project::glossary::GlossaryService;
use crate::project::registry::{
    BindRepoReq, ProjectRegistry, UpsertProjectBindingReq, UpsertSpaceReq,
};
use crate::proposal::service::ProposalService;
use crate::proposal::types::{CallerRole, CreateProposalReq, ProposalStatus};
use crate::semantic::memsearch::{MemsearchBridge, SearchMode};
use crate::vault::graph::MarkdownGraphEngine;
use crate::vault::service::VaultService;
use crate::CoreApp;

pub struct ToolRegistry {
    vault: Arc<VaultService>,
    graph: Arc<MarkdownGraphEngine>,
    projects: Arc<ProjectRegistry>,
    glossary: Arc<GlossaryService>,
    proposals: Arc<ProposalService>,
    capture: Arc<CaptureOrchestrator>,
    memsearch: Arc<MemsearchBridge>,
    sleep: Arc<OnceLock<Weak<SleepScheduler>>>,
}

impl ToolRegistry {
    pub fn new(app: CoreApp) -> Self {
        let sleep_slot = Arc::new(OnceLock::new());
        let _ = sleep_slot.set(Arc::downgrade(app.sleep()));
        Self {
            vault: Arc::clone(app.vault()),
            graph: Arc::clone(app.graph()),
            projects: Arc::clone(app.projects()),
            glossary: Arc::clone(app.glossary()),
            proposals: Arc::clone(app.proposals()),
            capture: Arc::clone(app.capture()),
            memsearch: Arc::clone(app.memsearch()),
            sleep: sleep_slot,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_components(
        vault: Arc<VaultService>,
        graph: Arc<MarkdownGraphEngine>,
        projects: Arc<ProjectRegistry>,
        glossary: Arc<GlossaryService>,
        proposals: Arc<ProposalService>,
        capture: Arc<CaptureOrchestrator>,
        memsearch: Arc<MemsearchBridge>,
        sleep: Arc<OnceLock<Weak<SleepScheduler>>>,
    ) -> Self {
        Self {
            vault,
            graph,
            projects,
            glossary,
            proposals,
            capture,
            memsearch,
            sleep,
        }
    }

    pub async fn dispatch_async(
        &self,
        caller: CallerRole,
        tool: &str,
        args: Value,
    ) -> CoreResult<Value> {
        match tool {
            "vault.search" => {
                let req: SearchArgs = parse_args(tool, args)?;
                let mode = req
                    .mode
                    .as_deref()
                    .unwrap_or("lexical")
                    .parse::<SearchMode>()
                    .map_err(CoreError::InvalidInput)?;
                let extra = req.synonyms.unwrap_or_default();
                let resp = self
                    .memsearch
                    .search(
                        &req.query,
                        mode,
                        req.scope.as_deref(),
                        &extra,
                        req.top_k.unwrap_or(20),
                    )
                    .await?;
                Ok(serde_json::to_value(resp)?)
            }
            "memory.index_status" => Ok(serde_json::to_value(self.memsearch.status().await)?),
            "memory.reindex" => {
                reject_sleep_agent(caller, tool)?;
                let req: ReindexArgs = parse_args(tool, args)?;
                let res = self.memsearch.reindex(req.force.unwrap_or(false)).await?;
                Ok(serde_json::to_value(res)?)
            }
            "memory.sleep_run" => {
                reject_sleep_agent(caller, tool)?;
                let req: SleepRunArgs = parse_args(tool, args)?;
                let scheduler = self
                    .sleep
                    .get()
                    .and_then(|w| w.upgrade())
                    .ok_or_else(|| CoreError::Internal("SleepScheduler unavailable".into()))?;
                let report = Box::pin(scheduler.run_once(
                    req.scope.as_deref(),
                    req.dry_run.unwrap_or(false),
                    SleepTrigger::Manual,
                ))
                .await?;
                Ok(serde_json::to_value(report)?)
            }
            "capture.recording_start" => {
                reject_sleep_agent(caller, tool)?;
                let req: RecordingStartArgs = parse_args(tool, args)?;
                let session = self
                    .capture
                    .start_recording(&req.project_id, req.mode)
                    .await?;
                Ok(serde_json::to_value(session)?)
            }
            "capture.recording_stop" => {
                reject_sleep_agent(caller, tool)?;
                let req: RecordingStopArgs = parse_args(tool, args)?;
                let job = self
                    .capture
                    .stop_and_transcribe(&req.session_id, req.provider.as_deref())
                    .await?;
                Ok(serde_json::to_value(job)?)
            }
            "capture.transcribe_audio" => {
                reject_sleep_agent(caller, tool)?;
                let req: TranscribeAudioArgs = parse_args(tool, args)?;
                let job = self
                    .capture
                    .transcribe_audio(&req.audio_rel_path, req.provider.as_deref())
                    .await?;
                Ok(serde_json::to_value(job)?)
            }
            _ => self.dispatch(caller, tool, args),
        }
    }

    pub fn dispatch(&self, caller: CallerRole, tool: &str, args: Value) -> CoreResult<Value> {
        match tool {
            // Read-only tools: allowed for all 3 roles.
            "vault.list_tree" => {
                let req: ListTreeArgs = parse_args(tool, args)?;
                let entries = self
                    .vault
                    .list_tree_for_caller(caller, req.dir.as_deref())?;
                Ok(json!({ "entries": entries }))
            }
            "vault.read_note" => {
                let req: PathArgs = parse_args(tool, args)?;
                Ok(serde_json::to_value(
                    self.vault.read_note_for_caller(caller, &req.path)?,
                )?)
            }
            "vault.search" => {
                let req: SearchArgs = parse_args(tool, args)?;
                let mut synonyms = self
                    .glossary
                    .expand_search_terms(&req.query)
                    .unwrap_or_default();
                if let Some(extra) = req.synonyms {
                    for s in extra {
                        let t = s.trim();
                        if !t.is_empty()
                            && !synonyms.iter().any(|existing| existing.eq_ignore_ascii_case(t))
                        {
                            synonyms.push(t.to_string());
                        }
                    }
                }
                let hits =
                    self.graph
                        .search_lexical(&req.query, req.scope.as_deref(), &synonyms)?;
                Ok(json!({ "hits": hits }))
            }
            "project.list" => {
                let projects = self.projects.list()?;
                Ok(json!({ "projects": projects }))
            }
            "project.get" => {
                let req: ProjectIdArgs = parse_args(tool, args)?;
                Ok(serde_json::to_value(self.projects.get(&req.id)?)?)
            }
            "project.git_summary" => {
                let req: GitSummaryArgs = parse_args(tool, args)?;
                Ok(serde_json::to_value(self.projects.git_summary(
                    &req.id,
                    req.repo_id.as_deref(),
                    req.since.as_deref(),
                )?)?)
            }
            "project.list_repo_tree" => {
                let req: RepoTreeArgs = parse_args(tool, args)?;
                let entries = self.projects.list_repo_tree(
                    &req.id,
                    req.repo_id.as_deref(),
                    req.dir.as_deref(),
                )?;
                Ok(json!({ "entries": entries }))
            }
            "project.read_repo_file" => {
                let req: RepoFileArgs = parse_args(tool, args)?;
                Ok(serde_json::to_value(self.projects.read_repo_file(
                    &req.id,
                    req.repo_id.as_deref(),
                    &req.path,
                )?)?)
            }
            "glossary.list" => {
                let req: GlossaryListArgs = parse_args(tool, args)?;
                let (entries, sha256) = match req.project_id.as_deref() {
                    Some(pid) if !pid.trim().is_empty() => {
                        let (_, sha) = self.glossary.load_file()?;
                        (self.glossary.list(Some(pid))?, sha)
                    }
                    _ => {
                        let (file, sha) = self.glossary.load_file()?;
                        (file.entries, sha)
                    }
                };
                Ok(json!({ "entries": entries, "sha256": sha256 }))
            }
            "glossary.lookup" => {
                let req: GlossaryLookupArgs = parse_args(tool, args)?;
                let matches = self.glossary.lookup(&req.text)?;
                Ok(json!({ "matches": matches }))
            }
            "vault.get_links" => {
                let req: PathArgs = parse_args(tool, args)?;
                Ok(serde_json::to_value(
                    self.graph.get_links_for_caller(caller, &req.path)?,
                )?)
            }
            "vault.resolve_link" => {
                let req: ResolveLinkArgs = parse_args(tool, args)?;
                let resolved_path = self.graph.resolve_link(&req.target, req.from.as_deref())?;
                Ok(json!({ "resolved_path": resolved_path }))
            }
            "proposal.list" => {
                let req: ListProposalArgs = parse_args(tool, args)?;
                let proposals = self.proposals.list(req.status)?;
                Ok(json!({ "proposals": proposals }))
            }
            "proposal.get" => {
                let req: ProposalIdArgs = parse_args(tool, args)?;
                Ok(serde_json::to_value(self.proposals.get(&req.id)?)?)
            }

            // Proposal creation: allowed for all 3 roles.
            "proposal.create" => {
                let req: CreateProposalReq = parse_args(tool, args)?;
                let created = self.proposals.create(caller, req)?;
                Ok(serde_json::to_value(created)?)
            }

            // Capture status is read-only: allowed for all 3 roles (including SleepAgent).
            "capture.recording_status" => {
                Ok(serde_json::to_value(self.capture.recording_status())?)
            }

            // Safe additive capture import: HumanUI & InteractiveAgent ONLY.
            "capture.import_transcript" => {
                reject_sleep_agent(caller, tool)?;
                let req: ImportTranscriptReq = parse_args(tool, args)?;
                let res = self.capture.import_transcript(req)?;
                Ok(serde_json::to_value(res)?)
            }

            "capture.recording_start" | "capture.recording_stop" | "capture.transcribe_audio" => {
                reject_sleep_agent(caller, tool)?;
                Err(CoreError::Internal(format!(
                    "tool '{tool}' is async; invoke via ToolRegistry::dispatch_async"
                )))
            }

            // Safe additive write: HumanUI & InteractiveAgent ONLY (SleepAgent MUST be rejected).
            "vault.create_note" => {
                reject_sleep_agent(caller, tool)?;
                let req: CreateNoteArgs = parse_args(tool, args)?;
                let doc = self.vault.create_note_additive(&req.path, &req.content)?;
                if let Err(err) = self.graph.index_file(&doc.path) {
                    tracing::warn!(path = %doc.path, error = %err, "failed to index created note");
                }
                Ok(serde_json::to_value(doc)?)
            }

            // HumanUI ONLY: strictly blocked for InteractiveAgent and SleepAgent.
            "vault.write_note_human" => {
                require_human(caller, tool)?;
                let req: WriteHumanArgs = parse_args(tool, args)?;
                let doc = self.vault.write_note_human(
                    &req.path,
                    &req.content,
                    req.expected_sha256.as_deref(),
                )?;
                if let Err(err) = self.graph.index_file(&doc.path) {
                    tracing::warn!(path = %doc.path, error = %err, "failed to index updated note");
                }
                Ok(serde_json::to_value(doc)?)
            }
            "space.upsert" => {
                require_human(caller, tool)?;
                let req: UpsertSpaceReq = parse_args(tool, args)?;
                let manifest = self.projects.upsert_space(caller, req)?;
                Ok(serde_json::to_value(manifest)?)
            }
            "space.remove" => {
                require_human(caller, tool)?;
                let req: SpaceIdArgs = parse_args(tool, args)?;
                self.projects.remove_space(caller, &req.space_id)?;
                Ok(json!({ "ok": true }))
            }
            "space.bind_repo" => {
                require_human(caller, tool)?;
                let req: BindRepoReq = parse_args(tool, args)?;
                let manifest = self.projects.bind_repo(caller, req)?;
                Ok(serde_json::to_value(manifest)?)
            }
            "space.unbind_repo" => {
                require_human(caller, tool)?;
                let req: UnbindRepoArgs = parse_args(tool, args)?;
                let manifest = self
                    .projects
                    .unbind_repo(caller, &req.space_id, &req.repo_id)?;
                Ok(serde_json::to_value(manifest)?)
            }
            "space.set_embedded_code_dir" => {
                require_human(caller, tool)?;
                let req: SetEmbeddedCodeDirArgs = parse_args(tool, args)?;
                let manifest = self.projects.set_embedded_code_dir(
                    caller,
                    &req.space_id,
                    &req.rel_dir,
                    req.enabled,
                )?;
                Ok(serde_json::to_value(manifest)?)
            }
            "project.upsert_binding" => {
                require_human(caller, tool)?;
                let req: UpsertBindingArgs = parse_args(tool, args)?;
                let manifest = self.projects.upsert_binding(
                    caller,
                    UpsertProjectBindingReq {
                        project_id: req.project_id,
                        repo_path: req.repo_path,
                        allow_source_egress: req.allow_source_egress,
                        display_name: req.display_name,
                        vault_dir: req.vault_dir,
                        wiki_page: req.wiki_page,
                        base_sha256: req.base_sha256,
                    },
                )?;
                Ok(serde_json::to_value(manifest)?)
            }
            "proposal.approve" => {
                require_human(caller, tool)?;
                let req: ProposalIdArgs = parse_args(tool, args)?;
                let res = self.proposals.approve(caller, &req.id)?;
                Ok(serde_json::to_value(res)?)
            }
            "proposal.reject" => {
                require_human(caller, tool)?;
                let req: RejectProposalArgs = parse_args(tool, args)?;
                let res = self.proposals.reject(caller, &req.id, req.reason)?;
                Ok(serde_json::to_value(res)?)
            }

            other => Err(CoreError::InvalidInput(format!("unknown tool: {other}"))),
        }
    }
}

fn require_human(caller: CallerRole, tool: &str) -> CoreResult<()> {
    if caller != CallerRole::HumanUI {
        return Err(CoreError::AccessDenied(format!(
            "caller '{:?}' is not permitted to invoke '{tool}' (HumanUI required)",
            caller
        )));
    }
    Ok(())
}

fn reject_sleep_agent(caller: CallerRole, tool: &str) -> CoreResult<()> {
    if caller == CallerRole::SleepAgent {
        return Err(CoreError::AccessDenied(format!(
            "SleepAgent may only write via proposal.create (denied '{tool}')"
        )));
    }
    Ok(())
}

fn parse_args<T: for<'de> Deserialize<'de>>(tool: &str, args: Value) -> CoreResult<T> {
    serde_json::from_value(args)
        .map_err(|e| CoreError::InvalidInput(format!("invalid arguments for '{tool}': {e}")))
}

#[derive(Deserialize)]
struct ListTreeArgs {
    #[serde(default)]
    dir: Option<String>,
}

#[derive(Deserialize)]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
struct SearchArgs {
    query: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    synonyms: Option<Vec<String>>,
    #[serde(default)]
    top_k: Option<usize>,
}

#[derive(Deserialize, Default)]
struct ReindexArgs {
    #[serde(default)]
    force: Option<bool>,
}

#[derive(Deserialize, Default)]
struct SleepRunArgs {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    dry_run: Option<bool>,
}

#[derive(Deserialize)]
struct ResolveLinkArgs {
    target: String,
    #[serde(default)]
    from: Option<String>,
}

#[derive(Deserialize)]
struct ListProposalArgs {
    #[serde(default)]
    status: Option<ProposalStatus>,
}

#[derive(Deserialize)]
struct CreateNoteArgs {
    path: String,
    content: String,
}

#[derive(Deserialize)]
struct WriteHumanArgs {
    path: String,
    content: String,
    #[serde(default)]
    expected_sha256: Option<String>,
}

#[derive(Deserialize)]
struct UpsertBindingArgs {
    project_id: String,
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

#[derive(Deserialize)]
struct ProjectIdArgs {
    id: String,
}

#[derive(Deserialize)]
struct SpaceIdArgs {
    space_id: String,
}

#[derive(Deserialize)]
struct UnbindRepoArgs {
    space_id: String,
    repo_id: String,
}

#[derive(Deserialize)]
struct SetEmbeddedCodeDirArgs {
    space_id: String,
    rel_dir: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct GitSummaryArgs {
    id: String,
    #[serde(default)]
    repo_id: Option<String>,
    #[serde(default)]
    since: Option<String>,
}

#[derive(Deserialize)]
struct RepoTreeArgs {
    id: String,
    #[serde(default)]
    repo_id: Option<String>,
    #[serde(default)]
    dir: Option<String>,
}

#[derive(Deserialize)]
struct RepoFileArgs {
    id: String,
    #[serde(default)]
    repo_id: Option<String>,
    path: String,
}

#[derive(Deserialize)]
struct GlossaryListArgs {
    #[serde(default)]
    project_id: Option<String>,
}

#[derive(Deserialize)]
struct GlossaryLookupArgs {
    text: String,
}

#[derive(Deserialize)]
struct ProposalIdArgs {
    id: String,
}

#[derive(Deserialize)]
struct RejectProposalArgs {
    id: String,
    #[serde(default)]
    reason: Option<String>,
}

fn default_capture_mode() -> CaptureMode {
    CaptureMode::Both
}

#[derive(Deserialize)]
struct RecordingStartArgs {
    project_id: String,
    #[serde(default = "default_capture_mode")]
    mode: CaptureMode,
}

#[derive(Deserialize)]
struct RecordingStopArgs {
    session_id: String,
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Deserialize)]
struct TranscribeAudioArgs {
    audio_rel_path: String,
    #[serde(default)]
    provider: Option<String>,
}
