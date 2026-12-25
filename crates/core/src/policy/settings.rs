use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{normalize_segment_key, AccessMode, PathGuard};
use crate::proposal::types::CallerRole;
use crate::server::uds::CoreEvent;
use crate::vault::service::atomic_write_bytes;

pub const SETTINGS_REL_PATH: &str = ".agent-kb/settings.yaml";

fn default_attachments_dir() -> String {
    "Attachments".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultSettings {
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default)]
    pub extra_deny_paths: Vec<String>,
    #[serde(default)]
    pub inbox_dir: Option<String>,
    #[serde(default = "default_attachments_dir")]
    pub attachments_dir: String,
    #[serde(default)]
    pub show_dotfiles: bool,
}

impl Default for VaultSettings {
    fn default() -> Self {
        Self {
            protected_paths: Vec::new(),
            extra_deny_paths: Vec::new(),
            inbox_dir: None,
            attachments_dir: default_attachments_dir(),
            show_dotfiles: false,
        }
    }
}

#[derive(Clone)]
pub struct VaultSettingsService {
    guard: Arc<PathGuard>,
    env_extra_deny: Vec<PathBuf>,
    env_protected: Vec<PathBuf>,
    cached: Arc<RwLock<VaultSettings>>,
    write_lock: Arc<Mutex<()>>,
    events: Option<broadcast::Sender<CoreEvent>>,
}

impl VaultSettingsService {
    pub fn new(
        guard: Arc<PathGuard>,
        env_extra_deny: Vec<PathBuf>,
        env_protected: Vec<PathBuf>,
    ) -> CoreResult<Self> {
        let initial = read_settings_from_disk(&guard)?;
        let service = Self {
            guard,
            env_extra_deny,
            env_protected,
            cached: Arc::new(RwLock::new(initial.clone())),
            write_lock: Arc::new(Mutex::new(())),
            events: None,
        };
        service.apply_to_guard(&initial);
        Ok(service)
    }

    pub fn with_events(mut self, events: broadcast::Sender<CoreEvent>) -> Self {
        self.events = Some(events);
        self
    }

    /// Reads `.agent-kb/settings.yaml` from disk, refreshes the in-memory cache, and returns it.
    pub fn load(&self) -> CoreResult<VaultSettings> {
        let settings = read_settings_from_disk(&self.guard)?;
        if let Ok(mut slot) = self.cached.write() {
            *slot = settings.clone();
        }
        self.apply_to_guard(&settings);
        Ok(settings)
    }

    /// Returns the fast cached snapshot for hot paths like directory tree traversal.
    pub fn current(&self) -> VaultSettings {
        self.cached
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn show_dotfiles(&self) -> bool {
        self.cached
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .show_dotfiles
    }

    /// Atomically updates `.agent-kb/settings.yaml` and hot-reloads `PathGuard` dynamic rules.
    /// Strictly restricted to `CallerRole::HumanUI`.
    pub fn update(&self, caller: CallerRole, next: VaultSettings) -> CoreResult<VaultSettings> {
        if caller != CallerRole::HumanUI {
            return Err(CoreError::AccessDenied(format!(
                "caller '{:?}' is not permitted to update settings.yaml (HumanUI required)",
                caller
            )));
        }

        let normalized = self.normalize_and_validate(next)?;
        let abs = self
            .guard
            .resolve_vault_path(SETTINGS_REL_PATH, AccessMode::WriteHuman)?;

        let yaml = serde_yaml::to_string(&normalized)
            .map_err(|e| CoreError::Internal(format!("failed to serialize settings.yaml: {e}")))?;

        {
            let _lock = self
                .write_lock
                .lock()
                .map_err(|_| CoreError::Internal("settings write lock poisoned".into()))?;
            let parent = abs
                .parent()
                .ok_or_else(|| CoreError::InvalidInput("settings.yaml has no parent dir".into()))?;
            if !parent.exists() {
                fs::create_dir_all(parent)?;
            }
            atomic_write_bytes(parent, &abs, yaml.as_bytes())?;
            if let Ok(mut slot) = self.cached.write() {
                *slot = normalized.clone();
            }
        }

        self.apply_to_guard(&normalized);

        if let Some(tx) = &self.events {
            let _ = tx.send(CoreEvent::VaultChanged);
        }

        Ok(normalized)
    }

    fn apply_to_guard(&self, settings: &VaultSettings) {
        let mut deny = self.env_extra_deny.clone();
        for p in &settings.extra_deny_paths {
            let pb = PathBuf::from(p);
            if !deny.contains(&pb) {
                deny.push(pb);
            }
        }
        let mut prot = self.env_protected.clone();
        for p in &settings.protected_paths {
            let pb = PathBuf::from(p);
            if !prot.contains(&pb) {
                prot.push(pb);
            }
        }
        self.guard.update_dynamic_rules(deny, prot);
    }

    fn normalize_and_validate(&self, raw: VaultSettings) -> CoreResult<VaultSettings> {
        let protected_paths = sanitize_path_list(raw.protected_paths, "protected_paths")?;
        let extra_deny_paths = sanitize_path_list(raw.extra_deny_paths, "extra_deny_paths")?;

        let inbox_dir = match raw.inbox_dir {
            Some(s) => resolve_canonical_inbox_dir(&self.guard, &s)?,
            None => None,
        };

        let raw_attach = raw
            .attachments_dir
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_string();
        let attachments_dir = if raw_attach.is_empty() {
            default_attachments_dir()
        } else {
            if raw_attach.contains('\0') {
                return Err(CoreError::AccessDenied(
                    "attachments_dir contains null byte".into(),
                ));
            }
            let _ = self
                .guard
                .resolve_vault_path(&raw_attach, AccessMode::List)?;
            raw_attach
        };

        Ok(VaultSettings {
            protected_paths,
            extra_deny_paths,
            inbox_dir,
            attachments_dir,
            show_dotfiles: raw.show_dotfiles,
        })
    }
}

pub(crate) fn resolve_canonical_inbox_dir(
    guard: &PathGuard,
    raw: &str,
) -> CoreResult<Option<String>> {
    let cleaned = raw.trim().replace('\\', "/");
    let cleaned = cleaned.trim_matches('/');
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.contains('\0') {
        return Err(CoreError::AccessDenied(
            "inbox_dir contains null byte".into(),
        ));
    }
    let resolved = guard.resolve_vault_path(cleaned, AccessMode::List)?;
    let canonical_rel = guard.relative_path(&resolved)?;
    let canonical_rel = canonical_rel.trim_matches('/').to_string();
    if canonical_rel.is_empty() || canonical_rel == "." {
        return Err(CoreError::InvalidInput(
            "inbox_dir cannot point to the vault root".into(),
        ));
    }
    if let Some(first_seg) = canonical_rel.split('/').find(|s| !s.is_empty()) {
        let first_key = normalize_segment_key(first_seg);
        if first_key == ".agent-kb" {
            return Err(CoreError::AccessDenied(
                "inbox_dir cannot point to '.agent-kb'".into(),
            ));
        }
        if first_key == "wiki" {
            return Err(CoreError::InvalidInput(
                "inbox_dir cannot point to 'wiki/'".into(),
            ));
        }
    }
    let raw_abs = guard.vault_root().join(cleaned);
    if let Ok(meta) = fs::symlink_metadata(&raw_abs) {
        if meta.file_type().is_symlink() {
            return Err(CoreError::AccessDenied(
                "inbox_dir cannot be a symlink".into(),
            ));
        }
    }
    Ok(Some(canonical_rel))
}

pub(crate) fn read_settings_from_disk(guard: &PathGuard) -> CoreResult<VaultSettings> {
    let abs = guard.resolve_vault_path(SETTINGS_REL_PATH, AccessMode::Read)?;
    match fs::read(&abs) {
        Ok(bytes) => {
            if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                return Ok(VaultSettings::default());
            }
            serde_yaml::from_slice(&bytes)
                .map_err(|e| CoreError::InvalidInput(format!("invalid settings.yaml: {e}")))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(VaultSettings::default()),
        Err(e) => Err(CoreError::Io(e)),
    }
}

fn sanitize_path_list(items: Vec<String>, field: &str) -> CoreResult<Vec<String>> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for item in items {
        if item.contains('\0') {
            return Err(CoreError::AccessDenied(format!(
                "{field} entry contains null byte"
            )));
        }
        let cleaned = item.trim().replace('\\', "/");
        let cleaned = if cleaned.starts_with('/') {
            cleaned.trim_end_matches('/').to_string()
        } else {
            cleaned.trim_matches('/').to_string()
        };
        if cleaned.is_empty() || cleaned == "." {
            continue;
        }
        if seen.insert(cleaned.clone()) {
            out.push(cleaned);
        }
    }
    Ok(out)
}
