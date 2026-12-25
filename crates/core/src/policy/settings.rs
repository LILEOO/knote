use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{normalize_segment_key, AccessMode, PathGuard};
use crate::proposal::types::CallerRole;
use crate::server::uds::CoreEvent;
use crate::vault::service::atomic_write_bytes;

pub const SETTINGS_REL_PATH: &str = ".agent-kb/settings.yaml";
pub const APP_CONFIG_FILE_NAME: &str = "app-config.json";
const MAX_RECENT_VAULTS: usize = 12;
const LEGACY_PER_VAULT_ENTRIES: &[&str] = &[
    "shadow.sqlite",
    "shadow.sqlite-wal",
    "shadow.sqlite-shm",
    "proposals",
    "sleep-state.json",
    "agent-sessions",
    "capture-jobs",
    "import-cache",
    "memsearch-data",
];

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

fn default_ui_preferences() -> serde_json::Value {
    serde_json::json!({})
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecentVaultEntry {
    pub path: String,
    pub name: String,
    pub vault_id: String,
    pub last_opened_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AppConfig {
    #[serde(default)]
    pub active_vault_root: Option<String>,
    #[serde(default)]
    pub recent_vaults: Vec<RecentVaultEntry>,
    #[serde(default = "default_ui_preferences")]
    pub ui_preferences: serde_json::Value,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_vault_root: None,
            recent_vaults: Vec::new(),
            ui_preferences: default_ui_preferences(),
        }
    }
}

/// Computes a deterministic 16-hex-char SHA-256 prefix from a canonical vault path.
/// Used to isolate shadow DB, proposals, sleep cursors, sessions, capture jobs,
/// and memsearch vector data across multiple vaults — even when they share a basename.
pub fn vault_id_for_root(canonical_vault_root: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical_vault_root.to_string_lossy().as_bytes());
    hex::encode(hasher.finalize())[..16].to_string()
}

/// Resolves the startup vault root with strict precedence:
/// 1. Non-empty `KNOTE_VAULT_ROOT` env var (deterministic CLI & test isolation)
/// 2. `app-config.json`'s `active_vault_root` (if directory still exists)
/// 3. Fallback default (`~/Documents/KnoteVault`)
pub fn resolve_startup_vault_root(
    app_config: &AppConfig,
    env_vault_root: Option<&str>,
    fallback: PathBuf,
) -> PathBuf {
    if let Some(env_val) = env_vault_root {
        let trimmed = env_val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(cfg_val) = app_config.active_vault_root.as_deref() {
        let trimmed = cfg_val.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    fallback
}

/// Returns the isolated runtime directory `<base_runtime_dir>/vaults/<sha256_prefix16>/`.
/// On the first single-vault upgrade (when `target_dir` does not yet exist and no other
/// vault subdirectory exists under `vaults/`), moves legacy root-level per-vault state
/// into `target_dir` idempotently.
pub fn vault_runtime_dir(
    base_runtime_dir: &Path,
    canonical_vault_root: &Path,
) -> CoreResult<PathBuf> {
    let canonical = fs::canonicalize(canonical_vault_root)
        .unwrap_or_else(|_| canonical_vault_root.to_path_buf());
    let vault_id = vault_id_for_root(&canonical);
    let vaults_parent = base_runtime_dir.join("vaults");
    let target_dir = vaults_parent.join(&vault_id);

    if target_dir.exists() {
        return Ok(target_dir);
    }

    let vaults_parent_has_entries = fs::read_dir(&vaults_parent)
        .ok()
        .map(|mut rd| rd.next().is_some())
        .unwrap_or(false);

    fs::create_dir_all(&target_dir)?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(&vaults_parent, fs::Permissions::from_mode(0o700));
        let _ = fs::set_permissions(&target_dir, fs::Permissions::from_mode(0o700));
    }

    if !vaults_parent_has_entries {
        migrate_legacy_root_entries(base_runtime_dir, &target_dir)?;
    }

    Ok(target_dir)
}

fn migrate_legacy_root_entries(base_runtime_dir: &Path, target_dir: &Path) -> CoreResult<()> {
    for name in LEGACY_PER_VAULT_ENTRIES {
        let src = base_runtime_dir.join(name);
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let dst = target_dir.join(name);
        if fs::symlink_metadata(&dst).is_ok() {
            continue;
        }
        if fs::rename(&src, &dst).is_err() {
            copy_recursive(&src, &dst)?;
            if meta.file_type().is_dir() {
                let _ = fs::remove_dir_all(&src);
            } else {
                let _ = fs::remove_file(&src);
            }
        }
    }
    Ok(())
}

fn copy_recursive(src: &Path, dst: &Path) -> CoreResult<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.file_type().is_dir() {
        fs::create_dir_all(dst)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let child_src = entry.path();
            if fs::symlink_metadata(&child_src)?.file_type().is_symlink() {
                continue;
            }
            let child_dst = dst.join(entry.file_name());
            copy_recursive(&child_src, &child_dst)?;
        }
    } else if meta.file_type().is_file() {
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(src, dst)?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct AppConfigStore {
    base_runtime_dir: PathBuf,
    config_path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl AppConfigStore {
    pub fn new(base_runtime_dir: PathBuf) -> Self {
        let config_path = base_runtime_dir.join(APP_CONFIG_FILE_NAME);
        Self {
            base_runtime_dir,
            config_path,
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn load(&self) -> CoreResult<AppConfig> {
        match fs::read(&self.config_path) {
            Ok(bytes) => {
                if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                    return Ok(AppConfig::default());
                }
                let mut cfg: AppConfig = serde_json::from_slice(&bytes).map_err(|e| {
                    CoreError::InvalidInput(format!("invalid app-config.json: {e}"))
                })?;
                if !cfg.ui_preferences.is_object() {
                    cfg.ui_preferences = default_ui_preferences();
                }
                Ok(cfg)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AppConfig::default()),
            Err(e) => Err(CoreError::Io(e)),
        }
    }

    pub fn save(&self, cfg: &AppConfig) -> CoreResult<()> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| CoreError::Internal("app-config lock poisoned".into()))?;
        self.save_unlocked(cfg)
    }

    fn save_unlocked(&self, cfg: &AppConfig) -> CoreResult<()> {
        fs::create_dir_all(&self.base_runtime_dir)?;
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&self.base_runtime_dir, fs::Permissions::from_mode(0o700));
        }
        let mut normalized = cfg.clone();
        if !normalized.ui_preferences.is_object() {
            normalized.ui_preferences = default_ui_preferences();
        }
        let bytes = serde_json::to_vec_pretty(&normalized)?;
        atomic_write_bytes(&self.base_runtime_dir, &self.config_path, &bytes)?;
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&self.config_path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Updates `recent_vaults` (and optionally `active_vault_root`) atomically.
    pub fn record_vault(&self, canonical_vault_root: &Path, set_active: bool) -> CoreResult<AppConfig> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| CoreError::Internal("app-config lock poisoned".into()))?;
        let mut cfg = self.load()?;
        let path_str = canonical_vault_root.to_string_lossy().into_owned();
        let name = canonical_vault_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Vault".into());
        let vault_id = vault_id_for_root(canonical_vault_root);

        if set_active || cfg.active_vault_root.is_none() {
            cfg.active_vault_root = Some(path_str.clone());
        }

        cfg.recent_vaults.retain(|entry| entry.vault_id != vault_id && entry.path != path_str);
        cfg.recent_vaults.insert(
            0,
            RecentVaultEntry {
                path: path_str,
                name,
                vault_id,
                last_opened_ms: now_epoch_ms(),
            },
        );
        cfg.recent_vaults.truncate(MAX_RECENT_VAULTS);
        self.save_unlocked(&cfg)?;
        Ok(cfg)
    }

    /// Updates `ui_preferences` inside `app-config.json`. Strictly `CallerRole::HumanUI`.
    pub fn update_preferences(
        &self,
        caller: CallerRole,
        ui_preferences: serde_json::Value,
    ) -> CoreResult<AppConfig> {
        if caller != CallerRole::HumanUI {
            return Err(CoreError::AccessDenied(format!(
                "caller '{:?}' is not permitted to update app-config.json (HumanUI required)",
                caller
            )));
        }
        if !ui_preferences.is_object() {
            return Err(CoreError::InvalidInput(
                "ui_preferences must be a JSON object".into(),
            ));
        }
        let _guard = self
            .lock
            .lock()
            .map_err(|_| CoreError::Internal("app-config lock poisoned".into()))?;
        let mut cfg = self.load()?;
        cfg.ui_preferences = ui_preferences;
        self.save_unlocked(&cfg)?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    #[test]
    fn copy_recursive_and_migration_skip_symlinks_safely() {
        let tmp = TempDir::new().unwrap();
        let outside_dir = tmp.path().join("outside-secret-dir");
        fs::create_dir_all(&outside_dir).unwrap();
        let outside_secret = outside_dir.join("secret.txt");
        fs::write(&outside_secret, "DO_NOT_COPY").unwrap();

        let src = tmp.path().join("src-dir");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("ok.txt"), "safe").unwrap();
        fs::write(src.join("nested/inner.txt"), "safe-inner").unwrap();
        symlink(&outside_secret, src.join("link-file.txt")).unwrap();
        symlink(&outside_dir, src.join("link-dir")).unwrap();

        let dst = tmp.path().join("dst-dir");
        copy_recursive(&src, &dst).unwrap();

        assert_eq!(fs::read_to_string(dst.join("ok.txt")).unwrap(), "safe");
        assert_eq!(
            fs::read_to_string(dst.join("nested/inner.txt")).unwrap(),
            "safe-inner"
        );
        assert!(
            fs::symlink_metadata(dst.join("link-file.txt")).is_err(),
            "symlinked file inside src must be skipped"
        );
        assert!(
            fs::symlink_metadata(dst.join("link-dir")).is_err(),
            "symlinked dir inside src must be skipped"
        );

        // Root symlink must be skipped cleanly without creating dst
        let root_link = tmp.path().join("root-link");
        let root_dst = tmp.path().join("root-dst");
        symlink(&outside_dir, &root_link).unwrap();
        copy_recursive(&root_link, &root_dst).unwrap();
        assert!(fs::symlink_metadata(&root_dst).is_err());

        // migrate_legacy_root_entries must skip a symlinked legacy directory without removing target
        let base_rt = tmp.path().join("base-rt");
        let target_rt = tmp.path().join("target-rt");
        fs::create_dir_all(&base_rt).unwrap();
        fs::create_dir_all(&target_rt).unwrap();
        symlink(&outside_dir, base_rt.join("proposals")).unwrap();
        migrate_legacy_root_entries(&base_rt, &target_rt).unwrap();
        assert!(fs::symlink_metadata(target_rt.join("proposals")).is_err());
        assert!(outside_secret.exists());
    }
}
