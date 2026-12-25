use std::collections::HashSet;
use std::fs;
use std::sync::Arc;

use unicode_normalization::UnicodeNormalization;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::proposal::types::{GlossaryEntry, GlossaryFile, GlossaryPatch};
use crate::vault::service::sha256_hex;

pub const GLOSSARY_REL_PATH: &str = ".agent-kb/glossary.yaml";

#[derive(Debug, Clone)]
pub struct GlossaryService {
    guard: Arc<PathGuard>,
}

impl GlossaryService {
    pub fn new(guard: Arc<PathGuard>) -> Self {
        Self { guard }
    }

    pub fn load_file(&self) -> CoreResult<(GlossaryFile, Option<String>)> {
        let abs = self
            .guard
            .resolve_vault_path(GLOSSARY_REL_PATH, AccessMode::Read)?;
        match fs::read(&abs) {
            Ok(bytes) => {
                let sha = sha256_hex(&bytes);
                let doc = parse_glossary_yaml(&bytes)?;
                Ok((doc, Some(sha)))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok((GlossaryFile::default(), None))
            }
            Err(e) => Err(CoreError::Io(e)),
        }
    }

    /// Lists glossary entries; when `project_id` is supplied, returns global entries
    /// (`project_id: None`) plus entries scoped to that project.
    pub fn list(&self, project_id: Option<&str>) -> CoreResult<Vec<GlossaryEntry>> {
        let (doc, _) = self.load_file()?;
        let filter_key = project_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(norm_key);

        Ok(match filter_key {
            None => doc.entries,
            Some(ref key) => doc
                .entries
                .into_iter()
                .filter(|e| match e.project_id.as_deref() {
                    None => true,
                    Some(pid) if pid.trim().is_empty() => true,
                    Some(pid) => norm_key(pid) == *key,
                })
                .collect(),
        })
    }

    /// Finds every glossary entry whose canonical term or alias appears inside `text`
    /// (enforcing ASCII alphanumeric word boundaries for ASCII terms/aliases).
    pub fn lookup(&self, text: &str) -> CoreResult<Vec<GlossaryEntry>> {
        let haystack = normalize_nfc(text);
        if haystack.is_empty() {
            return Ok(Vec::new());
        }
        let (doc, _) = self.load_file()?;
        let mut matched = Vec::new();
        for entry in doc.entries {
            let hit_canon = find_term_match(&haystack, &entry.canonical).is_some();
            let hit_alias = entry
                .aliases
                .iter()
                .any(|alias| find_term_match(&haystack, alias).is_some());
            if hit_canon || hit_alias {
                matched.push(entry);
            }
        }
        Ok(matched)
    }

    /// Expands a search query bidirectionally using glossary canonical terms and aliases
    /// (e.g. `"星尘"` -> `["星辰"]`, `"java"` -> `["Jira"]`), enforcing ASCII word boundaries
    /// so `"javascript"` does not spuriously expand via `java -> Jira`.
    pub fn expand_search_terms(&self, query: &str) -> CoreResult<Vec<String>> {
        let trimmed = normalize_nfc(query);
        let q_key = norm_key(&trimmed);
        if q_key.is_empty() {
            return Ok(Vec::new());
        }

        let (doc, _) = self.load_file()?;
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        seen.insert(q_key.clone());

        let mut push_unique = |candidate: &str| {
            let c = candidate.trim();
            if c.is_empty() {
                return;
            }
            let ck = norm_key(c);
            if seen.insert(ck) {
                out.push(c.to_string());
            }
        };

        for entry in &doc.entries {
            let canon = normalize_nfc(&entry.canonical);
            let canon_key = norm_key(&canon);
            if canon_key.is_empty() {
                continue;
            }

            let query_eq_canon = q_key == canon_key;
            let matched_alias = entry
                .aliases
                .iter()
                .map(|a| normalize_nfc(a))
                .filter(|a| !a.is_empty())
                .find(|a| {
                    let ak = norm_key(a);
                    q_key == ak || find_term_match(&trimmed, a).is_some()
                });

            if query_eq_canon || find_term_match(&trimmed, &canon).is_some() {
                for alias in &entry.aliases {
                    let clean_alias = normalize_nfc(alias);
                    push_unique(&clean_alias);
                    if !query_eq_canon {
                        if let Some(replaced) = replace_term_with_boundary(&trimmed, &canon, &clean_alias) {
                            push_unique(&replaced);
                        }
                    }
                }
            }

            if let Some(alias) = matched_alias {
                push_unique(&canon);
                if q_key != norm_key(&alias) {
                    if let Some(replaced) = replace_term_with_boundary(&trimmed, &alias, &canon) {
                        push_unique(&replaced);
                    }
                }
                for other_alias in &entry.aliases {
                    if norm_key(other_alias) != norm_key(&alias) {
                        push_unique(other_alias);
                    }
                }
            }
        }

        Ok(out)
    }
}

pub(crate) fn parse_glossary_yaml(existing: &[u8]) -> CoreResult<GlossaryFile> {
    if existing.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(GlossaryFile::default());
    }
    serde_yaml::from_slice(existing)
        .map_err(|e| CoreError::InvalidInput(format!("invalid glossary.yaml: {e}")))
}

/// Canonical merge implementation shared by `ProposalService` (`ProposalOp::GlossaryMerge`)
/// and `GlossaryService` so `.agent-kb/glossary.yaml` never drifts in schema.
pub(crate) fn merge_glossary_yaml(
    existing: &[u8],
    patches: &[GlossaryPatch],
) -> CoreResult<Vec<u8>> {
    let mut doc = parse_glossary_yaml(existing)?;

    for patch in patches {
        let canonical = patch.canonical.trim();
        if canonical.is_empty() {
            return Err(CoreError::InvalidInput(
                "glossary canonical term must not be empty".into(),
            ));
        }
        let key = norm_key(canonical);
        if let Some(existing_entry) = doc
            .entries
            .iter_mut()
            .find(|e| norm_key(&e.canonical) == key)
        {
            for alias in &patch.aliases {
                let a = alias.trim();
                if !a.is_empty()
                    && !existing_entry
                        .aliases
                        .iter()
                        .any(|cur| norm_key(cur) == norm_key(a))
                {
                    existing_entry.aliases.push(a.to_string());
                }
            }
            if let Some(ref desc) = patch.description {
                existing_entry.description = Some(desc.clone());
            }
        } else {
            let mut aliases = Vec::new();
            for alias in &patch.aliases {
                let a = alias.trim();
                if !a.is_empty() && !aliases.iter().any(|cur: &String| norm_key(cur) == norm_key(a))
                {
                    aliases.push(a.to_string());
                }
            }
            doc.entries.push(GlossaryEntry {
                canonical: canonical.to_string(),
                aliases,
                description: patch.description.clone(),
                project_id: None,
                kind: None,
            });
        }
    }

    let yaml = serde_yaml::to_string(&doc)
        .map_err(|e| CoreError::Internal(format!("failed to serialize glossary.yaml: {e}")))?;
    Ok(yaml.into_bytes())
}

fn normalize_nfc(s: &str) -> String {
    s.trim().nfc().collect()
}

fn norm_key(s: &str) -> String {
    s.trim().nfc().flat_map(char::to_lowercase).collect()
}

/// Finds the first match of `needle` inside `haystack` (case-insensitive on ASCII and Unicode chars),
/// enforcing ASCII alphanumeric word boundaries whenever `needle` starts or ends with an ASCII
/// alphanumeric character (so `"java"` matches `"java 报错"` and `"my-java"`, NOT `"javascript"`),
/// while keeping substring matching for CJK terms (so `"星尘"` matches `"星尘大会"`).
fn find_term_match(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let n_norm = normalize_nfc(needle);
    if n_norm.is_empty() {
        return None;
    }
    let n_chars: Vec<char> = n_norm.chars().collect();
    let first_ascii_alnum = n_chars.first().is_some_and(char::is_ascii_alphanumeric);
    let last_ascii_alnum = n_chars.last().is_some_and(char::is_ascii_alphanumeric);

    let h_indices: Vec<(usize, char)> = haystack.char_indices().collect();
    if h_indices.len() < n_chars.len() {
        return None;
    }

    let chars_match = |a: char, b: char| -> bool {
        if a.is_ascii() && b.is_ascii() {
            a.eq_ignore_ascii_case(&b)
        } else {
            a.to_lowercase().eq(b.to_lowercase())
        }
    };

    'outer: for start in 0..=(h_indices.len() - n_chars.len()) {
        for offset in 0..n_chars.len() {
            if !chars_match(h_indices[start + offset].1, n_chars[offset]) {
                continue 'outer;
            }
        }
        if first_ascii_alnum && start > 0 && h_indices[start - 1].1.is_ascii_alphanumeric() {
            continue;
        }
        let end_idx = start + n_chars.len();
        if last_ascii_alnum && end_idx < h_indices.len() && h_indices[end_idx].1.is_ascii_alphanumeric() {
            continue;
        }
        let byte_start = h_indices[start].0;
        let byte_end = if end_idx < h_indices.len() {
            h_indices[end_idx].0
        } else {
            haystack.len()
        };
        return Some((byte_start, byte_end));
    }
    None
}

pub(crate) fn replace_all_with_boundary(
    input: &str,
    needle: &str,
    replacement: &str,
) -> (String, usize) {
    let n_norm = normalize_nfc(needle);
    if n_norm.is_empty() {
        return (input.to_string(), 0);
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    let mut count = 0usize;
    while let Some((start, end)) = find_term_match(rest, &n_norm) {
        out.push_str(&rest[..start]);
        out.push_str(replacement);
        rest = &rest[end..];
        count += 1;
    }
    if count == 0 {
        return (input.to_string(), 0);
    }
    out.push_str(rest);
    (out, count)
}

pub(crate) fn count_term_matches(input: &str, needle: &str) -> usize {
    let n_norm = normalize_nfc(needle);
    if n_norm.is_empty() {
        return 0;
    }
    let mut rest = input;
    let mut count = 0usize;
    while let Some((_start, end)) = find_term_match(rest, &n_norm) {
        rest = &rest[end..];
        count += 1;
    }
    count
}

fn replace_term_with_boundary(input: &str, needle: &str, replacement: &str) -> Option<String> {
    let (start, end) = find_term_match(input, needle)?;
    let mut out = String::with_capacity(input.len() + replacement.len());
    out.push_str(&input[..start]);
    out.push_str(replacement);
    out.push_str(&input[end..]);
    Some(out)
}
