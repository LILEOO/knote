use std::sync::Arc;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::project::registry::{ProjectManifest, RepoManifest};

pub const DEFAULT_ARCHIVE_TOP_DIR: &str = "归档";

/// Orthogonality axis 2: controls what outbound LLM/cloud context triggered the read.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EgressContext {
    /// User explicitly asked about or `@`-referenced this note/path.
    InteractiveExplicit,
    /// Interactive chat/search automatically pulled context without explicit user citation.
    InteractiveAuto,
    /// Background/scheduled sleep consolidation run.
    SleepScheduled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EgressDecision {
    Allow,
    Skip,
    Deny,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepoReadKind {
    /// Branch name, git log stats, directory structure (default allowed).
    Metadata,
    /// Source file content or code diff (requires per-project `allow_source_egress == true`).
    SourceOrDiff,
}

#[derive(Clone)]
pub struct EgressPolicy {
    guard: Arc<PathGuard>,
    embedded_index: Option<Arc<EmbeddedRepoIndex>>,
}

impl EgressPolicy {
    pub fn new(guard: Arc<PathGuard>) -> Self {
        Self {
            guard,
            embedded_index: None,
        }
    }

    pub fn with_embedded_index(mut self, embedded_index: Arc<EmbeddedRepoIndex>) -> Self {
        self.embedded_index = Some(embedded_index);
        self
    }

    pub(crate) fn guard(&self) -> &Arc<PathGuard> {
        &self.guard
    }

    /// Evaluates whether a Vault-relative path may leave the device under `mode`.
    ///
    /// Rules (from `docs/TRUTH.md` §2):
    /// - Hard-deny zones (`秘钥存储/`, `.git/`, `.vault-meta/`, `.obsidian/`, escapes) => `Deny` always.
    /// - Embedded code repos => `Skip` under auto/sleep; under `InteractiveExplicit`, `Allow` only
    ///   when that repo's `allow_source_egress` is enabled, otherwise `Deny`.
    /// - Read-only personal protected zones (`notes/`, `private/`, plus configured `KNOTE_PROTECTED_PATHS`) => `Allow`
    ///   only under `InteractiveExplicit`, otherwise `Skip`.
    /// - Cold archive (`归档/`) => `Skip` under `SleepScheduled`, `Allow` on interactive modes.
    /// - Normal project dirs, `学习/`, `wiki/`, `.agent-kb/` => `Allow`.
    pub fn check_vault_path(&self, rel: &str, mode: EgressContext) -> CoreResult<EgressDecision> {
        let resolved = match self.guard.resolve_vault_path(rel, AccessMode::Read) {
            Ok(p) => p,
            Err(CoreError::AccessDenied(_)) => return Ok(EgressDecision::Deny),
            Err(other) => return Err(other),
        };

        if let Ok(canonical_rel) = self.guard.relative_path(&resolved) {
            if let Some(ref idx) = self.embedded_index {
                if let Some(embedded) = idx.is_in_embedded_repo(&canonical_rel) {
                    return Ok(match mode {
                        EgressContext::InteractiveExplicit => {
                            if embedded.allow_source_egress {
                                EgressDecision::Allow
                            } else {
                                EgressDecision::Deny
                            }
                        }
                        EgressContext::InteractiveAuto | EgressContext::SleepScheduled => {
                            EgressDecision::Skip
                        }
                    });
                }
            }
        }

        if self.guard.is_protected(&resolved) {
            return Ok(match mode {
                EgressContext::InteractiveExplicit => EgressDecision::Allow,
                EgressContext::InteractiveAuto | EgressContext::SleepScheduled => {
                    EgressDecision::Skip
                }
            });
        }

        if let Ok(canonical_rel) = self.guard.relative_path(&resolved) {
            if is_archive_path(&canonical_rel) && mode == EgressContext::SleepScheduled {
                return Ok(EgressDecision::Skip);
            }
        }

        Ok(EgressDecision::Allow)
    }

    /// Enforces outbound policy for a specific repository entry (external or embedded).
    pub fn check_repo_entry_read(
        &self,
        space_id: &str,
        repo: &RepoManifest,
        kind: RepoReadKind,
    ) -> CoreResult<()> {
        match kind {
            RepoReadKind::Metadata => Ok(()),
            RepoReadKind::SourceOrDiff => {
                if repo.allow_source_egress {
                    Ok(())
                } else {
                    Err(CoreError::EgressDenied(format!(
                        "source egress is disabled for repo '{}' in space '{}' (metadata_only default); enable allow_source_egress in space settings",
                        repo.id, space_id
                    )))
                }
            }
        }
    }

    /// Enforces outbound policy for the space's default code repository.
    pub fn check_repo_read(&self, project: &ProjectManifest, kind: RepoReadKind) -> CoreResult<()> {
        match kind {
            RepoReadKind::Metadata => Ok(()),
            RepoReadKind::SourceOrDiff => {
                if project.allow_source_egress {
                    Ok(())
                } else {
                    Err(CoreError::EgressDenied(format!(
                        "source egress is disabled for project '{}' (metadata_only default); enable allow_source_egress in project settings",
                        project.id
                    )))
                }
            }
        }
    }
}

fn is_archive_path(canonical_rel: &str) -> bool {
    let Some(first) = canonical_rel.split('/').find(|s| !s.is_empty()) else {
        return false;
    };
    let key: String = first.nfc().flat_map(char::to_lowercase).collect();
    key == DEFAULT_ARCHIVE_TOP_DIR.nfc().flat_map(char::to_lowercase).collect::<String>()
}
