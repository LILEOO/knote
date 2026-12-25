use std::collections::BTreeMap;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use similar::TextDiff;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallerRole {
    HumanUI,
    InteractiveAgent,
    SleepAgent,
}

impl CallerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            CallerRole::HumanUI => "human_ui",
            CallerRole::InteractiveAgent => "interactive_agent",
            CallerRole::SleepAgent => "sleep_agent",
        }
    }
}

impl FromStr for CallerRole {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "human" | "human_ui" | "ui" => Ok(CallerRole::HumanUI),
            "agent" | "interactive" | "interactive_agent" | "cli" | "mcp" => {
                Ok(CallerRole::InteractiveAgent)
            }
            "sleep" | "sleep_agent" => Ok(CallerRole::SleepAgent),
            other => Err(format!("unknown caller role: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    Approved,
    Rejected,
}

impl FromStr for ProposalStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pending" => Ok(ProposalStatus::Pending),
            "approved" => Ok(ProposalStatus::Approved),
            "rejected" => Ok(ProposalStatus::Rejected),
            other => Err(format!("unknown proposal status: {other}")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditFileOp {
    pub path: String,
    pub base_sha256: String,
    pub new_content: String,
    #[serde(default)]
    pub unified_diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryPatch {
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryEntry {
    pub canonical: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryFile {
    #[serde(default)]
    pub entries: Vec<GlossaryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectBindingEntry {
    pub repo_path: PathBuf,
    #[serde(default)]
    pub allow_source_egress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wiki_page: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectsFile {
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectBindingEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalOp {
    EditFile {
        path: String,
        base_sha256: String,
        new_content: String,
        #[serde(default)]
        unified_diff: String,
    },
    CreateFile {
        path: String,
        content: String,
    },
    MoveAndRelink {
        from: String,
        to: String,
        #[serde(default)]
        companion_audio_moves: Vec<(String, String)>,
        #[serde(default)]
        relink_edits: Vec<EditFileOp>,
    },
    GlossaryMerge {
        #[serde(default)]
        base_sha256: String,
        entries: Vec<GlossaryPatch>,
    },
    ProjectBind {
        #[serde(default)]
        base_sha256: Option<String>,
        project_id: String,
        repo_path: PathBuf,
        #[serde(default)]
        allow_source_egress: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposalWarning {
    ProtectedBacklinkWarning {
        path: String,
        line: usize,
        raw_target: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceRef {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Proposal {
    pub id: String,
    pub title: String,
    pub rationale: String,
    pub created_by: CallerRole,
    pub status: ProposalStatus,
    pub ops: Vec<ProposalOp>,
    #[serde(default)]
    pub source_refs: Vec<SourceRef>,
    #[serde(default)]
    pub warnings: Vec<ProposalWarning>,
    #[serde(default)]
    pub move_locks: BTreeMap<String, String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution_reason: Option<String>,
    #[serde(default)]
    pub applied_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateProposalReq {
    pub title: String,
    pub rationale: String,
    pub ops: Vec<ProposalOp>,
    #[serde(default)]
    pub source_refs: Vec<SourceRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApproveResult {
    pub proposal: Proposal,
    pub applied_paths: Vec<String>,
}

pub fn compute_unified_diff(path: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}
