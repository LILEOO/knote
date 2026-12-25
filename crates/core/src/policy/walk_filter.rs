use std::path::Path;

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::policy::path_guard::{normalize_segment_key, DEFAULT_HARD_DENY_NAMES};

pub const HEAVY_BUILD_DIRS: &[&str] = &[
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".nuxt",
    ".turbo",
    ".svelte-kit",
    ".gradle",
    "Pods",
    "DerivedData",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkPurpose {
    SidebarTree,
    IndexAndSleep,
}

pub struct VaultWalkFilter;

impl VaultWalkFilter {
    /// Determines whether a single directory or file entry name should be skipped during traversal.
    ///
    /// - Hard-deny names (`秘钥存储`, `.git`, `.vault-meta`, `.obsidian`), `.agent-kb`, `.DS_Store`,
    ///   and `.knote.tmp.*` are always skipped for both purposes.
    /// - Heavy build/dependency directories (`node_modules`, `target`, `.venv`, etc.) are always skipped.
    /// - Other dot-prefixed entries (e.g. `.omx`, `.claude`, `.vscode`) are controlled by `show_dotfiles`
    ///   ONLY for `WalkPurpose::SidebarTree`; `WalkPurpose::IndexAndSleep` ALWAYS skips them.
    pub fn should_skip_entry(
        name: &str,
        is_dir: bool,
        purpose: WalkPurpose,
        show_dotfiles: bool,
    ) -> bool {
        if name.is_empty() || name == ".DS_Store" || name.starts_with(".knote.tmp.") {
            return true;
        }

        let norm = normalize_segment_key(name);
        if norm == ".agent-kb"
            || DEFAULT_HARD_DENY_NAMES
                .iter()
                .any(|deny| norm == normalize_segment_key(deny))
        {
            return true;
        }

        if is_dir && is_heavy_build_dir_key(&norm) {
            return true;
        }

        if name.starts_with('.') {
            return match purpose {
                WalkPurpose::SidebarTree => !show_dotfiles,
                WalkPurpose::IndexAndSleep => true,
            };
        }

        false
    }

    /// Checks every segment in a Vault-relative path against `should_skip_entry`.
    /// Intermediate segments are always treated as directories.
    pub fn should_skip_rel_path(
        rel: &str,
        is_dir: bool,
        purpose: WalkPurpose,
        show_dotfiles: bool,
    ) -> bool {
        let normalized = rel.replace('\\', "/");
        let segments: Vec<&str> = normalized
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .collect();
        for (idx, seg) in segments.iter().enumerate() {
            let seg_is_dir = is_dir || idx + 1 < segments.len();
            if Self::should_skip_entry(seg, seg_is_dir, purpose, show_dotfiles) {
                return true;
            }
        }
        false
    }

    /// Builds a `.gitignore` matcher anchored at `repo_root` using the `ignore` crate.
    /// Returns `None` if no `.gitignore` file exists or building fails.
    pub fn build_gitignore_matcher(repo_root: &Path) -> Option<Gitignore> {
        let gitignore_path = repo_root.join(".gitignore");
        if !gitignore_path.is_file() {
            return None;
        }
        let mut builder = GitignoreBuilder::new(repo_root);
        let _ = builder.add(gitignore_path);
        builder.build().ok()
    }
}

fn is_heavy_build_dir_key(norm_segment: &str) -> bool {
    HEAVY_BUILD_DIRS
        .iter()
        .any(|d| norm_segment == normalize_segment_key(d))
}
