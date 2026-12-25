use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::llm::LlmToolDef;
use crate::proposal::types::CallerRole;
use crate::CoreApp;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

/// Canonical schema catalog shared by MCP `tools/list` and built-in `AgentRuntime`.
pub fn tool_definitions() -> Vec<ToolDefinition> {
    vec![
        def(
            "vault.list_tree",
            "List Vault directories and files (omits hard-deny zones).",
            json!({
                "type": "object",
                "properties": {
                    "dir": { "type": "string", "description": "Optional vault-relative directory path." }
                }
            }),
        ),
        def(
            "vault.read_note",
            "Read a UTF-8 Markdown note inside the Vault (returns path, content, sha256, readonly_protected).",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Vault-relative note path." }
                },
                "required": ["path"]
            }),
        ),
        def(
            "vault.search",
            "Search Vault notes using lexical (SQLite FTS5 + glossary), semantic (memsearch), or hybrid mode.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "mode": { "type": "string", "enum": ["lexical", "semantic", "hybrid"] },
                    "scope": { "type": "string" },
                    "synonyms": { "type": "array", "items": { "type": "string" } },
                    "top_k": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "required": ["query"]
            }),
        ),
        def(
            "vault.get_links",
            "Get outgoing wikilinks, backlinks, and unresolved links for a note.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" }
                },
                "required": ["path"]
            }),
        ),
        def(
            "vault.resolve_link",
            "Resolve a [[wikilink]] target to a vault-relative note path.",
            json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string" },
                    "from": { "type": "string" }
                },
                "required": ["target"]
            }),
        ),
        def(
            "vault.create_note",
            "Create a new note in a non-wiki, non-protected project directory (never overwrites existing files).",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        ),
        def(
            "vault.write_note_human",
            "HumanUI-only direct note write (denied for InteractiveAgent / MCP / SleepAgent).",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" },
                    "expected_sha256": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        ),
        def(
            "project.list",
            "List project spaces configured in .agent-kb/projects.yaml and discovered from Vault root.",
            json!({ "type": "object", "properties": {} }),
        ),
        def(
            "project.get",
            "Get manifest details for a single project space.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
        ),
        def(
            "project.git_summary",
            "Read read-only Git branch and commit metadata for a bound external or embedded repository.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "repo_id": { "type": "string", "description": "Optional repository ID inside the space." },
                    "since": { "type": "string" }
                },
                "required": ["id"]
            }),
        ),
        def(
            "project.list_repo_tree",
            "List read-only directory entries of a bound external or embedded repository (metadata_only allowed, respects .gitignore).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "repo_id": { "type": "string", "description": "Optional repository ID inside the space." },
                    "dir": { "type": "string" }
                },
                "required": ["id"]
            }),
        ),
        def(
            "project.read_repo_file",
            "Read source file contents from a bound external or embedded repository (requires allow_source_egress: true).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "repo_id": { "type": "string", "description": "Optional repository ID inside the space." },
                    "path": { "type": "string" }
                },
                "required": ["id", "path"]
            }),
        ),
        def(
            "project.upsert_binding",
            "HumanUI-only external repository binding (denied for Agent/MCP; use proposal.create with kind='project_bind').",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "repo_path": { "type": "string" },
                    "allow_source_egress": { "type": "boolean" }
                },
                "required": ["project_id", "repo_path"]
            }),
        ),
        def(
            "glossary.list",
            "List terminology and speaker aliases from .agent-kb/glossary.yaml.",
            json!({
                "type": "object",
                "properties": { "project_id": { "type": "string" } }
            }),
        ),
        def(
            "glossary.lookup",
            "Match glossary entries against input text using safe word boundaries.",
            json!({
                "type": "object",
                "properties": { "text": { "type": "string" } },
                "required": ["text"]
            }),
        ),
        def(
            "capture.import_transcript",
            "Clean a Doubao/Yuanbao transcript into one clean Markdown note in the target project (raw cached 7 days locally).",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "raw_text": { "type": "string" },
                    "title": { "type": "string" },
                    "apply_glossary": { "type": "boolean" }
                },
                "required": ["project_id", "raw_text"]
            }),
        ),
        def(
            "capture.recording_status",
            "Get active recording state and configured BYOK ASR providers.",
            json!({ "type": "object", "properties": {} }),
        ),
        def(
            "capture.recording_start",
            "Start dual-track Core Audio recording inside Knote.app.",
            json!({
                "type": "object",
                "properties": {
                    "project_id": { "type": "string" },
                    "mode": { "type": "string", "enum": ["both", "mic", "system"] }
                },
                "required": ["project_id"]
            }),
        ),
        def(
            "capture.recording_stop",
            "Stop active recording, flush audio file, and start BYOK ASR transcription.",
            json!({
                "type": "object",
                "properties": {
                    "session_id": { "type": "string" },
                    "provider": { "type": "string" }
                },
                "required": ["session_id"]
            }),
        ),
        def(
            "capture.transcribe_audio",
            "Transcribe an existing audio file inside the Vault using local silence slicing + BYOK ASR.",
            json!({
                "type": "object",
                "properties": {
                    "audio_rel_path": { "type": "string" },
                    "provider": { "type": "string" }
                },
                "required": ["audio_rel_path"]
            }),
        ),
        def(
            "proposal.list",
            "List typed multi-op proposals filtered by optional status.",
            json!({
                "type": "object",
                "properties": { "status": { "type": "string", "enum": ["pending", "approved", "rejected"] } }
            }),
        ),
        def(
            "proposal.get",
            "Get a single proposal by ID.",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
        ),
        def(
            "proposal.create",
            "Create an atomic multi-op proposal (edit_file, create_file, move_and_relink, glossary_merge, project_bind) for human Diff review.",
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "rationale": { "type": "string" },
                    "ops": {
                        "type": "array",
                        "description": "List of ProposalOp objects with `kind` = edit_file | create_file | move_and_relink | glossary_merge | project_bind.",
                        "items": { "type": "object" }
                    },
                    "source_refs": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" },
                                "line": { "type": "integer" },
                                "excerpt": { "type": "string" }
                            },
                            "required": ["path"]
                        }
                    }
                },
                "required": ["title", "rationale", "ops"]
            }),
        ),
        def(
            "proposal.approve",
            "HumanUI-only atomic proposal approval (denied for Agent/MCP/SleepAgent).",
            json!({
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            }),
        ),
        def(
            "proposal.reject",
            "HumanUI-only proposal rejection (denied for Agent/MCP/SleepAgent).",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "required": ["id"]
            }),
        ),
        def(
            "memory.index_status",
            "Get shadow FTS5 and optional memsearch semantic sidecar health status.",
            json!({ "type": "object", "properties": {} }),
        ),
        def(
            "memory.reindex",
            "Rebuild SQLite FTS5 shadow index and optional whitelisted memsearch index.",
            json!({
                "type": "object",
                "properties": { "force": { "type": "boolean" } }
            }),
        ),
        def(
            "memory.sleep_run",
            "Trigger incremental Sleep Consolidation (strictly outputs proposals under SleepAgent role).",
            json!({
                "type": "object",
                "properties": {
                    "scope": { "type": "string" },
                    "dry_run": { "type": "boolean" }
                }
            }),
        ),
    ]
}

pub fn llm_tool_defs_for_role(role: CallerRole) -> Vec<LlmToolDef> {
    tool_definitions()
        .into_iter()
        .filter(|d| match role {
            CallerRole::SleepAgent => matches!(
                d.name.as_str(),
                "vault.list_tree"
                    | "vault.read_note"
                    | "vault.search"
                    | "vault.get_links"
                    | "project.list"
                    | "project.get"
                    | "project.git_summary"
                    | "project.list_repo_tree"
                    | "glossary.list"
                    | "glossary.lookup"
                    | "proposal.list"
                    | "proposal.create"
            ),
            CallerRole::InteractiveAgent => !matches!(
                d.name.as_str(),
                "vault.write_note_human"
                    | "project.upsert_binding"
                    | "proposal.approve"
                    | "proposal.reject"
            ),
            CallerRole::HumanUI => true,
        })
        .map(|d| LlmToolDef {
            name: d.name,
            description: d.description,
            parameters: d.input_schema,
        })
        .collect()
}

fn def(name: &str, description: &str, input_schema: Value) -> ToolDefinition {
    ToolDefinition {
        name: name.to_string(),
        description: description.to_string(),
        input_schema,
    }
}

/// Processes a single MCP JSON-RPC 2.0 request strictly under `CallerRole::InteractiveAgent`.
/// Returns `None` for notifications (requests without `id`).
pub async fn handle_mcp_request(app: &CoreApp, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC notifications omit `id` and expect no reply.
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Value::Null);

    let response = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "knote-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
        "ping" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": tool_definitions()
            }
        }),
        "tools/call" => {
            let Some(tool_name) = params.get("name").and_then(|v| v.as_str()) else {
                return Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": { "code": -32602, "message": "tools/call missing 'name'" }
                }));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            // Strictly lock MCP execution to InteractiveAgent; never escalate to HumanUI.
            match app
                .tools()
                .dispatch_async(CallerRole::InteractiveAgent, tool_name, arguments)
                .await
            {
                Ok(val) => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "content": [{
                            "type": "text",
                            "text": serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                        }],
                        "isError": false
                    }
                }),
                Err(err) => {
                    let payload = err.to_payload();
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{
                                "type": "text",
                                "text": serde_json::to_string_pretty(&json!({
                                    "code": payload.code,
                                    "status": payload.status,
                                    "message": payload.message
                                })).unwrap_or_else(|_| payload.message)
                            }],
                            "isError": true
                        }
                    })
                }
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {other}")
            }
        }),
    };

    Some(response)
}
