use std::collections::VecDeque;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, RwLock};

use unicode_normalization::UnicodeNormalization;

use crate::error::{CoreError, CoreResult};

pub const DEFAULT_HARD_DENY_NAMES: &[&str] = &["秘钥存储", ".git", ".vault-meta", ".obsidian"];

pub const DEFAULT_PROTECTED_REL_PATHS: &[&str] = &["notes", "private"];

/// Parses an OS path-list environment variable (colon-separated on Unix, e.g.
/// `KNOTE_PROTECTED_PATHS="private-docs:resume.md"`) into non-empty `PathBuf` entries.
pub fn parse_env_path_list(var_name: &str) -> Vec<PathBuf> {
    let Some(raw) = std::env::var_os(var_name) else {
        return Vec::new();
    };
    std::env::split_paths(&raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

const MAX_SYMLINK_DEPTH: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    Read,
    List,
    WriteHuman,
    WriteAgent,
}

#[derive(Debug, Clone)]
pub struct PathGuard {
    vault_root: PathBuf,
    extra_deny: Arc<RwLock<Vec<PathBuf>>>,
    protected: Arc<RwLock<Vec<PathBuf>>>,
}

impl PathGuard {
    pub fn new(
        vault_root: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
    ) -> CoreResult<Self> {
        let canonical_root = fs::canonicalize(&vault_root).map_err(|e| {
            CoreError::InvalidInput(format!(
                "vault root '{}' is not accessible: {e}",
                vault_root.display()
            ))
        })?;
        if !canonical_root.is_dir() {
            return Err(CoreError::InvalidInput(format!(
                "vault root '{}' is not a directory",
                canonical_root.display()
            )));
        }

        let guard = Self {
            vault_root: canonical_root,
            extra_deny: Arc::new(RwLock::new(Vec::new())),
            protected: Arc::new(RwLock::new(Vec::new())),
        };
        guard.update_dynamic_rules(extra_deny, protected);
        Ok(guard)
    }

    /// Hot-reloads dynamic extra-deny and read-only protected rules without restarting Core.
    /// Built-in `DEFAULT_HARD_DENY_NAMES` and `DEFAULT_PROTECTED_REL_PATHS` remain immutable baselines.
    pub fn update_dynamic_rules(&self, extra_deny: Vec<PathBuf>, protected: Vec<PathBuf>) {
        let mut normalized_extra_deny: Vec<PathBuf> = Vec::new();
        for p in extra_deny {
            if p.as_os_str().is_empty() {
                continue;
            }
            let np = normalize_policy_path(&self.vault_root, &p);
            if !normalized_extra_deny.contains(&np) {
                normalized_extra_deny.push(np);
            }
        }

        let mut normalized_protected: Vec<PathBuf> = DEFAULT_PROTECTED_REL_PATHS
            .iter()
            .map(|rel| self.vault_root.join(rel))
            .collect();
        for p in protected {
            if p.as_os_str().is_empty() {
                continue;
            }
            let np = normalize_policy_path(&self.vault_root, &p);
            if !normalized_protected.contains(&np) {
                normalized_protected.push(np);
            }
        }

        *self.extra_deny.write().unwrap_or_else(|e| e.into_inner()) = normalized_extra_deny;
        *self.protected.write().unwrap_or_else(|e| e.into_inner()) = normalized_protected;
    }

    pub fn vault_root(&self) -> &Path {
        &self.vault_root
    }

    pub fn resolve_vault_path(&self, rel: &str, access: AccessMode) -> CoreResult<PathBuf> {
        if rel.contains('\0') {
            return Err(CoreError::AccessDenied("path contains null byte".into()));
        }

        if rel.is_empty() || rel == "." {
            return match access {
                AccessMode::List => Ok(self.vault_root.clone()),
                _ => Err(CoreError::InvalidInput("note path must not be empty".into())),
            };
        }

        let raw = Path::new(rel);
        if raw.is_absolute() {
            return Err(CoreError::AccessDenied(format!(
                "absolute path not allowed: {rel}"
            )));
        }

        let resolved = self.resolve_from_components(&self.vault_root, raw)?;

        if !self.is_within_vault(&resolved) {
            return Err(CoreError::AccessDenied(format!(
                "path escapes vault root: {rel}"
            )));
        }

        if self.is_hard_denied_abs(&resolved) {
            return Err(CoreError::AccessDenied(format!(
                "path is in hard-deny zone: {rel}"
            )));
        }

        if access == AccessMode::WriteAgent && self.is_protected(&resolved) {
            return Err(CoreError::AccessDenied(format!(
                "path is in read-only protected zone: {rel}"
            )));
        }

        Ok(resolved)
    }

    /// Resolves a direct child directory entry during tree listing without following escaping
    /// or hard-deny symlinks. Returns `None` if the entry must be omitted from listings.
    pub fn resolve_for_listing(&self, abs_entry: &Path) -> Option<PathBuf> {
        let name = abs_entry.file_name()?.to_str()?;
        if is_hard_deny_segment(name) {
            return None;
        }
        let rel = abs_entry.strip_prefix(&self.vault_root).ok()?;
        let rel_str = path_to_forward_slashes(rel);
        self.resolve_vault_path(&rel_str, AccessMode::Read).ok()
    }

    pub fn is_hard_denied_abs(&self, abs_path: &Path) -> bool {
        if let Some(rel) = strip_prefix_normalized(abs_path, &self.vault_root) {
            for comp in rel {
                if is_hard_deny_segment(&comp) {
                    return true;
                }
            }
        }
        let extra = self.extra_deny.read().unwrap_or_else(|e| e.into_inner());
        extra
            .iter()
            .any(|deny| path_starts_with_normalized(abs_path, deny))
    }

    pub fn is_protected(&self, abs_path: &Path) -> bool {
        let candidate = if abs_path.is_absolute() {
            abs_path.to_path_buf()
        } else {
            self.vault_root.join(abs_path)
        };
        let protected = self.protected.read().unwrap_or_else(|e| e.into_inner());
        protected
            .iter()
            .any(|prot| path_starts_with_normalized(&candidate, prot))
    }

    pub fn is_protected_rel(&self, rel_path: &str) -> bool {
        match self.resolve_vault_path(rel_path, AccessMode::Read) {
            Ok(abs_path) => self.is_protected(&abs_path),
            Err(_) => {
                // Fall back to lexical normalized comparison for non-existent or symlink-checked paths.
                self.is_protected(Path::new(rel_path))
            }
        }
    }

    pub fn relative_path(&self, abs_path: &Path) -> CoreResult<String> {
        let rel = abs_path.strip_prefix(&self.vault_root).map_err(|_| {
            CoreError::AccessDenied(format!("path '{}' escapes vault root", abs_path.display()))
        })?;
        Ok(path_to_forward_slashes(rel))
    }

    fn is_within_vault(&self, abs_path: &Path) -> bool {
        path_starts_with_normalized(abs_path, &self.vault_root)
    }

    fn resolve_from_components(&self, base: &Path, input: &Path) -> CoreResult<PathBuf> {
        let mut current = base.to_path_buf();
        let mut queue: VecDeque<Component<'_>> = input.components().collect();
        // Owned storage for symlink target components we splice onto the front of resolution.
        let mut owned_stack: VecDeque<OwnedComponent> =
            queue.drain(..).map(OwnedComponent::from).collect();
        let mut symlink_hops = 0usize;

        while let Some(comp) = owned_stack.pop_front() {
            match comp {
                OwnedComponent::CurDir => continue,
                OwnedComponent::RootDir | OwnedComponent::Prefix => {
                    return Err(CoreError::AccessDenied(
                        "path escapes vault root via absolute target".into(),
                    ));
                }
                OwnedComponent::ParentDir => {
                    if current == self.vault_root || !current.pop() || !self.is_within_vault(&current) {
                        return Err(CoreError::AccessDenied(
                            "path escapes vault root via '..'".into(),
                        ));
                    }
                }
                OwnedComponent::Normal(part) => {
                    if let Some(s) = part.to_str() {
                        if is_hard_deny_segment(s) {
                            return Err(CoreError::AccessDenied(format!(
                                "path enters hard-deny segment '{s}'"
                            )));
                        }
                    }

                    current.push(&part);

                    if self.is_hard_denied_abs(&current) {
                        return Err(CoreError::AccessDenied(format!(
                            "path enters hard-deny zone '{}'",
                            current.display()
                        )));
                    }

                    match fs::symlink_metadata(&current) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            symlink_hops += 1;
                            if symlink_hops > MAX_SYMLINK_DEPTH {
                                return Err(CoreError::AccessDenied(
                                    "symlink loop or depth limit exceeded".into(),
                                ));
                            }

                            // If the symlink target exists, canonicalize directly to catch OS-level
                            // hops and macOS /var -> /private/var aliases.
                            if let Ok(canon) = fs::canonicalize(&current) {
                                if !self.is_within_vault(&canon) {
                                    return Err(CoreError::AccessDenied(
                                        "symlink escapes vault root".into(),
                                    ));
                                }
                                if self.is_hard_denied_abs(&canon) {
                                    return Err(CoreError::AccessDenied(
                                        "symlink enters hard-deny zone".into(),
                                    ));
                                }
                                current = canon;
                                continue;
                            }

                            // Broken symlink: inspect its target manually so broken links pointing
                            // outside the vault or into hard-deny zones return AccessDenied.
                            let target = fs::read_link(&current).map_err(|e| {
                                CoreError::AccessDenied(format!("unreadable symlink: {e}"))
                            })?;
                            current.pop();

                            let target_components = if target.is_absolute() {
                                let norm_target = canonicalize_existing_ancestor(&target);
                                if let Ok(rel_inside) = norm_target.strip_prefix(&self.vault_root) {
                                    current = self.vault_root.clone();
                                    rel_inside
                                        .components()
                                        .map(OwnedComponent::from)
                                        .collect::<Vec<_>>()
                                } else {
                                    return Err(CoreError::AccessDenied(
                                        "symlink target escapes vault root".into(),
                                    ));
                                }
                            } else {
                                target
                                    .components()
                                    .map(OwnedComponent::from)
                                    .collect::<Vec<_>>()
                            };

                            for tc in target_components.into_iter().rev() {
                                owned_stack.push_front(tc);
                            }
                        }
                        Ok(_) => {
                            // Canonicalize existing non-symlink entries too so case-insensitive
                            // filesystems (APFS) reveal real on-disk casing before boundary checks.
                            let canon = fs::canonicalize(&current).map_err(CoreError::Io)?;
                            if !self.is_within_vault(&canon) {
                                return Err(CoreError::AccessDenied(
                                    "path escapes vault root".into(),
                                ));
                            }
                            if self.is_hard_denied_abs(&canon) {
                                return Err(CoreError::AccessDenied(
                                    "path enters hard-deny zone".into(),
                                ));
                            }
                            current = canon;
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            // Non-existent tail component (valid for new files/dirs); keep lexical
                            // path anchored under canonicalized parent and continue checking.
                        }
                        Err(err) => return Err(CoreError::Io(err)),
                    }
                }
            }
        }

        Ok(current)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum OwnedComponent {
    Prefix,
    RootDir,
    CurDir,
    ParentDir,
    Normal(std::ffi::OsString),
}

impl From<Component<'_>> for OwnedComponent {
    fn from(c: Component<'_>) -> Self {
        match c {
            Component::Prefix(_) => Self::Prefix,
            Component::RootDir => Self::RootDir,
            Component::CurDir => Self::CurDir,
            Component::ParentDir => Self::ParentDir,
            Component::Normal(s) => Self::Normal(s.to_os_string()),
        }
    }
}

pub(crate) fn normalize_segment_key(seg: &str) -> String {
    seg.nfc().flat_map(char::to_lowercase).collect()
}

fn is_hard_deny_segment(seg: &str) -> bool {
    let key = normalize_segment_key(seg);
    DEFAULT_HARD_DENY_NAMES
        .iter()
        .any(|deny| key == normalize_segment_key(deny))
}

fn normalize_policy_path(vault_root: &Path, raw: &Path) -> PathBuf {
    if raw.is_relative() {
        canonicalize_existing_ancestor(&vault_root.join(raw))
    } else {
        canonicalize_existing_ancestor(raw)
    }
}

pub(crate) fn canonicalize_existing_ancestor(path: &Path) -> PathBuf {
    let mut suffix = Vec::new();
    let mut probe = path;
    loop {
        if let Ok(canon) = fs::canonicalize(probe) {
            let mut out = canon;
            for part in suffix.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (probe.file_name(), probe.parent()) {
            (Some(name), Some(parent)) => {
                suffix.push(name.to_os_string());
                probe = parent;
            }
            _ => return path.to_path_buf(),
        }
    }
}

pub(crate) fn path_starts_with_normalized(candidate: &Path, prefix: &Path) -> bool {
    let mut c_iter = candidate.components();
    for p_comp in prefix.components() {
        let Some(c_comp) = c_iter.next() else {
            return false;
        };
        let p_key = normalize_segment_key(&p_comp.as_os_str().to_string_lossy());
        let c_key = normalize_segment_key(&c_comp.as_os_str().to_string_lossy());
        if p_key != c_key {
            return false;
        }
    }
    true
}

fn strip_prefix_normalized(candidate: &Path, prefix: &Path) -> Option<Vec<String>> {
    let mut c_iter = candidate.components();
    for p_comp in prefix.components() {
        let c_comp = c_iter.next()?;
        let p_key = normalize_segment_key(&p_comp.as_os_str().to_string_lossy());
        let c_key = normalize_segment_key(&c_comp.as_os_str().to_string_lossy());
        if p_key != c_key {
            return None;
        }
    }
    Some(
        c_iter
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect(),
    )
}

pub fn path_to_forward_slashes(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
