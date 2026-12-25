use std::sync::RwLock;

use crate::policy::path_guard::normalize_segment_key;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedRepoRef {
    pub space_id: String,
    pub repo_id: String,
    pub root_rel: String,
    pub allow_source_egress: bool,
}

/// Shared, thread-safe index of embedded code repositories inside the Vault.
/// Kept under `project/` with zero dependency on `ProjectRegistry` so `VaultService`,
/// `MarkdownGraphEngine`, `EgressPolicy`, and `ProposalService` can check boundaries
/// without circular dependencies.
pub struct EmbeddedRepoIndex {
    entries: RwLock<Vec<EmbeddedRepoRef>>,
}

impl Default for EmbeddedRepoIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl EmbeddedRepoIndex {
    pub fn new() -> Self {
        Self {
            entries: RwLock::new(Vec::new()),
        }
    }

    pub fn is_in_embedded_repo(&self, rel: &str) -> Option<EmbeddedRepoRef> {
        let target_key = normalize_rel_key(rel);
        if target_key.is_empty() {
            return None;
        }

        let guard = self.entries.read().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .filter_map(|entry| {
                let root_key = normalize_rel_key(&entry.root_rel);
                if root_key.is_empty() {
                    return None;
                }
                let matches = target_key == root_key
                    || target_key
                        .strip_prefix(&root_key)
                        .is_some_and(|rest| rest.starts_with('/'));
                matches.then(|| (root_key.len(), entry.clone()))
            })
            .max_by_key(|(len, _)| *len)
            .map(|(_, entry)| entry)
    }

    pub fn is_embedded_repo_path(&self, rel: &str) -> bool {
        self.is_in_embedded_repo(rel).is_some()
    }

    pub fn replace_entries(&self, entries: Vec<EmbeddedRepoRef>) {
        let mut guard = self.entries.write().unwrap_or_else(|e| e.into_inner());
        *guard = entries;
    }

    pub fn replace_roots(&self, roots: Vec<String>) {
        let entries = roots
            .into_iter()
            .filter(|r| !r.trim().is_empty())
            .map(|root_rel| EmbeddedRepoRef {
                space_id: String::new(),
                repo_id: String::new(),
                root_rel,
                allow_source_egress: false,
            })
            .collect();
        self.replace_entries(entries);
    }

    pub fn snapshot(&self) -> Vec<EmbeddedRepoRef> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

fn normalize_rel_key(rel: &str) -> String {
    rel.replace('\\', "/")
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .map(normalize_segment_key)
        .collect::<Vec<_>>()
        .join("/")
}
