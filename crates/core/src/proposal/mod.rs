pub mod service;
pub mod types;

pub use service::ProposalService;
pub use types::{
    ApproveResult, CallerRole, CreateProposalReq, EditFileOp, GlossaryEntry, GlossaryFile,
    GlossaryPatch, ProjectBindingEntry, ProjectsFile, Proposal, ProposalOp, ProposalStatus,
    ProposalWarning, SourceRef,
};
