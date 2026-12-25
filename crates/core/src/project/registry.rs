use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use unicode_normalization::UnicodeNormalization;

use crate::error::{CoreError, CoreResult};
use crate::policy::egress::{EgressPolicy, RepoReadKind};
use crate::policy::path_guard::{
    canonicalize_existing_ancestor, normalize_segment_key, path_starts_with_normalized,
    path_to_forward_slashes, AccessMode, OwnedComponent, PathGuard,
};
use crate::proposal::types::{CallerRole, ProjectBindingEntry, ProjectsFile};
use crate::server::uds::CoreEvent;
use crate::vault::graph::MarkdownGraphEngine;
use crate::vault::service::{atomic_write_bytes, sha256_hex, TreeEntryKind, VaultService};

pub const PROJECTS_REL_PATH: &str = ".agent-kb/projects.yaml";
const ABSENT_SHA_SENTINEL: &str = "ABSENT";
const MAX_REPO_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SYMLINK_DEPTH: usize = 32;
const RESERVED_TOP_DIRS: &[&str] = &[
    "学习",
    "wiki",
    "归档",
    "notes",
    "private",
    "attachments",
    ".agent-kb",
];
const REPO_SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", ".DS_Store"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepoStatus {
    Connected,
    Missing,
    NotGitRepo,
    Unbound,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectManifest {
    pub id: String,
    pub display_name: String,
    pub vault_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_path: Option<PathBuf>,
    #[serde(default)]
    pub allow_source_egress: bool,
    pub repo_status: RepoStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_page: Option<String>,
    #[serde(default)]
    pub wiki_exists: bool,
    #[serde(default)]
    pub doc_count: usize,
    #[serde(default)]
    pub audio_count: usize,
    #[serde(default)]
    pub docs: Vec<String>,
    #[serde(default)]
    pub audio_files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitCommitSummary {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stat_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitSummary {
    pub project_id: String,
    pub repo_status: RepoStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default)]
    pub commits: Vec<GitCommitSummary>,
    #[serde(default)]
    pub raw_stat: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoTreeEntry {
    pub name: String,
    pub path: String,
    pub kind: TreeEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepoFileContent {
    pub project_id: String,
    pub path: String,
    pub content: String,
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertProjectBindingReq {
    pub project_id: String,
    pub repo_path: PathBuf,
    #[serde(default)]
    pub allow_source_egress: bool,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub vault_dir: Option<String>,
    #[serde(default)]
    pub wiki_page: Option<String>,
    #[serde(default)]
    pub base_sha256: Option<String>,
}

#[derive(Clone)]
pub struct ProjectRegistry {
    guard: Arc<PathGuard>,
    egress: Arc<EgressPolicy>,
    vault: Arc<VaultService>,
    graph: Arc<MarkdownGraphEngine>,
    events: broadcast::Sender<CoreEvent>,
}

impl ProjectRegistry {
    pub fn new(
        guard: Arc<PathGuard>,
        egress: Arc<EgressPolicy>,
        vault: Arc<VaultService>,
        graph: Arc<MarkdownGraphEngine>,
        events: broadcast::Sender<CoreEvent>,
    ) -> Self {
        Self {
            guard,
            egress,
            vault,
            graph,
            events,
        }
    }

    pub fn list(&self) -> CoreResult<Vec<ProjectManifest>> {
        let projects_file = self.load_projects_file()?;
        let mut manifests = BTreeMap::<String, ProjectManifest>::new();
        let mut claimed_dirs = BTreeSet::<String>::new();

        for (id, entry) in projects_file.projects {
            let manifest = self.build_manifest(&id, Some(&entry));
            claimed_dirs.insert(norm_dir_key(&manifest.vault_dir));
            manifests.insert(id, manifest);
        }

        // Automatically surface unbound top-level project folders from the Vault
        // (excluding reserved sections like 学习/, wiki/, 归档/, notes/, private/, Attachments/).
        if let Ok(read_dir) = fs::read_dir(self.guard.vault_root()) {
            for item in read_dir.flatten() {
                let raw_path = item.path();
                let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                    continue;
                };
                if !safe_path.is_dir() {
                    continue;
                }
                let name = item.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || is_reserved_top_dir(&name) {
                    continue;
                }
                let key = norm_dir_key(&name);
                if claimed_dirs.contains(&key) || manifests.contains_key(&name) {
                    continue;
                }
                manifests.insert(name.clone(), self.build_manifest(&name, None));
            }
        }

        Ok(manifests.into_values().collect())
    }

    pub fn get(&self, id: &str) -> CoreResult<ProjectManifest> {
        let clean = id.trim();
        if clean.is_empty() {
            return Err(CoreError::InvalidInput("project id must not be empty".into()));
        }
        let target_key = norm_dir_key(clean);
        let projects_file = self.load_projects_file()?;

        // Resolve only the requested project without scanning or running git on siblings.
        if let Some((found_id, entry)) = projects_file
            .projects
            .iter()
            .find(|(k, _)| k.as_str() == clean || norm_dir_key(k) == target_key)
        {
            return Ok(self.build_manifest(found_id, Some(entry)));
        }

        // Check direct non-reserved top-level Vault folder matching `clean`.
        let vault_root = self.guard.vault_root();
        if let Ok(read_dir) = fs::read_dir(vault_root) {
            for item in read_dir.flatten() {
                let name = item.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || is_reserved_top_dir(&name) {
                    continue;
                }
                if name != clean && norm_dir_key(&name) != target_key {
                    continue;
                }
                let raw_path = item.path();
                let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                    continue;
                };
                if safe_path.is_dir() {
                    return Ok(self.build_manifest(&name, None));
                }
            }
        }

        Err(CoreError::NotFound(format!("project not found: {clean}")))
    }

    /// Writes or updates a project binding directly in `.agent-kb/projects.yaml`.
    /// Strictly restricted to `CallerRole::HumanUI` (agents must propose `ProposalOp::ProjectBind`).
    pub fn upsert_binding(
        &self,
        caller: CallerRole,
        req: UpsertProjectBindingReq,
    ) -> CoreResult<ProjectManifest> {
        if caller != CallerRole::HumanUI {
            return Err(CoreError::AccessDenied(format!(
                "caller '{:?}' is not permitted to invoke 'project.upsert_binding' (HumanUI required)",
                caller
            )));
        }

        let clean_id = req.project_id.trim();
        if clean_id.is_empty() {
            return Err(CoreError::InvalidInput(
                "project_id must not be empty".into(),
            ));
        }
        if !req.repo_path.is_absolute() {
            return Err(CoreError::InvalidInput(format!(
                "repo_path must be absolute: {}",
                req.repo_path.display()
            )));
        }
        if req.repo_path.to_string_lossy().contains('\0') {
            return Err(CoreError::AccessDenied(
                "repo_path contains null byte".into(),
            ));
        }
        validate_external_repo_not_overlapping_vault(&req.repo_path, self.guard.vault_root())?;

        // Validate optional vault_dir and wiki_page against PathGuard if provided.
        if let Some(ref vd) = req.vault_dir {
            let trimmed = vd.trim();
            if !trimmed.is_empty() {
                let _ = self.guard.resolve_vault_path(trimmed, AccessMode::List)?;
            }
        }
        if let Some(ref wp) = req.wiki_page {
            let trimmed = wp.trim();
            if !trimmed.is_empty() {
                let _ = self.guard.resolve_vault_path(trimmed, AccessMode::Read)?;
            }
        }

        let abs = self
            .guard
            .resolve_vault_path(PROJECTS_REL_PATH, AccessMode::WriteHuman)?;
        let rel = self.guard.relative_path(&abs)?;

        {
            let _lock = self.vault.lock_write()?;
            let existing = match fs::read(&abs) {
                Ok(bytes) => {
                    if let Some(ref raw_exp) = req.base_sha256 {
                        let exp = raw_exp.trim();
                        if !exp.is_empty() {
                            if exp == ABSENT_SHA_SENTINEL {
                                return Err(CoreError::Conflict(
                                    "projects.yaml was created externally (expected absent)".into(),
                                ));
                            }
                            let current = sha256_hex(&bytes);
                            if current != exp {
                                return Err(CoreError::Conflict(format!(
                                    "projects.yaml was modified externally (expected sha256 {exp}, found {current})"
                                )));
                            }
                        }
                    }
                    bytes
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if let Some(ref raw_exp) = req.base_sha256 {
                        let exp = raw_exp.trim();
                        if !exp.is_empty() && exp != ABSENT_SHA_SENTINEL && exp != sha256_hex(b"") {
                            return Err(CoreError::Conflict(format!(
                                "projects.yaml does not exist on disk (expected sha256 {exp})"
                            )));
                        }
                    }
                    Vec::new()
                }
                Err(e) => return Err(CoreError::Io(e)),
            };

            let merged = merge_projects_yaml_with_metadata(
                &existing,
                clean_id,
                &req.repo_path,
                req.allow_source_egress,
                req.display_name.as_deref(),
                req.vault_dir.as_deref(),
                req.wiki_page.as_deref(),
            )?;
            let parent = abs
                .parent()
                .ok_or_else(|| CoreError::InvalidInput("projects.yaml has no parent dir".into()))?;
            if !parent.exists() {
                fs::create_dir_all(parent)?;
            }
            atomic_write_bytes(parent, &abs, &merged)?;
        }

        let _ = self.graph.index_file(&rel);
        let _ = self.events.send(CoreEvent::VaultChanged);
        self.get(clean_id)
    }

    /// Runs strictly read-only git metadata inspection (`rev-parse` + `git log --stat`).
    /// Allowed even when `allow_source_egress == false` (`RepoReadKind::Metadata`).
    pub fn git_summary(&self, id: &str, since: Option<&str>) -> CoreResult<GitSummary> {
        let project = self.get(id)?;
        self.egress.check_repo_read(&project, RepoReadKind::Metadata)?;

        let Some(ref repo_path) = project.repo_path else {
            return Ok(GitSummary {
                project_id: project.id,
                repo_status: RepoStatus::Unbound,
                branch: None,
                commits: Vec::new(),
                raw_stat: String::new(),
            });
        };

        validate_external_repo_not_overlapping_vault(repo_path, self.guard.vault_root())?;

        let status = inspect_repo_status(repo_path);
        if status != RepoStatus::Connected {
            return Ok(GitSummary {
                project_id: project.id,
                repo_status: status,
                branch: None,
                commits: Vec::new(),
                raw_stat: String::new(),
            });
        }

        let canon_root = fs::canonicalize(repo_path).map_err(|_| {
            CoreError::NotFound(format!("external repo path is missing: {}", repo_path.display()))
        })?;

        let branch = Command::new("git")
            .args([
                "-C",
                &canon_root.to_string_lossy(),
                "--no-optional-locks",
                "-c",
                "core.fsmonitor=false",
                "rev-parse",
                "--abbrev-ref",
                "HEAD",
            ])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty());

        let mut log_args = vec![
            "-C".to_string(),
            canon_root.to_string_lossy().into_owned(),
            "--no-optional-locks".to_string(),
            "-c".to_string(),
            "core.fsmonitor=false".to_string(),
            "log".to_string(),
            "--stat".to_string(),
            "-n".to_string(),
            "15".to_string(),
            "--date=short".to_string(),
            "--pretty=format:__KNOTE_COMMIT__%x1f%H%x1f%h%x1f%an%x1f%ad%x1f%s".to_string(),
        ];

        if let Some(s) = since.map(str::trim).filter(|s| !s.is_empty()) {
            if s.starts_with('-') {
                return Err(CoreError::InvalidInput(
                    "git since filter must not start with '-'".into(),
                ));
            }
            log_args.push(format!("--since={s}"));
        }

        let output = Command::new("git")
            .args(&log_args)
            .output()
            .map_err(|e| CoreError::Internal(format!("failed to invoke git: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // Empty repo with zero commits is valid — return empty commit list cleanly.
            if stderr.contains("does not have any commits yet") {
                return Ok(GitSummary {
                    project_id: project.id,
                    repo_status: RepoStatus::Connected,
                    branch,
                    commits: Vec::new(),
                    raw_stat: String::new(),
                });
            }
            return Ok(GitSummary {
                project_id: project.id,
                repo_status: RepoStatus::NotGitRepo,
                branch: None,
                commits: Vec::new(),
                raw_stat: String::new(),
            });
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let commits = parse_git_log_stat(&stdout);
        let raw_stat = stdout.replace("__KNOTE_COMMIT__\u{1f}", "").trim().to_string();

        Ok(GitSummary {
            project_id: project.id,
            repo_status: RepoStatus::Connected,
            branch,
            commits,
            raw_stat,
        })
    }

    /// Lists read-only entries inside the bound external repo (omitting `.git/` and escaping symlinks).
    pub fn list_repo_tree(&self, id: &str, dir: Option<&str>) -> CoreResult<Vec<RepoTreeEntry>> {
        let project = self.get(id)?;
        self.egress.check_repo_read(&project, RepoReadKind::Metadata)?;

        let repo_root = self.require_connected_repo_path(&project)?;
        let (canon_root, target_dir) = resolve_external_repo_path(&repo_root, dir.unwrap_or(""), true)?;
        if !target_dir.exists() {
            return Err(CoreError::NotFound(format!(
                "repo directory not found: {}",
                dir.unwrap_or(".")
            )));
        }
        if !target_dir.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "repo path is not a directory: {}",
                dir.unwrap_or(".")
            )));
        }

        let mut entries = Vec::new();
        for item in fs::read_dir(&target_dir)? {
            let Ok(item) = item else { continue };
            let name = item.file_name().to_string_lossy().into_owned();
            if should_skip_repo_entry(&name) {
                continue;
            }
            let raw_path = item.path();
            let Ok(smeta) = fs::symlink_metadata(&raw_path) else {
                continue;
            };
            let is_symlink = smeta.file_type().is_symlink();
            let Ok(canon_entry) = fs::canonicalize(&raw_path) else {
                continue;
            };
            if !path_starts_with_normalized(&canon_entry, &canon_root) {
                continue;
            }
            if contains_git_segment(&canon_entry, &canon_root) {
                continue;
            }
            let Ok(rel) = raw_path.strip_prefix(&canon_root) else {
                continue;
            };
            let rel_str = path_to_forward_slashes(rel);
            let Ok(meta) = fs::metadata(&canon_entry) else {
                continue;
            };
            if meta.is_dir() {
                if is_symlink {
                    continue;
                }
                entries.push(RepoTreeEntry {
                    name,
                    path: rel_str,
                    kind: TreeEntryKind::Dir,
                    size_bytes: None,
                });
            } else if meta.is_file() {
                entries.push(RepoTreeEntry {
                    name,
                    path: rel_str,
                    kind: TreeEntryKind::File,
                    size_bytes: Some(meta.len()),
                });
            }
        }

        entries.sort_by(|a, b| match (&a.kind, &b.kind) {
            (TreeEntryKind::Dir, TreeEntryKind::File) => std::cmp::Ordering::Less,
            (TreeEntryKind::File, TreeEntryKind::Dir) => std::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        });

        Ok(entries)
    }

    /// Reads a source file from the bound external repo.
    /// Enforces strict repo-root canonicalization (blocking `../`, `.git/`, escaping symlinks -> `AccessDenied`)
    /// AND `EgressPolicy::check_repo_read(SourceOrDiff)` (`allow_source_egress == false` -> `EgressDenied`).
    pub fn read_repo_file(&self, id: &str, rel_path: &str) -> CoreResult<RepoFileContent> {
        let project = self.get(id)?;
        let repo_root = self.require_connected_repo_path(&project)?;

        // Always run path confinement FIRST so escaping symlinks / `.git/` / `../` cannot be probed.
        let (canon_root, abs_file) = resolve_external_repo_path(&repo_root, rel_path, false)?;

        // Then enforce the two-axis outbound source egress gate.
        self.egress
            .check_repo_read(&project, RepoReadKind::SourceOrDiff)?;

        if !abs_file.exists() {
            return Err(CoreError::NotFound(format!(
                "repo file not found: {rel_path}"
            )));
        }
        if abs_file.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "repo path is a directory: {rel_path}"
            )));
        }

        let meta = fs::metadata(&abs_file)?;
        if meta.len() > MAX_REPO_FILE_BYTES {
            return Err(CoreError::InvalidInput(format!(
                "repo file '{}' exceeds max read limit ({MAX_REPO_FILE_BYTES} bytes)",
                rel_path
            )));
        }

        let bytes = fs::read(&abs_file)?;
        let sha256 = sha256_hex(&bytes);
        let content = String::from_utf8(bytes).map_err(|e| {
            CoreError::InvalidInput(format!("repo file '{rel_path}' is not valid UTF-8: {e}"))
        })?;
        let rel = abs_file.strip_prefix(&canon_root).map_err(|_| {
            CoreError::AccessDenied(format!("repo file escapes repo root: {rel_path}"))
        })?;

        Ok(RepoFileContent {
            project_id: project.id,
            path: path_to_forward_slashes(rel),
            content,
            sha256,
            size_bytes: meta.len(),
        })
    }

    fn load_projects_file(&self) -> CoreResult<ProjectsFile> {
        let abs = self
            .guard
            .resolve_vault_path(PROJECTS_REL_PATH, AccessMode::Read)?;
        match fs::read(&abs) {
            Ok(bytes) => parse_projects_yaml(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ProjectsFile::default()),
            Err(e) => Err(CoreError::Io(e)),
        }
    }

    fn build_manifest(&self, id: &str, entry: Option<&ProjectBindingEntry>) -> ProjectManifest {
        let display_name = entry
            .and_then(|e| e.display_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();

        let vault_dir = entry
            .and_then(|e| e.vault_dir.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();

        let wiki_page = entry
            .and_then(|e| e.wiki_page.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let wiki_exists = wiki_page
            .as_deref()
            .and_then(|wp| self.guard.resolve_vault_path(wp, AccessMode::Read).ok())
            .map(|p| p.is_file())
            .unwrap_or(false);

        let (docs, audio_files) = self.scan_project_vault_dir(&vault_dir);

        let (repo_path, allow_source_egress, repo_status) = match entry {
            Some(e) => (
                Some(e.repo_path.clone()),
                e.allow_source_egress,
                inspect_repo_status(&e.repo_path),
            ),
            None => (None, false, RepoStatus::Unbound),
        };

        ProjectManifest {
            id: id.to_string(),
            display_name,
            vault_dir,
            repo_path,
            allow_source_egress,
            repo_status,
            wiki_page,
            wiki_exists,
            doc_count: docs.len(),
            audio_count: audio_files.len(),
            docs,
            audio_files,
        }
    }

    fn scan_project_vault_dir(&self, vault_dir: &str) -> (Vec<String>, Vec<String>) {
        let Ok(abs_dir) = self.guard.resolve_vault_path(vault_dir, AccessMode::List) else {
            return (Vec::new(), Vec::new());
        };
        if !abs_dir.is_dir() {
            return (Vec::new(), Vec::new());
        }
        let mut docs = Vec::new();
        let mut audio_files = Vec::new();
        let mut visited = BTreeSet::new();
        self.walk_project_dir(&abs_dir, &mut visited, &mut docs, &mut audio_files);
        docs.sort();
        audio_files.sort();
        (docs, audio_files)
    }

    fn walk_project_dir(
        &self,
        dir: &Path,
        visited: &mut BTreeSet<PathBuf>,
        docs: &mut Vec<String>,
        audio_files: &mut Vec<String>,
    ) {
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !visited.insert(canon.clone()) {
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else {
            visited.remove(&canon);
            return;
        };
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name == ".DS_Store" || name.starts_with(".knote.tmp.") {
                continue;
            }
            let raw = item.path();
            let Ok(smeta) = fs::symlink_metadata(&raw) else {
                continue;
            };
            let is_symlink = smeta.file_type().is_symlink();
            let Some(safe) = self.guard.resolve_for_listing(&raw) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&safe) else {
                continue;
            };
            let Ok(rel) = self.guard.relative_path(&raw) else {
                continue;
            };
            if meta.is_dir() {
                if !is_symlink {
                    self.walk_project_dir(&safe, visited, docs, audio_files);
                }
            } else if meta.is_file() {
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".md") || lower.ends_with(".markdown") {
                    docs.push(rel);
                } else if lower.ends_with(".m4a")
                    || lower.ends_with(".wav")
                    || lower.ends_with(".mp3")
                {
                    audio_files.push(rel);
                }
            }
        }
        visited.remove(&canon);
    }

    fn require_connected_repo_path(&self, project: &ProjectManifest) -> CoreResult<PathBuf> {
        let Some(ref path) = project.repo_path else {
            return Err(CoreError::NotFound(format!(
                "project '{}' has no bound external repo",
                project.id
            )));
        };
        validate_external_repo_not_overlapping_vault(path, self.guard.vault_root())?;
        match inspect_repo_status(path) {
            RepoStatus::Connected => Ok(path.clone()),
            RepoStatus::Missing | RepoStatus::Unbound => Err(CoreError::NotFound(format!(
                "external repo path for project '{}' is missing: {}",
                project.id,
                path.display()
            ))),
            RepoStatus::NotGitRepo => Err(CoreError::InvalidInput(format!(
                "external repo path for project '{}' is not a git repository: {}",
                project.id,
                path.display()
            ))),
        }
    }
}

pub(crate) fn parse_projects_yaml(existing: &[u8]) -> CoreResult<ProjectsFile> {
    if existing.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(ProjectsFile::default());
    }
    serde_yaml::from_slice(existing)
        .map_err(|e| CoreError::InvalidInput(format!("invalid projects.yaml: {e}")))
}

/// Canonical merge implementation shared by `ProposalService` (`ProposalOp::ProjectBind`)
/// and `ProjectRegistry::upsert_binding`. Preserves existing optional metadata fields.
pub(crate) fn merge_projects_yaml(
    existing: &[u8],
    project_id: &str,
    repo_path: &Path,
    allow_source_egress: bool,
) -> CoreResult<Vec<u8>> {
    merge_projects_yaml_with_metadata(
        existing,
        project_id,
        repo_path,
        allow_source_egress,
        None,
        None,
        None,
    )
}

pub(crate) fn merge_projects_yaml_with_metadata(
    existing: &[u8],
    project_id: &str,
    repo_path: &Path,
    allow_source_egress: bool,
    display_name: Option<&str>,
    vault_dir: Option<&str>,
    wiki_page: Option<&str>,
) -> CoreResult<Vec<u8>> {
    let clean_id = project_id.trim();
    if clean_id.is_empty() {
        return Err(CoreError::InvalidInput(
            "project_id must not be empty".into(),
        ));
    }
    if !repo_path.is_absolute() {
        return Err(CoreError::InvalidInput(format!(
            "repo_path must be absolute: {}",
            repo_path.display()
        )));
    }

    let mut doc = parse_projects_yaml(existing)?;
    let prev = doc.projects.get(clean_id).cloned();

    let clean_opt = |opt: Option<&str>, fallback: Option<String>| -> Option<String> {
        match opt {
            Some(raw) => {
                let t = raw.trim();
                (!t.is_empty()).then(|| t.to_string())
            }
            None => fallback,
        }
    };

    doc.projects.insert(
        clean_id.to_string(),
        ProjectBindingEntry {
            repo_path: repo_path.to_path_buf(),
            allow_source_egress,
            display_name: clean_opt(display_name, prev.as_ref().and_then(|p| p.display_name.clone())),
            vault_dir: clean_opt(vault_dir, prev.as_ref().and_then(|p| p.vault_dir.clone())),
            wiki_page: clean_opt(wiki_page, prev.as_ref().and_then(|p| p.wiki_page.clone())),
        },
    );

    let yaml = serde_yaml::to_string(&doc)
        .map_err(|e| CoreError::Internal(format!("failed to serialize projects.yaml: {e}")))?;
    Ok(yaml.into_bytes())
}

/// Rejects any external repository binding that is equal to, nested inside (e.g. `<vault>/秘钥存储`),
/// or an ancestor containing `vault_root` (e.g. `/Users/alice/workspace`), preventing `PathGuard` bypasses.
pub(crate) fn validate_external_repo_not_overlapping_vault(
    repo_path: &Path,
    vault_root: &Path,
) -> CoreResult<()> {
    if repo_path.to_string_lossy().contains('\0') {
        return Err(CoreError::AccessDenied(
            "repo_path contains null byte".into(),
        ));
    }
    if !repo_path.is_absolute() {
        return Err(CoreError::InvalidInput(format!(
            "repo_path must be absolute: {}",
            repo_path.display()
        )));
    }
    let norm_repo = normalize_lexical_path(&canonicalize_existing_ancestor(repo_path));
    let norm_vault = normalize_lexical_path(&canonicalize_existing_ancestor(vault_root));

    if path_starts_with_normalized(&norm_repo, &norm_vault) {
        return Err(CoreError::AccessDenied(format!(
            "external repo_path '{}' may not equal or reside inside vault root '{}'",
            repo_path.display(),
            vault_root.display()
        )));
    }
    if path_starts_with_normalized(&norm_vault, &norm_repo) {
        return Err(CoreError::AccessDenied(format!(
            "external repo_path '{}' may not be an ancestor directory containing vault root '{}'",
            repo_path.display(),
            vault_root.display()
        )));
    }
    Ok(())
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => continue,
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn inspect_repo_status(repo_path: &Path) -> RepoStatus {
    if !repo_path.exists() || !repo_path.is_dir() {
        return RepoStatus::Missing;
    }
    let Ok(canon) = fs::canonicalize(repo_path) else {
        return RepoStatus::Missing;
    };
    let ok = Command::new("git")
        .args([
            "-C",
            &canon.to_string_lossy(),
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "rev-parse",
            "--is-inside-work-tree",
        ])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);
    if ok {
        RepoStatus::Connected
    } else {
        RepoStatus::NotGitRepo
    }
}

/// Resolves a relative path strictly inside an external code repository root.
/// Blocks null bytes, absolute paths, `..` traversal, `.git/` segments, and escaping symlinks.
fn resolve_external_repo_path(
    repo_root: &Path,
    rel: &str,
    allow_root: bool,
) -> CoreResult<(PathBuf, PathBuf)> {
    let canon_root = fs::canonicalize(repo_root).map_err(|e| {
        CoreError::NotFound(format!(
            "external repo root '{}' is not accessible: {e}",
            repo_root.display()
        ))
    })?;
    if !canon_root.is_dir() {
        return Err(CoreError::NotFound(format!(
            "external repo root '{}' is not a directory",
            canon_root.display()
        )));
    }

    if rel.contains('\0') {
        return Err(CoreError::AccessDenied("repo path contains null byte".into()));
    }
    if rel.is_empty() || rel == "." {
        return if allow_root {
            Ok((canon_root.clone(), canon_root))
        } else {
            Err(CoreError::InvalidInput("repo file path must not be empty".into()))
        };
    }

    let raw = Path::new(rel);
    if raw.is_absolute() {
        return Err(CoreError::AccessDenied(format!(
            "absolute repo path not allowed: {rel}"
        )));
    }

    let mut current = canon_root.clone();
    let mut stack: VecDeque<OwnedComponent> = raw.components().map(OwnedComponent::from).collect();
    let mut symlink_hops = 0usize;

    while let Some(comp) = stack.pop_front() {
        match comp {
            OwnedComponent::CurDir => continue,
            OwnedComponent::RootDir | OwnedComponent::Prefix => {
                return Err(CoreError::AccessDenied(
                    "repo path escapes root via absolute component".into(),
                ));
            }
            OwnedComponent::ParentDir => {
                if current == canon_root
                    || !current.pop()
                    || !path_starts_with_normalized(&current, &canon_root)
                {
                    return Err(CoreError::AccessDenied(
                        "repo path escapes root via '..'".into(),
                    ));
                }
            }
            OwnedComponent::Normal(part) => {
                if let Some(s) = part.to_str() {
                    if normalize_segment_key(s) == ".git" {
                        return Err(CoreError::AccessDenied(
                            "access to '.git' inside external repo is denied".into(),
                        ));
                    }
                }
                current.push(&part);

                match fs::symlink_metadata(&current) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        symlink_hops += 1;
                        if symlink_hops > MAX_SYMLINK_DEPTH {
                            return Err(CoreError::AccessDenied(
                                "symlink loop or depth limit exceeded in repo".into(),
                            ));
                        }
                        if let Ok(canon) = fs::canonicalize(&current) {
                            if !path_starts_with_normalized(&canon, &canon_root) {
                                return Err(CoreError::AccessDenied(
                                    "symlink escapes external repo root".into(),
                                ));
                            }
                            if contains_git_segment(&canon, &canon_root) {
                                return Err(CoreError::AccessDenied(
                                    "symlink enters '.git' directory inside external repo".into(),
                                ));
                            }
                            current = canon;
                            continue;
                        }
                        // Broken symlink: verify its target stays inside repo root.
                        let target = fs::read_link(&current).map_err(|e| {
                            CoreError::AccessDenied(format!("unreadable symlink in repo: {e}"))
                        })?;
                        current.pop();
                        if target.is_absolute() {
                            return Err(CoreError::AccessDenied(
                                "absolute symlink target escapes external repo root".into(),
                            ));
                        }
                        for tc in target.components().rev() {
                            stack.push_front(OwnedComponent::from(tc));
                        }
                    }
                    Ok(_) => {
                        let canon = fs::canonicalize(&current).map_err(CoreError::Io)?;
                        if !path_starts_with_normalized(&canon, &canon_root) {
                            return Err(CoreError::AccessDenied(
                                "repo path escapes root".into(),
                            ));
                        }
                        if contains_git_segment(&canon, &canon_root) {
                            return Err(CoreError::AccessDenied(
                                "access to '.git' inside external repo is denied".into(),
                            ));
                        }
                        current = canon;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(CoreError::Io(e)),
                }
            }
        }
    }

    Ok((canon_root, current))
}

fn contains_git_segment(abs_path: &Path, root: &Path) -> bool {
    let Ok(rel) = abs_path.strip_prefix(root) else {
        return false;
    };
    rel.components().any(|c| match c {
        Component::Normal(s) => normalize_segment_key(&s.to_string_lossy()) == ".git",
        _ => false,
    })
}

fn should_skip_repo_entry(name: &str) -> bool {
    let key = normalize_segment_key(name);
    REPO_SKIP_DIRS
        .iter()
        .any(|skip| key == normalize_segment_key(skip))
}

fn is_reserved_top_dir(name: &str) -> bool {
    let key = norm_dir_key(name);
    RESERVED_TOP_DIRS.iter().any(|r| key == norm_dir_key(r))
}

fn norm_dir_key(s: &str) -> String {
    s.trim().nfc().flat_map(char::to_lowercase).collect()
}

fn parse_git_log_stat(raw: &str) -> Vec<GitCommitSummary> {
    let mut commits = Vec::new();
    for block in raw.split("__KNOTE_COMMIT__\u{1f}") {
        let trimmed = block.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut lines = trimmed.lines();
        let Some(header) = lines.next() else {
            continue;
        };
        let fields: Vec<&str> = header.split('\u{1f}').collect();
        if fields.len() < 5 {
            continue;
        }
        let stat_lines: Vec<&str> = lines.map(str::trim).filter(|l| !l.is_empty()).collect();
        let stat_summary = stat_lines.last().map(|s| s.to_string());
        commits.push(GitCommitSummary {
            hash: fields[0].to_string(),
            short_hash: fields[1].to_string(),
            author: fields[2].to_string(),
            date: fields[3].to_string(),
            subject: fields[4].to_string(),
            stat_summary,
        });
    }
    commits
}
