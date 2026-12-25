pub mod agent;
pub mod capture;
pub mod error;
pub mod host;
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
    SleepCursor, SleepRunReport, SleepScheduler, SleepState, SleepTrigger, UpdateSleepConfigReq,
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
pub use host::{ActiveVaultInfo, CoreHost, VaultSwitchResult};
pub use policy::egress::{EgressContext, EgressDecision, EgressPolicy, RepoReadKind};
pub use policy::path_guard::{parse_env_path_list, AccessMode, PathGuard};
use policy::path_guard::{
    canonicalize_existing_ancestor, path_starts_with_normalized, DEFAULT_PROTECTED_REL_PATHS,
};
pub use policy::settings::{
    resolve_startup_vault_root, vault_id_for_root, vault_runtime_dir, AppConfig, AppConfigStore,
    RecentVaultEntry, VaultSettings, VaultSettingsService, APP_CONFIG_FILE_NAME, SETTINGS_REL_PATH,
};
pub use policy::walk_filter::{VaultWalkFilter, WalkPurpose, HEAVY_BUILD_DIRS};
pub use project::embedded_index::{EmbeddedRepoIndex, EmbeddedRepoRef};
pub use project::glossary::{GlossaryService, GLOSSARY_REL_PATH};
pub use project::registry::{
    BindRepoReq, GitCommitSummary, GitSummary, ProjectManifest, ProjectRegistry, RepoFileContent,
    RepoManifest, RepoStatus, RepoTreeEntry, SpaceDirStatus, UpsertProjectBindingReq,
    UpsertSpaceReq, PROJECTS_REL_PATH,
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
    AssetData, GitignoreStatus, MoveOpResult, NoteDocument, TrashOpResult, TreeEntry,
    TreeEntryKind, VaultService,
};
use vault::service::{atomic_write_bytes, is_agent_kb_path};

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
            None,
            Arc::new(MemorySecretStore::new()),
            None,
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
            None,
            Arc::new(MemorySecretStore::new()),
            None,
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
            None,
            secrets,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_runtime_options(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        shadow_db_path: &Path,
        runtime_dir: PathBuf,
        config_dir: Option<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        helper_binary: Option<PathBuf>,
    ) -> CoreResult<Self> {
        Self::build(
            vault_root,
            extra_deny,
            protected,
            Some(shadow_db_path),
            runtime_dir,
            config_dir,
            secrets,
            helper_binary,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        shadow_db_path: Option<&Path>,
        runtime_dir: PathBuf,
        config_dir: Option<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        helper_binary: Option<PathBuf>,
    ) -> CoreResult<Self> {
        let guard = Arc::new(PathGuard::new(vault_root, extra_deny.clone(), protected.clone())?);
        let (events, _) = broadcast::channel(256);
        let settings = Arc::new(
            VaultSettingsService::new(Arc::clone(&guard), extra_deny, protected)?
                .with_events(events.clone()),
        );
        let embedded_index = Arc::new(EmbeddedRepoIndex::new());
        let egress = Arc::new(
            EgressPolicy::new(Arc::clone(&guard))
                .with_embedded_index(Arc::clone(&embedded_index)),
        );
        let vault = Arc::new(
            VaultService::new(Arc::clone(&guard))
                .with_events(events.clone())
                .with_settings(Arc::clone(&settings))
                .with_embedded_index(Arc::clone(&embedded_index)),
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
        let sleep_slot: Arc<OnceLock<Weak<SleepScheduler>>> = Arc::new(OnceLock::new());
        let projects = Arc::new(
            ProjectRegistry::new(
                Arc::clone(&guard),
                Arc::clone(&egress),
                Arc::clone(&vault),
                Arc::clone(&graph),
                events.clone(),
            )
            .with_embedded_index(Arc::clone(&embedded_index))
            .with_sleep_slot(Arc::clone(&sleep_slot)),
        );
        projects.refresh_embedded_index();
        let glossary = Arc::new(GlossaryService::new(Arc::clone(&guard)));
        let proposals_dir = shadow_db_path.map(|_| runtime_dir.join("proposals"));
        let proposals = Arc::new(
            ProposalService::new(
                Arc::clone(&guard),
                Arc::clone(&vault),
                Arc::clone(&graph),
                events.clone(),
                proposals_dir,
            )?
            .with_embedded_index(Arc::clone(&embedded_index)),
        );
        let mut capture_svc = CaptureOrchestrator::new(
            Arc::clone(&guard),
            Arc::clone(&vault),
            Arc::clone(&graph),
            Arc::clone(&glossary),
            events.clone(),
            runtime_dir.clone(),
            Arc::clone(&secrets),
        )
        .with_embedded_index(Arc::clone(&embedded_index));
        if let Some(bin) = helper_binary {
            capture_svc = capture_svc.with_helper_binary(bin);
        }
        let capture = Arc::new(capture_svc);
        let mut llm_svc = LlmManager::new(runtime_dir.clone(), Arc::clone(&secrets));
        if let Some(ref cfg_dir) = config_dir {
            llm_svc = llm_svc.with_config_dir(cfg_dir.clone());
        }
        let llm = Arc::new(llm_svc);
        let mut memsearch_svc = MemsearchBridge::new(
            Arc::clone(&guard),
            Arc::clone(&graph),
            Arc::clone(&glossary),
            runtime_dir.clone(),
        )
        .with_embedded_index(Arc::clone(&embedded_index));
        if let Some(ref cfg_dir) = config_dir {
            memsearch_svc = memsearch_svc.with_config_dir(cfg_dir.clone());
        }
        let memsearch = Arc::new(memsearch_svc);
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
            Arc::clone(&settings),
            Arc::clone(&embedded_index),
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

    /// Renames or moves a file or directory for `HumanUI`.
    /// - Rejects self-nesting (`a -> a/b`), overwrites, vault root, `.agent-kb/`, hard-deny,
    ///   and escaping/hard-deny symlinks (direct or nested inside a moved directory).
    /// - Automatically rewrites non-protected `[[wikilink]]` backlinks via the shared helper
    ///   shared with `ProposalService`, skipping read-only protected backlinks with warnings.
    /// - Moves companion audio referenced by frontmatter `audio:` for single `.md` notes.
    /// - Atomically migrates `.agent-kb/projects.yaml` (spaces, nested subspaces, embedded repos,
    ///   `wiki_page`) and `.agent-kb/settings.yaml` (`inbox_dir`, `attachments_dir`,
    ///   `protected_paths`, including preserving protection when renaming `notes/` or `private/`).
    pub fn rename_or_move_human(&self, from_rel: &str, to_rel: &str) -> CoreResult<MoveOpResult> {
        use std::collections::{BTreeMap, HashSet};
        use std::fs;
        use project::registry::{norm_rel_dir_key, replace_rel_prefix};
        use proposal::service::{
            collect_backlink_relink_edits, discover_companion_audio_moves,
            rewrite_audio_frontmatter, RelinkScanOptions,
        };

        let clean_from = normalize_move_rel_input(from_rel, "move source")?;
        let clean_to = normalize_move_rel_input(to_rel, "move destination")?;

        let from_abs = self
            .guard
            .resolve_vault_path(&clean_from, AccessMode::WriteHuman)?;
        let _to_abs = self
            .guard
            .resolve_vault_path(&clean_to, AccessMode::WriteHuman)?;

        let canonical_from = self.guard.relative_path(&from_abs)?;
        let canonical_to = self.guard.relative_path(&_to_abs)?;

        if canonical_from.is_empty()
            || canonical_from == "."
            || canonical_to.is_empty()
            || canonical_to == "."
        {
            return Err(CoreError::InvalidInput("cannot move vault root".into()));
        }
        if is_agent_kb_path(&canonical_from)
            || is_agent_kb_path(&clean_from)
            || is_agent_kb_path(&canonical_to)
            || is_agent_kb_path(&clean_to)
        {
            return Err(CoreError::AccessDenied(
                "cannot move internal '.agent-kb' directory or files".into(),
            ));
        }

        // Check raw lexical path too in case `clean_from` is a symlink pointing elsewhere in the vault.
        let raw_from = self.guard.vault_root().join(&clean_from);
        let raw_to = self.guard.vault_root().join(&clean_to);
        let from_meta = match fs::symlink_metadata(&raw_from) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::NotFound(format!(
                    "move source not found: {clean_from}"
                )));
            }
            Err(e) => return Err(CoreError::Io(e)),
        };

        let target_from_rel = if from_meta.file_type().is_symlink() {
            clean_from.clone()
        } else {
            canonical_from.clone()
        };
        let target_to_rel = clean_to.clone();

        // Compare exact casing so APFS case-only renames (e.g. `foo.md` -> `Foo.md`)
        // proceed to the `same_inode` check and `fs::rename` instead of being falsely
        // rejected as identical after `fs::canonicalize`.
        if target_from_rel == target_to_rel {
            return Err(CoreError::InvalidInput(format!(
                "move source and destination are identical: {target_from_rel}"
            )));
        }

        // Guard against self-nesting (e.g. `a -> a/b` or APFS case-folded `A/b`).
        let from_canon = fs::canonicalize(&from_abs)
            .unwrap_or_else(|_| canonicalize_existing_ancestor(&from_abs));
        let to_canon = canonicalize_existing_ancestor(&raw_to);
        let is_dir = from_meta.file_type().is_dir();
        if is_dir && path_starts_with_normalized(&to_canon, &from_canon) && from_canon != to_canon {
            return Err(CoreError::InvalidInput(format!(
                "cannot move directory '{target_from_rel}' into its own subdirectory '{target_to_rel}'"
            )));
        }

        // Reject overwriting existing destination (except verified same-inode case-only rename on macOS).
        if let Ok(to_meta) = fs::symlink_metadata(&raw_to) {
            let same_inode = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    from_meta.dev() == to_meta.dev() && from_meta.ino() == to_meta.ino()
                }
                #[cfg(not(unix))]
                {
                    let _ = &to_meta;
                    false
                }
            };
            if !same_inode {
                return Err(CoreError::Conflict(format!(
                    "move destination already exists: {target_to_rel}"
                )));
            }
        }

        // Reject directories containing symlinks that escape the vault or point into hard-deny zones.
        if is_dir {
            validate_no_escaping_symlinks(self.guard.as_ref(), &raw_from)?;
        }

        let (relinked_files, warnings, updated_spaces, moved_audio_pairs) = {
            let _lock = self.vault.lock_write()?;

            // 1. Collect moved markdown note pairs for backlink scanning.
            let mut moved_md_pairs: Vec<(String, String)> = Vec::new();
            let mut single_note_orig: Option<(Vec<u8>, Option<Vec<u8>>)> = None;
            let mut audio_moves: Vec<(String, String)> = Vec::new();

            if is_dir {
                collect_markdown_files_for_move(
                    self.guard.as_ref(),
                    &raw_from,
                    &target_from_rel,
                    &target_to_rel,
                    &mut moved_md_pairs,
                );
            } else if is_markdown_filename(&target_from_rel) && !from_meta.file_type().is_symlink() {
                moved_md_pairs.push((target_from_rel.clone(), target_to_rel.clone()));
                let orig_bytes = fs::read(&raw_from)?;
                if let Ok(orig_text) = String::from_utf8(orig_bytes.clone()) {
                    let discovered = discover_companion_audio_moves(
                        self.guard.as_ref(),
                        &target_from_rel,
                        &target_to_rel,
                        &orig_text,
                        AccessMode::WriteHuman,
                    );
                    for (af_rel, at_rel) in discovered {
                        let af_abs = self.guard.vault_root().join(&af_rel);
                        let at_abs = self.guard.vault_root().join(&at_rel);
                        if af_abs.is_file() && fs::symlink_metadata(&at_abs).is_err() {
                            audio_moves.push((af_rel, at_rel));
                        }
                    }
                    let rewritten = rewrite_audio_frontmatter(
                        &orig_text,
                        &target_from_rel,
                        &target_to_rel,
                        &audio_moves,
                    );
                    let updated_bytes = (rewritten != orig_text).then(|| rewritten.into_bytes());
                    single_note_orig = Some((orig_bytes, updated_bytes));
                }
            }

            // 2. Scan and stage wikilink rewrites using the shared canonical helper.
            let mut staged_contents: BTreeMap<String, String> = BTreeMap::new();
            let mut prev_file_bytes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
            let mut all_warnings = Vec::new();
            let empty_skips = HashSet::new();

            for (old_note_rel, new_note_rel) in &moved_md_pairs {
                let (edits, note_warnings) = collect_backlink_relink_edits(
                    RelinkScanOptions {
                        guard: self.guard.as_ref(),
                        graph: self.graph.as_ref(),
                        from_rel: old_note_rel,
                        to_rel: new_note_rel,
                        access_mode: AccessMode::WriteHuman,
                        skip_paths: &empty_skips,
                        sleep_egress: None,
                        sleep_acl: None,
                    },
                    &mut staged_contents,
                )?;
                all_warnings.extend(note_warnings);
                for edit in edits {
                    prev_file_bytes.entry(edit.path.clone()).or_insert_with(|| {
                        fs::read(self.guard.vault_root().join(&edit.path)).unwrap_or_default()
                    });
                }
            }

            // 3. Plan projects.yaml & settings.yaml migrations before touching disk.
            let (prev_projects_bytes, next_projects_bytes, updated_spaces) = self
                .projects
                .plan_move_migration_unlocked(&target_from_rel, &target_to_rel)?;

            let prev_settings = self.settings.load()?;
            let mut next_settings = prev_settings.clone();
            let mut settings_changed = false;

            if let Some(ref inbox) = next_settings.inbox_dir {
                if let Some(migrated) = replace_rel_prefix(inbox, &target_from_rel, &target_to_rel) {
                    next_settings.inbox_dir = Some(migrated);
                    settings_changed = true;
                }
            }
            if let Some(migrated) =
                replace_rel_prefix(&next_settings.attachments_dir, &target_from_rel, &target_to_rel)
            {
                next_settings.attachments_dir = migrated;
                settings_changed = true;
            }
            for prot in &mut next_settings.protected_paths {
                if !prot.starts_with('/') {
                    if let Some(migrated) = replace_rel_prefix(prot, &target_from_rel, &target_to_rel) {
                        *prot = migrated;
                        settings_changed = true;
                    }
                }
            }
            // Preserve read-only protection when human renames built-in `notes/` or `private/`.
            let from_key = norm_rel_dir_key(&target_from_rel);
            let is_builtin_protected_root = DEFAULT_PROTECTED_REL_PATHS
                .iter()
                .any(|p| norm_rel_dir_key(p) == from_key);
            if is_builtin_protected_root {
                let to_key = norm_rel_dir_key(&target_to_rel);
                if !next_settings
                    .protected_paths
                    .iter()
                    .any(|p| norm_rel_dir_key(p) == to_key)
                {
                    next_settings.protected_paths.push(target_to_rel.clone());
                    settings_changed = true;
                }
            }

            // 4. Execute filesystem rename (creating destination parent if needed).
            let dest_parent = raw_to.parent().ok_or_else(|| {
                CoreError::InvalidInput("move destination has no parent directory".into())
            })?;
            if !dest_parent.exists() {
                fs::create_dir_all(dest_parent)?;
            }
            fs::rename(&raw_from, &raw_to)?;

            // Track committed side effects for rollback on unexpected IO errors.
            let mut moved_audio_done: Vec<(PathBuf, PathBuf)> = Vec::new();
            let mut written_relinks: Vec<(PathBuf, Vec<u8>)> = Vec::new();
            let mut projects_written = false;
            let mut relinked_files: Vec<String> = Vec::new();

            let apply_res = (|| -> CoreResult<()> {
                // 5. Move companion audio and update moved note frontmatter.
                for (af_rel, at_rel) in &audio_moves {
                    let af_abs = self.guard.vault_root().join(af_rel);
                    let at_abs = self.guard.vault_root().join(at_rel);
                    if let Some(ap) = at_abs.parent() {
                        if !ap.exists() {
                            fs::create_dir_all(ap)?;
                        }
                    }
                    fs::rename(&af_abs, &at_abs)?;
                    moved_audio_done.push((af_abs, at_abs));
                }

                if let Some((_orig, Some(ref updated))) = &single_note_orig {
                    atomic_write_bytes(dest_parent, &raw_to, updated)?;
                }

                // 6. Apply cumulative backlink rewrites (remapping paths inside moved folder).
                for (orig_rel, new_content) in &staged_contents {
                    let dest_rel = if is_dir {
                        replace_rel_prefix(orig_rel, &target_from_rel, &target_to_rel)
                            .unwrap_or_else(|| orig_rel.clone())
                    } else {
                        orig_rel.clone()
                    };
                    let dest_abs = self.guard.vault_root().join(&dest_rel);
                    if !dest_abs.is_file() {
                        continue;
                    }
                    let parent = dest_abs.parent().ok_or_else(|| {
                        CoreError::InvalidInput("relink target has no parent directory".into())
                    })?;
                    let prev_bytes = prev_file_bytes
                        .get(orig_rel)
                        .cloned()
                        .unwrap_or_else(|| fs::read(&dest_abs).unwrap_or_default());
                    atomic_write_bytes(parent, &dest_abs, new_content.as_bytes())?;
                    written_relinks.push((dest_abs, prev_bytes));
                    relinked_files.push(dest_rel);
                }

                // 7. Update projects.yaml atomically and refresh embedded index.
                if let Some(ref next_proj_bytes) = next_projects_bytes {
                    self.projects.write_projects_yaml_unlocked(next_proj_bytes)?;
                    projects_written = true;
                }

                // 8. Update settings.yaml & hot-reload PathGuard dynamic rules.
                if settings_changed {
                    self.settings.update(CallerRole::HumanUI, next_settings)?;
                }

                Ok(())
            })();

            if let Err(err) = apply_res {
                if projects_written {
                    let _ = self
                        .projects
                        .restore_projects_yaml_unlocked(prev_projects_bytes.as_deref());
                }
                for (path, prev) in written_relinks.into_iter().rev() {
                    if let Some(parent) = path.parent() {
                        let _ = atomic_write_bytes(parent, &path, &prev);
                    }
                }
                if let Some((ref orig, Some(_))) = single_note_orig {
                    let _ = atomic_write_bytes(dest_parent, &raw_to, orig);
                }
                for (af_abs, at_abs) in moved_audio_done.into_iter().rev() {
                    let _ = fs::rename(&at_abs, &af_abs);
                }
                let _ = fs::rename(&raw_to, &raw_from);
                return Err(err);
            }

            (relinked_files, all_warnings, updated_spaces, audio_moves)
        };

        // 9. Refresh shadow index outside write lock.
        let _ = self.graph.remove_path_or_prefix(&target_from_rel);
        for (af_rel, at_rel) in &moved_audio_pairs {
            let _ = self.graph.remove_file(af_rel);
            let _ = self.graph.index_file(at_rel);
        }
        if raw_to.is_dir() {
            let _ = self.graph.index_dir(&raw_to);
        } else {
            let _ = self.graph.index_file(&target_to_rel);
        }
        for rel in &relinked_files {
            let _ = self.graph.index_file(rel);
        }

        let _ = self.events.send(CoreEvent::VaultChanged);

        Ok(MoveOpResult {
            from: target_from_rel,
            to: target_to_rel,
            relinked_files,
            warnings,
            updated_spaces,
        })
    }

    /// Safely moves a file or directory to the OS Trash (`trash::delete`) for `HumanUI`.
    /// Never calls `fs::remove_dir_all`. Blocks vault root, hard-deny zones, escaping symlinks,
    /// and `.agent-kb/`. Synchronously prunes any registered spaces at or inside the trashed path.
    pub fn trash_item_human(&self, rel_path: &str) -> CoreResult<TrashOpResult> {
        use std::fs;

        let clean = rel_path.trim().replace('\\', "/");
        let clean = clean.trim_matches('/');
        if clean.is_empty() || clean == "." {
            return Err(CoreError::InvalidInput(
                "cannot trash vault root".into(),
            ));
        }

        let abs_resolved = self
            .guard
            .resolve_vault_path(clean, AccessMode::WriteHuman)?;
        let canonical_rel = self.guard.relative_path(&abs_resolved)?;
        if canonical_rel.is_empty() || canonical_rel == "." {
            return Err(CoreError::InvalidInput(
                "cannot trash vault root".into(),
            ));
        }
        if is_agent_kb_path(&canonical_rel) || is_agent_kb_path(clean) {
            return Err(CoreError::AccessDenied(
                "cannot trash internal '.agent-kb' directory or files".into(),
            ));
        }

        let raw_abs = self.guard.vault_root().join(clean);
        let meta = match fs::symlink_metadata(&raw_abs) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::NotFound(format!("path not found: {clean}")));
            }
            Err(e) => return Err(CoreError::Io(e)),
        };

        let target_rel = if meta.file_type().is_symlink() {
            clean.to_string()
        } else {
            canonical_rel
        };

        let removed_spaces = {
            let _lock = self.vault.lock_write()?;
            trash::delete(&raw_abs).map_err(|e| {
                CoreError::Internal(format!("failed to move '{target_rel}' to Trash: {e}"))
            })?;
            self.projects.prune_for_trash_unlocked(&target_rel)?
        };

        let _ = self.graph.remove_path_or_prefix(&target_rel);
        for sid in &removed_spaces {
            let _ = self.sleep.remove_space_cursor(sid);
        }
        let _ = self.events.send(CoreEvent::VaultChanged);

        Ok(TrashOpResult {
            path: target_rel,
            removed_spaces,
        })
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

    /// Updates `.agent-kb/settings.yaml` for `HumanUI`, hot-reloads `PathGuard`,
    /// and evicts any newly added `extra_deny_paths` from the shadow index immediately.
    /// Does NOT trigger full reindex when toggling `show_dotfiles`.
    pub fn update_vault_settings_human(
        &self,
        next: VaultSettings,
    ) -> CoreResult<VaultSettings> {
        let prev = self.settings.current();
        let updated = self.settings.update(CallerRole::HumanUI, next)?;
        for entry in &updated.extra_deny_paths {
            if !prev.extra_deny_paths.contains(entry) {
                let rel = if Path::new(entry).is_absolute() {
                    self.guard.relative_path(Path::new(entry)).ok()
                } else {
                    Some(entry.clone())
                };
                if let Some(rel_path) = rel {
                    let _ = self.graph.remove_path_or_prefix(&rel_path);
                }
            }
        }
        Ok(updated)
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

fn normalize_move_rel_input(raw: &str, label: &str) -> CoreResult<String> {
    if raw.contains('\0') {
        return Err(CoreError::AccessDenied(format!(
            "{label} path contains null byte"
        )));
    }
    let replaced = raw.trim().replace('\\', "/");
    if replaced.starts_with('/') {
        return Err(CoreError::AccessDenied(format!(
            "{label} must be a relative vault path: {raw}"
        )));
    }
    let mut segments: Vec<&str> = Vec::new();
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                return Err(CoreError::AccessDenied(format!(
                    "{label} must not contain '..' segments: {raw}"
                )));
            }
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        return Err(CoreError::InvalidInput(format!(
            "{label} path must not be empty"
        )));
    }
    Ok(segments.join("/"))
}

fn is_markdown_filename(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

fn validate_no_escaping_symlinks(guard: &PathGuard, dir: &Path) -> CoreResult<()> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    for item in rd.flatten() {
        let raw_path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(&raw_path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            let rel = guard.relative_path(&raw_path)?;
            guard.resolve_vault_path(&rel, AccessMode::Read)?;
        } else if meta.file_type().is_dir() && name != ".git" {
            validate_no_escaping_symlinks(guard, &raw_path)?;
        }
    }
    Ok(())
}

fn collect_markdown_files_for_move(
    guard: &PathGuard,
    dir: &Path,
    from_prefix: &str,
    to_prefix: &str,
    out: &mut Vec<(String, String)>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for item in rd.flatten() {
        let raw_path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(&raw_path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.file_type().is_dir() {
            if VaultWalkFilter::should_skip_entry(&name, true, WalkPurpose::IndexAndSleep, false) {
                continue;
            }
            collect_markdown_files_for_move(guard, &raw_path, from_prefix, to_prefix, out);
        } else if meta.file_type().is_file() && is_markdown_filename(&name) {
            if let Ok(rel) = guard.relative_path(&raw_path) {
                if let Some(new_rel) = project::registry::replace_rel_prefix(&rel, from_prefix, to_prefix) {
                    out.push((rel, new_rel));
                }
            }
        }
    }
}
