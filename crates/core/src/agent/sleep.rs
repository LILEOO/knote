use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::agent::runtime::{AgentProposalBadge, AgentRuntime};
use crate::error::{CoreError, CoreResult};
use crate::policy::egress::{EgressContext, EgressDecision, EgressPolicy};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::policy::settings::{read_settings_from_disk, VaultSettingsService};
use crate::policy::walk_filter::{VaultWalkFilter, WalkPurpose};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::project::registry::{
    norm_dir_key, norm_rel_dir_key, parse_projects_yaml, ProjectManifest, ProjectRegistry,
    RepoStatus, SpaceDirStatus, PROJECTS_REL_PATH,
};
use crate::proposal::types::{CallerRole, RepoKind};
use crate::server::uds::CoreEvent;

pub const SLEEP_STATE_NAME: &str = "sleep-state.json";
const MAX_FILES_PER_RUN: usize = 24;
const MAX_CHARS_PER_FILE: usize = 4_000;

const SLEEP_SYSTEM_PROMPT: &str = r#"你是 Knote 的睡眠巩固任务（CallerRole::SleepAgent）。
权限与严格边界：
- 你只能读取本次扫描提供的白名单沉淀空间（`sleep_enabled: true`）与可选收件箱（`inbox_dir`）的增量变更，以及 `wiki/` 与 `.agent-kb/glossary.yaml`；禁止尝试越权读取或写入。
- 唯一写操作是调用 `proposal.create` 生成高信噪比待审提案（严禁发起 `project_bind`）。
- 仅允许产出以下 3 类提案（严禁凑数生成空泛综述）：
  1. `glossary_merge`：新出现的专有名词/误听词/说话人别名映射。
  2. 增量 `wiki/` Diff（`edit_file` / `create_file`）：`source_refs` 必须全部指向已启用睡眠的沉淀空间文档（严禁使用 `inbox_dir`、普通未标记目录、已暂停子空间或内置代码仓），更新 `wiki/` 页时可顺带同步 `wiki/index.md` 与 `wiki/log.md` 增量 Diff。
  3. 收件箱（`inbox_dir`）笔记归类建议（`move_and_relink`）：`from` 必须位于配置的 `inbox_dir` 内，`to` 必须落入已注册的沉淀空间内。
- 若本次变更无值得沉淀的内容，直接回复“暂无高价值增量提案”即可。"#;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SleepTrigger {
    Manual,
    Scheduled,
    WakeCatchUp,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SleepCursor {
    pub last_consolidated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_consolidated_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SleepState {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_schedule_hour")]
    pub schedule_hour: u8,
    #[serde(default)]
    pub schedule_minute: u8,
    #[serde(default = "default_interval_hours")]
    pub interval_hours: u32,
    #[serde(default = "default_cooldown_minutes")]
    pub cooldown_minutes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_consolidated_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_consolidated_path: Option<String>,
    #[serde(default)]
    pub space_cursors: BTreeMap<String, SleepCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_cursor: Option<SleepCursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_status: Option<String>,
    #[serde(default)]
    pub last_proposal_count: usize,
}

fn default_schedule_hour() -> u8 {
    3
}
fn default_interval_hours() -> u32 {
    24
}
fn default_cooldown_minutes() -> u32 {
    30
}

impl Default for SleepState {
    fn default() -> Self {
        Self {
            enabled: false,
            schedule_hour: default_schedule_hour(),
            schedule_minute: 0,
            interval_hours: default_interval_hours(),
            cooldown_minutes: default_cooldown_minutes(),
            last_consolidated_at_ms: None,
            last_consolidated_path: None,
            space_cursors: BTreeMap::new(),
            inbox_cursor: None,
            last_run_at_ms: None,
            last_run_status: None,
            last_proposal_count: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdateSleepConfigReq {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub schedule_hour: Option<u8>,
    #[serde(default)]
    pub schedule_minute: Option<u8>,
    #[serde(default)]
    pub interval_hours: Option<u32>,
    #[serde(default)]
    pub cooldown_minutes: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SleepRunReport {
    pub trigger: SleepTrigger,
    pub dry_run: bool,
    pub skipped_cooldown: bool,
    pub scanned_files: Vec<String>,
    #[serde(default)]
    pub scanned_inbox_files: Vec<String>,
    #[serde(default)]
    pub scanned_spaces: Vec<String>,
    pub skipped_egress_count: usize,
    pub repo_summaries_count: usize,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub remaining_files: usize,
    pub created_proposals: Vec<AgentProposalBadge>,
    pub summary: String,
    pub state: SleepState,
}

/// Shared Rust-enforced ACL evaluator for `CallerRole::SleepAgent`.
/// Reads live `.agent-kb/projects.yaml` and `.agent-kb/settings.yaml` so both
/// `AgentRuntime::execute_guarded_tool` and `ProposalService::validate_sleep_agent_op`
/// enforce the exact same whitelist and `inbox_dir` boundaries with zero stale cache.
#[derive(Debug, Clone)]
struct SleepSpaceAclEntry {
    id: String,
    dir_key: String,
    sleep_enabled: bool,
    dir_exists: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SleepAcl {
    spaces: Vec<SleepSpaceAclEntry>,
    inbox_key: Option<String>,
}

impl SleepAcl {
    pub(crate) fn load_live(guard: &PathGuard) -> Self {
        let mut spaces = Vec::new();
        if let Ok(abs) = guard.resolve_vault_path(PROJECTS_REL_PATH, AccessMode::Read) {
            if let Ok(bytes) = fs::read(&abs) {
                if let Ok(doc) = parse_projects_yaml(&bytes) {
                    for (id, entry) in doc.spaces {
                        let dir_key = norm_rel_dir_key(&entry.vault_dir);
                        if dir_key.is_empty() {
                            continue;
                        }
                        let dir_exists = matches!(
                            guard.resolve_vault_path(&entry.vault_dir, AccessMode::List),
                            Ok(dir_abs) if dir_abs.is_dir()
                        );
                        spaces.push(SleepSpaceAclEntry {
                            id,
                            dir_key,
                            sleep_enabled: entry.sleep_enabled,
                            dir_exists,
                        });
                    }
                }
            }
        }

        let inbox_key = read_settings_from_disk(guard).ok().and_then(|s| {
            let raw = s.inbox_dir?;
            let key = norm_rel_dir_key(&raw);
            if key.is_empty() || Self::is_wiki_path(&key) || Self::is_agent_kb_path(&key) {
                return None;
            }
            match guard.resolve_vault_path(&raw, AccessMode::List) {
                Ok(_) => Some(key),
                Err(_) => None,
            }
        });

        Self { spaces, inbox_key }
    }

    pub(crate) fn is_agent_kb_path(rel_path: &str) -> bool {
        let Some(first) = rel_path.replace('\\', "/").split('/').find(|s| !s.is_empty()).map(str::to_string) else {
            return false;
        };
        let key: String = first.nfc().flat_map(char::to_lowercase).collect();
        key == ".agent-kb"
    }

    pub(crate) fn is_wiki_path(rel_path: &str) -> bool {
        let Some(first) = rel_path.replace('\\', "/").split('/').find(|s| !s.is_empty()).map(str::to_string) else {
            return false;
        };
        let key: String = first.nfc().flat_map(char::to_lowercase).collect();
        key == "wiki"
    }

    pub(crate) fn is_glossary_yaml(rel_path: &str) -> bool {
        norm_rel_dir_key(rel_path) == ".agent-kb/glossary.yaml"
    }

    fn owning_space(&self, canonical_rel: &str) -> Option<&SleepSpaceAclEntry> {
        let target_key = norm_rel_dir_key(canonical_rel);
        if target_key.is_empty() {
            return None;
        }
        self.spaces
            .iter()
            .filter(|sp| {
                sp.dir_exists
                    && (target_key == sp.dir_key
                        || target_key
                            .strip_prefix(&sp.dir_key)
                            .is_some_and(|rest| rest.starts_with('/')))
            })
            .max_by_key(|sp| sp.dir_key.len())
    }

    pub(crate) fn is_in_inbox(&self, canonical_rel: &str) -> bool {
        let Some(ref inbox_key) = self.inbox_key else {
            return false;
        };
        let target_key = norm_rel_dir_key(canonical_rel);
        target_key == *inbox_key
            || target_key
                .strip_prefix(inbox_key.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    }

    pub(crate) fn is_strictly_inside_inbox(&self, canonical_rel: &str) -> bool {
        let Some(ref inbox_key) = self.inbox_key else {
            return false;
        };
        if Self::is_wiki_path(canonical_rel) || self.owning_space(canonical_rel).is_some() {
            return false;
        }
        let target_key = norm_rel_dir_key(canonical_rel);
        target_key
            .strip_prefix(inbox_key.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    }

    pub(crate) fn is_in_enabled_space(&self, canonical_rel: &str) -> bool {
        self.owning_space(canonical_rel)
            .is_some_and(|sp| sp.sleep_enabled && sp.dir_exists)
    }

    pub(crate) fn is_strictly_inside_registered_space(&self, canonical_rel: &str) -> bool {
        let target_key = norm_rel_dir_key(canonical_rel);
        self.owning_space(canonical_rel).is_some_and(|sp| {
            sp.dir_exists
                && target_key
                    .strip_prefix(&sp.dir_key)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    pub(crate) fn is_space_sleep_enabled(&self, id_or_dir: &str) -> bool {
        let trimmed = id_or_dir.trim();
        if trimmed.is_empty() {
            return false;
        }
        let id_key = norm_dir_key(trimmed);
        let dir_key = norm_rel_dir_key(trimmed);
        self.spaces.iter().any(|sp| {
            sp.dir_exists
                && sp.sleep_enabled
                && (sp.id == trimmed || norm_dir_key(&sp.id) == id_key || sp.dir_key == dir_key)
        })
    }

    /// Hard read guard for `SleepAgent` tools (`vault.read_note`, `vault.get_links`,
    /// `vault.search`, and leaf entries in `vault.list_tree`).
    pub(crate) fn can_read_vault_path(
        &self,
        guard: &PathGuard,
        egress: &EgressPolicy,
        raw_rel: &str,
    ) -> bool {
        let Ok(resolved) = guard.resolve_vault_path(raw_rel, AccessMode::Read) else {
            return false;
        };
        let Ok(canonical_rel) = guard.relative_path(&resolved) else {
            return false;
        };
        if canonical_rel.is_empty() {
            return false;
        }
        if Self::is_agent_kb_path(&canonical_rel) {
            return Self::is_glossary_yaml(&canonical_rel);
        }
        if !matches!(
            egress.check_vault_path(&canonical_rel, EgressContext::SleepScheduled),
            Ok(EgressDecision::Allow)
        ) {
            return false;
        }
        if Self::is_wiki_path(&canonical_rel) {
            return true;
        }
        if self.is_in_inbox(&canonical_rel)
            && !Self::is_wiki_path(&canonical_rel)
            && self.owning_space(&canonical_rel).is_none()
        {
            return true;
        }
        self.is_in_enabled_space(&canonical_rel)
    }

    /// Allows listing root `""`, any allowed directory, or a strict ancestor directory
    /// that contains at least one allowed root (whose descendants are strictly filtered).
    pub(crate) fn can_list_vault_dir(
        &self,
        guard: &PathGuard,
        egress: &EgressPolicy,
        raw_dir: &str,
    ) -> bool {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() || trimmed == "." {
            return true;
        }
        let Ok(resolved) = guard.resolve_vault_path(trimmed, AccessMode::List) else {
            return false;
        };
        let Ok(canonical_rel) = guard.relative_path(&resolved) else {
            return false;
        };
        if canonical_rel.is_empty() {
            return true;
        }
        if Self::is_agent_kb_path(&canonical_rel) {
            return false;
        }
        if !matches!(
            egress.check_vault_path(&canonical_rel, EgressContext::SleepScheduled),
            Ok(EgressDecision::Allow)
        ) {
            return false;
        }
        if self.can_read_vault_path(guard, egress, &canonical_rel) {
            return true;
        }
        self.is_ancestor_of_allowed_root(&canonical_rel)
    }

    fn is_ancestor_of_allowed_root(&self, canonical_rel: &str) -> bool {
        let dir_key = norm_rel_dir_key(canonical_rel);
        if dir_key.is_empty() {
            return true;
        }
        let prefix = format!("{dir_key}/");
        if self
            .inbox_key
            .as_ref()
            .is_some_and(|k| k.starts_with(&prefix))
        {
            return true;
        }
        if "wiki".starts_with(&prefix) {
            return true;
        }
        self.spaces
            .iter()
            .any(|sp| sp.dir_exists && sp.sleep_enabled && sp.dir_key.starts_with(&prefix))
    }

    /// Hard guard for `wiki/` proposal `source_refs`: ONLY `sleep_enabled: true` spaces
    /// (excluding `inbox_dir`, unmarked folders, `sleep_enabled: false` subspaces, `wiki/`,
    /// `.agent-kb/`, protected paths, `归档/`, hard-deny, and embedded code repos).
    pub(crate) fn can_be_wiki_source_ref(
        &self,
        guard: &PathGuard,
        egress: &EgressPolicy,
        raw_rel: &str,
    ) -> bool {
        let Ok(resolved) = guard.resolve_vault_path(raw_rel, AccessMode::Read) else {
            return false;
        };
        let Ok(canonical_rel) = guard.relative_path(&resolved) else {
            return false;
        };
        if canonical_rel.is_empty() {
            return false;
        }
        if Self::is_agent_kb_path(&canonical_rel) || Self::is_wiki_path(&canonical_rel) {
            return false;
        }
        if self.is_in_inbox(&canonical_rel) {
            return false;
        }
        if !matches!(
            egress.check_vault_path(&canonical_rel, EgressContext::SleepScheduled),
            Ok(EgressDecision::Allow)
        ) {
            return false;
        }
        self.is_in_enabled_space(&canonical_rel)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum ScanOrigin {
    Space(String),
    Inbox,
}

struct SpaceScanTarget {
    manifest: ProjectManifest,
    dir_key: String,
    embedded_keys: BTreeSet<String>,
    cursor: SleepCursor,
}

struct ScanBundle {
    allowed_space_files: Vec<(String, u64, String)>,
    allowed_inbox_files: Vec<(String, u64, String)>,
    scanned_spaces: Vec<String>,
    no_active_targets: bool,
    empty_message: Option<String>,
    is_scoped: bool,
    next_space_cursors: BTreeMap<String, SleepCursor>,
    next_inbox_cursor: Option<SleepCursor>,
    advance_top_level_cursor: bool,
    has_more: bool,
    remaining_files: usize,
    skipped_egress_count: usize,
    repo_summaries: Vec<String>,
}

pub struct SleepScheduler {
    guard: Arc<PathGuard>,
    egress: Arc<EgressPolicy>,
    settings: Arc<VaultSettingsService>,
    embedded_index: Arc<EmbeddedRepoIndex>,
    projects: Arc<ProjectRegistry>,
    agent: Arc<AgentRuntime>,
    events: broadcast::Sender<CoreEvent>,
    runtime_dir: PathBuf,
    state: StdMutex<SleepState>,
    run_lock: AsyncMutex<()>,
}

impl SleepScheduler {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        guard: Arc<PathGuard>,
        egress: Arc<EgressPolicy>,
        settings: Arc<VaultSettingsService>,
        embedded_index: Arc<EmbeddedRepoIndex>,
        projects: Arc<ProjectRegistry>,
        agent: Arc<AgentRuntime>,
        events: broadcast::Sender<CoreEvent>,
        runtime_dir: PathBuf,
    ) -> Self {
        let state = load_state(&runtime_dir);
        Self {
            guard,
            egress,
            settings,
            embedded_index,
            projects,
            agent,
            events,
            runtime_dir,
            state: StdMutex::new(state),
            run_lock: AsyncMutex::new(()),
        }
    }

    pub fn get_state(&self) -> SleepState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn update_config(&self, req: UpdateSleepConfigReq) -> CoreResult<SleepState> {
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            if let Some(enabled) = req.enabled {
                st.enabled = enabled;
            }
            if let Some(hour) = req.schedule_hour {
                if hour > 23 {
                    return Err(CoreError::InvalidInput("schedule_hour must be 0..=23".into()));
                }
                st.schedule_hour = hour;
            }
            if let Some(minute) = req.schedule_minute {
                if minute > 59 {
                    return Err(CoreError::InvalidInput(
                        "schedule_minute must be 0..=59".into(),
                    ));
                }
                st.schedule_minute = minute;
            }
            if let Some(hours) = req.interval_hours {
                st.interval_hours = hours.clamp(1, 168);
            }
            if let Some(cool) = req.cooldown_minutes {
                st.cooldown_minutes = cool.clamp(1, 1440);
            }
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        let _ = self.events.send(CoreEvent::SleepStatusChanged {
            state: updated.clone(),
        });
        Ok(updated)
    }

    /// Initializes a newly marked Special Folder's sleep cursor to `now_ms` so existing
    /// historical files are NOT unexpectedly sent to a cloud LLM on first run.
    /// Idempotent: never overwrites an existing cursor.
    pub fn init_space_cursor_now(&self, space_id: &str) -> CoreResult<()> {
        let clean = space_id.trim();
        if clean.is_empty() {
            return Err(CoreError::InvalidInput("space_id must not be empty".into()));
        }
        let now = now_ms();
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            if st.space_cursors.contains_key(clean) {
                return Ok(());
            }
            st.space_cursors.insert(
                clean.to_string(),
                SleepCursor {
                    last_consolidated_at_ms: now,
                    last_consolidated_path: None,
                },
            );
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        let _ = self.events.send(CoreEvent::SleepStatusChanged {
            state: updated,
        });
        Ok(())
    }

    /// Removes the cursor entry for a removed or trashed space so re-marking later starts at `now_ms`.
    pub fn remove_space_cursor(&self, space_id: &str) -> CoreResult<()> {
        let clean = space_id.trim();
        if clean.is_empty() {
            return Ok(());
        }
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            if st.space_cursors.remove(clean).is_none() {
                return Ok(());
            }
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        let _ = self.events.send(CoreEvent::SleepStatusChanged {
            state: updated,
        });
        Ok(())
    }

    /// Resets ONLY `space_id`'s cursor to `0` so the next scoped sleep run backfills history
    /// for that space without touching any sibling space cursor.
    pub fn reset_space_cursor_for_backfill(&self, space_id: &str) -> CoreResult<()> {
        let clean = space_id.trim();
        if clean.is_empty() {
            return Err(CoreError::InvalidInput("space_id must not be empty".into()));
        }
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            st.space_cursors.insert(
                clean.to_string(),
                SleepCursor {
                    last_consolidated_at_ms: 0,
                    last_consolidated_path: None,
                },
            );
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        let _ = self.events.send(CoreEvent::SleepStatusChanged {
            state: updated,
        });
        Ok(())
    }

    /// Backfills a single Special Folder's historical notes.
    /// Passes `force_zero_cursor: true` under `run_lock` without pre-mutating disk state, so
    /// `dry_run` and LLM failures preserve the space's prior cursor cleanly.
    pub async fn backfill_space(
        &self,
        space_id: &str,
        dry_run: bool,
    ) -> CoreResult<SleepRunReport> {
        let space = self.projects.get(space_id)?;
        if space.dir_status != SpaceDirStatus::Ok {
            return Err(CoreError::NotFound(format!(
                "空间 '{}' 原目录已失联，请先重新定位后再回扫",
                space.display_name
            )));
        }
        if !space.sleep_enabled {
            return Err(CoreError::InvalidInput(format!(
                "空间 '{}' 已暂停睡眠巩固，请先开启睡眠开关后再回扫",
                space.display_name
            )));
        }
        self.run_once_internal(Some(&space.id), dry_run, SleepTrigger::Manual, true)
            .await
    }

    /// Test helper to move global and existing per-space consolidation cursors deterministically.
    pub fn set_cursor_for_test(
        &self,
        last_consolidated_at_ms: u64,
        last_run_at_ms: Option<u64>,
    ) -> CoreResult<()> {
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            st.last_consolidated_at_ms = Some(last_consolidated_at_ms);
            st.last_consolidated_path = None;
            for cur in st.space_cursors.values_mut() {
                cur.last_consolidated_at_ms = last_consolidated_at_ms;
                cur.last_consolidated_path = None;
            }
            if let Some(ref mut inbox_cur) = st.inbox_cursor {
                inbox_cur.last_consolidated_at_ms = last_consolidated_at_ms;
                inbox_cur.last_consolidated_path = None;
            }
            st.last_run_at_ms = last_run_at_ms;
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        Ok(())
    }

    /// Test helper to rewind or advance a single space cursor without touching siblings.
    pub fn set_space_cursor_for_test(
        &self,
        space_id: &str,
        last_consolidated_at_ms: u64,
        last_consolidated_path: Option<String>,
    ) -> CoreResult<()> {
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            st.space_cursors.insert(
                space_id.to_string(),
                SleepCursor {
                    last_consolidated_at_ms,
                    last_consolidated_path,
                },
            );
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        Ok(())
    }

    pub async fn maybe_catch_up(&self) -> CoreResult<Option<SleepRunReport>> {
        let st = self.get_state();
        if !st.enabled {
            return Ok(None);
        }
        let now = now_ms();
        let offset = local_utc_offset_secs();
        if !is_sleep_due(now, &st, offset) {
            return Ok(None);
        }
        let report = self.run_once(None, false, SleepTrigger::WakeCatchUp).await?;
        Ok(Some(report))
    }

    pub async fn run_once(
        &self,
        scope: Option<&str>,
        dry_run: bool,
        trigger: SleepTrigger,
    ) -> CoreResult<SleepRunReport> {
        self.run_once_internal(scope, dry_run, trigger, false).await
    }

    async fn run_once_internal(
        &self,
        scope: Option<&str>,
        dry_run: bool,
        trigger: SleepTrigger,
        force_zero_cursor: bool,
    ) -> CoreResult<SleepRunReport> {
        let _run_guard = self.run_lock.lock().await;
        let current = self.get_state();
        let now = now_ms();

        if !dry_run && trigger != SleepTrigger::Manual {
            let cooldown_ms = (current.cooldown_minutes as u64).saturating_mul(60 * 1000);
            if let Some(last_run) = current.last_run_at_ms {
                if now.saturating_sub(last_run) < cooldown_ms {
                    return Ok(SleepRunReport {
                        trigger,
                        dry_run: false,
                        skipped_cooldown: true,
                        scanned_files: Vec::new(),
                        scanned_inbox_files: Vec::new(),
                        scanned_spaces: Vec::new(),
                        skipped_egress_count: 0,
                        repo_summaries_count: 0,
                        has_more: false,
                        remaining_files: 0,
                        created_proposals: Vec::new(),
                        summary: "距上次睡眠巩固未超过冷却间隔，已跳过自动补跑".to_string(),
                        state: current,
                    });
                }
            }
        }

        let bundle = self.scan_incremental(&current, now, scope, force_zero_cursor)?;
        let scanned_space_paths: Vec<String> = bundle
            .allowed_space_files
            .iter()
            .map(|(p, _, _)| p.clone())
            .collect();
        let scanned_inbox_paths: Vec<String> = bundle
            .allowed_inbox_files
            .iter()
            .map(|(p, _, _)| p.clone())
            .collect();
        let mut all_scanned_paths = scanned_space_paths.clone();
        all_scanned_paths.extend(scanned_inbox_paths.iter().cloned());

        if bundle.no_active_targets {
            let summary = bundle.empty_message.unwrap_or_else(|| {
                "尚未标记任何沉淀空间（特殊文件夹），也未配置收件箱；请在侧栏右键文件夹设为特殊文件夹后再运行睡眠巩固。"
                    .to_string()
            });
            return Ok(SleepRunReport {
                trigger,
                dry_run,
                skipped_cooldown: false,
                scanned_files: Vec::new(),
                scanned_inbox_files: Vec::new(),
                scanned_spaces: Vec::new(),
                skipped_egress_count: bundle.skipped_egress_count,
                repo_summaries_count: 0,
                has_more: false,
                remaining_files: 0,
                created_proposals: Vec::new(),
                summary,
                state: current,
            });
        }

        if dry_run {
            let more_hint = if bundle.has_more {
                format!("（另有 {} 篇将在下一批继续扫描）", bundle.remaining_files)
            } else {
                String::new()
            };
            let inbox_hint = if scanned_inbox_paths.is_empty() {
                String::new()
            } else {
                format!("、{} 篇收件箱待归类笔记", scanned_inbox_paths.len())
            };
            let summary = format!(
                "试跑预览：扫描 {} 个沉淀空间，发现 {} 篇白名单增量笔记{}{more_hint}，已跳过 {} 项受限/归档/禁区路径，拉取 {} 个代码仓摘要",
                bundle.scanned_spaces.len(),
                scanned_space_paths.len(),
                inbox_hint,
                bundle.skipped_egress_count,
                bundle.repo_summaries.len()
            );
            return Ok(SleepRunReport {
                trigger,
                dry_run: true,
                skipped_cooldown: false,
                scanned_files: all_scanned_paths,
                scanned_inbox_files: scanned_inbox_paths,
                scanned_spaces: bundle.scanned_spaces,
                skipped_egress_count: bundle.skipped_egress_count,
                repo_summaries_count: bundle.repo_summaries.len(),
                has_more: bundle.has_more,
                remaining_files: bundle.remaining_files,
                created_proposals: Vec::new(),
                summary,
                state: current,
            });
        }

        if bundle.allowed_space_files.is_empty()
            && bundle.allowed_inbox_files.is_empty()
            && bundle.repo_summaries.is_empty()
        {
            let updated = self.record_run(
                now,
                !bundle.is_scoped && bundle.advance_top_level_cursor,
                bundle.next_space_cursors,
                bundle.next_inbox_cursor,
                "no_changes".to_string(),
                0,
            )?;
            return Ok(SleepRunReport {
                trigger,
                dry_run: false,
                skipped_cooldown: false,
                scanned_files: Vec::new(),
                scanned_inbox_files: Vec::new(),
                scanned_spaces: bundle.scanned_spaces,
                skipped_egress_count: bundle.skipped_egress_count,
                repo_summaries_count: 0,
                has_more: false,
                remaining_files: 0,
                created_proposals: Vec::new(),
                summary: "自上次游标以来无新增或修改的可出站内容".to_string(),
                state: updated,
            });
        }

        let mut prompt_sections = Vec::new();
        prompt_sections.push(format!(
            "请审阅以下自各空间独立游标以来的增量变更（严格限定白名单沉淀空间，已跳过 {} 项受限/归档/禁区路径）：",
            bundle.skipped_egress_count
        ));

        if !bundle.allowed_space_files.is_empty() {
            prompt_sections.push("## 沉淀空间增量文档（允许提炼术语与 wiki/ 增量提案）".to_string());
            for (rel, _, body) in &bundle.allowed_space_files {
                prompt_sections.push(format!("### Vault 文件: {rel}\n```markdown\n{body}\n```"));
            }
        }

        for repo_summary in &bundle.repo_summaries {
            prompt_sections.push(repo_summary.clone());
        }

        if !bundle.allowed_inbox_files.is_empty() {
            prompt_sections.push(
                "## 待归类收件箱（仅限 move_and_relink 归类建议，严禁用于 wiki/ source_refs）\n以下文件来自已配置的收件箱 `inbox_dir`。你只能对其发起 `move_and_relink` 提案移入已注册沉淀空间，严禁将其作为 `wiki/` 提案的 `source_refs`。"
                    .to_string(),
            );
            for (rel, _, body) in &bundle.allowed_inbox_files {
                prompt_sections.push(format!("### 收件箱文件: {rel}\n```markdown\n{body}\n```"));
            }
        }

        prompt_sections.push(
            "如有值得沉淀的术语、Wiki 增量（可附 index.md / log.md）或收件箱归类建议，请调用 `proposal.create` 生成待审提案。"
                .to_string(),
        );
        let full_prompt = prompt_sections.join("\n\n");

        let (tx, _rx) = tokio::sync::mpsc::channel(64);
        let sess_id = format!("sleep-{}", &Uuid::new_v4().simple().to_string()[..10]);
        let run_outcome = self
            .agent
            .run_turn_streaming(
                &sess_id,
                &full_prompt,
                &[],
                CallerRole::SleepAgent,
                Some(SLEEP_SYSTEM_PROMPT),
                tx,
            )
            .await;

        match run_outcome {
            Ok((text, created_proposals)) => {
                let updated = self.record_run(
                    now,
                    !bundle.is_scoped && bundle.advance_top_level_cursor,
                    bundle.next_space_cursors,
                    bundle.next_inbox_cursor,
                    if bundle.has_more {
                        "ok_partial".to_string()
                    } else {
                        "ok".to_string()
                    },
                    created_proposals.len(),
                )?;
                let summary = if text.trim().is_empty() {
                    format!("睡眠巩固完成，生成 {} 条待审提案", created_proposals.len())
                } else {
                    text
                };
                Ok(SleepRunReport {
                    trigger,
                    dry_run: false,
                    skipped_cooldown: false,
                    scanned_files: all_scanned_paths,
                    scanned_inbox_files: scanned_inbox_paths,
                    scanned_spaces: bundle.scanned_spaces,
                    skipped_egress_count: bundle.skipped_egress_count,
                    repo_summaries_count: bundle.repo_summaries.len(),
                    has_more: bundle.has_more,
                    remaining_files: bundle.remaining_files,
                    created_proposals,
                    summary,
                    state: updated,
                })
            }
            Err(err) => {
                let _ = self.record_run(
                    now,
                    false,
                    BTreeMap::new(),
                    None,
                    format!("error: {}", err),
                    0,
                );
                Err(err)
            }
        }
    }

    pub fn start_background_ticker(self: Arc<Self>) -> JoinHandle<()> {
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let _ = self.maybe_catch_up().await;
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                interval.tick().await;
                let _ = self.maybe_catch_up().await;
            }
        })
    }

    fn scan_incremental(
        &self,
        current: &SleepState,
        now: u64,
        scope: Option<&str>,
        force_zero_cursor: bool,
    ) -> CoreResult<ScanBundle> {
        let settings = self.settings.load().unwrap_or_default();
        let all_spaces = self.projects.list().unwrap_or_default();

        // Track ALL registered space dirs (enabled AND disabled) so parent walks always prune them.
        let all_space_keys: BTreeSet<String> = all_spaces
            .iter()
            .filter(|s| s.dir_status == SpaceDirStatus::Ok)
            .map(|s| norm_rel_dir_key(&s.vault_dir))
            .filter(|k| !k.is_empty())
            .collect();

        let fallback_cursor = || SleepCursor {
            last_consolidated_at_ms: current
                .last_consolidated_at_ms
                .unwrap_or_else(|| now.saturating_sub(24 * 3600 * 1000)),
            last_consolidated_path: if current.last_consolidated_at_ms.is_some() {
                current.last_consolidated_path.clone()
            } else {
                None
            },
        };

        let scope_clean = scope
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != ".");
        let is_scoped = scope_clean.is_some();
        let mut sub_prefix: Option<String> = None;

        let active_spaces: Vec<ProjectManifest> = if let Some(raw_scope) = scope_clean {
            let id_key = norm_dir_key(raw_scope);
            let dir_key = norm_rel_dir_key(raw_scope);
            if let Some(matched) = all_spaces.iter().find(|s| {
                s.id == raw_scope
                    || norm_dir_key(&s.id) == id_key
                    || norm_rel_dir_key(&s.vault_dir) == dir_key
            }) {
                if !matched.sleep_enabled || matched.dir_status != SpaceDirStatus::Ok {
                    Vec::new()
                } else {
                    vec![matched.clone()]
                }
            } else if let Some(owner) = all_spaces
                .iter()
                .filter(|s| {
                    s.dir_status == SpaceDirStatus::Ok
                        && dir_key
                            .strip_prefix(&norm_rel_dir_key(&s.vault_dir))
                            .is_some_and(|rest| rest.starts_with('/'))
                })
                .max_by_key(|s| norm_rel_dir_key(&s.vault_dir).len())
            {
                if owner.sleep_enabled {
                    sub_prefix = Some(format!("{}/", raw_scope.replace('\\', "/").trim_matches('/')));
                    vec![owner.clone()]
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        } else {
            all_spaces
                .iter()
                .filter(|s| s.sleep_enabled && s.dir_status == SpaceDirStatus::Ok)
                .cloned()
                .collect()
        };

        let active_inbox_dir: Option<String> = if is_scoped {
            None
        } else {
            settings.inbox_dir.as_deref().and_then(|raw| {
                let clean = raw.trim().replace('\\', "/").trim_matches('/').to_string();
                if clean.is_empty()
                    || SleepAcl::is_wiki_path(&clean)
                    || SleepAcl::is_agent_kb_path(&clean)
                {
                    return None;
                }
                let abs = self.guard.resolve_vault_path(&clean, AccessMode::List).ok()?;
                if !abs.is_dir() {
                    return None;
                }
                if !matches!(
                    self.egress.check_vault_path(&clean, EgressContext::SleepScheduled),
                    Ok(EgressDecision::Allow)
                ) {
                    return None;
                }
                Some(clean)
            })
        };

        if active_spaces.is_empty() && active_inbox_dir.is_none() {
            let empty_message = if is_scoped {
                "指定空间不存在、目录已失联或已暂停睡眠巩固，已跳过本次扫描。".to_string()
            } else if all_spaces.is_empty() && settings.inbox_dir.is_none() {
                "尚未标记任何沉淀空间（特殊文件夹），也未配置收件箱；请在侧栏右键文件夹设为特殊文件夹后再运行睡眠巩固。"
                    .to_string()
            } else {
                "当前没有启用睡眠巩固且目录正常的沉淀空间（也未检测到可用收件箱），已跳过扫描。"
                    .to_string()
            };
            return Ok(ScanBundle {
                allowed_space_files: Vec::new(),
                allowed_inbox_files: Vec::new(),
                scanned_spaces: Vec::new(),
                no_active_targets: true,
                empty_message: Some(empty_message),
                is_scoped,
                next_space_cursors: BTreeMap::new(),
                next_inbox_cursor: None,
                advance_top_level_cursor: false,
                has_more: false,
                remaining_files: 0,
                skipped_egress_count: 0,
                repo_summaries: Vec::new(),
            });
        }

        let space_targets: Vec<SpaceScanTarget> = active_spaces
            .into_iter()
            .map(|manifest| {
                let dir_key = norm_rel_dir_key(&manifest.vault_dir);
                let embedded_keys: BTreeSet<String> = manifest
                    .repos
                    .iter()
                    .filter(|r| r.kind == RepoKind::Embedded && r.repo_status != RepoStatus::Missing)
                    .map(|r| norm_rel_dir_key(&r.path.to_string_lossy()))
                    .collect();
                let cursor = if force_zero_cursor {
                    SleepCursor {
                        last_consolidated_at_ms: 0,
                        last_consolidated_path: None,
                    }
                } else {
                    current
                        .space_cursors
                        .get(&manifest.id)
                        .cloned()
                        .unwrap_or_else(&fallback_cursor)
                };
                SpaceScanTarget {
                    manifest,
                    dir_key,
                    embedded_keys,
                    cursor,
                }
            })
            .collect();

        let inbox_cursor = active_inbox_dir.as_ref().map(|_| {
            current
                .inbox_cursor
                .clone()
                .unwrap_or_else(&fallback_cursor)
        });

        let mut candidates: Vec<(ScanOrigin, String, u64, PathBuf)> = Vec::new();
        let mut skipped_egress_count = 0usize;
        let mut scanned_spaces = Vec::new();

        for target in &space_targets {
            scanned_spaces.push(target.manifest.id.clone());
            let Ok(abs_root) = self
                .guard
                .resolve_vault_path(&target.manifest.vault_dir, AccessMode::List)
            else {
                continue;
            };
            // Prune every descendant special folder (whether enabled or disabled),
            // never strict ancestors of the target itself (so nested child spaces stay scannable).
            let prune_dir_keys: BTreeSet<String> = all_space_keys
                .iter()
                .filter(|k| {
                    **k != target.dir_key
                        && !target
                            .dir_key
                            .strip_prefix(k.as_str())
                            .is_some_and(|rest| rest.starts_with('/'))
                })
                .cloned()
                .collect();
            let mut visited_dirs = HashSet::new();
            self.walk_incremental(
                &abs_root,
                &ScanOrigin::Space(target.manifest.id.clone()),
                &target.dir_key,
                &target.cursor,
                sub_prefix.as_deref(),
                &prune_dir_keys,
                &target.embedded_keys,
                &mut visited_dirs,
                &mut candidates,
                &mut skipped_egress_count,
            );
        }

        if let (Some(ref inbox_dir), Some(ref cur)) = (&active_inbox_dir, &inbox_cursor) {
            if let Ok(abs_inbox) = self.guard.resolve_vault_path(inbox_dir, AccessMode::List) {
                let inbox_key = norm_rel_dir_key(inbox_dir);
                let mut visited_dirs = HashSet::new();
                let empty_embedded = BTreeSet::new();
                self.walk_incremental(
                    &abs_inbox,
                    &ScanOrigin::Inbox,
                    &inbox_key,
                    cur,
                    None,
                    &all_space_keys,
                    &empty_embedded,
                    &mut visited_dirs,
                    &mut candidates,
                    &mut skipped_egress_count,
                );
            }
        }

        // Sort strictly ascending by (mtime_ms, rel_path) so truncated batches advance
        // per-space cursors deterministically without dropping any files 25+.
        candidates.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.1.cmp(&b.1)));

        let total_candidates = candidates.len();
        let has_more = total_candidates > MAX_FILES_PER_RUN;
        let remaining_files = total_candidates.saturating_sub(MAX_FILES_PER_RUN);
        let tail = if has_more {
            candidates.split_off(MAX_FILES_PER_RUN)
        } else {
            Vec::new()
        };

        let mut remaining_origins: BTreeSet<ScanOrigin> = BTreeSet::new();
        for (origin, _, _, _) in &tail {
            remaining_origins.insert(origin.clone());
        }

        let mut last_processed_by_origin: BTreeMap<ScanOrigin, SleepCursor> = BTreeMap::new();
        let mut allowed_space_files = Vec::new();
        let mut allowed_inbox_files = Vec::new();

        for (origin, rel, mtime_ms, safe_path) in candidates {
            last_processed_by_origin.insert(
                origin.clone(),
                SleepCursor {
                    last_consolidated_at_ms: mtime_ms,
                    last_consolidated_path: Some(rel.clone()),
                },
            );
            if let Ok(content) = fs::read_to_string(&safe_path) {
                let trimmed: String = content.chars().take(MAX_CHARS_PER_FILE).collect();
                match origin {
                    ScanOrigin::Space(_) => allowed_space_files.push((rel, mtime_ms, trimmed)),
                    ScanOrigin::Inbox => allowed_inbox_files.push((rel, mtime_ms, trimmed)),
                }
            }
        }

        let mut next_space_cursors = BTreeMap::new();
        if sub_prefix.is_none() {
            for target in &space_targets {
                let origin = ScanOrigin::Space(target.manifest.id.clone());
                if remaining_origins.contains(&origin) {
                    if let Some(partial) = last_processed_by_origin.get(&origin) {
                        next_space_cursors.insert(target.manifest.id.clone(), partial.clone());
                    }
                    // Otherwise zero files of this space entered the batch: keep cursor unchanged.
                } else {
                    next_space_cursors.insert(
                        target.manifest.id.clone(),
                        SleepCursor {
                            last_consolidated_at_ms: now,
                            last_consolidated_path: None,
                        },
                    );
                }
            }
        }

        let next_inbox_cursor = if active_inbox_dir.is_some() {
            if remaining_origins.contains(&ScanOrigin::Inbox) {
                last_processed_by_origin.get(&ScanOrigin::Inbox).cloned()
            } else {
                Some(SleepCursor {
                    last_consolidated_at_ms: now,
                    last_consolidated_path: None,
                })
            }
        } else {
            None
        };

        // Pull metadata-only git summaries for ALL connected external & embedded repos of enabled spaces.
        // Skip repo summaries on partial subdirectory scopes so callers don't over-fetch or imply full-space progress.
        let mut repo_summaries = Vec::new();
        if sub_prefix.is_none() {
            for target in &space_targets {
                let since_iso = ms_to_git_since(target.cursor.last_consolidated_at_ms);
                for repo in &target.manifest.repos {
                    if repo.repo_status != RepoStatus::Connected {
                        continue;
                    }
                    if let Ok(summary) = self.projects.git_summary(
                        &target.manifest.id,
                        Some(&repo.id),
                        Some(&since_iso),
                    ) {
                        if !summary.commits.is_empty() {
                            let kind_label = match repo.kind {
                                RepoKind::External => "外部代码仓",
                                RepoKind::Embedded => "内置代码仓",
                            };
                            let repo_label = repo.label.as_deref().unwrap_or(&repo.id);
                            let lines: Vec<String> = summary
                                .commits
                                .iter()
                                .take(10)
                                .map(|c| format!("- `{}` ({}) {}", c.short_hash, c.date, c.subject))
                                .collect();
                            repo_summaries.push(format!(
                                "### {kind_label}元数据（只读，metadata_only）: {} / {} (分支: {})\n{}",
                                target.manifest.display_name,
                                repo_label,
                                summary.branch.as_deref().unwrap_or("HEAD"),
                                lines.join("\n")
                            ));
                        }
                    }
                }
            }
        }

        Ok(ScanBundle {
            allowed_space_files,
            allowed_inbox_files,
            scanned_spaces,
            no_active_targets: false,
            empty_message: None,
            is_scoped,
            next_space_cursors,
            next_inbox_cursor,
            advance_top_level_cursor: !has_more,
            has_more,
            remaining_files,
            skipped_egress_count,
            repo_summaries,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_incremental(
        &self,
        dir: &Path,
        origin: &ScanOrigin,
        origin_root_key: &str,
        cursor: &SleepCursor,
        sub_prefix: Option<&str>,
        prune_dir_keys: &BTreeSet<String>,
        embedded_keys: &BTreeSet<String>,
        visited_dirs: &mut HashSet<PathBuf>,
        out: &mut Vec<(ScanOrigin, String, u64, PathBuf)>,
        skipped_egress_count: &mut usize,
    ) {
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !visited_dirs.insert(canon.clone()) {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            visited_dirs.remove(&canon);
            return;
        };
        for item in entries.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let raw_path = item.path();
            if self.guard.is_hard_denied_abs(&raw_path) {
                *skipped_egress_count += 1;
                continue;
            }
            let Ok(sym_meta) = fs::symlink_metadata(&raw_path) else {
                continue;
            };
            // Never traverse directory OR file symlinks during sleep scans to prevent
            // intra-vault symlink escapes into unmarked dirs or disabled spaces.
            if sym_meta.file_type().is_symlink() {
                continue;
            }
            let is_dir = sym_meta.file_type().is_dir();
            if VaultWalkFilter::should_skip_entry(&name, is_dir, WalkPurpose::IndexAndSleep, false) {
                continue;
            }
            let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                *skipped_egress_count += 1;
                continue;
            };
            let Ok(rel) = self.guard.relative_path(&safe_path) else {
                continue;
            };
            let rel_key = norm_rel_dir_key(&rel);

            let within_origin = rel_key == origin_root_key
                || rel_key
                    .strip_prefix(origin_root_key)
                    .is_some_and(|rest| rest.starts_with('/'));
            let in_pruned = prune_dir_keys.iter().any(|pk| {
                rel_key == *pk
                    || rel_key
                        .strip_prefix(pk.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            });
            if !within_origin || in_pruned {
                continue;
            }

            if safe_path.is_dir() {
                if embedded_keys.contains(&rel_key)
                    || self.embedded_index.is_embedded_repo_path(&rel)
                {
                    continue;
                }
                // Check directory-level egress (e.g. protected_paths, notes/, private/, 归档/).
                if !matches!(
                    self.egress.check_vault_path(&rel, EgressContext::SleepScheduled),
                    Ok(EgressDecision::Allow)
                ) {
                    *skipped_egress_count += 1;
                    continue;
                }
                self.walk_incremental(
                    &safe_path,
                    origin,
                    origin_root_key,
                    cursor,
                    sub_prefix,
                    prune_dir_keys,
                    embedded_keys,
                    visited_dirs,
                    out,
                    skipped_egress_count,
                );
            } else if safe_path.is_file() && is_markdown(&safe_path) {
                if self.embedded_index.is_embedded_repo_path(&rel) {
                    continue;
                }
                if let Some(prefix) = sub_prefix {
                    if !rel.starts_with(prefix) && rel != prefix.trim_end_matches('/') {
                        continue;
                    }
                }
                let Ok(meta) = fs::metadata(&safe_path) else {
                    continue;
                };
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let after_cursor = match cursor.last_consolidated_path.as_deref() {
                    Some(prev_rel) => (mtime_ms, rel.as_str()) > (cursor.last_consolidated_at_ms, prev_rel),
                    None => mtime_ms > cursor.last_consolidated_at_ms,
                };
                if !after_cursor {
                    continue;
                }

                // Enforce EgressPolicy::SleepScheduled strictly even inside marked spaces.
                match self
                    .egress
                    .check_vault_path(&rel, EgressContext::SleepScheduled)
                {
                    Ok(EgressDecision::Allow) => {
                        if self
                            .guard
                            .resolve_vault_path(&rel, AccessMode::Read)
                            .is_ok()
                        {
                            out.push((origin.clone(), rel, mtime_ms, safe_path));
                        }
                    }
                    _ => {
                        *skipped_egress_count += 1;
                    }
                }
            }
        }
        visited_dirs.remove(&canon);
    }

    fn record_run(
        &self,
        run_at_ms: u64,
        advance_top_level: bool,
        space_cursor_updates: BTreeMap<String, SleepCursor>,
        inbox_cursor_update: Option<SleepCursor>,
        status: String,
        proposal_count: usize,
    ) -> CoreResult<SleepState> {
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            st.last_run_at_ms = Some(run_at_ms);
            if advance_top_level {
                st.last_consolidated_at_ms = Some(run_at_ms);
                st.last_consolidated_path = None;
            }
            for (space_id, cur) in space_cursor_updates {
                st.space_cursors.insert(space_id, cur);
            }
            if let Some(inbox_cur) = inbox_cursor_update {
                st.inbox_cursor = Some(inbox_cur);
            }
            st.last_run_status = Some(status);
            st.last_proposal_count = proposal_count;
            st.clone()
        };
        save_state(&self.runtime_dir, &updated)?;
        let _ = self.events.send(CoreEvent::SleepStatusChanged {
            state: updated.clone(),
        });
        Ok(updated)
    }
}

/// Computes the most recent local wall-clock occurrence of `(hour, minute)` at or before `now_ms`.
pub fn most_recent_scheduled_ms(now_ms: u64, hour: u8, minute: u8, utc_offset_secs: i64) -> u64 {
    let local_sec = (now_ms / 1000) as i64 + utc_offset_secs;
    let day_start_local = local_sec.div_euclid(86_400) * 86_400;
    let target_today_local =
        day_start_local + (hour.min(23) as i64) * 3600 + (minute.min(59) as i64) * 60;
    let most_recent_local = if local_sec >= target_today_local {
        target_today_local
    } else {
        target_today_local - 86_400
    };
    let most_recent_utc = most_recent_local - utc_offset_secs;
    most_recent_utc.max(0) as u64 * 1000
}

pub fn is_sleep_due(now_ms: u64, state: &SleepState, utc_offset_secs: i64) -> bool {
    let Some(last_cursor) = state
        .last_consolidated_at_ms
        .or_else(|| state.space_cursors.values().map(|c| c.last_consolidated_at_ms).min())
    else {
        return true;
    };
    let scheduled_ms = most_recent_scheduled_ms(
        now_ms,
        state.schedule_hour,
        state.schedule_minute,
        utc_offset_secs,
    );
    if now_ms >= scheduled_ms && last_cursor < scheduled_ms {
        return true;
    }
    let interval_ms = (state.interval_hours as u64).saturating_mul(3600 * 1000);
    now_ms.saturating_sub(last_cursor) >= interval_ms
}

fn local_utc_offset_secs() -> i64 {
    // Query local timezone offset via `date +%z` (format e.g. "+0800" or "-0500").
    std::process::Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| parse_tz_offset(s.trim()))
        .unwrap_or(0)
}

fn parse_tz_offset(raw: &str) -> Option<i64> {
    if raw.len() != 5 {
        return None;
    }
    let sign = match &raw[0..1] {
        "+" => 1i64,
        "-" => -1i64,
        _ => return None,
    };
    let hours: i64 = raw[1..3].parse().ok()?;
    let mins: i64 = raw[3..5].parse().ok()?;
    Some(sign * (hours * 3600 + mins * 60))
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown"))
        .unwrap_or(false)
}

fn ms_to_git_since(ms: u64) -> String {
    let secs = ms / 1000;
    format!("@{secs}")
}

fn load_state(runtime_dir: &Path) -> SleepState {
    let path = runtime_dir.join(SLEEP_STATE_NAME);
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_state(runtime_dir: &Path, state: &SleepState) -> CoreResult<()> {
    fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join(SLEEP_STATE_NAME);
    let tmp = runtime_dir.join(format!(".sleep.tmp.{}", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(state)?;
    let res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut f = opts.open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &path)?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(CoreError::Io(e));
    }
    Ok(())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
