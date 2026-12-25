use std::cmp::Ordering;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use ignore::gitignore::Gitignore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::policy::settings::VaultSettingsService;
use crate::policy::walk_filter::{VaultWalkFilter, WalkPurpose};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::proposal::types::{CallerRole, ProposalWarning};
use crate::server::uds::CoreEvent;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TreeEntryKind {
    Dir,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeEntry {
    pub name: String,
    pub path: String,
    pub kind: TreeEntryKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readonly_protected: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<TreeEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteDocument {
    pub path: String,
    pub content: String,
    pub sha256: String,
    pub readonly_protected: bool,
    #[serde(default)]
    pub in_embedded_repo: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MoveOpResult {
    pub from: String,
    pub to: String,
    pub relinked_files: Vec<String>,
    pub warnings: Vec<ProposalWarning>,
    pub updated_spaces: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrashOpResult {
    pub path: String,
    pub removed_spaces: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AssetData {
    pub path: String,
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct AssetMeta {
    pub path: String,
    pub mime_type: String,
    pub total_size: u64,
}

#[derive(Debug, Clone)]
pub struct AssetRangeData {
    pub path: String,
    pub mime_type: String,
    pub total_size: u64,
    pub start: u64,
    pub end_inclusive: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GitignoreStatus {
    AlreadyIgnored {
        path: String,
    },
    NeedsConfirmation {
        path: String,
        missing_patterns: Vec<String>,
    },
    Updated {
        path: String,
        added_patterns: Vec<String>,
    },
}

const REQUIRED_AUDIO_GITIGNORE_PATTERNS: &[&str] = &["*.m4a", "*.wav"];

const MAX_ASSET_BYTES: u64 = 50 * 1024 * 1024;

pub struct VaultService {
    guard: Arc<PathGuard>,
    write_lock: Mutex<()>,
    event_tx: Option<broadcast::Sender<CoreEvent>>,
    settings: Option<Arc<VaultSettingsService>>,
    embedded_index: Option<Arc<EmbeddedRepoIndex>>,
}

impl VaultService {
    pub fn new(guard: Arc<PathGuard>) -> Self {
        Self {
            guard,
            write_lock: Mutex::new(()),
            event_tx: None,
            settings: None,
            embedded_index: None,
        }
    }

    pub fn with_events(mut self, event_tx: broadcast::Sender<CoreEvent>) -> Self {
        self.event_tx = Some(event_tx);
        self
    }

    pub fn with_settings(mut self, settings: Arc<VaultSettingsService>) -> Self {
        self.settings = Some(settings);
        self
    }

    pub fn with_embedded_index(mut self, embedded_index: Arc<EmbeddedRepoIndex>) -> Self {
        self.embedded_index = Some(embedded_index);
        self
    }

    pub fn is_embedded_repo_path(&self, rel: &str) -> bool {
        self.embedded_index
            .as_ref()
            .is_some_and(|idx| idx.is_embedded_repo_path(rel))
    }

    pub fn guard(&self) -> &Arc<PathGuard> {
        &self.guard
    }

    pub fn lock_write(&self) -> CoreResult<MutexGuard<'_, ()>> {
        self.write_lock
            .lock()
            .map_err(|_| CoreError::Internal("vault write lock poisoned".into()))
    }

    /// Creates a directory inside the Vault for `HumanUI`.
    /// Rejects vault root, `.agent-kb/`, hard-deny zones, escaping symlinks, and existing paths.
    pub fn create_folder(&self, rel_dir: &str) -> CoreResult<String> {
        let trimmed = rel_dir.trim().replace('\\', "/");
        let trimmed = trimmed.trim_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            return Err(CoreError::InvalidInput("folder path must not be empty".into()));
        }
        let abs_path = self
            .guard
            .resolve_vault_path(trimmed, AccessMode::WriteHuman)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if canonical_rel.is_empty() || canonical_rel == "." {
            return Err(CoreError::InvalidInput("folder path must not be empty".into()));
        }
        if is_agent_kb_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "cannot create folder inside internal '.agent-kb' directory: '{canonical_rel}'"
            )));
        }

        let _lock = self.lock_write()?;
        if fs::symlink_metadata(&abs_path).is_ok() {
            return Err(CoreError::Conflict(format!(
                "path already exists: '{canonical_rel}'"
            )));
        }
        fs::create_dir_all(&abs_path)?;

        if let Some(tx) = &self.event_tx {
            let _ = tx.send(CoreEvent::VaultChanged);
        }
        Ok(canonical_rel)
    }

    /// Creates a brand-new UTF-8 file (`.md`, `.txt`, `.json`, etc.) for `HumanUI`.
    /// Rejects overwriting existing files/symlinks, `.agent-kb/`, and hard-deny zones.
    pub fn create_file_human(&self, rel_path: &str, content: &str) -> CoreResult<NoteDocument> {
        let trimmed = rel_path.trim().replace('\\', "/");
        let trimmed = trimmed.trim_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            return Err(CoreError::InvalidInput("file path must not be empty".into()));
        }
        if rel_path.trim().ends_with('/') || rel_path.trim().ends_with('\\') {
            return Err(CoreError::InvalidInput("file path must not end with separator".into()));
        }
        let abs_path = self
            .guard
            .resolve_vault_path(trimmed, AccessMode::WriteHuman)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if canonical_rel.is_empty() || canonical_rel == "." {
            return Err(CoreError::InvalidInput("file path must not be empty".into()));
        }
        if is_agent_kb_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "cannot create file inside internal '.agent-kb' directory: '{canonical_rel}'"
            )));
        }

        let _lock = self.lock_write()?;
        if fs::symlink_metadata(&abs_path).is_ok() {
            return Err(CoreError::Conflict(format!(
                "file already exists: '{canonical_rel}'"
            )));
        }
        let parent = abs_path
            .parent()
            .ok_or_else(|| CoreError::InvalidInput("target path has no parent directory".into()))?;
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }

        let new_bytes = content.as_bytes();
        let new_sha = sha256_hex(new_bytes);
        atomic_write_bytes(parent, &abs_path, new_bytes)?;
        let readonly_protected = self.guard.is_protected(&abs_path);

        if let Some(tx) = &self.event_tx {
            let _ = tx.send(CoreEvent::NoteUpdated {
                path: canonical_rel.clone(),
                sha256: new_sha.clone(),
            });
            let _ = tx.send(CoreEvent::VaultChanged);
        }

        Ok(NoteDocument {
            path: canonical_rel.clone(),
            content: content.to_string(),
            sha256: new_sha,
            readonly_protected,
            in_embedded_repo: self.is_embedded_repo_path(&canonical_rel),
        })
    }

    /// Safe additive creation used by InteractiveAgent (`vault.create_note`).
    /// Refuses hard-deny zones, protected zones, embedded code repos, `wiki/`, `.agent-kb/`, and existing files.
    pub fn create_note_additive(&self, rel_path: &str, content: &str) -> CoreResult<NoteDocument> {
        let abs_path = self
            .guard
            .resolve_vault_path(rel_path, AccessMode::WriteAgent)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if is_restricted_agent_create_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "interactive agent cannot create directly in '{canonical_rel}'; use proposal.create"
            )));
        }
        if self.is_embedded_repo_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "interactive agent cannot create files inside embedded code repo '{canonical_rel}'"
            )));
        }

        let _lock = self.lock_write()?;
        if abs_path.exists() {
            return Err(CoreError::Conflict(format!(
                "note already exists at '{canonical_rel}'; use proposal.create to edit"
            )));
        }

        let parent = abs_path
            .parent()
            .ok_or_else(|| CoreError::InvalidInput("target path has no parent directory".into()))?;
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }

        let new_bytes = content.as_bytes();
        let new_sha = sha256_hex(new_bytes);
        atomic_write_bytes(parent, &abs_path, new_bytes)?;

        if let Some(tx) = &self.event_tx {
            let _ = tx.send(CoreEvent::NoteUpdated {
                path: canonical_rel.clone(),
                sha256: new_sha.clone(),
            });
            let _ = tx.send(CoreEvent::VaultChanged);
        }

        Ok(NoteDocument {
            path: canonical_rel,
            content: content.to_string(),
            sha256: new_sha,
            readonly_protected: false,
            in_embedded_repo: false,
        })
    }

    pub fn list_tree(&self, dir: Option<&str>) -> CoreResult<Vec<TreeEntry>> {
        self.list_tree_for_caller(CallerRole::HumanUI, dir)
    }

    pub fn list_tree_for_caller(
        &self,
        caller: CallerRole,
        dir: Option<&str>,
    ) -> CoreResult<Vec<TreeEntry>> {
        let target_dir = match dir {
            None | Some("") | Some(".") => self.guard.vault_root().to_path_buf(),
            Some(d) => self.guard.resolve_vault_path(d, AccessMode::List)?,
        };

        if !target_dir.exists() {
            return Err(CoreError::NotFound(format!(
                "directory not found: {}",
                dir.unwrap_or(".")
            )));
        }
        if !target_dir.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "path is not a directory: {}",
                dir.unwrap_or(".")
            )));
        }

        let target_rel = self.guard.relative_path(&target_dir).unwrap_or_default();
        if caller != CallerRole::HumanUI
            && !target_rel.is_empty()
            && self.is_embedded_repo_path(&target_rel)
        {
            return Err(CoreError::AccessDenied(format!(
                "directory '{target_rel}' is inside an embedded code repo; non-human callers must use project.list_repo_tree"
            )));
        }

        let active_gitignore = if caller == CallerRole::HumanUI && !target_rel.is_empty() {
            self.embedded_index
                .as_ref()
                .and_then(|idx| idx.is_in_embedded_repo(&target_rel))
                .and_then(|emb| {
                    VaultWalkFilter::build_gitignore_matcher(&self.guard.vault_root().join(emb.root_rel))
                })
        } else {
            None
        };

        let mut visited_dirs = HashSet::new();
        self.walk_dir(
            &target_dir,
            caller,
            active_gitignore.as_ref(),
            &mut visited_dirs,
        )
    }

    pub fn read_note(&self, rel_path: &str) -> CoreResult<NoteDocument> {
        self.read_note_for_caller(CallerRole::HumanUI, rel_path)
    }

    pub fn read_note_for_caller(
        &self,
        caller: CallerRole,
        rel_path: &str,
    ) -> CoreResult<NoteDocument> {
        let abs_path = self.guard.resolve_vault_path(rel_path, AccessMode::Read)?;
        if !abs_path.exists() {
            return Err(CoreError::NotFound(format!("note not found: {rel_path}")));
        }
        if abs_path.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "path is a directory, not a note: {rel_path}"
            )));
        }

        let canonical_rel = self.guard.relative_path(&abs_path)?;
        let in_embedded_repo = self.is_embedded_repo_path(&canonical_rel);
        if caller != CallerRole::HumanUI && in_embedded_repo {
            return Err(CoreError::AccessDenied(format!(
                "path '{canonical_rel}' is inside an embedded code repo; non-human callers must use project.read_repo_file (gated by allow_source_egress)"
            )));
        }

        let bytes = fs::read(&abs_path)?;
        let sha256 = sha256_hex(&bytes);
        let content = String::from_utf8(bytes).map_err(|e| {
            CoreError::InvalidInput(format!("note '{rel_path}' is not valid UTF-8: {e}"))
        })?;
        let readonly_protected = self.guard.is_protected(&abs_path);

        Ok(NoteDocument {
            path: canonical_rel,
            content,
            sha256,
            readonly_protected,
            in_embedded_repo,
        })
    }

    pub fn write_note_human(
        &self,
        rel_path: &str,
        content: &str,
        expected_sha256: Option<&str>,
    ) -> CoreResult<NoteDocument> {
        let abs_path = self
            .guard
            .resolve_vault_path(rel_path, AccessMode::WriteHuman)?;

        if abs_path.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "path is a directory, cannot write: {rel_path}"
            )));
        }

        let _lock = self
            .write_lock
            .lock()
            .map_err(|_| CoreError::Internal("vault write lock poisoned".into()))?;

        // Re-check optimistic concurrency lock under write_lock.
        match fs::read(&abs_path) {
            Ok(existing) => {
                if let Some(expected) = expected_sha256 {
                    let current = sha256_hex(&existing);
                    if current != expected {
                        return Err(CoreError::Conflict(format!(
                            "note '{rel_path}' was modified externally (expected sha256 {expected}, found {current})"
                        )));
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if expected_sha256.is_some() {
                    return Err(CoreError::Conflict(format!(
                        "note '{rel_path}' no longer exists on disk"
                    )));
                }
            }
            Err(e) => return Err(CoreError::Io(e)),
        }

        let parent = abs_path
            .parent()
            .ok_or_else(|| CoreError::InvalidInput("target path has no parent directory".into()))?;
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }

        let new_bytes = content.as_bytes();
        let new_sha = sha256_hex(new_bytes);
        atomic_write_bytes(parent, &abs_path, new_bytes)?;

        let canonical_rel = self.guard.relative_path(&abs_path)?;
        let readonly_protected = self.guard.is_protected(&abs_path);

        if let Some(tx) = &self.event_tx {
            let _ = tx.send(CoreEvent::NoteUpdated {
                path: canonical_rel.clone(),
                sha256: new_sha.clone(),
            });
        }

        Ok(NoteDocument {
            path: canonical_rel.clone(),
            content: content.to_string(),
            sha256: new_sha,
            readonly_protected,
            in_embedded_repo: self.is_embedded_repo_path(&canonical_rel),
        })
    }

    fn resolved_attachments_dir(&self) -> CoreResult<String> {
        let raw = self
            .settings
            .as_ref()
            .map(|s| s.current().attachments_dir)
            .unwrap_or_default();
        let normalized = raw.trim().replace('\\', "/");
        let trimmed = normalized.trim_matches('/');
        if trimmed.is_empty() || trimmed == "." {
            return Ok("Attachments".to_string());
        }
        let first_key = trimmed
            .split('/')
            .find(|s| !s.is_empty())
            .map(crate::policy::path_guard::normalize_segment_key)
            .unwrap_or_default();
        if first_key == ".agent-kb" {
            return Err(CoreError::AccessDenied(
                "attachments_dir cannot point inside .agent-kb/".into(),
            ));
        }
        Ok(trimmed.to_string())
    }

    pub fn save_pasted_attachment(
        &self,
        note_rel_path: &str,
        filename: &str,
        bytes: &[u8],
    ) -> CoreResult<String> {
        if bytes.is_empty() {
            return Err(CoreError::InvalidInput("attachment bytes must not be empty".into()));
        }
        if bytes.len() as u64 > MAX_ASSET_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "attachment exceeds maximum size of {} bytes",
                MAX_ASSET_BYTES
            )));
        }

        if !note_rel_path.trim().is_empty() {
            self.guard
                .resolve_vault_path(note_rel_path, AccessMode::WriteHuman)?;
        }

        let clean_name = sanitize_attachment_filename(filename)?;
        let _lock = self
            .write_lock
            .lock()
            .map_err(|_| CoreError::Internal("vault write lock poisoned".into()))?;

        let attach_dir = self.resolved_attachments_dir()?;
        let incoming_sha = sha256_hex(bytes);
        let candidate_rel = format!("{attach_dir}/{clean_name}");
        let mut target_abs = self
            .guard
            .resolve_vault_path(&candidate_rel, AccessMode::WriteHuman)?;

        if target_abs.exists() {
            if let Ok(existing) = fs::read(&target_abs) {
                if sha256_hex(&existing) == incoming_sha {
                    return self.guard.relative_path(&target_abs);
                }
            }
            let (stem, ext) = split_filename_stem_ext(&clean_name);
            let short = &incoming_sha[..8];
            let unique_name = if ext.is_empty() {
                format!("{stem}-{short}")
            } else {
                format!("{stem}-{short}.{ext}")
            };
            let unique_rel = format!("{attach_dir}/{unique_name}");
            target_abs = self
                .guard
                .resolve_vault_path(&unique_rel, AccessMode::WriteHuman)?;
        }

        let parent = target_abs
            .parent()
            .ok_or_else(|| CoreError::InvalidInput("attachment target has no parent".into()))?;
        if !parent.exists() {
            fs::create_dir_all(parent)?;
        }
        atomic_write_bytes(parent, &target_abs, bytes)?;

        let canonical_rel = self.guard.relative_path(&target_abs)?;
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(CoreEvent::VaultChanged);
        }
        Ok(canonical_rel)
    }

    /// Ensures `<VAULT_ROOT>/.gitignore` ignores local audio files (`*.m4a`, `*.wav`).
    /// When `confirm` is `false`, performs a read-only check and returns `NeedsConfirmation`
    /// if any required pattern is missing. When `confirm` is `true`, atomically appends only
    /// missing patterns (100% idempotent). `.git/` remains Hard Denied via `PathGuard`.
    pub fn ensure_audio_gitignore(&self, confirm: bool) -> CoreResult<GitignoreStatus> {
        let access = if confirm {
            AccessMode::WriteHuman
        } else {
            AccessMode::Read
        };
        let abs_path = self.guard.resolve_vault_path(".gitignore", access)?;
        let _lock = self.lock_write()?;

        let existing = match fs::read_to_string(&abs_path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(CoreError::Io(err)),
        };

        let existing_lines: HashSet<&str> = existing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect();

        let missing: Vec<String> = REQUIRED_AUDIO_GITIGNORE_PATTERNS
            .iter()
            .filter(|pat| !existing_lines.contains(**pat))
            .map(|pat| (*pat).to_string())
            .collect();

        if missing.is_empty() {
            return Ok(GitignoreStatus::AlreadyIgnored {
                path: ".gitignore".to_string(),
            });
        }

        if !confirm {
            return Ok(GitignoreStatus::NeedsConfirmation {
                path: ".gitignore".to_string(),
                missing_patterns: missing,
            });
        }

        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        for pat in &missing {
            updated.push_str(pat);
            updated.push('\n');
        }

        let parent = abs_path
            .parent()
            .ok_or_else(|| CoreError::Internal(".gitignore has no parent directory".into()))?;
        atomic_write_bytes(parent, &abs_path, updated.as_bytes())?;

        if let Some(tx) = &self.event_tx {
            let _ = tx.send(CoreEvent::VaultChanged);
        }

        Ok(GitignoreStatus::Updated {
            path: ".gitignore".to_string(),
            added_patterns: missing,
        })
    }

    pub fn inspect_asset_meta(&self, rel_path: &str) -> CoreResult<AssetMeta> {
        self.inspect_asset_meta_for_caller(CallerRole::HumanUI, rel_path)
    }

    pub fn inspect_asset_meta_for_caller(
        &self,
        caller: CallerRole,
        rel_path: &str,
    ) -> CoreResult<AssetMeta> {
        let abs_path = self.guard.resolve_vault_path(rel_path, AccessMode::Read)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if caller != CallerRole::HumanUI && self.is_embedded_repo_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "path '{canonical_rel}' is inside an embedded code repo; non-human callers must use project.read_repo_file (gated by allow_source_egress)"
            )));
        }
        if !abs_path.exists() {
            return Err(CoreError::NotFound(format!("asset not found: {rel_path}")));
        }
        if abs_path.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "path is a directory, not an asset: {rel_path}"
            )));
        }
        let meta = fs::metadata(&abs_path)?;
        let mime_type = detect_mime_type(&abs_path).to_string();
        Ok(AssetMeta {
            path: canonical_rel,
            mime_type,
            total_size: meta.len(),
        })
    }

    /// Reads strictly `[start, end_inclusive]` from disk using `seek` + `take` so HTTP `206`
    /// Range streaming never loads the entire asset into RAM.
    pub fn read_asset_range(
        &self,
        rel_path: &str,
        start: u64,
        end_inclusive: u64,
    ) -> CoreResult<AssetRangeData> {
        self.read_asset_range_for_caller(CallerRole::HumanUI, rel_path, start, end_inclusive)
    }

    pub fn read_asset_range_for_caller(
        &self,
        caller: CallerRole,
        rel_path: &str,
        start: u64,
        end_inclusive: u64,
    ) -> CoreResult<AssetRangeData> {
        let abs_path = self.guard.resolve_vault_path(rel_path, AccessMode::Read)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if caller != CallerRole::HumanUI && self.is_embedded_repo_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "path '{canonical_rel}' is inside an embedded code repo; non-human callers must use project.read_repo_file (gated by allow_source_egress)"
            )));
        }
        if !abs_path.exists() {
            return Err(CoreError::NotFound(format!("asset not found: {rel_path}")));
        }
        if abs_path.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "path is a directory, not an asset: {rel_path}"
            )));
        }
        let mut file = File::open(&abs_path)?;
        let total_size = file.metadata()?.len();
        if total_size == 0 || start >= total_size || start > end_inclusive {
            return Err(CoreError::InvalidInput(format!(
                "invalid byte range {start}-{end_inclusive} for asset '{rel_path}' (size {total_size})"
            )));
        }
        let clamped_end = end_inclusive.min(total_size - 1);
        let len = clamped_end - start + 1;
        if len > MAX_ASSET_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "requested asset range ({len} bytes) exceeds limit ({MAX_ASSET_BYTES} bytes)"
            )));
        }
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::with_capacity(len as usize);
        file.take(len).read_to_end(&mut bytes)?;
        let mime_type = detect_mime_type(&abs_path).to_string();
        Ok(AssetRangeData {
            path: canonical_rel,
            mime_type,
            total_size,
            start,
            end_inclusive: start + (bytes.len() as u64).saturating_sub(1),
            bytes,
        })
    }

    pub fn read_asset(&self, rel_path: &str) -> CoreResult<AssetData> {
        self.read_asset_for_caller(CallerRole::HumanUI, rel_path)
    }

    pub fn read_asset_for_caller(
        &self,
        caller: CallerRole,
        rel_path: &str,
    ) -> CoreResult<AssetData> {
        let abs_path = self.guard.resolve_vault_path(rel_path, AccessMode::Read)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if caller != CallerRole::HumanUI && self.is_embedded_repo_path(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "path '{canonical_rel}' is inside an embedded code repo; non-human callers must use project.read_repo_file (gated by allow_source_egress)"
            )));
        }
        if !abs_path.exists() {
            return Err(CoreError::NotFound(format!("asset not found: {rel_path}")));
        }
        if abs_path.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "path is a directory, not an asset: {rel_path}"
            )));
        }
        let meta = fs::metadata(&abs_path)?;
        if meta.len() > MAX_ASSET_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "asset '{}' exceeds maximum size limit ({} bytes)",
                rel_path, MAX_ASSET_BYTES
            )));
        }
        let bytes = fs::read(&abs_path)?;
        let mime_type = detect_mime_type(&abs_path).to_string();
        Ok(AssetData {
            path: canonical_rel,
            mime_type,
            bytes,
        })
    }

    fn walk_dir(
        &self,
        dir: &Path,
        caller: CallerRole,
        active_gitignore: Option<&Gitignore>,
        visited_dirs: &mut HashSet<PathBuf>,
    ) -> CoreResult<Vec<TreeEntry>> {
        let canon_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !visited_dirs.insert(canon_dir.clone()) {
            return Ok(Vec::new());
        }

        let show_dotfiles = self
            .settings
            .as_ref()
            .map(|s| s.show_dotfiles())
            .unwrap_or(false);

        let mut entries = Vec::new();
        for item in fs::read_dir(dir)? {
            let item = match item {
                Ok(entry) => entry,
                Err(_) => continue,
            };
            let file_name = item.file_name().to_string_lossy().into_owned();
            let raw_path = item.path();
            let Ok(symlink_meta) = fs::symlink_metadata(&raw_path) else {
                continue;
            };
            let is_symlink = symlink_meta.file_type().is_symlink();
            let raw_is_dir = symlink_meta.file_type().is_dir();
            if VaultWalkFilter::should_skip_entry(
                &file_name,
                raw_is_dir,
                WalkPurpose::SidebarTree,
                show_dotfiles,
            ) {
                continue;
            }

            let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&safe_path) else {
                continue;
            };
            if meta.is_dir()
                && VaultWalkFilter::should_skip_entry(
                    &file_name,
                    true,
                    WalkPurpose::SidebarTree,
                    show_dotfiles,
                )
            {
                continue;
            }
            let Ok(rel) = self.guard.relative_path(&raw_path) else {
                continue;
            };
            let is_embedded = self.is_embedded_repo_path(&rel);
            if caller != CallerRole::HumanUI && is_embedded {
                continue;
            }
            if let Some(matcher) = active_gitignore {
                if matcher.matched_path_or_any_parents(&safe_path, meta.is_dir()).is_ignore() {
                    continue;
                }
            }
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            let protected = self.guard.is_protected(&safe_path);

            if meta.is_dir() {
                // Skip symlinked directories during listing to prevent cyclic recursion
                // and mismatched parent/child paths across aliased subtrees.
                if is_symlink {
                    continue;
                }
                let next_matcher_owned = if active_gitignore.is_none() && is_embedded {
                    VaultWalkFilter::build_gitignore_matcher(&safe_path)
                } else {
                    None
                };
                let next_gitignore = next_matcher_owned.as_ref().or(active_gitignore);
                let children =
                    self.walk_dir(&safe_path, caller, next_gitignore, visited_dirs)?;
                entries.push(TreeEntry {
                    name: file_name,
                    path: rel,
                    kind: TreeEntryKind::Dir,
                    readonly_protected: protected.then_some(true),
                    size_bytes: None,
                    modified_ms,
                    children: Some(children),
                });
            } else if meta.is_file() {
                entries.push(TreeEntry {
                    name: file_name,
                    path: rel,
                    kind: TreeEntryKind::File,
                    readonly_protected: protected.then_some(true),
                    size_bytes: Some(meta.len()),
                    modified_ms,
                    children: None,
                });
            }
        }

        visited_dirs.remove(&canon_dir);

        entries.sort_by(|a, b| match (&a.kind, &b.kind) {
            (TreeEntryKind::Dir, TreeEntryKind::File) => Ordering::Less,
            (TreeEntryKind::File, TreeEntryKind::Dir) => Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        });

        Ok(entries)
    }
}

pub(crate) fn is_agent_kb_path(rel_path: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let Some(first) = rel_path.split('/').find(|s| !s.is_empty()) else {
        return false;
    };
    let key: String = first.nfc().flat_map(char::to_lowercase).collect();
    key == ".agent-kb"
}

fn is_restricted_agent_create_path(rel_path: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let Some(first) = rel_path.split('/').find(|s| !s.is_empty()) else {
        return true;
    };
    let key: String = first.nfc().flat_map(char::to_lowercase).collect();
    key == "wiki" || key == ".agent-kb"
}

pub fn atomic_write_bytes(parent: &Path, target: &Path, bytes: &[u8]) -> CoreResult<()> {
    let tmp_path = parent.join(format!(".knote.tmp.{}", Uuid::new_v4()));
    let write_res = (|| -> std::io::Result<()> {
        let mut tmp_file = File::create(&tmp_path)?;
        tmp_file.write_all(bytes)?;
        tmp_file.sync_all()?;
        drop(tmp_file);
        fs::rename(&tmp_path, target)?;
        Ok(())
    })();

    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(e));
    }

    if let Ok(dir_file) = File::open(parent) {
        let _ = dir_file.sync_all();
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

fn sanitize_attachment_filename(raw: &str) -> CoreResult<String> {
    if raw.contains('\0') {
        return Err(CoreError::AccessDenied(
            "attachment filename contains null byte".into(),
        ));
    }
    if raw.contains('/') || raw.contains('\\') || raw.contains("..") {
        return Err(CoreError::AccessDenied(format!(
            "attachment filename must not contain path separators or traversal: {raw}"
        )));
    }
    let trimmed = raw.trim().trim_matches('.');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "attachment filename must not be empty".into(),
        ));
    }

    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        return Err(CoreError::InvalidInput(
            "attachment filename is invalid".into(),
        ));
    }
    Ok(cleaned)
}

fn split_filename_stem_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

fn detect_mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("pdf") => "application/pdf",
        Some("m4a") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("txt") => "text/plain; charset=utf-8",
        Some("md") | Some("markdown") => "text/markdown; charset=utf-8",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}
