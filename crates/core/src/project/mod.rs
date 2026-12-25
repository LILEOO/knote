pub mod embedded_index;
pub mod glossary;
pub mod registry;

pub use embedded_index::{EmbeddedRepoIndex, EmbeddedRepoRef};
pub use glossary::{GlossaryService, GLOSSARY_REL_PATH};
pub use registry::{
    BindRepoReq, GitCommitSummary, GitSummary, ProjectManifest, ProjectRegistry, RepoFileContent,
    RepoManifest, RepoStatus, RepoTreeEntry, SpaceDirStatus, UpsertProjectBindingReq,
    UpsertSpaceReq, PROJECTS_REL_PATH,
};
