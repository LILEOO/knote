use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::agent::runtime::{AgentProposalBadge, AgentRuntime};
use crate::error::{CoreError, CoreResult};
use crate::policy::egress::{EgressContext, EgressDecision, EgressPolicy};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::project::registry::ProjectRegistry;
use crate::proposal::types::CallerRole;
use crate::server::uds::CoreEvent;

pub const SLEEP_STATE_NAME: &str = "sleep-state.json";
const MAX_FILES_PER_RUN: usize = 24;
const MAX_CHARS_PER_FILE: usize = 4_000;

const SLEEP_SYSTEM_PROMPT: &str = r#"你是 Knote 的睡眠巩固任务（CallerRole::SleepAgent）。
权限与严格边界：
- 你只能读取本次扫描提供的允许范围增量变更，禁止尝试越权写入。
- 唯一写操作是调用 `proposal.create` 生成高信噪比待审提案。
- 仅允许产出以下 3 类提案（严禁凑数生成空泛综述）：
  1. `glossary_merge`：新出现的专有名词/误听词/说话人别名映射。
  2. 增量 `wiki/` Diff（`edit_file` / `create_file`）：必须附带 `source_refs`（路径与行号），更新 `wiki/` 页时可顺带同步 `wiki/index.md` 与 `wiki/log.md` 增量 Diff。
  3. 根目录散乱笔记归类建议（`move_and_relink`）。
- 若本次变更无值得沉淀的内容，直接回复“暂无高价值增量提案”即可。"#;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SleepTrigger {
    Manual,
    Scheduled,
    WakeCatchUp,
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

struct ScanBundle {
    allowed_files: Vec<(String, u64, String)>,
    has_more: bool,
    remaining_files: usize,
    skipped_egress_count: usize,
    repo_summaries: Vec<String>,
}

pub struct SleepScheduler {
    guard: Arc<PathGuard>,
    egress: Arc<EgressPolicy>,
    projects: Arc<ProjectRegistry>,
    agent: Arc<AgentRuntime>,
    events: broadcast::Sender<CoreEvent>,
    runtime_dir: PathBuf,
    state: StdMutex<SleepState>,
    run_lock: AsyncMutex<()>,
}

impl SleepScheduler {
    pub fn new(
        guard: Arc<PathGuard>,
        egress: Arc<EgressPolicy>,
        projects: Arc<ProjectRegistry>,
        agent: Arc<AgentRuntime>,
        events: broadcast::Sender<CoreEvent>,
        runtime_dir: PathBuf,
    ) -> Self {
        let state = load_state(&runtime_dir);
        Self {
            guard,
            egress,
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

    /// Test helper to move the consolidation cursor backward/forward deterministically.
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
            st.last_run_at_ms = last_run_at_ms;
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

        // Default lookback cursor: 24h ago if never consolidated.
        let since_ms = current
            .last_consolidated_at_ms
            .unwrap_or_else(|| now.saturating_sub(24 * 3600 * 1000));
        let since_path = if current.last_consolidated_at_ms.is_some() {
            current.last_consolidated_path.as_deref()
        } else {
            None
        };

        let bundle = self.scan_incremental(since_ms, since_path, scope)?;
        let scanned_paths: Vec<String> = bundle
            .allowed_files
            .iter()
            .map(|(p, _, _)| p.clone())
            .collect();
        let (next_cursor_ms, next_cursor_path) = if bundle.has_more {
            if let Some((last_path, last_mtime, _)) = bundle.allowed_files.last() {
                (*last_mtime, Some(last_path.clone()))
            } else {
                (now, None)
            }
        } else {
            (now, None)
        };

        if dry_run {
            let more_hint = if bundle.has_more {
                format!("（另有 {} 篇将在下一批继续扫描）", bundle.remaining_files)
            } else {
                String::new()
            };
            let summary = format!(
                "试跑预览：发现 {} 篇符合睡眠出站边界的增量笔记{more_hint}，已跳过 {} 篇受限/归档/禁区文件，拉取 {} 个代码仓摘要",
                scanned_paths.len(),
                bundle.skipped_egress_count,
                bundle.repo_summaries.len()
            );
            return Ok(SleepRunReport {
                trigger,
                dry_run: true,
                skipped_cooldown: false,
                scanned_files: scanned_paths,
                skipped_egress_count: bundle.skipped_egress_count,
                repo_summaries_count: bundle.repo_summaries.len(),
                has_more: bundle.has_more,
                remaining_files: bundle.remaining_files,
                created_proposals: Vec::new(),
                summary,
                state: current,
            });
        }

        if bundle.allowed_files.is_empty() && bundle.repo_summaries.is_empty() {
            let updated =
                self.record_run(now, Some((now, None)), "no_changes".to_string(), 0)?;
            return Ok(SleepRunReport {
                trigger,
                dry_run: false,
                skipped_cooldown: false,
                scanned_files: Vec::new(),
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
            "请审阅以下自上次游标以来的增量变更（仅包含符合睡眠出站边界的文件，已跳过 {} 篇受限/归档文件）：",
            bundle.skipped_egress_count
        ));
        for (rel, _, body) in &bundle.allowed_files {
            prompt_sections.push(format!("### Vault 文件: {rel}\n```markdown\n{body}\n```"));
        }
        for repo_summary in &bundle.repo_summaries {
            prompt_sections.push(repo_summary.clone());
        }
        prompt_sections.push(
            "如有值得沉淀的术语、Wiki 增量（可附 index.md / log.md）或根目录散乱文件归类，请调用 `proposal.create` 生成待审提案。"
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
                    Some((next_cursor_ms, next_cursor_path)),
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
                    scanned_files: scanned_paths,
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
                let _ = self.record_run(now, None, format!("error: {}", err), 0);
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
        since_ms: u64,
        since_path: Option<&str>,
        scope: Option<&str>,
    ) -> CoreResult<ScanBundle> {
        let mut candidates: Vec<(String, u64, PathBuf)> = Vec::new();
        let mut skipped_egress_count = 0usize;
        let mut visited_dirs = HashSet::new();

        let scope_prefix = scope
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != ".")
            .map(|s| format!("{}/", s.trim_matches('/')));

        self.walk_incremental(
            self.guard.vault_root(),
            since_ms,
            since_path,
            scope_prefix.as_deref(),
            &mut visited_dirs,
            &mut candidates,
            &mut skipped_egress_count,
        );

        // Sort strictly ascending by (mtime_ms, rel_path) so truncated batches advance the
        // cursor deterministically without ever dropping files 25+.
        candidates.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

        let total_candidates = candidates.len();
        let has_more = total_candidates > MAX_FILES_PER_RUN;
        let remaining_files = total_candidates.saturating_sub(MAX_FILES_PER_RUN);
        candidates.truncate(MAX_FILES_PER_RUN);

        let mut allowed_files = Vec::with_capacity(candidates.len());
        for (rel, mtime_ms, safe_path) in candidates {
            if let Ok(content) = fs::read_to_string(&safe_path) {
                let trimmed: String = content.chars().take(MAX_CHARS_PER_FILE).collect();
                allowed_files.push((rel, mtime_ms, trimmed));
            }
        }

        let mut repo_summaries = Vec::new();
        if let Ok(manifests) = self.projects.list() {
            let since_iso = ms_to_git_since(since_ms);
            for project in manifests {
                if project.repo_path.is_none() {
                    continue;
                }
                if let Some(ref prefix) = scope_prefix {
                    let p_dir = format!("{}/", project.vault_dir.trim_matches('/'));
                    if !p_dir.starts_with(prefix) && !prefix.starts_with(&p_dir) {
                        continue;
                    }
                }
                // Metadata-only by default (branch + commit subjects + stat summary).
                if let Ok(summary) =
                    self.projects
                        .git_summary(&project.id, None, Some(&since_iso))
                {
                    if !summary.commits.is_empty() {
                        let lines: Vec<String> = summary
                            .commits
                            .iter()
                            .take(10)
                            .map(|c| format!("- `{}` ({}) {}", c.short_hash, c.date, c.subject))
                            .collect();
                        repo_summaries.push(format!(
                            "### 外部代码仓元数据（只读，metadata_only）: {} (分支: {})\n{}",
                            project.display_name,
                            summary.branch.as_deref().unwrap_or("HEAD"),
                            lines.join("\n")
                        ));
                    }
                }
            }
        }

        Ok(ScanBundle {
            allowed_files,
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
        since_ms: u64,
        since_path: Option<&str>,
        scope_prefix: Option<&str>,
        visited_dirs: &mut HashSet<PathBuf>,
        out: &mut Vec<(String, u64, PathBuf)>,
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
            if name == ".DS_Store" || name.starts_with(".knote.tmp.") || name == ".agent-kb" {
                continue;
            }
            let raw_path = item.path();
            if self.guard.is_hard_denied_abs(&raw_path) {
                *skipped_egress_count += 1;
                continue;
            }
            let Ok(sym_meta) = fs::symlink_metadata(&raw_path) else {
                continue;
            };
            let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                *skipped_egress_count += 1;
                continue;
            };
            if safe_path.is_dir() {
                if sym_meta.file_type().is_symlink() {
                    continue;
                }
                self.walk_incremental(
                    &safe_path,
                    since_ms,
                    since_path,
                    scope_prefix,
                    visited_dirs,
                    out,
                    skipped_egress_count,
                );
            } else if safe_path.is_file() && is_markdown(&safe_path) {
                let Ok(rel) = self.guard.relative_path(&safe_path) else {
                    continue;
                };
                if let Some(prefix) = scope_prefix {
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
                let after_cursor = match since_path {
                    Some(prev_rel) => (mtime_ms, rel.as_str()) > (since_ms, prev_rel),
                    None => mtime_ms > since_ms,
                };
                if !after_cursor {
                    continue;
                }

                // Enforce EgressPolicy::SleepScheduled strictly (skips notes/, private/, 归档/, 秘钥存储/).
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
                            out.push((rel, mtime_ms, safe_path));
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
        new_cursor: Option<(u64, Option<String>)>,
        status: String,
        proposal_count: usize,
    ) -> CoreResult<SleepState> {
        let updated = {
            let mut st = self
                .state
                .lock()
                .map_err(|_| CoreError::Internal("sleep state lock poisoned".into()))?;
            st.last_run_at_ms = Some(run_at_ms);
            if let Some((cursor_ms, cursor_path)) = new_cursor {
                st.last_consolidated_at_ms = Some(cursor_ms);
                st.last_consolidated_path = cursor_path;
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
    let Some(last_cursor) = state.last_consolidated_at_ms else {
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
