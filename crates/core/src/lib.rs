pub mod agent;
pub mod capture;
pub mod error;
pub mod policy;
pub mod project;
pub mod proposal;
pub mod secrets;
pub mod semantic;
pub mod server;
pub mod vault;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, Weak};

use tokio::sync::broadcast;

pub use agent::llm::{
    LlmConfig, LlmManager, LlmProviderKind, LlmStatus,
};
pub use agent::mcp::{handle_mcp_request, tool_definitions, ToolDefinition};
pub use agent::registry::ToolRegistry;
pub use agent::runtime::{
    AgentProposalBadge, AgentRuntime, AgentSession, AgentSessionSummary, AgentStreamEvent,
    AgentToolBadge, AgentTurnRecord,
};
pub use agent::sleep::{
    SleepRunReport, SleepScheduler, SleepState, SleepTrigger, UpdateSleepConfigReq,
};
pub use semantic::memsearch::{
    IndexStatus, MemsearchBridge, MemsearchConfig, ReindexResult, RelatedNoteHit, SearchMode,
    SemanticSearchResponse,
};
pub use capture::audio_host::{CaptureMode, PermissionState};
pub use capture::doubao::{
    clean_doubao_transcript, CleanedTranscript, DoubaoCleanOptions, GlossaryHint,
};
pub use capture::orchestrator::{
    AsrProviderFactory, AsrProviderStatus, CaptureDirPlacement, CaptureOrchestrator, ImportResult,
    ImportTranscriptReq, PermissionStatus, RecordingMode, RecordingSession, RecordingState,
    RecordingStatus, TranscriptPreview,
};
pub use capture::asr::{CaptureJob, CaptureJobStatus};
pub use error::{CoreError, CoreErrorPayload, CoreResult};
pub use policy::egress::{EgressContext, EgressDecision, EgressPolicy, RepoReadKind};
pub use policy::path_guard::{parse_env_path_list, AccessMode, PathGuard};
pub use policy::settings::{VaultSettings, VaultSettingsService, SETTINGS_REL_PATH};
pub use policy::walk_filter::{VaultWalkFilter, WalkPurpose, HEAVY_BUILD_DIRS};
pub use project::embedded_index::{EmbeddedRepoIndex, EmbeddedRepoRef};
pub use project::glossary::{GlossaryService, GLOSSARY_REL_PATH};
pub use project::registry::{
    GitCommitSummary, GitSummary, ProjectManifest, ProjectRegistry, RepoFileContent, RepoManifest,
    RepoStatus, RepoTreeEntry, SpaceDirStatus, UpsertProjectBindingReq, UpsertSpaceReq,
    PROJECTS_REL_PATH,
};
pub use proposal::service::ProposalService;
pub use proposal::types::{
    ApproveResult, CallerRole, CreateProposalReq, EditFileOp, GlossaryEntry, GlossaryFile,
    GlossaryPatch, ProjectBindingEntry, ProjectsFile, Proposal, ProposalOp, ProposalStatus,
    ProposalWarning, RepoBindingEntry, RepoKind, SourceRef, SpaceEntry,
};
pub use secrets::keychain::{KeychainSecretStore, MemorySecretStore, SecretStore};
pub use server::uds::{
    CoreEvent, HumanRuntimeInfo, RuntimeHandle, RuntimeInfo, HUMAN_RUNTIME_JSON_NAME,
    RUNTIME_JSON_NAME, SOCKET_FILE_NAME,
};
pub use vault::frontmatter::{parse_frontmatter, ParsedFrontmatter};
pub use vault::graph::{
    EventSender, IndexStats, LinkGraph, LinkRef, MarkdownGraphEngine, SearchHit, WatcherHandle,
};
pub use vault::service::{
    AssetData, GitignoreStatus, NoteDocument, TreeEntry, TreeEntryKind, VaultService,
};

#[derive(Clone)]
pub struct CoreApp {
    guard: Arc<PathGuard>,
    settings: Arc<VaultSettingsService>,
    embedded_index: Arc<EmbeddedRepoIndex>,
    egress: Arc<EgressPolicy>,
    vault: Arc<VaultService>,
    graph: Arc<MarkdownGraphEngine>,
    projects: Arc<ProjectRegistry>,
    glossary: Arc<GlossaryService>,
    proposals: Arc<ProposalService>,
    capture: Arc<CaptureOrchestrator>,
    llm: Arc<LlmManager>,
    memsearch: Arc<MemsearchBridge>,
    agent: Arc<AgentRuntime>,
    sleep: Arc<SleepScheduler>,
    events: broadcast::Sender<CoreEvent>,
}

impl CoreApp {
    pub fn new(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
    ) -> CoreResult<Self> {
        let runtime_dir = std::env::temp_dir().join(format!("knote-mem-rt-{}", uuid::Uuid::new_v4()));
        Self::build(
            vault_root,
            extra_deny,
            protected,
            None,
            runtime_dir,
            Arc::new(MemorySecretStore::new()),
        )
    }

    pub fn with_shadow_db(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        shadow_db_path: &Path,
    ) -> CoreResult<Self> {
        let runtime_dir = shadow_db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        Self::build(
            vault_root,
            extra_deny,
            protected,
            Some(shadow_db_path),
            runtime_dir,
            Arc::new(MemorySecretStore::new()),
        )
    }

    pub fn with_runtime(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        shadow_db_path: &Path,
        runtime_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> CoreResult<Self> {
        Self::build(
            vault_root,
            extra_deny,
            protected,
            Some(shadow_db_path),
            runtime_dir,
            secrets,
        )
    }

    fn build(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        shadow_db_path: Option<&Path>,
        runtime_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> CoreResult<Self> {
        let guard = Arc::new(PathGuard::new(vault_root, extra_deny.clone(), protected.clone())?);
        let (events, _) = broadcast::channel(256);
        let settings = Arc::new(
            VaultSettingsService::new(Arc::clone(&guard), extra_deny, protected)?
                .with_events(events.clone()),
        );
        let embedded_index = Arc::new(EmbeddedRepoIndex::new());
        let egress = Arc::new(EgressPolicy::new(Arc::clone(&guard)));
        let vault = Arc::new(
            VaultService::new(Arc::clone(&guard))
                .with_events(events.clone())
                .with_settings(Arc::clone(&settings)),
        );
        let graph = match shadow_db_path {
            Some(db_path) => Arc::new(
                MarkdownGraphEngine::open(db_path, Arc::clone(&guard))?
                    .with_embedded_index(Arc::clone(&embedded_index)),
            ),
            None => Arc::new(
                MarkdownGraphEngine::open_in_memory(Arc::clone(&guard))?
                    .with_embedded_index(Arc::clone(&embedded_index)),
            ),
        };
        let projects = Arc::new(
            ProjectRegistry::new(
                Arc::clone(&guard),
                Arc::clone(&egress),
                Arc::clone(&vault),
                Arc::clone(&graph),
                events.clone(),
            )
            .with_embedded_index(Arc::clone(&embedded_index)),
        );
        projects.sync_embedded_index();
        let glossary = Arc::new(GlossaryService::new(Arc::clone(&guard)));
        let proposals_dir = shadow_db_path.map(|_| runtime_dir.join("proposals"));
        let proposals = Arc::new(ProposalService::new(
            Arc::clone(&guard),
            Arc::clone(&vault),
            Arc::clone(&graph),
            events.clone(),
            proposals_dir,
        )?);
        let capture = Arc::new(CaptureOrchestrator::new(
            Arc::clone(&guard),
            Arc::clone(&vault),
            Arc::clone(&graph),
            Arc::clone(&glossary),
            events.clone(),
            runtime_dir.clone(),
            Arc::clone(&secrets),
        ));
        let llm = Arc::new(LlmManager::new(runtime_dir.clone(), Arc::clone(&secrets)));
        let memsearch = Arc::new(MemsearchBridge::new(
            Arc::clone(&guard),
            Arc::clone(&graph),
            Arc::clone(&glossary),
            runtime_dir.clone(),
        ));
        let sleep_slot: Arc<OnceLock<Weak<SleepScheduler>>> = Arc::new(OnceLock::new());
        let tf_vault = Arc::clone(&vault);
        let tf_graph = Arc::clone(&graph);
        let tf_projects = Arc::clone(&projects);
        let tf_glossary = Arc::clone(&glossary);
        let tf_proposals = Arc::clone(&proposals);
        let tf_capture = Arc::clone(&capture);
        let tf_memsearch = Arc::clone(&memsearch);
        let tf_sleep = Arc::clone(&sleep_slot);
        let tools_factory: Arc<dyn Fn() -> ToolRegistry + Send + Sync> = Arc::new(move || {
            ToolRegistry::from_components(
                Arc::clone(&tf_vault),
                Arc::clone(&tf_graph),
                Arc::clone(&tf_projects),
                Arc::clone(&tf_glossary),
                Arc::clone(&tf_proposals),
                Arc::clone(&tf_capture),
                Arc::clone(&tf_memsearch),
                Arc::clone(&tf_sleep),
            )
        });
        let agent = Arc::new(AgentRuntime::new(
            Arc::clone(&llm),
            Arc::clone(&egress),
            Arc::clone(&vault),
            events.clone(),
            runtime_dir.clone(),
            tools_factory,
        ));
        let sleep = Arc::new(SleepScheduler::new(
            Arc::clone(&guard),
            Arc::clone(&egress),
            Arc::clone(&projects),
            Arc::clone(&agent),
            events.clone(),
            runtime_dir,
        ));
        let _ = sleep_slot.set(Arc::downgrade(&sleep));
        Ok(Self {
            guard,
            settings,
            embedded_index,
            egress,
            vault,
            graph,
            projects,
            glossary,
            proposals,
            capture,
            llm,
            memsearch,
            agent,
            sleep,
            events,
        })
    }

    pub fn guard(&self) -> &Arc<PathGuard> {
        &self.guard
    }

    pub fn settings(&self) -> &Arc<VaultSettingsService> {
        &self.settings
    }

    pub fn embedded_index(&self) -> &Arc<EmbeddedRepoIndex> {
        &self.embedded_index
    }

    pub fn egress(&self) -> &Arc<EgressPolicy> {
        &self.egress
    }

    pub fn vault(&self) -> &Arc<VaultService> {
        &self.vault
    }

    pub fn graph(&self) -> &Arc<MarkdownGraphEngine> {
        &self.graph
    }

    pub fn projects(&self) -> &Arc<ProjectRegistry> {
        &self.projects
    }

    pub fn glossary(&self) -> &Arc<GlossaryService> {
        &self.glossary
    }

    pub fn proposals(&self) -> &Arc<ProposalService> {
        &self.proposals
    }

    pub fn capture(&self) -> &Arc<CaptureOrchestrator> {
        &self.capture
    }

    pub fn llm(&self) -> &Arc<LlmManager> {
        &self.llm
    }

    pub fn memsearch(&self) -> &Arc<MemsearchBridge> {
        &self.memsearch
    }

    pub fn agent(&self) -> &Arc<AgentRuntime> {
        &self.agent
    }

    pub fn sleep(&self) -> &Arc<SleepScheduler> {
        &self.sleep
    }

    /// Runs lexical FTS5 search automatically enriched with `.agent-kb/glossary.yaml` synonyms.
    pub fn search_with_glossary(
        &self,
        query: &str,
        scope: Option<&str>,
        extra_synonyms: &[String],
    ) -> CoreResult<Vec<SearchHit>> {
        let mut merged = self.glossary.expand_search_terms(query).unwrap_or_default();
        for syn in extra_synonyms {
            let trimmed = syn.trim();
            if !trimmed.is_empty()
                && !merged.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed))
            {
                merged.push(trimmed.to_string());
            }
        }
        self.graph.search_lexical(query, scope, &merged)
    }

    pub fn tools(&self) -> ToolRegistry {
        ToolRegistry::new(self.clone())
    }

    pub fn events(&self) -> &broadcast::Sender<CoreEvent> {
        &self.events
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<CoreEvent> {
        self.events.subscribe()
    }

    pub async fn start_uds_server(&self, runtime_dir: &Path) -> CoreResult<RuntimeHandle> {
        server::uds::start_server(self, runtime_dir, 0).await
    }

    pub async fn start_uds_server_with_port(
        &self,
        runtime_dir: &Path,
        http_port: u16,
    ) -> CoreResult<RuntimeHandle> {
        server::uds::start_server(self, runtime_dir, http_port).await
    }
}
