use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::agent::llm::{LlmManager, LlmMessage, LlmRequest, LlmRole};
use crate::agent::mcp::llm_tool_defs_for_role;
use crate::agent::registry::ToolRegistry;
use crate::agent::sleep::SleepAcl;
use crate::error::{CoreError, CoreResult};
use crate::policy::egress::{EgressContext, EgressDecision, EgressPolicy};
use crate::proposal::types::CallerRole;
use crate::server::uds::CoreEvent;
use crate::vault::service::VaultService;

pub const SESSIONS_DIR_NAME: &str = "sessions";
const MAX_TOOL_STEPS: usize = 8;
const MAX_EXPLICIT_REF_CHARS: usize = 12_000;
const MAX_TOOL_RESULT_CHARS: usize = 16_000;

const INTERACTIVE_SYSTEM_PROMPT: &str = r#"你是 Knote 知识工作台的内置 Agent。
规则：
1. 只依据通过原子工具读取或用户显式 @引用的真实内容作答，引用出处使用 [[笔记路径]] 格式。
2. 你运行在 InteractiveAgent 权限下：不可改写 `notes/`、`private/` 等只读保护区，不可直写 `wiki/` 或绑定外部代码仓。
3. 凡涉及改写已有笔记、更新 `wiki/`（可同步附上 `wiki/index.md` / `wiki/log.md` 增量 Diff）、移动重链、术语合并或绑定外部代码仓，一律调用 `proposal.create` 生成待审提案，并在回复中说明已提交提案。
4. 若遇到 `egress_skipped` 提示（只读保护区默认不自动出站），直接提示用户可以在对话框使用 `@引用` 显式授权该文件。
5. 使用简洁中文回复，避免废话。"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentStreamEvent {
    TextDelta {
        session_id: String,
        delta: String,
    },
    ToolCallStart {
        session_id: String,
        call_id: String,
        tool: String,
        args: Value,
    },
    ToolCallResult {
        session_id: String,
        call_id: String,
        tool: String,
        ok: bool,
        summary: String,
        egress_filtered: bool,
    },
    ProposalCreated {
        session_id: String,
        proposal_id: String,
        title: String,
    },
    Done {
        session_id: String,
        final_text: String,
    },
    Error {
        session_id: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTurnRecord {
    pub id: String,
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explicit_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<AgentToolBadge>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposals: Vec<AgentProposalBadge>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentToolBadge {
    pub call_id: String,
    pub tool: String,
    pub ok: bool,
    pub summary: String,
    pub egress_filtered: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentProposalBadge {
    pub proposal_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSession {
    pub id: String,
    pub title: String,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub records: Vec<AgentTurnRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSessionSummary {
    pub id: String,
    pub title: String,
    pub updated_at_ms: u64,
    pub message_count: usize,
}

pub struct AgentRuntime {
    llm: Arc<LlmManager>,
    egress: Arc<EgressPolicy>,
    vault: Arc<VaultService>,
    events: broadcast::Sender<CoreEvent>,
    sessions_dir: PathBuf,
    tools_factory: Arc<dyn Fn() -> ToolRegistry + Send + Sync>,
}

impl AgentRuntime {
    pub fn new(
        llm: Arc<LlmManager>,
        egress: Arc<EgressPolicy>,
        vault: Arc<VaultService>,
        events: broadcast::Sender<CoreEvent>,
        runtime_dir: PathBuf,
        tools_factory: Arc<dyn Fn() -> ToolRegistry + Send + Sync>,
    ) -> Self {
        Self {
            llm,
            egress,
            vault,
            events,
            sessions_dir: runtime_dir.join(SESSIONS_DIR_NAME),
            tools_factory,
        }
    }

    pub fn list_sessions(&self) -> CoreResult<Vec<AgentSessionSummary>> {
        if !self.sessions_dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.sessions_dir)?.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(sess) = serde_json::from_str::<AgentSession>(&raw) {
                    out.push(AgentSessionSummary {
                        id: sess.id,
                        title: sess.title,
                        updated_at_ms: sess.updated_at_ms,
                        message_count: sess.records.len(),
                    });
                }
            }
        }
        out.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        Ok(out)
    }

    pub fn get_session(&self, session_id: &str) -> CoreResult<AgentSession> {
        let safe_id = sanitize_session_id(session_id)?;
        let path = self.sessions_dir.join(format!("{safe_id}.json"));
        if !path.is_file() {
            return Ok(AgentSession {
                id: safe_id,
                title: "新对话".into(),
                updated_at_ms: now_ms(),
                records: Vec::new(),
            });
        }
        let raw = fs::read_to_string(path)?;
        serde_json::from_str(&raw).map_err(CoreError::Serialization)
    }

    fn save_session(&self, session: &AgentSession) -> CoreResult<()> {
        fs::create_dir_all(&self.sessions_dir)?;
        let safe_id = sanitize_session_id(&session.id)?;
        let path = self.sessions_dir.join(format!("{safe_id}.json"));
        let tmp = self
            .sessions_dir
            .join(format!(".sess.tmp.{}.json", Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(session)?;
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

    pub async fn run_turn(
        &self,
        session_id: &str,
        prompt: &str,
        explicit_refs: &[String],
        role: CallerRole,
    ) -> CoreResult<Vec<AgentStreamEvent>> {
        let (tx, mut rx) = mpsc::channel(64);
        let run_res = self
            .run_turn_streaming(session_id, prompt, explicit_refs, role, None, tx)
            .await;
        let mut collected = Vec::new();
        while let Ok(evt) = rx.try_recv() {
            collected.push(evt);
        }
        run_res?;
        Ok(collected)
    }

    pub async fn run_turn_streaming(
        &self,
        session_id: &str,
        prompt: &str,
        explicit_refs: &[String],
        role: CallerRole,
        system_override: Option<&str>,
        stream_tx: mpsc::Sender<AgentStreamEvent>,
    ) -> CoreResult<(String, Vec<AgentProposalBadge>)> {
        let safe_id = sanitize_session_id(session_id)?;
        let clean_prompt = prompt.trim();
        if clean_prompt.is_empty() {
            return Err(CoreError::InvalidInput("提问内容不能为空".into()));
        }

        let provider = match self.llm.build_provider() {
            Ok(p) => p,
            Err(err) => {
                let _ = stream_tx
                    .send(AgentStreamEvent::Error {
                        session_id: safe_id.clone(),
                        message: err.to_string(),
                    })
                    .await;
                return Err(err);
            }
        };

        let explicit_set: HashSet<String> = explicit_refs
            .iter()
            .map(|r| normalize_rel(r))
            .filter(|r| !r.is_empty())
            .collect();

        let is_sleep = role == CallerRole::SleepAgent;
        let mut session = if is_sleep {
            AgentSession {
                id: safe_id.clone(),
                title: "睡眠巩固".into(),
                updated_at_ms: now_ms(),
                records: Vec::new(),
            }
        } else {
            self.get_session(&safe_id)?
        };

        // Build LLM conversation history from persisted session records (interactive only).
        let mut messages: Vec<LlmMessage> = Vec::new();
        if !is_sleep {
            for rec in session.records.iter().rev().take(12).rev() {
                let msg_role = if rec.role == "user" {
                    LlmRole::User
                } else {
                    LlmRole::Assistant
                };
                messages.push(LlmMessage {
                    role: msg_role,
                    content: rec.content.clone(),
                    tool_calls: Vec::new(),
                    tool_call_id: None,
                    name: None,
                });
            }
        }

        // Inject explicitly @-referenced notes ONLY after EgressPolicy validation.
        let mut user_content = clean_prompt.to_string();
        if !explicit_set.is_empty() && !is_sleep {
            let mut ref_blocks = Vec::new();
            for ref_path in &explicit_set {
                match self
                    .egress
                    .check_vault_path(ref_path, EgressContext::InteractiveExplicit)
                {
                    Ok(EgressDecision::Allow) => {
                        if let Ok(doc) = self.vault.read_note(ref_path) {
                            let body: String =
                                doc.content.chars().take(MAX_EXPLICIT_REF_CHARS).collect();
                            ref_blocks.push(format!(
                                "--- 显式 @引用: {} (sha256: {}) ---\n{}",
                                doc.path, doc.sha256, body
                            ));
                        }
                    }
                    Ok(EgressDecision::Deny) | Err(_) => {
                        ref_blocks.push(format!(
                            "--- 显式 @引用: {ref_path} [egress_denied: 硬禁区禁止访问或出站] ---"
                        ));
                    }
                    Ok(EgressDecision::Skip) => {
                        ref_blocks.push(format!(
                            "--- 显式 @引用: {ref_path} [egress_skipped] ---"
                        ));
                    }
                }
            }
            if !ref_blocks.is_empty() {
                user_content = format!(
                    "{clean_prompt}\n\n[用户已显式 @引用授权以下内容]\n{}",
                    ref_blocks.join("\n\n")
                );
            }
        }

        messages.push(LlmMessage {
            role: LlmRole::User,
            content: user_content,
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
        });

        let tools = llm_tool_defs_for_role(role);
        let system_prompt = system_override
            .unwrap_or(INTERACTIVE_SYSTEM_PROMPT)
            .to_string();
        let registry = (self.tools_factory)();

        let mut tool_badges: Vec<AgentToolBadge> = Vec::new();
        let mut proposal_badges: Vec<AgentProposalBadge> = Vec::new();
        let mut final_text = String::new();

        for _step in 0..MAX_TOOL_STEPS {
            if stream_tx.is_closed() {
                return Ok((final_text, proposal_badges));
            }
            let req = LlmRequest {
                system: system_prompt.clone(),
                messages: messages.clone(),
                tools: tools.clone(),
            };
            let resp = tokio::select! {
                _ = stream_tx.closed() => {
                    return Ok((final_text, proposal_badges));
                }
                res = provider.complete(&req) => match res {
                    Ok(r) => r,
                    Err(err) => {
                        let _ = stream_tx
                            .send(AgentStreamEvent::Error {
                                session_id: safe_id.clone(),
                                message: err.to_string(),
                            })
                            .await;
                        return Err(err);
                    }
                }
            };

            if stream_tx.is_closed() {
                return Ok((final_text, proposal_badges));
            }

            if !resp.text.is_empty() {
                if !final_text.is_empty() {
                    final_text.push('\n');
                }
                final_text.push_str(&resp.text);
                let evt = AgentStreamEvent::TextDelta {
                    session_id: safe_id.clone(),
                    delta: resp.text.clone(),
                };
                if stream_tx.send(evt.clone()).await.is_err() {
                    return Ok((final_text, proposal_badges));
                }
                let _ = self.events.send(CoreEvent::AgentEvent { event: evt });
            }

            if resp.tool_calls.is_empty() {
                break;
            }

            messages.push(LlmMessage {
                role: LlmRole::Assistant,
                content: resp.text.clone(),
                tool_calls: resp.tool_calls.clone(),
                tool_call_id: None,
                name: None,
            });

            for tc in resp.tool_calls {
                if stream_tx.is_closed() {
                    return Ok((final_text, proposal_badges));
                }
                let start_evt = AgentStreamEvent::ToolCallStart {
                    session_id: safe_id.clone(),
                    call_id: tc.id.clone(),
                    tool: tc.name.clone(),
                    args: tc.arguments.clone(),
                };
                if stream_tx.send(start_evt.clone()).await.is_err() {
                    return Ok((final_text, proposal_badges));
                }
                let _ = self.events.send(CoreEvent::AgentEvent { event: start_evt });

                let (ok, tool_json_str, summary, egress_filtered, created_prop) = self
                    .execute_guarded_tool(
                        &registry,
                        role,
                        &tc.name,
                        &tc.arguments,
                        &explicit_set,
                    )
                    .await;

                tool_badges.push(AgentToolBadge {
                    call_id: tc.id.clone(),
                    tool: tc.name.clone(),
                    ok,
                    summary: summary.clone(),
                    egress_filtered,
                });

                let res_evt = AgentStreamEvent::ToolCallResult {
                    session_id: safe_id.clone(),
                    call_id: tc.id.clone(),
                    tool: tc.name.clone(),
                    ok,
                    summary,
                    egress_filtered,
                };
                let _ = stream_tx.send(res_evt.clone()).await;
                let _ = self.events.send(CoreEvent::AgentEvent { event: res_evt });

                if let Some((pid, title)) = created_prop {
                    proposal_badges.push(AgentProposalBadge {
                        proposal_id: pid.clone(),
                        title: title.clone(),
                    });
                    let prop_evt = AgentStreamEvent::ProposalCreated {
                        session_id: safe_id.clone(),
                        proposal_id: pid,
                        title,
                    };
                    let _ = stream_tx.send(prop_evt.clone()).await;
                    let _ = self.events.send(CoreEvent::AgentEvent { event: prop_evt });
                }

                if stream_tx.is_closed() {
                    return Ok((final_text, proposal_badges));
                }

                let truncated: String = tool_json_str.chars().take(MAX_TOOL_RESULT_CHARS).collect();
                messages.push(LlmMessage {
                    role: LlmRole::Tool,
                    content: truncated,
                    tool_calls: Vec::new(),
                    tool_call_id: Some(tc.id),
                    name: Some(tc.name),
                });
            }
        }

        if stream_tx.is_closed() {
            return Ok((final_text, proposal_badges));
        }

        if final_text.trim().is_empty() && !proposal_badges.is_empty() {
            final_text = format!(
                "已生成 {} 条待审提案，请在 Diff 审批台中确认。",
                proposal_badges.len()
            );
            if stream_tx
                .send(AgentStreamEvent::TextDelta {
                    session_id: safe_id.clone(),
                    delta: final_text.clone(),
                })
                .await
                .is_err()
            {
                return Ok((final_text, proposal_badges));
            }
        }

        if stream_tx.is_closed() {
            return Ok((final_text, proposal_badges));
        }

        if !is_sleep {
            if session.records.is_empty() {
                session.title = clean_prompt.chars().take(28).collect();
            }
            session.records.push(AgentTurnRecord {
                id: format!("u-{}", Uuid::new_v4().simple()),
                role: "user".into(),
                content: clean_prompt.to_string(),
                explicit_refs: explicit_refs.to_vec(),
                tool_calls: Vec::new(),
                proposals: Vec::new(),
                timestamp_ms: now_ms(),
            });
            session.records.push(AgentTurnRecord {
                id: format!("a-{}", Uuid::new_v4().simple()),
                role: "assistant".into(),
                content: final_text.clone(),
                explicit_refs: Vec::new(),
                tool_calls: tool_badges,
                proposals: proposal_badges.clone(),
                timestamp_ms: now_ms(),
            });
            session.updated_at_ms = now_ms();
            let _ = self.save_session(&session);
        }

        let done_evt = AgentStreamEvent::Done {
            session_id: safe_id,
            final_text: final_text.clone(),
        };
        let _ = stream_tx.send(done_evt.clone()).await;
        let _ = self.events.send(CoreEvent::AgentEvent { event: done_evt });

        Ok((final_text, proposal_badges))
    }

    /// Executes a tool via `ToolRegistry` AND applies `EgressPolicy` to every outbound result
    /// before anything is passed back to a cloud LLM.
    async fn execute_guarded_tool(
        &self,
        registry: &ToolRegistry,
        role: CallerRole,
        tool: &str,
        args: &Value,
        explicit_set: &HashSet<String>,
    ) -> (bool, String, String, bool, Option<(String, String)>) {
        // Hard role allowlist gate: reject any tool not permitted for `role` before dispatch,
        // even if a prompt-injected LLM hallucinates or attempts an unauthorized tool call.
        let allowed = llm_tool_defs_for_role(role);
        if !allowed.iter().any(|t| t.name == tool) {
            let payload = json!({
                "code": "access_denied",
                "status": 403,
                "message": format!("caller '{:?}' is not allowed to invoke tool '{tool}'", role)
            });
            return (
                false,
                payload.to_string(),
                format!("已拦截越权工具调用: {tool}"),
                true,
                None,
            );
        }

        // Load live SleepAgent whitelist/inbox ACL snapshot when running as SleepAgent.
        let sleep_acl = (role == CallerRole::SleepAgent)
            .then(|| SleepAcl::load_live(self.egress.guard().as_ref()));

        // Pre-check vault.read_note / vault.get_links / vault.list_tree / project.* before dispatch.
        if let Some(ref acl) = sleep_acl {
            match tool {
                "vault.read_note" | "vault.get_links" => {
                    let rel = args
                        .get("path")
                        .and_then(|v| v.as_str())
                        .map(normalize_rel)
                        .unwrap_or_default();
                    if !acl.can_read_vault_path(self.egress.guard().as_ref(), &self.egress, &rel) {
                        let payload = json!({
                            "code": "access_denied",
                            "status": 403,
                            "message": format!("SleepAgent is not permitted to access '{rel}' (outside sleep-enabled spaces, inbox_dir, wiki/, or glossary.yaml)")
                        });
                        return (
                            false,
                            payload.to_string(),
                            format!("已拦截睡眠越界访问: {rel}"),
                            true,
                            None,
                        );
                    }
                }
                "vault.list_tree" => {
                    let dir = args
                        .get("dir")
                        .and_then(|v| v.as_str())
                        .map(normalize_rel)
                        .unwrap_or_default();
                    if !acl.can_list_vault_dir(self.egress.guard().as_ref(), &self.egress, &dir) {
                        let payload = json!({
                            "code": "access_denied",
                            "status": 403,
                            "message": format!("SleepAgent is not permitted to list directory '{dir}'")
                        });
                        return (
                            false,
                            payload.to_string(),
                            format!("已拦截睡眠越界列目录: {dir}"),
                            true,
                            None,
                        );
                    }
                }
                "project.git_summary" | "project.list_repo_tree" => {
                    let id = args.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                    if !acl.is_space_sleep_enabled(id) {
                        let payload = json!({
                            "code": "access_denied",
                            "status": 403,
                            "message": format!("SleepAgent is not permitted to inspect non-enabled space '{id}'")
                        });
                        return (
                            false,
                            payload.to_string(),
                            format!("已拦截睡眠访问未启用空间: {id}"),
                            true,
                            None,
                        );
                    }
                }
                _ => {}
            }
        }

        // Pre-check vault.read_note before content is ever fetched or serialized.
        if tool == "vault.read_note" {
            let rel = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(normalize_rel)
                .unwrap_or_default();
            let mode = if role == CallerRole::SleepAgent {
                EgressContext::SleepScheduled
            } else if explicit_set.contains(&rel) {
                EgressContext::InteractiveExplicit
            } else {
                EgressContext::InteractiveAuto
            };
            match self.egress.check_vault_path(&rel, mode) {
                Ok(EgressDecision::Allow) => {}
                Ok(EgressDecision::Deny) => {
                    let payload = json!({
                        "code": "egress_denied",
                        "message": "硬禁区内容严禁读取或出站至云端模型"
                    });
                    return (
                        false,
                        payload.to_string(),
                        format!("已拦截硬禁区读取: {rel}"),
                        true,
                        None,
                    );
                }
                Ok(EgressDecision::Skip) => {
                    let payload = json!({
                        "code": "egress_skipped",
                        "message": format!("只读保护区/受限路径 '{rel}' 默认不自动出站；请使用 @引用 显式授权后再读取。")
                    });
                    return (
                        false,
                        payload.to_string(),
                        format!("受限区域未自动出站: {rel}"),
                        true,
                        None,
                    );
                }
                Err(e) => {
                    let payload = json!({ "code": e.code(), "message": e.to_string() });
                    return (false, payload.to_string(), e.to_string(), true, None);
                }
            }
        }

        match registry.dispatch_async(role, tool, args.clone()).await {
            Ok(mut val) => {
                let mut egress_filtered = false;
                let mut summary = format!("{tool} 完成");
                let mut created_prop = None;

                if tool == "vault.search" {
                    let (remaining, dropped) = if let Some(hits) =
                        val.get_mut("hits").and_then(|v| v.as_array_mut())
                    {
                        let before = hits.len();
                        hits.retain(|hit| {
                            let Some(p) = hit.get("path").and_then(|v| v.as_str()) else {
                                return false;
                            };
                            let norm = normalize_rel(p);
                            let mode = if role == CallerRole::SleepAgent {
                                EgressContext::SleepScheduled
                            } else if explicit_set.contains(&norm) {
                                EgressContext::InteractiveExplicit
                            } else {
                                EgressContext::InteractiveAuto
                            };
                            if let Some(ref acl) = sleep_acl {
                                if !acl.can_read_vault_path(
                                    self.egress.guard().as_ref(),
                                    &self.egress,
                                    &norm,
                                ) {
                                    return false;
                                }
                            }
                            matches!(
                                self.egress.check_vault_path(&norm, mode),
                                Ok(EgressDecision::Allow)
                            )
                        });
                        let dropped = before.saturating_sub(hits.len());
                        (hits.len(), dropped)
                    } else {
                        (0, 0)
                    };
                    if dropped > 0 {
                        egress_filtered = true;
                        val["egress_skipped_count"] = json!(dropped);
                        summary = format!("命中 {remaining} 条（已过滤 {dropped} 条受限结果）");
                    } else {
                        summary = format!("命中 {remaining} 条");
                    }
                } else if tool == "vault.read_note" {
                    if let Some(p) = val.get("path").and_then(|v| v.as_str()) {
                        summary = format!("读取 {p}");
                    }
                } else if tool == "proposal.create" {
                    if let (Some(pid), Some(title)) = (
                        val.get("id").and_then(|v| v.as_str()),
                        val.get("title").and_then(|v| v.as_str()),
                    ) {
                        summary = format!("已生成提案：{title}");
                        created_prop = Some((pid.to_string(), title.to_string()));
                    }
                } else if tool == "vault.list_tree" {
                    let dropped = if let Some(entries) =
                        val.get_mut("entries").and_then(|v| v.as_array_mut())
                    {
                        filter_tree_entries_for_egress(
                            entries,
                            &self.egress,
                            role,
                            explicit_set,
                            sleep_acl.as_ref(),
                        )
                    } else {
                        0
                    };
                    let count = val
                        .get("entries")
                        .and_then(|v| v.as_array())
                        .map(|a| a.len())
                        .unwrap_or(0);
                    if dropped > 0 {
                        egress_filtered = true;
                        val["egress_skipped_count"] = json!(dropped);
                        summary = format!("列出 {count} 项（已隐藏 {dropped} 项受限路径）");
                    } else {
                        summary = format!("列出 {count} 项");
                    }
                } else if tool == "vault.get_links" {
                    let mut dropped = 0usize;
                    if let Some(outgoing) =
                        val.get_mut("outgoing").and_then(|v| v.as_array_mut())
                    {
                        let before = outgoing.len();
                        outgoing.retain(|item| {
                            if let Some(rp) = item.get("resolved_path").and_then(|v| v.as_str()) {
                                let norm = normalize_rel(rp);
                                let mode = egress_ctx_for(role, &norm, explicit_set);
                                if let Some(ref acl) = sleep_acl {
                                    if !acl.can_read_vault_path(
                                        self.egress.guard().as_ref(),
                                        &self.egress,
                                        &norm,
                                    ) {
                                        return false;
                                    }
                                }
                                matches!(
                                    self.egress.check_vault_path(&norm, mode),
                                    Ok(EgressDecision::Allow)
                                )
                            } else if let Some(raw) =
                                item.get("raw_target").and_then(|v| v.as_str())
                            {
                                let norm = normalize_rel(raw);
                                if let Some(ref acl) = sleep_acl {
                                    if !acl.can_read_vault_path(
                                        self.egress.guard().as_ref(),
                                        &self.egress,
                                        &norm,
                                    ) {
                                        return false;
                                    }
                                }
                                !matches!(
                                    self.egress
                                        .check_vault_path(&norm, egress_ctx_for(role, &norm, explicit_set)),
                                    Ok(EgressDecision::Deny | EgressDecision::Skip)
                                )
                            } else {
                                true
                            }
                        });
                        dropped += before.saturating_sub(outgoing.len());
                    }
                    if let Some(backlinks) =
                        val.get_mut("backlinks").and_then(|v| v.as_array_mut())
                    {
                        let before = backlinks.len();
                        backlinks.retain(|item| {
                            let Some(sp) = item.get("src_path").and_then(|v| v.as_str()) else {
                                return false;
                            };
                            let norm = normalize_rel(sp);
                            let mode = egress_ctx_for(role, &norm, explicit_set);
                            if let Some(ref acl) = sleep_acl {
                                if !acl.can_read_vault_path(
                                    self.egress.guard().as_ref(),
                                    &self.egress,
                                    &norm,
                                ) {
                                    return false;
                                }
                            }
                            matches!(
                                self.egress.check_vault_path(&norm, mode),
                                Ok(EgressDecision::Allow)
                            )
                        });
                        dropped += before.saturating_sub(backlinks.len());
                    }
                    if let Some(unresolved) =
                        val.get_mut("unresolved").and_then(|v| v.as_array_mut())
                    {
                        let before = unresolved.len();
                        unresolved.retain(|item| {
                            let Some(raw) = item.as_str() else {
                                return false;
                            };
                            let norm = normalize_rel(raw);
                            if let Some(ref acl) = sleep_acl {
                                if !acl.can_read_vault_path(
                                    self.egress.guard().as_ref(),
                                    &self.egress,
                                    &norm,
                                ) {
                                    return false;
                                }
                            }
                            !matches!(
                                self.egress
                                    .check_vault_path(&norm, egress_ctx_for(role, &norm, explicit_set)),
                                Ok(EgressDecision::Deny | EgressDecision::Skip)
                            )
                        });
                        dropped += before.saturating_sub(unresolved.len());
                    }
                    if dropped > 0 {
                        egress_filtered = true;
                        val["egress_skipped_count"] = json!(dropped);
                        summary = format!("链接图谱（已过滤 {dropped} 条受限引用）");
                    } else {
                        summary = "读取链接图谱".to_string();
                    }
                }

                (
                    true,
                    serde_json::to_string(&val).unwrap_or_else(|_| val.to_string()),
                    summary,
                    egress_filtered,
                    created_prop,
                )
            }
            Err(err) => {
                let payload = err.to_payload();
                let filtered = matches!(
                    err,
                    CoreError::AccessDenied(_) | CoreError::EgressDenied(_)
                );
                let json_str = json!({
                    "code": payload.code,
                    "status": payload.status,
                    "message": payload.message
                })
                .to_string();
                (false, json_str, payload.message, filtered, None)
            }
        }
    }
}

fn egress_ctx_for(role: CallerRole, rel: &str, explicit_set: &HashSet<String>) -> EgressContext {
    if role == CallerRole::SleepAgent {
        EgressContext::SleepScheduled
    } else if explicit_set.contains(rel) {
        EgressContext::InteractiveExplicit
    } else {
        EgressContext::InteractiveAuto
    }
}

fn filter_tree_entries_for_egress(
    entries: &mut Vec<Value>,
    egress: &EgressPolicy,
    role: CallerRole,
    explicit_set: &HashSet<String>,
    sleep_acl: Option<&SleepAcl>,
) -> usize {
    let mut dropped = 0usize;
    let mut kept = Vec::with_capacity(entries.len());
    for mut entry in entries.drain(..) {
        let Some(raw_path) = entry.get("path").and_then(|v| v.as_str()).map(str::to_string) else {
            dropped += 1;
            continue;
        };
        let norm = normalize_rel(&raw_path);
        let kind = entry
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or("file")
            .to_string();

        if kind == "dir" {
            let dir_decision = egress
                .check_vault_path(&norm, egress_ctx_for(role, &norm, explicit_set))
                .unwrap_or(EgressDecision::Deny);
            if dir_decision == EgressDecision::Deny {
                dropped += 1;
                continue;
            }
            let dir_allowed_for_sleep = sleep_acl.map_or(true, |acl| {
                acl.can_read_vault_path(egress.guard().as_ref(), egress, &norm)
            });
            if let Some(children) = entry.get_mut("children").and_then(|v| v.as_array_mut()) {
                dropped +=
                    filter_tree_entries_for_egress(children, egress, role, explicit_set, sleep_acl);
                if (dir_decision == EgressDecision::Skip || !dir_allowed_for_sleep)
                    && children.is_empty()
                {
                    dropped += 1;
                    continue;
                }
            } else if dir_decision == EgressDecision::Skip || !dir_allowed_for_sleep {
                dropped += 1;
                continue;
            }
            kept.push(entry);
        } else {
            let decision = egress
                .check_vault_path(&norm, egress_ctx_for(role, &norm, explicit_set))
                .unwrap_or(EgressDecision::Deny);
            let file_allowed_for_sleep = sleep_acl.map_or(true, |acl| {
                acl.can_read_vault_path(egress.guard().as_ref(), egress, &norm)
            });
            if decision == EgressDecision::Allow && file_allowed_for_sleep {
                kept.push(entry);
            } else {
                dropped += 1;
            }
        }
    }
    *entries = kept;
    dropped
}

fn sanitize_session_id(raw: &str) -> CoreResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(format!("sess-{}", &Uuid::new_v4().simple().to_string()[..12]));
    }
    if trimmed.len() > 64
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(CoreError::InvalidInput(format!(
            "invalid session_id: {trimmed}"
        )));
    }
    Ok(trimmed.to_string())
}

fn normalize_rel(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('@')
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
