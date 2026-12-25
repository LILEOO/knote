use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::broadcast;
use uuid::Uuid;

use crate::agent::sleep::SleepAcl;
use crate::error::{CoreError, CoreResult};
use crate::policy::egress::{EgressContext, EgressDecision, EgressPolicy};
use crate::policy::path_guard::{path_to_forward_slashes, AccessMode, PathGuard};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::project::glossary::{merge_glossary_yaml, GLOSSARY_REL_PATH};
use crate::project::registry::{
    merge_projects_yaml_with_repo, validate_external_repo_not_overlapping_vault,
    PROJECTS_REL_PATH,
};
use crate::proposal::types::{
    compute_unified_diff, ApproveResult, CallerRole, CreateProposalReq, EditFileOp, Proposal,
    ProposalOp, ProposalStatus, ProposalWarning,
};
use crate::server::uds::CoreEvent;
use crate::vault::frontmatter::parse_frontmatter;
use crate::vault::graph::MarkdownGraphEngine;
use crate::vault::service::{atomic_write_bytes, sha256_hex, VaultService};

const ABSENT_SHA_SENTINEL: &str = "ABSENT";

pub struct ProposalService {
    guard: Arc<PathGuard>,
    vault: Arc<VaultService>,
    graph: Arc<MarkdownGraphEngine>,
    events: broadcast::Sender<CoreEvent>,
    storage_dir: Option<PathBuf>,
    memory_store: Mutex<BTreeMap<String, Proposal>>,
    store_lock: Mutex<()>,
    embedded_index: Option<Arc<EmbeddedRepoIndex>>,
}

impl ProposalService {
    pub fn new(
        guard: Arc<PathGuard>,
        vault: Arc<VaultService>,
        graph: Arc<MarkdownGraphEngine>,
        events: broadcast::Sender<CoreEvent>,
        storage_dir: Option<PathBuf>,
    ) -> CoreResult<Self> {
        if let Some(ref dir) = storage_dir {
            fs::create_dir_all(dir)?;
        }
        Ok(Self {
            guard,
            vault,
            graph,
            events,
            storage_dir,
            memory_store: Mutex::new(BTreeMap::new()),
            store_lock: Mutex::new(()),
            embedded_index: None,
        })
    }

    pub fn with_embedded_index(mut self, embedded_index: Arc<EmbeddedRepoIndex>) -> Self {
        self.embedded_index = Some(embedded_index);
        self
    }

    fn reject_if_embedded(&self, rel_path: &str) -> CoreResult<()> {
        if self
            .embedded_index
            .as_ref()
            .is_some_and(|idx| idx.is_embedded_repo_path(rel_path))
        {
            return Err(CoreError::AccessDenied(format!(
                "proposals may not modify files inside embedded code repo '{rel_path}'"
            )));
        }
        Ok(())
    }

    fn sleep_egress_policy(&self) -> EgressPolicy {
        let policy = EgressPolicy::new(Arc::clone(&self.guard));
        match self.embedded_index {
            Some(ref idx) => policy.with_embedded_index(Arc::clone(idx)),
            None => policy,
        }
    }

    pub fn storage_dir(&self) -> Option<&Path> {
        self.storage_dir.as_deref()
    }

    pub fn pending_count(&self) -> CoreResult<usize> {
        Ok(self.list(Some(ProposalStatus::Pending))?.len())
    }

    pub fn get(&self, id: &str) -> CoreResult<Proposal> {
        validate_proposal_id(id)?;
        let _lock = self
            .store_lock
            .lock()
            .map_err(|_| CoreError::Internal("proposal store lock poisoned".into()))?;
        self.load_unlocked(id)
    }

    pub fn list(&self, status: Option<ProposalStatus>) -> CoreResult<Vec<Proposal>> {
        let _lock = self
            .store_lock
            .lock()
            .map_err(|_| CoreError::Internal("proposal store lock poisoned".into()))?;
        let mut items = self.load_all_unlocked()?;
        if let Some(filter) = status {
            items.retain(|p| p.status == filter);
        }
        items.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        Ok(items)
    }

    pub fn create(&self, caller: CallerRole, req: CreateProposalReq) -> CoreResult<Proposal> {
        let title = req.title.trim().to_string();
        if title.is_empty() {
            return Err(CoreError::InvalidInput("proposal title must not be empty".into()));
        }
        if req.ops.is_empty() {
            return Err(CoreError::InvalidInput(
                "proposal must contain at least one operation".into(),
            ));
        }

        let mut normalized_ops = Vec::with_capacity(req.ops.len());
        let mut warnings = Vec::new();
        let mut move_locks = BTreeMap::new();

        let sleep_acl = (caller == CallerRole::SleepAgent)
            .then(|| SleepAcl::load_live(&self.guard));
        let sleep_egress = (caller == CallerRole::SleepAgent).then(|| self.sleep_egress_policy());

        for op in req.ops {
            if let (Some(ref egress), Some(ref acl)) = (&sleep_egress, &sleep_acl) {
                validate_sleep_agent_op(&self.guard, egress, acl, &op, &req.source_refs)?;
            }
            match op {
                ProposalOp::EditFile {
                    path,
                    base_sha256,
                    new_content,
                    unified_diff: _,
                } => {
                    let abs = self
                        .guard
                        .resolve_vault_path(&path, AccessMode::WriteAgent)?;
                    let canonical_rel = self.guard.relative_path(&abs)?;
                    self.reject_if_embedded(&canonical_rel)?;
                    let old_content = fs::read_to_string(&abs).map_err(|e| {
                        if e.kind() == std::io::ErrorKind::NotFound {
                            CoreError::NotFound(format!("edit target not found: {canonical_rel}"))
                        } else {
                            CoreError::Io(e)
                        }
                    })?;
                    let actual_sha = if base_sha256.trim().is_empty() {
                        sha256_hex(old_content.as_bytes())
                    } else {
                        base_sha256
                    };
                    // Always derive unified_diff server-side from actual disk content vs new_content
                    // so callers cannot spoof a benign preview diff.
                    let diff = compute_unified_diff(&canonical_rel, &old_content, &new_content);
                    normalized_ops.push(ProposalOp::EditFile {
                        path: canonical_rel,
                        base_sha256: actual_sha,
                        new_content,
                        unified_diff: diff,
                    });
                }
                ProposalOp::CreateFile { path, content } => {
                    let abs = self
                        .guard
                        .resolve_vault_path(&path, AccessMode::WriteAgent)?;
                    let canonical_rel = self.guard.relative_path(&abs)?;
                    self.reject_if_embedded(&canonical_rel)?;
                    normalized_ops.push(ProposalOp::CreateFile {
                        path: canonical_rel,
                        content,
                    });
                }
                ProposalOp::MoveAndRelink {
                    from,
                    to,
                    companion_audio_moves,
                    relink_edits,
                } => {
                    let (norm_op, op_warnings, op_locks) = self.prepare_move_and_relink(
                        caller,
                        from,
                        to,
                        companion_audio_moves,
                        relink_edits,
                    )?;
                    warnings.extend(op_warnings);
                    move_locks.extend(op_locks);
                    normalized_ops.push(norm_op);
                }
                ProposalOp::GlossaryMerge {
                    base_sha256,
                    entries,
                } => {
                    let abs = self
                        .guard
                        .resolve_vault_path(GLOSSARY_REL_PATH, AccessMode::WriteAgent)?;
                    let locked_sha = if !base_sha256.trim().is_empty() {
                        base_sha256
                    } else if abs.exists() {
                        sha256_hex(&fs::read(&abs)?)
                    } else {
                        ABSENT_SHA_SENTINEL.to_string()
                    };
                    if entries.is_empty() {
                        return Err(CoreError::InvalidInput(
                            "glossary_merge must contain at least one entry".into(),
                        ));
                    }
                    normalized_ops.push(ProposalOp::GlossaryMerge {
                        base_sha256: locked_sha,
                        entries,
                    });
                }
                ProposalOp::ProjectBind {
                    base_sha256,
                    project_id,
                    repo_id,
                    vault_dir,
                    repo_path,
                    allow_source_egress,
                } => {
                    let clean_id = project_id.trim().to_string();
                    if clean_id.is_empty() {
                        return Err(CoreError::InvalidInput(
                            "project_bind project_id must not be empty".into(),
                        ));
                    }
                    let clean_repo_id = repo_id
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let clean_vault_dir = match vault_dir {
                        Some(raw) => {
                            let t = raw.trim().replace('\\', "/").trim_matches('/').to_string();
                            if t.is_empty() {
                                None
                            } else {
                                if is_agent_kb_rel_path(&t) {
                                    return Err(CoreError::AccessDenied(
                                        "project_bind vault_dir cannot target '.agent-kb'".into(),
                                    ));
                                }
                                let _ = self.guard.resolve_vault_path(&t, AccessMode::List)?;
                                Some(t)
                            }
                        }
                        None => None,
                    };
                    if !repo_path.is_absolute() {
                        return Err(CoreError::InvalidInput(format!(
                            "project_bind repo_path must be absolute: {}",
                            repo_path.display()
                        )));
                    }
                    validate_external_repo_not_overlapping_vault(
                        &repo_path,
                        self.guard.vault_root(),
                    )?;
                    let abs = self
                        .guard
                        .resolve_vault_path(PROJECTS_REL_PATH, AccessMode::WriteAgent)?;
                    let locked_sha = match base_sha256 {
                        Some(s) if !s.trim().is_empty() => Some(s),
                        _ if abs.exists() => Some(sha256_hex(&fs::read(&abs)?)),
                        _ => Some(ABSENT_SHA_SENTINEL.to_string()),
                    };
                    normalized_ops.push(ProposalOp::ProjectBind {
                        base_sha256: locked_sha,
                        project_id: clean_id,
                        repo_id: clean_repo_id,
                        vault_dir: clean_vault_dir,
                        repo_path,
                        allow_source_egress,
                    });
                }
            }
        }

        let now = now_ms();
        let proposal = Proposal {
            id: format!("prop-{}", Uuid::new_v4().simple()),
            title,
            rationale: req.rationale,
            created_by: caller,
            status: ProposalStatus::Pending,
            ops: normalized_ops,
            source_refs: req.source_refs,
            warnings,
            move_locks,
            created_at_ms: now,
            updated_at_ms: now,
            resolution_reason: None,
            applied_paths: Vec::new(),
        };

        let pending_count = {
            let _lock = self
                .store_lock
                .lock()
                .map_err(|_| CoreError::Internal("proposal store lock poisoned".into()))?;
            self.save_unlocked(&proposal)?;
            self.load_all_unlocked()?
                .into_iter()
                .filter(|p| p.status == ProposalStatus::Pending)
                .count()
        };

        let _ = self.events.send(CoreEvent::ProposalUpdated {
            proposal_id: proposal.id.clone(),
            status: proposal.status,
            pending_count,
        });

        Ok(proposal)
    }

    pub fn approve(&self, caller: CallerRole, id: &str) -> CoreResult<ApproveResult> {
        if caller != CallerRole::HumanUI {
            return Err(CoreError::AccessDenied(
                "only HumanUI may approve proposals".into(),
            ));
        }
        validate_proposal_id(id)?;

        // Hold vault write_lock across preflight validation AND commit so external saves cannot
        // race between SHA-256 verification and atomic writes.
        let (updated_proposal, applied_paths, removed_paths, indexed_paths, pending_count) = {
            let _vault_lock = self.vault.lock_write()?;
            let _store_lock = self
                .store_lock
                .lock()
                .map_err(|_| CoreError::Internal("proposal store lock poisoned".into()))?;

            let mut proposal = self.load_unlocked(id)?;
            if proposal.status != ProposalStatus::Pending {
                return Err(CoreError::Conflict(format!(
                    "proposal '{id}' is already {:?}",
                    proposal.status
                )));
            }

            // Phase 1: preflight validate ALL ops BEFORE mutating a single byte on disk.
            let plan = self.build_commit_plan(&proposal)?;

            // Phase 2: apply plan with best-effort rollback on unexpected IO failure.
            let (applied, removed, indexed) = self.apply_commit_plan(&plan)?;

            proposal.status = ProposalStatus::Approved;
            proposal.updated_at_ms = now_ms();
            proposal.applied_paths = applied.clone();
            self.save_unlocked(&proposal)?;

            let pending = self
                .load_all_unlocked()?
                .into_iter()
                .filter(|p| p.status == ProposalStatus::Pending)
                .count();
            (proposal, applied, removed, indexed, pending)
        };

        // Phase 3: refresh shadow index & broadcast events outside locks.
        for old_rel in &removed_paths {
            if let Err(err) = self.graph.remove_file(old_rel) {
                tracing::warn!(path = %old_rel, error = %err, "failed to remove moved path from index");
            }
        }
        for rel in &indexed_paths {
            if let Err(err) = self.graph.index_file(rel) {
                tracing::warn!(path = %rel, error = %err, "failed to reindex applied proposal path");
            }
        }

        let _ = self.events.send(CoreEvent::ProposalUpdated {
            proposal_id: updated_proposal.id.clone(),
            status: updated_proposal.status,
            pending_count,
        });
        let _ = self.events.send(CoreEvent::VaultChanged);

        Ok(ApproveResult {
            proposal: updated_proposal,
            applied_paths,
        })
    }

    pub fn reject(
        &self,
        caller: CallerRole,
        id: &str,
        reason: Option<String>,
    ) -> CoreResult<Proposal> {
        if caller != CallerRole::HumanUI {
            return Err(CoreError::AccessDenied(
                "only HumanUI may reject proposals".into(),
            ));
        }
        validate_proposal_id(id)?;

        let (proposal, pending_count) = {
            let _lock = self
                .store_lock
                .lock()
                .map_err(|_| CoreError::Internal("proposal store lock poisoned".into()))?;
            let mut proposal = self.load_unlocked(id)?;
            if proposal.status != ProposalStatus::Pending {
                return Err(CoreError::Conflict(format!(
                    "proposal '{id}' is already {:?}",
                    proposal.status
                )));
            }
            proposal.status = ProposalStatus::Rejected;
            proposal.resolution_reason = reason.and_then(|r| {
                let t = r.trim().to_string();
                (!t.is_empty()).then_some(t)
            });
            proposal.updated_at_ms = now_ms();
            self.save_unlocked(&proposal)?;
            let pending = self
                .load_all_unlocked()?
                .into_iter()
                .filter(|p| p.status == ProposalStatus::Pending)
                .count();
            (proposal, pending)
        };

        let _ = self.events.send(CoreEvent::ProposalUpdated {
            proposal_id: proposal.id.clone(),
            status: proposal.status,
            pending_count,
        });

        Ok(proposal)
    }

    fn prepare_move_and_relink(
        &self,
        caller: CallerRole,
        from: String,
        to: String,
        companion_audio_moves: Vec<(String, String)>,
        supplied_relink_edits: Vec<EditFileOp>,
    ) -> CoreResult<(ProposalOp, Vec<ProposalWarning>, BTreeMap<String, String>)> {
        let sleep_acl = (caller == CallerRole::SleepAgent)
            .then(|| SleepAcl::load_live(&self.guard));
        let sleep_egress = (caller == CallerRole::SleepAgent).then(|| self.sleep_egress_policy());
        let from_abs = self
            .guard
            .resolve_vault_path(&from, AccessMode::WriteAgent)?;
        let to_abs = self
            .guard
            .resolve_vault_path(&to, AccessMode::WriteAgent)?;
        if !from_abs.exists() || from_abs.is_dir() {
            return Err(CoreError::NotFound(format!(
                "move source file not found: {from}"
            )));
        }
        let from_rel = self.guard.relative_path(&from_abs)?;
        let to_rel = self.guard.relative_path(&to_abs)?;
        self.reject_if_embedded(&from_rel)?;
        self.reject_if_embedded(&to_rel)?;
        if from_rel == to_rel {
            return Err(CoreError::InvalidInput(format!(
                "move source and destination are identical: {from_rel}"
            )));
        }
        if to_abs.exists() {
            return Err(CoreError::Conflict(format!(
                "move destination already exists: {to_rel}"
            )));
        }

        let source_bytes = fs::read(&from_abs)?;
        let source_sha = sha256_hex(&source_bytes);
        let source_content = String::from_utf8(source_bytes).map_err(|e| {
            CoreError::InvalidInput(format!("source note '{from_rel}' is not valid UTF-8: {e}"))
        })?;

        let mut locks = BTreeMap::new();
        locks.insert(from_rel.clone(), source_sha);

        // Normalize caller-provided companion audio moves first.
        let mut audio_moves: Vec<(String, String)> = Vec::new();
        let mut seen_audio_from: HashSet<String> = HashSet::new();
        for (a_from, a_to) in companion_audio_moves {
            let af_abs = self
                .guard
                .resolve_vault_path(&a_from, AccessMode::WriteAgent)?;
            let at_abs = self
                .guard
                .resolve_vault_path(&a_to, AccessMode::WriteAgent)?;
            if !af_abs.exists() || af_abs.is_dir() {
                return Err(CoreError::NotFound(format!(
                    "companion audio source not found: {a_from}"
                )));
            }
            if at_abs.exists() {
                return Err(CoreError::Conflict(format!(
                    "companion audio destination already exists: {a_to}"
                )));
            }
            let af_rel = self.guard.relative_path(&af_abs)?;
            let at_rel = self.guard.relative_path(&at_abs)?;
            self.reject_if_embedded(&af_rel)?;
            self.reject_if_embedded(&at_rel)?;
            if seen_audio_from.insert(af_rel.clone()) {
                locks.insert(af_rel.clone(), sha256_hex(&fs::read(&af_abs)?));
                audio_moves.push((af_rel, at_rel));
            }
        }

        // Auto-discover companion audio files referenced by YAML frontmatter `audio:`.
        let discovered_audio = discover_companion_audio_moves(
            &self.guard,
            &from_rel,
            &to_rel,
            &source_content,
            AccessMode::WriteAgent,
        );
        for (af_rel, at_rel) in discovered_audio {
            if seen_audio_from.contains(&af_rel) {
                continue;
            }
            let af_abs = self
                .guard
                .resolve_vault_path(&af_rel, AccessMode::WriteAgent)?;
            let at_abs = self
                .guard
                .resolve_vault_path(&at_rel, AccessMode::WriteAgent)?;
            if let (Some(ref egress), Some(ref acl)) = (&sleep_egress, &sleep_acl) {
                if !acl.is_strictly_inside_inbox(&af_rel)
                    || is_agent_kb_rel_path(&af_rel)
                    || is_agent_kb_rel_path(&at_rel)
                    || !matches!(
                        egress.check_vault_path(&af_rel, EgressContext::SleepScheduled),
                        Ok(EgressDecision::Allow)
                    )
                {
                    continue;
                }
            }
            if af_abs.is_file() && !at_abs.exists() {
                seen_audio_from.insert(af_rel.clone());
                locks.insert(af_rel.clone(), sha256_hex(&fs::read(&af_abs)?));
                audio_moves.push((af_rel, at_rel));
            }
        }

        // Normalize caller-supplied relink edits and strictly reject protected/hard-deny targets.
        let mut relink_map: BTreeMap<String, EditFileOp> = BTreeMap::new();
        for edit in supplied_relink_edits {
            let e_abs = self
                .guard
                .resolve_vault_path(&edit.path, AccessMode::WriteAgent)?;
            let e_rel = self.guard.relative_path(&e_abs)?;
            if is_agent_kb_rel_path(&e_rel) {
                return Err(CoreError::AccessDenied(format!(
                    "relink_edits may not modify '.agent-kb/' (denied '{e_rel}')"
                )));
            }
            self.reject_if_embedded(&e_rel)?;
            let old_content = fs::read_to_string(&e_abs).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    CoreError::NotFound(format!("relink edit target not found: {e_rel}"))
                } else {
                    CoreError::Io(e)
                }
            })?;
            let base_sha256 = if edit.base_sha256.trim().is_empty() {
                sha256_hex(old_content.as_bytes())
            } else {
                edit.base_sha256
            };
            // Always derive unified_diff server-side from actual disk content vs new_content
            // so callers cannot spoof a benign preview diff on relink edits.
            let unified_diff = compute_unified_diff(&e_rel, &old_content, &edit.new_content);
            relink_map.insert(
                e_rel.clone(),
                EditFileOp {
                    path: e_rel,
                    base_sha256,
                    new_content: edit.new_content,
                    unified_diff,
                },
            );
        }

        // Scan backlinks via the shared canonical helper so ProposalService and human rename/move stay aligned.
        let skip_paths: HashSet<String> = relink_map.keys().cloned().collect();
        let mut staged_contents: BTreeMap<String, String> = BTreeMap::new();
        let (auto_edits, warnings) = collect_backlink_relink_edits(
            RelinkScanOptions {
                guard: &self.guard,
                graph: &self.graph,
                from_rel: &from_rel,
                to_rel: &to_rel,
                access_mode: AccessMode::WriteAgent,
                skip_paths: &skip_paths,
                sleep_egress: sleep_egress.as_ref(),
                sleep_acl: sleep_acl.as_ref(),
            },
            &mut staged_contents,
        )?;
        for edit in auto_edits {
            relink_map.insert(edit.path.clone(), edit);
        }

        let op = ProposalOp::MoveAndRelink {
            from: from_rel,
            to: to_rel,
            companion_audio_moves: audio_moves,
            relink_edits: relink_map.into_values().collect(),
        };

        Ok((op, warnings, locks))
    }

    fn build_commit_plan(&self, proposal: &Proposal) -> CoreResult<CommitPlan> {
        let mut writes: Vec<PlannedWrite> = Vec::new();
        let mut moves: Vec<PlannedMove> = Vec::new();
        let mut claimed_writes: HashSet<PathBuf> = HashSet::new();
        let mut claimed_sources: HashSet<PathBuf> = HashSet::new();

        // Track cumulative content for .agent-kb/*.yaml if multiple ops target them in one proposal.
        let mut pending_glossary: Option<(String, Vec<u8>)> = None;
        let mut pending_projects: Option<(String, Vec<u8>)> = None;

        for op in &proposal.ops {
            match op {
                ProposalOp::EditFile {
                    path,
                    base_sha256,
                    new_content,
                    ..
                } => {
                    let abs = self
                        .guard
                        .resolve_vault_path(path, AccessMode::WriteAgent)?;
                    let rel = self.guard.relative_path(&abs)?;
                    self.reject_if_embedded(&rel)?;
                    let current = verify_existing_sha256(&abs, &rel, base_sha256)?;
                    if !claimed_writes.insert(abs.clone()) {
                        return Err(CoreError::Conflict(format!(
                            "duplicate write target in proposal: {rel}"
                        )));
                    }
                    writes.push(PlannedWrite {
                        abs_path: abs,
                        rel_path: rel,
                        bytes: new_content.as_bytes().to_vec(),
                        prev_bytes: Some(current),
                    });
                }
                ProposalOp::CreateFile { path, content } => {
                    let abs = self
                        .guard
                        .resolve_vault_path(path, AccessMode::WriteAgent)?;
                    let rel = self.guard.relative_path(&abs)?;
                    self.reject_if_embedded(&rel)?;
                    if abs.exists() {
                        return Err(CoreError::Conflict(format!(
                            "create target already exists on disk: {rel}"
                        )));
                    }
                    if !claimed_writes.insert(abs.clone()) {
                        return Err(CoreError::Conflict(format!(
                            "duplicate create target in proposal: {rel}"
                        )));
                    }
                    writes.push(PlannedWrite {
                        abs_path: abs,
                        rel_path: rel,
                        bytes: content.as_bytes().to_vec(),
                        prev_bytes: None,
                    });
                }
                ProposalOp::MoveAndRelink {
                    from,
                    to,
                    companion_audio_moves,
                    relink_edits,
                } => {
                    let from_abs = self
                        .guard
                        .resolve_vault_path(from, AccessMode::WriteAgent)?;
                    let to_abs = self
                        .guard
                        .resolve_vault_path(to, AccessMode::WriteAgent)?;
                    let from_rel = self.guard.relative_path(&from_abs)?;
                    let to_rel = self.guard.relative_path(&to_abs)?;
                    self.reject_if_embedded(&from_rel)?;
                    self.reject_if_embedded(&to_rel)?;

                    if !from_abs.exists() || from_abs.is_dir() {
                        return Err(CoreError::Conflict(format!(
                            "move source no longer exists: {from_rel}"
                        )));
                    }
                    if from_rel == to_rel {
                        return Err(CoreError::InvalidInput(format!(
                            "move source and destination are identical: {from_rel}"
                        )));
                    }
                    if to_abs.exists() {
                        return Err(CoreError::Conflict(format!(
                            "move destination already exists: {to_rel}"
                        )));
                    }
                    let orig_bytes = if let Some(expected) = proposal.move_locks.get(&from_rel) {
                        verify_existing_sha256(&from_abs, &from_rel, expected)?
                    } else {
                        fs::read(&from_abs)?
                    };

                    if !claimed_sources.insert(from_abs.clone())
                        || !claimed_writes.insert(to_abs.clone())
                    {
                        return Err(CoreError::Conflict(format!(
                            "conflicting move target in proposal: {from_rel} -> {to_rel}"
                        )));
                    }

                    let audio_map: Vec<(String, String)> = companion_audio_moves.clone();
                    let new_bytes = String::from_utf8(orig_bytes.clone())
                        .ok()
                        .and_then(|txt| {
                            let rewritten =
                                rewrite_audio_frontmatter(&txt, &from_rel, &to_rel, &audio_map);
                            (rewritten != txt).then(|| rewritten.into_bytes())
                        });

                    moves.push(PlannedMove {
                        from_abs,
                        from_rel,
                        to_abs,
                        to_rel,
                        orig_bytes,
                        new_bytes,
                    });

                    for (a_from, a_to) in companion_audio_moves {
                        let af_abs = self
                            .guard
                            .resolve_vault_path(a_from, AccessMode::WriteAgent)?;
                        let at_abs = self
                            .guard
                            .resolve_vault_path(a_to, AccessMode::WriteAgent)?;
                        let af_rel = self.guard.relative_path(&af_abs)?;
                        let at_rel = self.guard.relative_path(&at_abs)?;
                        self.reject_if_embedded(&af_rel)?;
                        self.reject_if_embedded(&at_rel)?;

                        if !af_abs.exists() || af_abs.is_dir() {
                            return Err(CoreError::Conflict(format!(
                                "companion audio source missing: {af_rel}"
                            )));
                        }
                        if at_abs.exists() {
                            return Err(CoreError::Conflict(format!(
                                "companion audio destination already exists: {at_rel}"
                            )));
                        }
                        let a_orig = if let Some(expected) = proposal.move_locks.get(&af_rel) {
                            verify_existing_sha256(&af_abs, &af_rel, expected)?
                        } else {
                            fs::read(&af_abs)?
                        };
                        if !claimed_sources.insert(af_abs.clone())
                            || !claimed_writes.insert(at_abs.clone())
                        {
                            return Err(CoreError::Conflict(format!(
                                "conflicting companion audio move in proposal: {af_rel} -> {at_rel}"
                            )));
                        }
                        moves.push(PlannedMove {
                            from_abs: af_abs,
                            from_rel: af_rel,
                            to_abs: at_abs,
                            to_rel: at_rel,
                            orig_bytes: a_orig,
                            new_bytes: None,
                        });
                    }

                    for edit in relink_edits {
                        let e_abs = self
                            .guard
                            .resolve_vault_path(&edit.path, AccessMode::WriteAgent)?;
                        let e_rel = self.guard.relative_path(&e_abs)?;
                        self.reject_if_embedded(&e_rel)?;
                        let current = verify_existing_sha256(&e_abs, &e_rel, &edit.base_sha256)?;
                        if !claimed_writes.insert(e_abs.clone()) {
                            return Err(CoreError::Conflict(format!(
                                "duplicate relink edit target in proposal: {e_rel}"
                            )));
                        }
                        writes.push(PlannedWrite {
                            abs_path: e_abs,
                            rel_path: e_rel,
                            bytes: edit.new_content.as_bytes().to_vec(),
                            prev_bytes: Some(current),
                        });
                    }
                }
                ProposalOp::GlossaryMerge {
                    base_sha256,
                    entries,
                } => {
                    let abs = self
                        .guard
                        .resolve_vault_path(GLOSSARY_REL_PATH, AccessMode::WriteAgent)?;
                    let rel = self.guard.relative_path(&abs)?;
                    let base_bytes = if let Some((_, ref staged)) = pending_glossary {
                        staged.clone()
                    } else {
                        read_optional_with_lock(
                            &abs,
                            &rel,
                            expected_state_for_proposal(non_empty_opt(base_sha256)),
                        )?
                        .unwrap_or_default()
                    };
                    let merged = merge_glossary_yaml(&base_bytes, entries)?;
                    pending_glossary = Some((rel, merged));
                }
                ProposalOp::ProjectBind {
                    base_sha256,
                    project_id,
                    repo_id,
                    vault_dir,
                    repo_path,
                    allow_source_egress,
                } => {
                    validate_external_repo_not_overlapping_vault(
                        repo_path,
                        self.guard.vault_root(),
                    )?;
                    if let Some(ref vd) = vault_dir {
                        if is_agent_kb_rel_path(vd) {
                            return Err(CoreError::AccessDenied(
                                "project_bind vault_dir cannot target '.agent-kb'".into(),
                            ));
                        }
                        let _ = self.guard.resolve_vault_path(vd, AccessMode::List)?;
                    }
                    let abs = self
                        .guard
                        .resolve_vault_path(PROJECTS_REL_PATH, AccessMode::WriteAgent)?;
                    let rel = self.guard.relative_path(&abs)?;
                    let base_bytes = if let Some((_, ref staged)) = pending_projects {
                        staged.clone()
                    } else {
                        read_optional_with_lock(
                            &abs,
                            &rel,
                            expected_state_for_proposal(base_sha256.as_deref()),
                        )?
                        .unwrap_or_default()
                    };
                    let merged = merge_projects_yaml_with_repo(
                        &base_bytes,
                        project_id,
                        repo_id.as_deref(),
                        repo_path,
                        *allow_source_egress,
                        None,
                        vault_dir.as_deref(),
                        None,
                    )?;
                    pending_projects = Some((rel, merged));
                }
            }
        }

        if let Some((rel, bytes)) = pending_glossary {
            let abs = self
                .guard
                .resolve_vault_path(&rel, AccessMode::WriteAgent)?;
            let prev = fs::read(&abs).ok();
            if !claimed_writes.insert(abs.clone()) {
                return Err(CoreError::Conflict(format!(
                    "conflicting write to {rel} in proposal"
                )));
            }
            writes.push(PlannedWrite {
                abs_path: abs,
                rel_path: rel,
                bytes,
                prev_bytes: prev,
            });
        }

        if let Some((rel, bytes)) = pending_projects {
            let abs = self
                .guard
                .resolve_vault_path(&rel, AccessMode::WriteAgent)?;
            let prev = fs::read(&abs).ok();
            if !claimed_writes.insert(abs.clone()) {
                return Err(CoreError::Conflict(format!(
                    "conflicting write to {rel} in proposal"
                )));
            }
            writes.push(PlannedWrite {
                abs_path: abs,
                rel_path: rel,
                bytes,
                prev_bytes: prev,
            });
        }

        // Prevent a move source from also being overwritten in the same transaction.
        for src in &claimed_sources {
            if claimed_writes.contains(src) {
                return Err(CoreError::Conflict(format!(
                    "proposal both moves and edits the same source path: {}",
                    src.display()
                )));
            }
        }

        Ok(CommitPlan { writes, moves })
    }

    fn apply_commit_plan(&self, plan: &CommitPlan) -> CoreResult<(Vec<String>, Vec<String>, Vec<String>)> {
        apply_commit_plan_with_remove(plan, |p| fs::remove_file(p))
    }

    fn save_unlocked(&self, proposal: &Proposal) -> CoreResult<()> {
        if let Some(ref dir) = self.storage_dir {
            fs::create_dir_all(dir)?;
            let path = dir.join(format!("{}.json", proposal.id));
            let bytes = serde_json::to_vec_pretty(proposal)?;
            atomic_write_bytes(dir, &path, &bytes)?;
            return Ok(());
        }
        let mut mem = self
            .memory_store
            .lock()
            .map_err(|_| CoreError::Internal("proposal memory store poisoned".into()))?;
        mem.insert(proposal.id.clone(), proposal.clone());
        Ok(())
    }

    fn load_unlocked(&self, id: &str) -> CoreResult<Proposal> {
        if let Some(ref dir) = self.storage_dir {
            let path = dir.join(format!("{id}.json"));
            let bytes = fs::read(&path).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    CoreError::NotFound(format!("proposal not found: {id}"))
                } else {
                    CoreError::Io(e)
                }
            })?;
            return Ok(serde_json::from_slice(&bytes)?);
        }
        let mem = self
            .memory_store
            .lock()
            .map_err(|_| CoreError::Internal("proposal memory store poisoned".into()))?;
        mem.get(id)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("proposal not found: {id}")))
    }

    fn load_all_unlocked(&self) -> CoreResult<Vec<Proposal>> {
        if let Some(ref dir) = self.storage_dir {
            if !dir.exists() {
                return Ok(Vec::new());
            }
            let mut out = Vec::new();
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with('.'))
                    .unwrap_or(false)
                {
                    continue;
                }
                let bytes = match fs::read(&p) {
                    Ok(b) => b,
                    Err(err) => {
                        tracing::warn!(
                            path = %p.display(),
                            error = %err,
                            "skipping unreadable proposal file"
                        );
                        continue;
                    }
                };
                match serde_json::from_slice::<Proposal>(&bytes) {
                    Ok(proposal) => out.push(proposal),
                    Err(err) => {
                        tracing::warn!(
                            path = %p.display(),
                            error = %err,
                            "skipping corrupt proposal JSON file"
                        );
                    }
                }
            }
            return Ok(out);
        }
        let mem = self
            .memory_store
            .lock()
            .map_err(|_| CoreError::Internal("proposal memory store poisoned".into()))?;
        Ok(mem.values().cloned().collect())
    }
}

struct PlannedWrite {
    abs_path: PathBuf,
    rel_path: String,
    bytes: Vec<u8>,
    prev_bytes: Option<Vec<u8>>,
}

struct PlannedMove {
    from_abs: PathBuf,
    from_rel: String,
    to_abs: PathBuf,
    to_rel: String,
    orig_bytes: Vec<u8>,
    new_bytes: Option<Vec<u8>>,
}

struct CommitPlan {
    writes: Vec<PlannedWrite>,
    moves: Vec<PlannedMove>,
}

fn apply_commit_plan_with_remove<F>(
    plan: &CommitPlan,
    remove_src: F,
) -> CoreResult<(Vec<String>, Vec<String>, Vec<String>)>
where
    F: Fn(&Path) -> std::io::Result<()>,
{
    let mut applied_writes: Vec<&PlannedWrite> = Vec::new();
    let mut applied_moves: Vec<&PlannedMove> = Vec::new();
    // Track destination paths created by copy/atomic_write immediately before remove_file so
    // rollback cleans up partial moves even when source deletion fails.
    let mut created_dest_paths: Vec<PathBuf> = Vec::new();
    let mut applied_paths: Vec<String> = Vec::new();
    let mut removed_paths: Vec<String> = Vec::new();
    let mut indexed_paths: Vec<String> = Vec::new();

    let run = (|| -> CoreResult<()> {
        for m in &plan.moves {
            let dest_parent = m.to_abs.parent().ok_or_else(|| {
                CoreError::InvalidInput("move destination has no parent directory".into())
            })?;
            if !dest_parent.exists() {
                fs::create_dir_all(dest_parent)?;
            }
            if let Some(ref updated_bytes) = m.new_bytes {
                atomic_write_bytes(dest_parent, &m.to_abs, updated_bytes)?;
                created_dest_paths.push(m.to_abs.clone());
                remove_src(&m.from_abs)?;
            } else {
                match fs::rename(&m.from_abs, &m.to_abs) {
                    Ok(()) => {}
                    Err(_) => {
                        atomic_write_bytes(dest_parent, &m.to_abs, &m.orig_bytes)?;
                        created_dest_paths.push(m.to_abs.clone());
                        remove_src(&m.from_abs)?;
                    }
                }
            }
            applied_moves.push(m);
            removed_paths.push(m.from_rel.clone());
            indexed_paths.push(m.to_rel.clone());
            applied_paths.push(format!("{} -> {}", m.from_rel, m.to_rel));
        }

        for w in &plan.writes {
            let parent = w.abs_path.parent().ok_or_else(|| {
                CoreError::InvalidInput("write target has no parent directory".into())
            })?;
            if !parent.exists() {
                fs::create_dir_all(parent)?;
            }
            atomic_write_bytes(parent, &w.abs_path, &w.bytes)?;
            applied_writes.push(w);
            indexed_paths.push(w.rel_path.clone());
            applied_paths.push(w.rel_path.clone());
        }

        Ok(())
    })();

    if let Err(err) = run {
        for w in applied_writes.into_iter().rev() {
            match &w.prev_bytes {
                Some(prev) => {
                    if let Some(parent) = w.abs_path.parent() {
                        let _ = atomic_write_bytes(parent, &w.abs_path, prev);
                    }
                }
                None => {
                    let _ = fs::remove_file(&w.abs_path);
                }
            }
        }
        for m in applied_moves.into_iter().rev() {
            if let Some(src_parent) = m.from_abs.parent() {
                let _ = fs::create_dir_all(src_parent);
                let _ = atomic_write_bytes(src_parent, &m.from_abs, &m.orig_bytes);
            }
            let _ = fs::remove_file(&m.to_abs);
        }
        for dest in created_dest_paths.into_iter().rev() {
            let _ = fs::remove_file(&dest);
        }
        return Err(err);
    }

    Ok((applied_paths, removed_paths, indexed_paths))
}

fn verify_existing_sha256(abs_path: &Path, rel_path: &str, expected: &str) -> CoreResult<Vec<u8>> {
    let bytes = fs::read(abs_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::Conflict(format!("file '{rel_path}' no longer exists on disk"))
        } else {
            CoreError::Io(e)
        }
    })?;
    let current = sha256_hex(&bytes);
    if current != expected {
        return Err(CoreError::Conflict(format!(
            "file '{rel_path}' was modified externally (expected sha256 {expected}, found {current})"
        )));
    }
    Ok(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectedFileState<'a> {
    Absent,
    Sha256(&'a str),
}

fn expected_state_for_proposal(raw: Option<&str>) -> ExpectedFileState<'_> {
    match raw.map(str::trim) {
        None | Some("") | Some(ABSENT_SHA_SENTINEL) => ExpectedFileState::Absent,
        Some(hex) => ExpectedFileState::Sha256(hex),
    }
}

fn read_optional_with_lock(
    abs_path: &Path,
    rel_path: &str,
    expected: ExpectedFileState<'_>,
) -> CoreResult<Option<Vec<u8>>> {
    match fs::read(abs_path) {
        Ok(bytes) => match expected {
            ExpectedFileState::Absent => Err(CoreError::Conflict(format!(
                "file '{rel_path}' was created externally after proposal creation (expected absent)"
            ))),
            ExpectedFileState::Sha256(exp) => {
                let current = sha256_hex(&bytes);
                if current != exp {
                    return Err(CoreError::Conflict(format!(
                        "file '{rel_path}' was modified externally (expected sha256 {exp}, found {current})"
                    )));
                }
                Ok(Some(bytes))
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match expected {
            ExpectedFileState::Absent => Ok(None),
            ExpectedFileState::Sha256(exp) => {
                if exp == sha256_hex(b"") {
                    Ok(None)
                } else {
                    Err(CoreError::Conflict(format!(
                        "file '{rel_path}' does not exist on disk (expected sha256 {exp})"
                    )))
                }
            }
        },
        Err(e) => Err(CoreError::Io(e)),
    }
}

fn non_empty_opt(s: &str) -> Option<&str> {
    let trimmed = s.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn is_wiki_rel_path(rel_path: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let Some(first) = rel_path.split('/').find(|s| !s.is_empty()) else {
        return false;
    };
    let key: String = first.nfc().flat_map(char::to_lowercase).collect();
    key == "wiki"
}

fn is_agent_kb_rel_path(rel_path: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let Some(first) = rel_path.split('/').find(|s| !s.is_empty()) else {
        return false;
    };
    let key: String = first.nfc().flat_map(char::to_lowercase).collect();
    key == ".agent-kb"
}

fn validate_sleep_agent_op(
    guard: &PathGuard,
    egress: &EgressPolicy,
    sleep_acl: &SleepAcl,
    op: &ProposalOp,
    source_refs: &[crate::proposal::types::SourceRef],
) -> CoreResult<()> {
    match op {
        ProposalOp::GlossaryMerge { .. } => Ok(()),
        ProposalOp::EditFile { path, .. } | ProposalOp::CreateFile { path, .. } => {
            let abs = guard.resolve_vault_path(path, AccessMode::WriteAgent)?;
            let canonical_rel = guard.relative_path(&abs)?;
            if !is_wiki_rel_path(&canonical_rel) {
                return Err(CoreError::AccessDenied(format!(
                    "SleepAgent may only edit/create files under wiki/ (denied '{canonical_rel}')"
                )));
            }
            if !matches!(
                egress.check_vault_path(&canonical_rel, EgressContext::SleepScheduled),
                Ok(EgressDecision::Allow)
            ) {
                return Err(CoreError::AccessDenied(format!(
                    "SleepAgent target denied by SleepScheduled egress policy: '{canonical_rel}'"
                )));
            }
            if source_refs.is_empty() {
                return Err(CoreError::AccessDenied(
                    "SleepAgent wiki proposals must include non-empty source_refs".into(),
                ));
            }
            for sref in source_refs {
                if !sleep_acl.can_be_wiki_source_ref(guard, egress, &sref.path) {
                    return Err(CoreError::AccessDenied(format!(
                        "SleepAgent source_ref '{}' must reside inside a sleep-enabled special folder (denied inbox_dir, unmarked dirs, disabled subspaces, embedded repos, wiki/, and protected paths)",
                        sref.path
                    )));
                }
            }
            Ok(())
        }
        ProposalOp::MoveAndRelink {
            from,
            to,
            companion_audio_moves,
            relink_edits,
        } => {
            let from_abs = guard.resolve_vault_path(from, AccessMode::WriteAgent)?;
            let from_rel = guard.relative_path(&from_abs)?;
            if is_agent_kb_rel_path(&from_rel) || !sleep_acl.is_strictly_inside_inbox(&from_rel) {
                return Err(CoreError::AccessDenied(format!(
                    "SleepAgent move_and_relink source must reside inside configured inbox_dir (denied '{from_rel}')"
                )));
            }
            if !matches!(
                egress.check_vault_path(&from_rel, EgressContext::SleepScheduled),
                Ok(EgressDecision::Allow)
            ) {
                return Err(CoreError::AccessDenied(format!(
                    "SleepAgent move source '{from_rel}' denied by SleepScheduled egress policy"
                )));
            }
            let to_abs = guard.resolve_vault_path(to, AccessMode::WriteAgent)?;
            let to_rel = guard.relative_path(&to_abs)?;
            if is_agent_kb_rel_path(&to_rel)
                || !sleep_acl.is_strictly_inside_registered_space(&to_rel)
                || !matches!(
                    egress.check_vault_path(&to_rel, EgressContext::SleepScheduled),
                    Ok(EgressDecision::Allow)
                )
            {
                return Err(CoreError::AccessDenied(format!(
                    "SleepAgent move destination must land inside a registered special folder (denied '{to_rel}')"
                )));
            }
            for (a_from, a_to) in companion_audio_moves {
                let af_abs = guard.resolve_vault_path(a_from, AccessMode::WriteAgent)?;
                let af_rel = guard.relative_path(&af_abs)?;
                if is_agent_kb_rel_path(&af_rel) || !sleep_acl.is_strictly_inside_inbox(&af_rel) {
                    return Err(CoreError::AccessDenied(format!(
                        "SleepAgent companion audio move source must reside inside configured inbox_dir (denied '{af_rel}')"
                    )));
                }
                if !matches!(
                    egress.check_vault_path(&af_rel, EgressContext::SleepScheduled),
                    Ok(EgressDecision::Allow)
                ) {
                    return Err(CoreError::AccessDenied(format!(
                        "SleepAgent companion audio source '{af_rel}' denied by SleepScheduled egress policy"
                    )));
                }
                let at_abs = guard.resolve_vault_path(a_to, AccessMode::WriteAgent)?;
                let at_rel = guard.relative_path(&at_abs)?;
                if is_agent_kb_rel_path(&at_rel)
                    || !sleep_acl.is_strictly_inside_registered_space(&at_rel)
                    || !matches!(
                        egress.check_vault_path(&at_rel, EgressContext::SleepScheduled),
                        Ok(EgressDecision::Allow)
                    )
                {
                    return Err(CoreError::AccessDenied(format!(
                        "SleepAgent companion audio destination must land inside a registered special folder (denied '{at_rel}')"
                    )));
                }
            }
            for edit in relink_edits {
                let e_abs = guard.resolve_vault_path(&edit.path, AccessMode::WriteAgent)?;
                let e_rel = guard.relative_path(&e_abs)?;
                if is_agent_kb_rel_path(&e_rel)
                    || !sleep_acl.can_read_vault_path(guard, egress, &e_rel)
                {
                    return Err(CoreError::AccessDenied(format!(
                        "SleepAgent relink_edit '{}' denied by sleep whitelist/egress ACL",
                        edit.path
                    )));
                }
            }
            Ok(())
        }
        ProposalOp::ProjectBind { .. } => Err(CoreError::AccessDenied(
            "SleepAgent is not permitted to propose project_bind".into(),
        )),
    }
}

fn validate_proposal_id(id: &str) -> CoreResult<()> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CoreError::InvalidInput(format!("invalid proposal id: {id}")));
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn strip_md_ext(path: &str) -> &str {
    path.strip_suffix(".md")
        .or_else(|| path.strip_suffix(".MD"))
        .or_else(|| path.strip_suffix(".markdown"))
        .unwrap_or(path)
}

fn parent_rel(rel: &str) -> String {
    Path::new(rel)
        .parent()
        .map(path_to_forward_slashes)
        .unwrap_or_default()
}

fn normalize_rel_join(base_dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = base_dir.split('/').filter(|s| !s.is_empty()).collect();
    let replaced = rel.replace('\\', "/");
    for seg in replaced.split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn relative_between_dirs(from_dir: &str, target_rel: &str) -> String {
    let from_parts: Vec<&str> = from_dir.split('/').filter(|s| !s.is_empty()).collect();
    let target_parts: Vec<&str> = target_rel.split('/').filter(|s| !s.is_empty()).collect();
    let mut common = 0usize;
    while common < from_parts.len()
        && common < target_parts.len()
        && from_parts[common] == target_parts[common]
    {
        common += 1;
    }
    let mut out = Vec::new();
    for _ in common..from_parts.len() {
        out.push("..");
    }
    for part in &target_parts[common..] {
        out.push(*part);
    }
    out.join("/")
}

fn strip_wikilink_wrappers(raw: &str) -> &str {
    if let Some(inner) = raw.strip_prefix("[[").and_then(|s| s.strip_suffix("]]")) {
        inner.split('|').next().unwrap_or(inner).trim()
    } else {
        raw
    }
}

pub(crate) struct RelinkScanOptions<'a> {
    pub guard: &'a PathGuard,
    pub graph: &'a MarkdownGraphEngine,
    pub from_rel: &'a str,
    pub to_rel: &'a str,
    pub access_mode: AccessMode,
    pub skip_paths: &'a HashSet<String>,
    pub sleep_egress: Option<&'a EgressPolicy>,
    pub sleep_acl: Option<&'a SleepAcl>,
}

/// Canonical backlink scan and wikilink rewrite helper shared by `ProposalService`
/// and `CoreApp::rename_or_move_human`. Never edits read-only protected backlinks;
/// instead skips them and emits `ProposalWarning::ProtectedBacklinkWarning`.
///
/// `staged_contents` allows cumulative rewrites when moving a whole directory where
/// one external note references multiple moved files.
pub(crate) fn collect_backlink_relink_edits(
    opts: RelinkScanOptions<'_>,
    staged_contents: &mut BTreeMap<String, String>,
) -> CoreResult<(Vec<EditFileOp>, Vec<ProposalWarning>)> {
    let mut warnings = Vec::new();
    let link_graph = opts.graph.get_links(opts.from_rel)?;
    let mut editable_refs: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();

    for backlink in link_graph.backlinks {
        if backlink.src_path == opts.from_rel {
            continue;
        }
        if backlink.readonly_protected || opts.guard.is_protected_rel(&backlink.src_path) {
            warnings.push(ProposalWarning::ProtectedBacklinkWarning {
                path: backlink.src_path.clone(),
                line: backlink.line,
                raw_target: backlink.raw_target.clone(),
                message: format!(
                    "只读保护区文件 '{}'（第 {} 行）引用了 [[{}]]，已跳过自动改写。",
                    backlink.src_path, backlink.line, backlink.raw_target
                ),
            });
            continue;
        }
        if opts.skip_paths.contains(&backlink.src_path) {
            continue;
        }
        if let Some(egress) = opts.sleep_egress {
            let allowed_by_acl = opts.sleep_acl.map_or(true, |acl| {
                acl.can_read_vault_path(opts.guard, egress, &backlink.src_path)
            });
            if !allowed_by_acl
                || !matches!(
                    egress.check_vault_path(&backlink.src_path, EgressContext::SleepScheduled),
                    Ok(EgressDecision::Allow)
                )
            {
                warnings.push(ProposalWarning::ProtectedBacklinkWarning {
                    path: backlink.src_path.clone(),
                    line: backlink.line,
                    raw_target: backlink.raw_target.clone(),
                    message: format!(
                        "睡眠受限区域文件 '{}'（第 {} 行）引用了 [[{}]]，已跳过读取与自动改写。",
                        backlink.src_path, backlink.line, backlink.raw_target
                    ),
                });
                continue;
            }
        }
        editable_refs
            .entry(backlink.src_path)
            .or_default()
            .push((backlink.line, backlink.raw_target));
    }

    let mut edits = Vec::new();
    for (src_rel, refs) in editable_refs {
        let Ok(src_abs) = opts.guard.resolve_vault_path(&src_rel, opts.access_mode) else {
            continue;
        };
        let Ok(disk_content) = fs::read_to_string(&src_abs) else {
            continue;
        };
        let base_content = staged_contents
            .get(&src_rel)
            .cloned()
            .unwrap_or_else(|| disk_content.clone());
        let new_content =
            rewrite_wikilinks_for_move(&base_content, opts.from_rel, opts.to_rel, &refs);
        if new_content != base_content {
            let base_sha256 = sha256_hex(disk_content.as_bytes());
            let unified_diff = compute_unified_diff(&src_rel, &disk_content, &new_content);
            staged_contents.insert(src_rel.clone(), new_content.clone());
            edits.push(EditFileOp {
                path: src_rel,
                base_sha256,
                new_content,
                unified_diff,
            });
        }
    }

    Ok((edits, warnings))
}

pub(crate) fn discover_companion_audio_moves(
    guard: &PathGuard,
    from_rel: &str,
    to_rel: &str,
    content: &str,
    access_mode: AccessMode,
) -> Vec<(String, String)> {
    let fm = parse_frontmatter(content);
    let Some(serde_json::Value::Object(map)) = fm.data else {
        return Vec::new();
    };
    let Some(audio_val) = map.get("audio") else {
        return Vec::new();
    };

    let raw_entries: Vec<String> = match audio_val {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };

    let from_parent = parent_rel(from_rel);
    let to_parent = parent_rel(to_rel);
    let mut moves = Vec::new();

    for raw in raw_entries {
        let cleaned = strip_wikilink_wrappers(raw.trim());
        if cleaned.is_empty() || cleaned.contains("://") {
            continue;
        }
        let normalized_audio = cleaned.strip_prefix("./").unwrap_or(cleaned);

        let candidate_rel = if !from_parent.is_empty() {
            let beside = normalize_rel_join(&from_parent, normalized_audio);
            if guard
                .resolve_vault_path(&beside, access_mode)
                .map(|p| p.is_file())
                .unwrap_or(false)
            {
                beside
            } else {
                normalized_audio.to_string()
            }
        } else {
            normalized_audio.to_string()
        };

        let Ok(af_abs) = guard.resolve_vault_path(&candidate_rel, access_mode) else {
            continue;
        };
        if !af_abs.is_file() {
            continue;
        }
        let Ok(af_rel) = guard.relative_path(&af_abs) else {
            continue;
        };
        let Some(file_name) = Path::new(&af_rel).file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let at_rel = if to_parent.is_empty() {
            file_name.to_string()
        } else {
            format!("{to_parent}/{file_name}")
        };
        if af_rel != at_rel {
            moves.push((af_rel, at_rel));
        }
    }

    moves
}

pub(crate) fn rewrite_wikilinks_for_move(
    content: &str,
    from_rel: &str,
    to_rel: &str,
    target_refs: &[(usize, String)],
) -> String {
    let from_no_ext = strip_md_ext(from_rel);
    let to_no_ext = strip_md_ext(to_rel);
    let from_stem = Path::new(from_no_ext)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(from_no_ext);
    let to_stem = Path::new(to_no_ext)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(to_no_ext);

    let ref_lookup: HashMap<usize, HashSet<&str>> = {
        let mut map: HashMap<usize, HashSet<&str>> = HashMap::new();
        for (line, raw) in target_refs {
            map.entry(*line).or_default().insert(raw.as_str());
        }
        map
    };

    let mut out = String::with_capacity(content.len());
    for (idx, line_chunk) in content.split_inclusive('\n').enumerate() {
        let line_no = idx + 1;
        if let Some(allowed_raws) = ref_lookup.get(&line_no) {
            out.push_str(&rewrite_line_wikilinks(
                line_chunk,
                allowed_raws,
                from_stem,
                to_stem,
                to_no_ext,
            ));
        } else {
            out.push_str(line_chunk);
        }
    }
    if content.is_empty() {
        return String::new();
    }
    out
}

fn rewrite_line_wikilinks(
    line: &str,
    allowed_raws: &HashSet<&str>,
    from_stem: &str,
    to_stem: &str,
    to_no_ext: &str,
) -> String {
    let mut result = String::with_capacity(line.len());
    let mut cursor = 0usize;

    while let Some(rel_start) = line[cursor..].find("[[") {
        let open = cursor + rel_start;
        result.push_str(&line[cursor..open]);
        let after_open = open + 2;
        let Some(rel_end) = line[after_open..].find("]]") else {
            result.push_str(&line[open..]);
            return result;
        };
        let close = after_open + rel_end;
        let inner = &line[after_open..close];

        let (raw_target, alias_suffix) = match inner.find('|') {
            Some(pipe) => (&inner[..pipe], &inner[pipe..]),
            None => (inner, ""),
        };
        let raw_trimmed = raw_target.trim();

        let (path_part, anchor_suffix) = match raw_trimmed.find('#') {
            Some(hash) => (&raw_trimmed[..hash], &raw_trimmed[hash..]),
            None => (raw_trimmed, ""),
        };

        let should_rewrite = allowed_raws.contains(raw_trimmed) || allowed_raws.contains(path_part);
        if should_rewrite && !path_part.is_empty() {
            let had_slash = path_part.contains('/');
            let had_md = path_part.to_ascii_lowercase().ends_with(".md");
            let new_base = if had_slash || from_stem.to_lowercase() == to_stem.to_lowercase() {
                to_no_ext.to_string()
            } else {
                to_stem.to_string()
            };
            let new_target = if had_md {
                format!("{new_base}.md")
            } else {
                new_base
            };
            result.push_str("[[");
            result.push_str(&new_target);
            result.push_str(anchor_suffix);
            result.push_str(alias_suffix);
            result.push_str("]]");
        } else {
            result.push_str(&line[open..close + 2]);
        }

        cursor = close + 2;
    }

    result.push_str(&line[cursor..]);
    result
}

pub(crate) fn rewrite_audio_frontmatter(
    content: &str,
    from_rel: &str,
    to_rel: &str,
    audio_moves: &[(String, String)],
) -> String {
    if audio_moves.is_empty() {
        return content.to_string();
    }
    let from_parent = parent_rel(from_rel);
    let to_parent = parent_rel(to_rel);

    let (bom, stripped) = match content.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", content),
    };
    let (open_delim, after_open) = if let Some(rest) = stripped.strip_prefix("---\r\n") {
        ("---\r\n", rest)
    } else if let Some(rest) = stripped.strip_prefix("---\n") {
        ("---\n", rest)
    } else {
        return content.to_string();
    };

    let mut out_fm = String::new();
    let mut offset = 0usize;
    let mut closed = false;
    let mut changed = false;

    for chunk in after_open.split_inclusive('\n') {
        offset += chunk.len();
        let trimmed_nl = chunk.trim_end_matches(&['\r', '\n'][..]);
        let nl = &chunk[trimmed_nl.len()..];
        if trimmed_nl == "---" {
            out_fm.push_str(chunk);
            closed = true;
            break;
        }
        if let Some(rest) = trimmed_nl.strip_prefix("audio:") {
            let leading_ws_len = rest.len() - rest.trim_start().len();
            let ws = &rest[..leading_ws_len];
            let val_raw = rest[leading_ws_len..].trim();
            let (quote_open, inner, quote_close) = if val_raw.starts_with('"') && val_raw.ends_with('"') && val_raw.len() >= 2 {
                ("\"", &val_raw[1..val_raw.len() - 1], "\"")
            } else if val_raw.starts_with('\'') && val_raw.ends_with('\'') && val_raw.len() >= 2 {
                ("'", &val_raw[1..val_raw.len() - 1], "'")
            } else {
                ("", val_raw, "")
            };
            let is_wiki = inner.starts_with("[[") && inner.ends_with("]]");
            let bare = strip_wikilink_wrappers(inner).strip_prefix("./").unwrap_or(strip_wikilink_wrappers(inner));
            let resolved_from = if !from_parent.is_empty() {
                normalize_rel_join(&from_parent, bare)
            } else {
                bare.to_string()
            };
            if let Some((_, dest_rel)) = audio_moves
                .iter()
                .find(|(src, _)| src == &resolved_from || src == bare)
            {
                let next_rel = relative_between_dirs(&to_parent, dest_rel);
                if next_rel != bare {
                    let formatted = if is_wiki {
                        format!("[[{next_rel}]]")
                    } else {
                        next_rel
                    };
                    out_fm.push_str("audio:");
                    out_fm.push_str(ws);
                    out_fm.push_str(quote_open);
                    out_fm.push_str(&formatted);
                    out_fm.push_str(quote_close);
                    out_fm.push_str(nl);
                    changed = true;
                    continue;
                }
            }
        }
        out_fm.push_str(chunk);
    }

    if !closed || !changed {
        return content.to_string();
    }
    format!("{bom}{open_delim}{out_fm}{}", &after_open[offset..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn partial_move_cleans_up_copied_destination_when_source_removal_fails() {
        let tmp = TempDir::new().unwrap();
        let from_abs = tmp.path().join("src/note.md");
        let to_abs = tmp.path().join("dst/note.md");
        fs::create_dir_all(from_abs.parent().unwrap()).unwrap();
        fs::write(&from_abs, b"original-note").unwrap();

        let other_path = tmp.path().join("other.md");
        fs::write(&other_path, b"before").unwrap();

        let plan = CommitPlan {
            moves: vec![PlannedMove {
                from_abs: from_abs.clone(),
                from_rel: "src/note.md".into(),
                to_abs: to_abs.clone(),
                to_rel: "dst/note.md".into(),
                orig_bytes: b"original-note".to_vec(),
                new_bytes: Some(b"rewritten-note".to_vec()),
            }],
            writes: vec![PlannedWrite {
                abs_path: other_path.clone(),
                rel_path: "other.md".into(),
                bytes: b"after".to_vec(),
                prev_bytes: Some(b"before".to_vec()),
            }],
        };

        let res = apply_commit_plan_with_remove(&plan, |_path| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated remove failure",
            ))
        });

        assert!(res.is_err());
        assert!(!to_abs.exists(), "copied destination must be removed on rollback");
        assert_eq!(fs::read(&from_abs).unwrap(), b"original-note");
        assert_eq!(fs::read(&other_path).unwrap(), b"before");
    }
}
