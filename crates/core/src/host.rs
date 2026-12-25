use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

use crate::capture::orchestrator::RecordingState;
use crate::error::{CoreError, CoreResult};
use crate::policy::settings::{
    vault_id_for_root, vault_runtime_dir, AppConfigStore, RecentVaultEntry,
};
use crate::secrets::keychain::{MemorySecretStore, SecretStore};
use crate::server::uds::{CoreEvent, RuntimeHandle};
use crate::vault::graph::WatcherHandle;
use crate::CoreApp;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultSwitchResult {
    pub vault_root: String,
    pub vault_name: String,
    pub vault_id: String,
    pub recent_vaults: Vec<RecentVaultEntry>,
}

#[derive(Debug, Clone)]
pub struct ActiveVaultInfo {
    pub vault_root: String,
    pub vault_name: String,
    pub vault_id: String,
}

struct ActiveCore {
    core: CoreApp,
    vault_root: PathBuf,
    vault_name: String,
    vault_id: String,
    watcher: Option<WatcherHandle>,
    sleep_ticker: Option<JoinHandle<()>>,
    forward_task: Option<JoinHandle<()>>,
}

impl ActiveCore {
    fn stop_background(&mut self) {
        if let Some(task) = self.forward_task.take() {
            task.abort();
        }
        if let Some(ticker) = self.sleep_ticker.take() {
            ticker.abort();
        }
        drop(self.watcher.take());
    }
}

/// Thread-safe multi-vault host owning the active `CoreApp`, watcher, background sleep ticker,
/// persistent event broadcast channel, and global `AppConfigStore` (`app-config.json`).
///
/// Guarantees:
/// - Each vault stores shadow SQLite, proposals, sleep cursors, sessions, capture jobs,
///   import cache, and memsearch vector data under `<base_runtime_dir>/vaults/<sha256_prefix16>/`.
/// - `switch_vault` refuses to swap while `RecordingState != Idle` (returns `CoreError::Conflict`).
/// - Old watcher, sleep ticker, and event forwarder are stopped cleanly outside the lock so zero
///   stale events or data leak across vaults.
#[derive(Clone)]
pub struct CoreHost {
    base_runtime_dir: PathBuf,
    app_config: AppConfigStore,
    extra_deny: Vec<PathBuf>,
    protected: Vec<PathBuf>,
    secrets: Arc<dyn SecretStore>,
    helper_binary: Option<PathBuf>,
    events: broadcast::Sender<CoreEvent>,
    active: Arc<RwLock<ActiveCore>>,
    switch_lock: Arc<AsyncMutex<()>>,
}

impl CoreHost {
    pub async fn init(
        vault_root: PathBuf,
        base_runtime_dir: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        secrets: Arc<dyn SecretStore>,
    ) -> CoreResult<Self> {
        Self::init_with_options(
            vault_root,
            base_runtime_dir,
            extra_deny,
            protected,
            secrets,
            None,
            true,
        )
        .await
    }

    pub async fn init_with_options(
        vault_root: PathBuf,
        base_runtime_dir: PathBuf,
        extra_deny: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        helper_binary: Option<PathBuf>,
        record_as_active: bool,
    ) -> CoreResult<Self> {
        fs::create_dir_all(&base_runtime_dir)?;
        let canon_root = canonicalize_vault_dir(&vault_root)?;
        let app_config = AppConfigStore::new(base_runtime_dir.clone());
        let (events, _) = broadcast::channel(256);

        let active_core = build_active_core(
            &canon_root,
            &base_runtime_dir,
            &extra_deny,
            &protected,
            Arc::clone(&secrets),
            helper_binary.clone(),
            events.clone(),
        )
        .await?;

        let _ = app_config.record_vault(&canon_root, record_as_active);

        Ok(Self {
            base_runtime_dir,
            app_config,
            extra_deny,
            protected,
            secrets,
            helper_binary,
            events,
            active: Arc::new(RwLock::new(active_core)),
            switch_lock: Arc::new(AsyncMutex::new(())),
        })
    }

    /// Wraps an already-constructed `CoreApp` (used by legacy `CoreApp::start_uds_server*` callers).
    pub fn from_single_app(core: CoreApp, base_runtime_dir: PathBuf) -> Self {
        let vault_root = core.guard().vault_root().to_path_buf();
        let vault_name = vault_display_name(&vault_root);
        let vault_id = vault_id_for_root(&vault_root);
        let events = core.events().clone();
        let active_core = ActiveCore {
            core,
            vault_root,
            vault_name,
            vault_id,
            watcher: None,
            sleep_ticker: None,
            forward_task: None,
        };
        Self {
            app_config: AppConfigStore::new(base_runtime_dir.clone()),
            base_runtime_dir,
            extra_deny: Vec::new(),
            protected: Vec::new(),
            secrets: Arc::new(MemorySecretStore::new()),
            helper_binary: None,
            events,
            active: Arc::new(RwLock::new(active_core)),
            switch_lock: Arc::new(AsyncMutex::new(())),
        }
    }

    pub fn base_runtime_dir(&self) -> &PathBuf {
        &self.base_runtime_dir
    }

    pub fn app_config(&self) -> &AppConfigStore {
        &self.app_config
    }

    pub fn events(&self) -> &broadcast::Sender<CoreEvent> {
        &self.events
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<CoreEvent> {
        self.events.subscribe()
    }

    pub fn active_app(&self) -> CoreApp {
        self.active
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .core
            .clone()
    }

    pub fn active_vault_root(&self) -> PathBuf {
        self.active
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .vault_root
            .clone()
    }

    pub fn active_info(&self) -> ActiveVaultInfo {
        let guard = self.active.read().unwrap_or_else(|e| e.into_inner());
        ActiveVaultInfo {
            vault_root: guard.vault_root.to_string_lossy().into_owned(),
            vault_name: guard.vault_name.clone(),
            vault_id: guard.vault_id.clone(),
        }
    }

    /// Hot-swaps the active vault to `new_vault_root` with full runtime isolation.
    pub async fn switch_vault(&self, new_vault_root: PathBuf) -> CoreResult<VaultSwitchResult> {
        let _switch_guard = self.switch_lock.lock().await;

        // Hard safety gate: never interrupt active recording.
        let current_rec_state = self.active_app().capture().recording_status().state;
        if current_rec_state != RecordingState::Idle {
            return Err(CoreError::Conflict(
                "正在录音中，请先停止录音后再切换 Vault".into(),
            ));
        }

        let canon_target = canonicalize_vault_dir(&new_vault_root)?;
        let current_root = self.active_vault_root();
        if canon_target == current_root {
            let cfg = self.app_config.record_vault(&canon_target, true)?;
            let info = self.active_info();
            return Ok(VaultSwitchResult {
                vault_root: info.vault_root,
                vault_name: info.vault_name,
                vault_id: info.vault_id,
                recent_vaults: cfg.recent_vaults,
            });
        }

        // Build and reindex target vault BEFORE touching the live active slot so failures
        // leave the previous vault completely healthy.
        let mut next_active = build_active_core(
            &canon_target,
            &self.base_runtime_dir,
            &self.extra_deny,
            &self.protected,
            Arc::clone(&self.secrets),
            self.helper_binary.clone(),
            self.events.clone(),
        )
        .await?;

        // Re-check recording state atomically right as we swap out the old ActiveCore.
        // Do NOT mutate app-config.json before the swap commits.
        let mut old_active = {
            let mut slot = self.active.write().unwrap_or_else(|e| e.into_inner());
            if slot.core.capture().recording_status().state != RecordingState::Idle {
                drop(slot);
                next_active.stop_background();
                return Err(CoreError::Conflict(
                    "正在录音中，请先停止录音后再切换 Vault".into(),
                ));
            }
            std::mem::replace(&mut *slot, next_active)
        };

        // Stop old watcher, sleep ticker, and event forwarder outside the write lock.
        old_active.stop_background();

        // Persist active_vault_root & recent_vaults only after the swap has committed.
        let recent_vaults = match self.app_config.record_vault(&canon_target, true) {
            Ok(cfg) => cfg.recent_vaults,
            Err(err) => {
                tracing::warn!(error = %err, "failed to persist app-config.json after vault switch");
                self.app_config
                    .load()
                    .map(|c| c.recent_vaults)
                    .unwrap_or_default()
            }
        };

        let info = self.active_info();
        let _ = self.events.send(CoreEvent::VaultSwitched {
            vault_root: info.vault_root.clone(),
            vault_name: info.vault_name.clone(),
            vault_id: info.vault_id.clone(),
        });

        Ok(VaultSwitchResult {
            vault_root: info.vault_root,
            vault_name: info.vault_name,
            vault_id: info.vault_id,
            recent_vaults,
        })
    }

    pub async fn start_uds_server_with_port(&self, http_port: u16) -> CoreResult<RuntimeHandle> {
        crate::server::uds::start_host_server(self, &self.base_runtime_dir, http_port).await
    }

    /// Cleanly stops the active watcher, sleep ticker, and event forwarder.
    pub async fn shutdown(&self) {
        let mut slot = self.active.write().unwrap_or_else(|e| e.into_inner());
        slot.stop_background();
    }
}

fn canonicalize_vault_dir(raw: &PathBuf) -> CoreResult<PathBuf> {
    if raw.as_os_str().is_empty() {
        return Err(CoreError::InvalidInput("Vault 路径不能为空".into()));
    }
    let canon = fs::canonicalize(raw).map_err(|e| {
        CoreError::InvalidInput(format!("无法访问 Vault 目录 '{}': {e}", raw.display()))
    })?;
    if !canon.is_dir() {
        return Err(CoreError::InvalidInput(format!(
            "Vault 路径不是文件夹: '{}'",
            canon.display()
        )));
    }
    Ok(canon)
}

fn vault_display_name(canon_root: &PathBuf) -> String {
    canon_root
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Vault".into())
}

async fn build_active_core(
    canon_root: &PathBuf,
    base_runtime_dir: &PathBuf,
    extra_deny: &[PathBuf],
    protected: &[PathBuf],
    secrets: Arc<dyn SecretStore>,
    helper_binary: Option<PathBuf>,
    host_events: broadcast::Sender<CoreEvent>,
) -> CoreResult<ActiveCore> {
    let vault_rt_dir = vault_runtime_dir(base_runtime_dir, canon_root)?;
    let shadow_db_path = vault_rt_dir.join("shadow.sqlite");
    let vault_name = vault_display_name(canon_root);
    let vault_id = vault_id_for_root(canon_root);

    let core = CoreApp::with_runtime_options(
        canon_root.clone(),
        extra_deny.to_vec(),
        protected.to_vec(),
        &shadow_db_path,
        vault_rt_dir,
        Some(base_runtime_dir.clone()),
        secrets,
        helper_binary,
    )?;

    let graph_for_index = Arc::clone(core.graph());
    tokio::task::spawn_blocking(move || graph_for_index.full_reindex())
        .await
        .map_err(|e| CoreError::Internal(format!("shadow reindex task failed: {e}")))??;

    let watcher = core.graph().start_watcher(core.events().clone())?;
    let sleep_ticker = core.sleep().clone().start_background_ticker();

    let mut sub_rx = core.subscribe_events();
    let forward_task = tokio::spawn(async move {
        loop {
            match sub_rx.recv().await {
                Ok(evt) => {
                    let _ = host_events.send(evt);
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    Ok(ActiveCore {
        core,
        vault_root: canon_root.clone(),
        vault_name,
        vault_id,
        watcher: Some(watcher),
        sleep_ticker: Some(sleep_ticker),
        forward_task: Some(forward_task),
    })
}
