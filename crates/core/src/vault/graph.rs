use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, UNIX_EPOCH};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use unicode_normalization::UnicodeNormalization;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::policy::walk_filter::{VaultWalkFilter, WalkPurpose};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::proposal::types::CallerRole;
use crate::server::uds::CoreEvent;
use crate::vault::frontmatter::parse_frontmatter;
use crate::vault::service::sha256_hex;

pub type EventSender = broadcast::Sender<CoreEvent>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexStats {
    pub indexed_files: usize,
    pub skipped_invalid_utf8: usize,
    pub skipped_denied: usize,
    pub total_links: usize,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub path: String,
    pub title: String,
    pub snippet: String,
    pub score: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkRef {
    pub src_path: String,
    pub raw_target: String,
    pub resolved_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    pub embed: bool,
    pub line: usize,
    pub readonly_protected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkGraph {
    pub outgoing: Vec<LinkRef>,
    pub backlinks: Vec<LinkRef>,
    pub unresolved: Vec<String>,
}

#[derive(Debug, Clone)]
struct ParsedLink {
    raw_target: String,
    target_key: String,
    alias: Option<String>,
    embed: bool,
    line: usize,
}

pub struct WatcherHandle {
    stop: Arc<AtomicBool>,
    _watcher: RecommendedWatcher,
    worker: Option<JoinHandle<()>>,
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub struct MarkdownGraphEngine {
    guard: Arc<PathGuard>,
    conn: Mutex<Connection>,
    embedded_index: Option<Arc<EmbeddedRepoIndex>>,
}

impl MarkdownGraphEngine {
    pub fn open(shadow_db_path: &Path, guard: Arc<PathGuard>) -> CoreResult<Self> {
        if let Some(parent) = shadow_db_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(shadow_db_path).map_err(sqlite_err)?;
        init_schema(&conn)?;
        Ok(Self {
            guard,
            conn: Mutex::new(conn),
            embedded_index: None,
        })
    }

    pub fn open_in_memory(guard: Arc<PathGuard>) -> CoreResult<Self> {
        let conn = Connection::open_in_memory().map_err(sqlite_err)?;
        init_schema(&conn)?;
        Ok(Self {
            guard,
            conn: Mutex::new(conn),
            embedded_index: None,
        })
    }

    pub fn with_embedded_index(mut self, embedded_index: Arc<EmbeddedRepoIndex>) -> Self {
        self.embedded_index = Some(embedded_index);
        self
    }

    fn is_embedded(&self, rel: &str) -> bool {
        self.embedded_index
            .as_ref()
            .is_some_and(|idx| idx.is_embedded_repo_path(rel))
    }

    pub fn guard(&self) -> &Arc<PathGuard> {
        &self.guard
    }

    pub fn full_reindex(&self) -> CoreResult<IndexStats> {
        let start = Instant::now();
        let mut skipped_invalid_utf8 = 0usize;
        let mut skipped_denied = 0usize;
        let mut notes: Vec<ScannedNote> = Vec::new();
        let mut assets: Vec<String> = Vec::new();
        let mut visited_dirs: HashSet<PathBuf> = HashSet::new();

        self.walk_for_index(
            self.guard.vault_root(),
            &mut visited_dirs,
            &mut notes,
            &mut assets,
            &mut skipped_invalid_utf8,
            &mut skipped_denied,
        );

        let all_targets: Vec<String> = notes
            .iter()
            .map(|n| n.path.clone())
            .chain(assets.iter().cloned())
            .collect();
        let resolver = TargetResolver::build(&all_targets);

        let mut total_links = 0usize;
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        tx.execute("DELETE FROM links", []).map_err(sqlite_err)?;
        tx.execute("DELETE FROM notes_trigram", [])
            .map_err(sqlite_err)?;
        tx.execute("DELETE FROM notes_cjk", []).map_err(sqlite_err)?;
        tx.execute("DELETE FROM files", []).map_err(sqlite_err)?;
        tx.execute("DELETE FROM assets", []).map_err(sqlite_err)?;

        {
            let mut insert_file = tx
                .prepare(
                    "INSERT INTO files(path, title, stem, sha256, mtime_ms, content)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                )
                .map_err(sqlite_err)?;
            let mut insert_trigram = tx
                .prepare(
                    "INSERT INTO notes_trigram(path, title, body) VALUES(?1, ?2, ?3)",
                )
                .map_err(sqlite_err)?;
            let mut insert_cjk = tx
                .prepare("INSERT INTO notes_cjk(path, title, body) VALUES(?1, ?2, ?3)")
                .map_err(sqlite_err)?;
            let mut insert_link = tx
                .prepare(
                    "INSERT INTO links(src_path, raw_target, target_key, resolved_path, alias, embed, line)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                )
                .map_err(sqlite_err)?;

            for note in &notes {
                insert_file
                    .execute(params![
                        note.path,
                        note.title,
                        note.stem,
                        note.sha256,
                        note.mtime_ms,
                        note.content
                    ])
                    .map_err(sqlite_err)?;
                insert_trigram
                    .execute(params![note.path, note.title, note.body])
                    .map_err(sqlite_err)?;
                insert_cjk
                    .execute(params![
                        note.path,
                        space_cjk_for_fts(&note.title),
                        space_cjk_for_fts(&note.body)
                    ])
                    .map_err(sqlite_err)?;

                for link in &note.links {
                    let resolved = if link.target_key.is_empty() {
                        None
                    } else {
                        resolver.resolve(&link.target_key, Some(&note.path))
                    };
                    insert_link
                        .execute(params![
                            note.path,
                            link.raw_target,
                            link.target_key,
                            resolved,
                            link.alias,
                            if link.embed { 1i64 } else { 0i64 },
                            link.line as i64
                        ])
                        .map_err(sqlite_err)?;
                    total_links += 1;
                }
            }

            let mut insert_asset = tx
                .prepare("INSERT INTO assets(path, name) VALUES(?1, ?2)")
                .map_err(sqlite_err)?;
            for asset in &assets {
                let name = Path::new(asset)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| asset.clone());
                insert_asset
                    .execute(params![asset, name])
                    .map_err(sqlite_err)?;
            }
        }

        tx.commit().map_err(sqlite_err)?;

        Ok(IndexStats {
            indexed_files: notes.len(),
            skipped_invalid_utf8,
            skipped_denied,
            total_links,
            duration_ms: start.elapsed().as_millis() as u64,
        })
    }

    pub fn index_file(&self, rel_path: &str) -> CoreResult<bool> {
        let abs_path = self.guard.resolve_vault_path(rel_path, AccessMode::Read)?;
        if !abs_path.exists() {
            return self.remove_path_or_prefix(rel_path);
        }
        if abs_path.is_dir() {
            return self.index_dir(&abs_path);
        }
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if VaultWalkFilter::should_skip_rel_path(
            &canonical_rel,
            false,
            WalkPurpose::IndexAndSleep,
            false,
        ) || self.is_embedded(&canonical_rel)
        {
            return Ok(false);
        }
        let is_md = is_markdown_path(&abs_path);

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let mut changed = false;

        if is_md {
            match read_note_for_index(&abs_path, &canonical_rel) {
                Ok(note) => {
                    let prev_sha: Option<String> = tx
                        .query_row(
                            "SELECT sha256 FROM files WHERE path = ?1",
                            params![canonical_rel],
                            |r| r.get(0),
                        )
                        .optional()
                        .map_err(sqlite_err)?;
                    if prev_sha.as_deref() == Some(note.sha256.as_str()) {
                        return Ok(false);
                    }

                    tx.execute("DELETE FROM assets WHERE path = ?1", params![canonical_rel])
                        .map_err(sqlite_err)?;
                    delete_note_rows(&tx, &canonical_rel)?;
                    insert_note_rows(&tx, &note)?;
                    re_resolve_links_tx(&tx)?;
                    changed = true;
                }
                Err(NoteReadSkip::InvalidUtf8) | Err(NoteReadSkip::Io) => {
                    // Invalid UTF-8 or vanished during read: remove stale index entry cleanly.
                    let removed = delete_note_rows(&tx, &canonical_rel)?;
                    if removed {
                        re_resolve_links_tx(&tx)?;
                        changed = true;
                    }
                }
            }
        } else {
            let existed: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM assets WHERE path = ?1",
                    params![canonical_rel],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sqlite_err)?;
            let name = abs_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| canonical_rel.clone());
            tx.execute(
                "INSERT INTO assets(path, name) VALUES(?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET name = excluded.name",
                params![canonical_rel, name],
            )
            .map_err(sqlite_err)?;
            if existed.is_none() {
                re_resolve_links_tx(&tx)?;
                changed = true;
            }
        }

        if changed {
            tx.commit().map_err(sqlite_err)?;
        }
        Ok(changed)
    }

    pub fn index_dir(&self, abs_dir: &Path) -> CoreResult<bool> {
        if self.guard.is_hard_denied_abs(abs_dir) {
            return Ok(false);
        }
        let rel = self.guard.relative_path(abs_dir)?;
        if !rel.is_empty() {
            if VaultWalkFilter::should_skip_rel_path(
                &rel,
                true,
                WalkPurpose::IndexAndSleep,
                false,
            ) || self.is_embedded(&rel)
            {
                return Ok(false);
            }
            let safe = self.guard.resolve_vault_path(&rel, AccessMode::Read)?;
            if !safe.is_dir() {
                return Ok(false);
            }
        }

        let mut notes = Vec::new();
        let mut assets = Vec::new();
        let mut visited_dirs = HashSet::new();
        let mut skipped_invalid_utf8 = 0usize;
        let mut skipped_denied = 0usize;
        self.walk_for_index(
            abs_dir,
            &mut visited_dirs,
            &mut notes,
            &mut assets,
            &mut skipped_invalid_utf8,
            &mut skipped_denied,
        );

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let mut changed = false;

        for note in &notes {
            let prev_sha: Option<String> = tx
                .query_row(
                    "SELECT sha256 FROM files WHERE path = ?1",
                    params![note.path],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sqlite_err)?;
            if prev_sha.as_deref() == Some(note.sha256.as_str()) {
                continue;
            }
            tx.execute("DELETE FROM assets WHERE path = ?1", params![note.path])
                .map_err(sqlite_err)?;
            delete_note_rows(&tx, &note.path)?;
            insert_note_rows(&tx, note)?;
            changed = true;
        }

        for asset in &assets {
            let existed: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM assets WHERE path = ?1",
                    params![asset],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sqlite_err)?;
            if existed.is_some() {
                continue;
            }
            let name = Path::new(asset)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| asset.clone());
            tx.execute(
                "INSERT INTO assets(path, name) VALUES(?1, ?2)
                 ON CONFLICT(path) DO UPDATE SET name = excluded.name",
                params![asset, name],
            )
            .map_err(sqlite_err)?;
            changed = true;
        }

        if changed {
            re_resolve_links_tx(&tx)?;
            tx.commit().map_err(sqlite_err)?;
        }
        Ok(changed)
    }

    pub fn remove_file(&self, rel_path: &str) -> CoreResult<bool> {
        self.remove_path_or_prefix(rel_path)
    }

    pub fn remove_path_or_prefix(&self, rel_path: &str) -> CoreResult<bool> {
        let normalized = rel_path
            .replace('\\', "/")
            .trim_matches('/')
            .to_string();
        if normalized.is_empty() {
            return Ok(false);
        }
        if self
            .guard
            .is_hard_denied_abs(&self.guard.vault_root().join(&normalized))
        {
            return Err(CoreError::AccessDenied(format!(
                "path is in hard-deny zone: {rel_path}"
            )));
        }

        let prefix_pat = format!("{}/%", escape_like(&normalized));
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        let mut deleted = 0usize;
        deleted += tx
            .execute(
                "DELETE FROM links WHERE src_path = ?1 OR src_path LIKE ?2 ESCAPE '\\'",
                params![normalized, prefix_pat],
            )
            .map_err(sqlite_err)?;
        deleted += tx
            .execute(
                "DELETE FROM notes_trigram WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
                params![normalized, prefix_pat],
            )
            .map_err(sqlite_err)?;
        deleted += tx
            .execute(
                "DELETE FROM notes_cjk WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
                params![normalized, prefix_pat],
            )
            .map_err(sqlite_err)?;
        deleted += tx
            .execute(
                "DELETE FROM files WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
                params![normalized, prefix_pat],
            )
            .map_err(sqlite_err)?;
        deleted += tx
            .execute(
                "DELETE FROM assets WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
                params![normalized, prefix_pat],
            )
            .map_err(sqlite_err)?;

        if deleted > 0 {
            re_resolve_links_tx(&tx)?;
            tx.commit().map_err(sqlite_err)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn start_watcher(self: &Arc<Self>, tx: EventSender) -> CoreResult<WatcherHandle> {
        let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<Event>>();
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = raw_tx.send(res);
        })
        .map_err(|e| CoreError::Internal(format!("failed to start file watcher: {e}")))?;

        watcher
            .watch(self.guard.vault_root(), RecursiveMode::Recursive)
            .map_err(|e| CoreError::Internal(format!("failed to watch vault root: {e}")))?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let engine = Arc::clone(self);

        let worker = thread::spawn(move || {
            let mut pending: HashSet<PathBuf> = HashSet::new();
            let mut last_event: Option<Instant> = None;

            loop {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }

                match raw_rx.recv_timeout(Duration::from_millis(80)) {
                    Ok(Ok(event)) => {
                        for p in event.paths {
                            if engine.guard.is_hard_denied_abs(&p) {
                                continue;
                            }
                            let Ok(rel) = engine.guard.relative_path(&p) else {
                                continue;
                            };
                            if VaultWalkFilter::should_skip_rel_path(
                                &rel,
                                p.is_dir(),
                                WalkPurpose::IndexAndSleep,
                                false,
                            ) || engine.is_embedded(&rel)
                            {
                                continue;
                            }
                            pending.insert(p);
                            last_event = Some(Instant::now());
                        }
                    }
                    Ok(Err(_)) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }

                let ready = last_event
                    .map(|t| t.elapsed() >= Duration::from_millis(120))
                    .unwrap_or(false);
                if ready && !pending.is_empty() {
                    let batch: Vec<PathBuf> = pending.drain().collect();
                    last_event = None;
                    let mut changed = false;

                    for abs_path in batch {
                        if engine.guard.is_hard_denied_abs(&abs_path) {
                            continue;
                        }
                        let Ok(rel) = engine.guard.relative_path(&abs_path) else {
                            continue;
                        };
                        if rel.is_empty() {
                            continue;
                        }
                        if abs_path.exists() {
                            if engine.guard.resolve_vault_path(&rel, AccessMode::Read).is_ok() {
                                if abs_path.is_dir() {
                                    if matches!(engine.index_dir(&abs_path), Ok(true)) {
                                        changed = true;
                                    }
                                } else if abs_path.is_file()
                                    && matches!(engine.index_file(&rel), Ok(true))
                                {
                                    changed = true;
                                }
                            }
                        } else if matches!(engine.remove_path_or_prefix(&rel), Ok(true)) {
                            changed = true;
                        }
                    }

                    if changed {
                        let _ = tx.send(CoreEvent::VaultChanged);
                    }
                }
            }
        });

        Ok(WatcherHandle {
            stop,
            _watcher: watcher,
            worker: Some(worker),
        })
    }

    pub fn search_lexical(
        &self,
        query: &str,
        scope: Option<&str>,
        synonyms: &[String],
    ) -> CoreResult<Vec<SearchHit>> {
        let primary = query.trim();
        let mut terms: Vec<(String, bool)> = Vec::new();
        if !primary.is_empty() {
            terms.push((primary.to_string(), true));
        }
        for syn in synonyms {
            let trimmed = syn.trim();
            if !trimmed.is_empty()
                && !terms
                    .iter()
                    .any(|(existing, _)| normalize_key(existing) == normalize_key(trimmed))
            {
                terms.push((trimmed.to_string(), false));
            }
        }
        if terms.is_empty() {
            return Ok(Vec::new());
        }

        let scope_prefix = scope
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != ".")
            .map(|s| format!("{}/", normalize_key(s.trim_matches('/'))));

        let conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;

        let mut best_by_path: HashMap<String, SearchHit> = HashMap::new();

        for (term, is_primary) in &terms {
            let term_hits = query_single_term(&conn, term)?;
            let weight = if *is_primary { 1.0 } else { 0.65 };

            for (path, fts_rank) in term_hits {
                let norm_path = normalize_key(&path);
                if let Some(ref prefix) = scope_prefix {
                    if !norm_path.starts_with(prefix) && norm_path != prefix.trim_end_matches('/') {
                        continue;
                    }
                }
                if self.is_embedded(&path) {
                    continue;
                }
                if self
                    .guard
                    .resolve_vault_path(&path, AccessMode::Read)
                    .is_err()
                {
                    continue;
                }

                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT title, content FROM files WHERE path = ?1",
                        params![path],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(sqlite_err)?;
                let Some((title, content)) = row else {
                    continue;
                };

                let term_lower = term.to_lowercase();
                let mut score = (1.0 / (1.0 + fts_rank.abs())).max(0.05) + 1.0;
                if title.to_lowercase().contains(&term_lower) {
                    score += 10.0;
                }
                if path.to_lowercase().contains(&term_lower) {
                    score += 5.0;
                }
                score *= weight;

                let (snippet, line) = make_snippet_and_line(&title, &content, term);

                best_by_path
                    .entry(path.clone())
                    .and_modify(|existing| {
                        if score > existing.score {
                            existing.score = score;
                            existing.snippet = snippet.clone();
                            existing.line = line;
                        }
                    })
                    .or_insert(SearchHit {
                        path,
                        title,
                        snippet,
                        score,
                        line,
                    });
            }
        }

        let mut results: Vec<SearchHit> = best_by_path.into_values().collect();
        results.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.path.cmp(&b.path))
        });
        results.truncate(50);
        Ok(results)
    }

    pub fn resolve_link(&self, raw_target: &str, from_path: Option<&str>) -> CoreResult<Option<String>> {
        let key = extract_target_key(raw_target);
        if key.is_empty() {
            return Ok(None);
        }
        let conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;
        let resolver = load_resolver_from_db(&conn)?;
        let resolved = resolver.resolve(&key, from_path);
        if let Some(ref p) = resolved {
            if self.is_embedded(p) || self.guard.resolve_vault_path(p, AccessMode::Read).is_err() {
                return Ok(None);
            }
        }
        Ok(resolved)
    }

    pub fn get_links(&self, rel_path: &str) -> CoreResult<LinkGraph> {
        self.get_links_for_caller(CallerRole::HumanUI, rel_path)
    }

    pub fn get_links_for_caller(
        &self,
        caller: CallerRole,
        rel_path: &str,
    ) -> CoreResult<LinkGraph> {
        let abs_path = self.guard.resolve_vault_path(rel_path, AccessMode::Read)?;
        let canonical_rel = self.guard.relative_path(&abs_path)?;
        if caller != CallerRole::HumanUI && self.is_embedded(&canonical_rel) {
            return Err(CoreError::AccessDenied(format!(
                "path '{canonical_rel}' is inside an embedded code repo; non-human callers may not query vault links inside it"
            )));
        }

        let conn = self
            .conn
            .lock()
            .map_err(|_| CoreError::Internal("shadow db lock poisoned".into()))?;

        let mut outgoing = Vec::new();
        let mut unresolved = Vec::new();
        let mut unresolved_seen = HashSet::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT src_path, raw_target, resolved_path, alias, embed, line
                     FROM links
                     WHERE src_path = ?1
                     ORDER BY line ASC, id ASC",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map(params![canonical_rel], |r| {
                    let src_path: String = r.get(0)?;
                    let raw_target: String = r.get(1)?;
                    let resolved_path: Option<String> = r.get(2)?;
                    let alias: Option<String> = r.get(3)?;
                    let embed: i64 = r.get(4)?;
                    let line: i64 = r.get(5)?;
                    Ok((src_path, raw_target, resolved_path, alias, embed != 0, line as usize))
                })
                .map_err(sqlite_err)?;
            for row in rows {
                let (src_path, raw_target, resolved_path, alias, embed, line) =
                    row.map_err(sqlite_err)?;
                let target_key = extract_target_key(&raw_target);
                let resolved_path = match resolved_path {
                    Some(rp) if caller != CallerRole::HumanUI && self.is_embedded(&rp) => None,
                    other => other,
                };
                if resolved_path.is_none()
                    && !target_key.is_empty()
                    && unresolved_seen.insert(raw_target.clone())
                {
                    unresolved.push(raw_target.clone());
                }
                let readonly_protected = self
                    .guard
                    .is_protected(&self.guard.vault_root().join(&src_path));
                outgoing.push(LinkRef {
                    src_path,
                    raw_target,
                    resolved_path,
                    alias,
                    embed,
                    line,
                    readonly_protected,
                });
            }
        }

        let mut backlinks = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT src_path, raw_target, resolved_path, alias, embed, line
                     FROM links
                     WHERE resolved_path = ?1
                     ORDER BY src_path ASC, line ASC, id ASC",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map(params![canonical_rel], |r| {
                    let src_path: String = r.get(0)?;
                    let raw_target: String = r.get(1)?;
                    let resolved_path: Option<String> = r.get(2)?;
                    let alias: Option<String> = r.get(3)?;
                    let embed: i64 = r.get(4)?;
                    let line: i64 = r.get(5)?;
                    Ok((src_path, raw_target, resolved_path, alias, embed != 0, line as usize))
                })
                .map_err(sqlite_err)?;
            for row in rows {
                let (src_path, raw_target, resolved_path, alias, embed, line) =
                    row.map_err(sqlite_err)?;
                if caller != CallerRole::HumanUI && self.is_embedded(&src_path) {
                    continue;
                }
                if self
                    .guard
                    .resolve_vault_path(&src_path, AccessMode::Read)
                    .is_err()
                {
                    continue;
                }
                let readonly_protected = self
                    .guard
                    .is_protected(&self.guard.vault_root().join(&src_path));
                backlinks.push(LinkRef {
                    src_path,
                    raw_target,
                    resolved_path,
                    alias,
                    embed,
                    line,
                    readonly_protected,
                });
            }
        }

        Ok(LinkGraph {
            outgoing,
            backlinks,
            unresolved,
        })
    }

    fn walk_for_index(
        &self,
        dir: &Path,
        visited_dirs: &mut HashSet<PathBuf>,
        notes: &mut Vec<ScannedNote>,
        assets: &mut Vec<String>,
        skipped_invalid_utf8: &mut usize,
        skipped_denied: &mut usize,
    ) {
        let canon_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if !visited_dirs.insert(canon_dir.clone()) {
            return;
        }

        let Ok(iter) = fs::read_dir(dir) else {
            visited_dirs.remove(&canon_dir);
            return;
        };

        for item in iter.flatten() {
            let file_name = item.file_name().to_string_lossy().into_owned();
            let raw_path = item.path();
            if self.guard.is_hard_denied_abs(&raw_path) {
                *skipped_denied += 1;
                continue;
            }
            let Ok(symlink_meta) = fs::symlink_metadata(&raw_path) else {
                continue;
            };
            let is_symlink = symlink_meta.file_type().is_symlink();
            let raw_is_dir = symlink_meta.file_type().is_dir();
            if VaultWalkFilter::should_skip_entry(
                &file_name,
                raw_is_dir,
                WalkPurpose::IndexAndSleep,
                false,
            ) {
                continue;
            }

            let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                *skipped_denied += 1;
                continue;
            };
            let Ok(meta) = fs::metadata(&safe_path) else {
                continue;
            };
            let Ok(rel) = self.guard.relative_path(&raw_path) else {
                *skipped_denied += 1;
                continue;
            };
            if self.is_embedded(&rel) {
                continue;
            }

            if meta.is_dir() {
                if is_symlink
                    || VaultWalkFilter::should_skip_entry(
                        &file_name,
                        true,
                        WalkPurpose::IndexAndSleep,
                        false,
                    )
                {
                    continue;
                }
                self.walk_for_index(
                    &safe_path,
                    visited_dirs,
                    notes,
                    assets,
                    skipped_invalid_utf8,
                    skipped_denied,
                );
            } else if meta.is_file() {
                if is_markdown_path(&safe_path) {
                    match read_note_for_index(&safe_path, &rel) {
                        Ok(note) => notes.push(note),
                        Err(NoteReadSkip::InvalidUtf8) => *skipped_invalid_utf8 += 1,
                        Err(NoteReadSkip::Io) => {}
                    }
                } else {
                    assets.push(rel);
                }
            }
        }

        visited_dirs.remove(&canon_dir);
    }
}

struct ScannedNote {
    path: String,
    title: String,
    stem: String,
    sha256: String,
    mtime_ms: i64,
    content: String,
    body: String,
    links: Vec<ParsedLink>,
}

enum NoteReadSkip {
    InvalidUtf8,
    Io,
}

fn read_note_for_index(abs_path: &Path, rel_path: &str) -> Result<ScannedNote, NoteReadSkip> {
    let bytes = fs::read(abs_path).map_err(|_| NoteReadSkip::Io)?;
    let sha256 = sha256_hex(&bytes);
    let content = String::from_utf8(bytes).map_err(|_| NoteReadSkip::InvalidUtf8)?;
    let mtime_ms = fs::metadata(abs_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let stem = Path::new(rel_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| rel_path.to_string());

    let fm = parse_frontmatter(&content);
    let title = fm.title.unwrap_or_else(|| stem.clone());
    let links = parse_wikilinks(&content);

    Ok(ScannedNote {
        path: rel_path.to_string(),
        title,
        stem,
        sha256,
        mtime_ms,
        body: fm.body,
        content,
        links,
    })
}

fn init_schema(conn: &Connection) -> CoreResult<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;

         CREATE TABLE IF NOT EXISTS files (
             path TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             stem TEXT NOT NULL,
             sha256 TEXT NOT NULL,
             mtime_ms INTEGER NOT NULL,
             content TEXT NOT NULL
         );

         CREATE TABLE IF NOT EXISTS assets (
             path TEXT PRIMARY KEY,
             name TEXT NOT NULL
         );

         CREATE VIRTUAL TABLE IF NOT EXISTS notes_trigram
             USING fts5(path UNINDEXED, title, body, tokenize='trigram');

         CREATE VIRTUAL TABLE IF NOT EXISTS notes_cjk
             USING fts5(path UNINDEXED, title, body, tokenize='unicode61');

         CREATE TABLE IF NOT EXISTS links (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             src_path TEXT NOT NULL,
             raw_target TEXT NOT NULL,
             target_key TEXT NOT NULL,
             resolved_path TEXT,
             alias TEXT,
             embed INTEGER NOT NULL DEFAULT 0,
             line INTEGER NOT NULL
         );

         CREATE INDEX IF NOT EXISTS idx_links_src ON links(src_path);
         CREATE INDEX IF NOT EXISTS idx_links_resolved ON links(resolved_path);
         CREATE INDEX IF NOT EXISTS idx_links_target_key ON links(target_key);",
    )
    .map_err(sqlite_err)
}

fn delete_note_rows(tx: &rusqlite::Transaction<'_>, rel_path: &str) -> CoreResult<bool> {
    let mut deleted = 0usize;
    deleted += tx
        .execute("DELETE FROM links WHERE src_path = ?1", params![rel_path])
        .map_err(sqlite_err)?;
    deleted += tx
        .execute(
            "DELETE FROM notes_trigram WHERE path = ?1",
            params![rel_path],
        )
        .map_err(sqlite_err)?;
    deleted += tx
        .execute("DELETE FROM notes_cjk WHERE path = ?1", params![rel_path])
        .map_err(sqlite_err)?;
    deleted += tx
        .execute("DELETE FROM files WHERE path = ?1", params![rel_path])
        .map_err(sqlite_err)?;
    Ok(deleted > 0)
}

fn insert_note_rows(tx: &rusqlite::Transaction<'_>, note: &ScannedNote) -> CoreResult<()> {
    tx.execute(
        "INSERT INTO files(path, title, stem, sha256, mtime_ms, content)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            note.path,
            note.title,
            note.stem,
            note.sha256,
            note.mtime_ms,
            note.content
        ],
    )
    .map_err(sqlite_err)?;
    tx.execute(
        "INSERT INTO notes_trigram(path, title, body) VALUES(?1, ?2, ?3)",
        params![note.path, note.title, note.body],
    )
    .map_err(sqlite_err)?;
    tx.execute(
        "INSERT INTO notes_cjk(path, title, body) VALUES(?1, ?2, ?3)",
        params![
            note.path,
            space_cjk_for_fts(&note.title),
            space_cjk_for_fts(&note.body)
        ],
    )
    .map_err(sqlite_err)?;

    for link in &note.links {
        tx.execute(
            "INSERT INTO links(src_path, raw_target, target_key, resolved_path, alias, embed, line)
             VALUES(?1, ?2, ?3, NULL, ?4, ?5, ?6)",
            params![
                note.path,
                link.raw_target,
                link.target_key,
                link.alias,
                if link.embed { 1i64 } else { 0i64 },
                link.line as i64
            ],
        )
        .map_err(sqlite_err)?;
    }
    Ok(())
}

fn load_resolver_from_db(conn: &Connection) -> CoreResult<TargetResolver> {
    let mut all_paths = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT path FROM files").map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?;
        for row in rows {
            all_paths.push(row.map_err(sqlite_err)?);
        }
    }
    {
        let mut stmt = conn.prepare("SELECT path FROM assets").map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?;
        for row in rows {
            all_paths.push(row.map_err(sqlite_err)?);
        }
    }
    Ok(TargetResolver::build(&all_paths))
}

fn re_resolve_links_tx(tx: &rusqlite::Transaction<'_>) -> CoreResult<()> {
    let resolver = load_resolver_from_db(tx)?;
    let mut updates: Vec<(i64, Option<String>)> = Vec::new();
    {
        let mut stmt = tx
            .prepare("SELECT id, src_path, target_key, resolved_path FROM links")
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(sqlite_err)?;
        for row in rows {
            let (id, src_path, target_key, old_resolved) = row.map_err(sqlite_err)?;
            let new_resolved = if target_key.is_empty() {
                None
            } else {
                resolver.resolve(&target_key, Some(&src_path))
            };
            if new_resolved != old_resolved {
                updates.push((id, new_resolved));
            }
        }
    }
    if !updates.is_empty() {
        let mut update_stmt = tx
            .prepare("UPDATE links SET resolved_path = ?1 WHERE id = ?2")
            .map_err(sqlite_err)?;
        for (id, resolved) in updates {
            update_stmt
                .execute(params![resolved, id])
                .map_err(sqlite_err)?;
        }
    }
    Ok(())
}

struct TargetResolver {
    by_exact: HashMap<String, String>,
    by_no_ext: HashMap<String, Vec<String>>,
    by_basename: HashMap<String, Vec<String>>,
    by_stem: HashMap<String, Vec<String>>,
}

impl TargetResolver {
    fn build(paths: &[String]) -> Self {
        let mut sorted = paths.to_vec();
        sorted.sort();

        let mut by_exact = HashMap::new();
        let mut by_no_ext: HashMap<String, Vec<String>> = HashMap::new();
        let mut by_basename: HashMap<String, Vec<String>> = HashMap::new();
        let mut by_stem: HashMap<String, Vec<String>> = HashMap::new();

        for rel in sorted {
            let norm = normalize_key(&rel);
            by_exact.insert(norm.clone(), rel.clone());

            if let Some(no_ext) = norm.strip_suffix(".md") {
                by_no_ext
                    .entry(no_ext.to_string())
                    .or_default()
                    .push(rel.clone());
            }

            if let Some(base) = Path::new(&rel).file_name().and_then(|s| s.to_str()) {
                let base_key = normalize_key(base);
                by_basename.entry(base_key.clone()).or_default().push(rel.clone());
                if let Some(stem_key) = base_key.strip_suffix(".md") {
                    by_stem.entry(stem_key.to_string()).or_default().push(rel.clone());
                }
            }
        }

        Self {
            by_exact,
            by_no_ext,
            by_basename,
            by_stem,
        }
    }

    fn resolve(&self, target_key: &str, from_path: Option<&str>) -> Option<String> {
        let key = normalize_key(target_key).trim_start_matches('/').to_string();
        if key.is_empty() {
            return None;
        }

        // Relative to source directory (e.g. ./img.png or ../notes/a.md)
        if let Some(src) = from_path {
            if let Some(parent) = Path::new(src).parent() {
                if !parent.as_os_str().is_empty() {
                    let joined = join_lexical(parent, &key);
                    let joined_key = normalize_key(&joined);
                    if let Some(exact) = self.by_exact.get(&joined_key) {
                        return Some(exact.clone());
                    }
                    if let Some(cands) = self.by_no_ext.get(&joined_key) {
                        return Some(pick_best(cands, from_path));
                    }
                }
            }
        }

        if let Some(exact) = self.by_exact.get(&key) {
            return Some(exact.clone());
        }
        if let Some(cands) = self.by_no_ext.get(&key) {
            return Some(pick_best(cands, from_path));
        }
        if let Some(cands) = self.by_basename.get(&key) {
            return Some(pick_best(cands, from_path));
        }
        if let Some(cands) = self.by_stem.get(&key) {
            return Some(pick_best(cands, from_path));
        }
        if let Some(stripped) = key.strip_suffix(".md") {
            if let Some(cands) = self.by_stem.get(stripped) {
                return Some(pick_best(cands, from_path));
            }
        }
        None
    }
}

fn pick_best(candidates: &[String], from_path: Option<&str>) -> String {
    let from_dir = from_path
        .and_then(|p| Path::new(p).parent())
        .map(|p| normalize_key(&p.to_string_lossy()));

    candidates
        .iter()
        .min_by_key(|cand| {
            let cand_dir = Path::new(cand.as_str())
                .parent()
                .map(|p| normalize_key(&p.to_string_lossy()));
            let same_dir = match (&from_dir, &cand_dir) {
                (Some(fd), Some(cd)) if fd == cd => 0usize,
                _ => 1usize,
            };
            (same_dir, cand.matches('/').count(), cand.len(), cand.as_str())
        })
        .cloned()
        .unwrap_or_else(|| candidates[0].clone())
}

fn join_lexical(base: &Path, rel: &str) -> String {
    let mut parts: Vec<String> = base
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    for seg in rel.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.to_string()),
        }
    }
    parts.join("/")
}

fn query_single_term(conn: &Connection, term: &str) -> CoreResult<Vec<(String, f64)>> {
    let trimmed = term.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    let mut out: HashMap<String, f64> = HashMap::new();
    let has_cjk = trimmed.chars().any(is_cjk_char);
    let char_count = trimmed.chars().count();

    // 1. Trigram FTS5 for >= 3-char substrings (exact Chinese phrases & ASCII substrings).
    if char_count >= 3 {
        let fts_query = quote_fts_phrase(trimmed);
        let mut stmt = conn
            .prepare("SELECT path, bm25(notes_trigram) FROM notes_trigram WHERE notes_trigram MATCH ?1 LIMIT 100")
            .map_err(sqlite_err)?;
        if let Ok(rows) = stmt.query_map(params![fts_query], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        }) {
            for row in rows.flatten() {
                out.entry(row.0)
                    .and_modify(|s| {
                        if row.1 < *s {
                            *s = row.1;
                        }
                    })
                    .or_insert(row.1);
            }
        };
    }

    // 2. CJK-spaced unicode61 FTS5 for 1-2 char CJK terms (e.g. "架构") and word-boundary ASCII terms.
    if has_cjk || char_count < 3 {
        let spaced = space_cjk_for_fts(trimmed);
        let words: Vec<String> = spaced
            .split_whitespace()
            .map(quote_fts_phrase)
            .collect();
        if !words.is_empty() {
            // Quote the entire sequence as a contiguous phrase so "架 构" only matches adjacent "架构".
            let phrase_q = if words.len() == 1 {
                words[0].clone()
            } else {
                quote_fts_phrase(&spaced.split_whitespace().collect::<Vec<_>>().join(" "))
            };
            let mut stmt = conn
                .prepare("SELECT path, bm25(notes_cjk) FROM notes_cjk WHERE notes_cjk MATCH ?1 LIMIT 100")
                .map_err(sqlite_err)?;
            if let Ok(rows) = stmt.query_map(params![phrase_q], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
            }) {
                for row in rows.flatten() {
                    out.entry(row.0).or_insert(row.1);
                }
            };
        }
    }

    // 3. Also match note path/title substring cleanly (handles filenames with numbers/symbols).
    let like_pat = format!("%{}%", escape_like(&trimmed.to_lowercase()));
    {
        let mut stmt = conn
            .prepare(
                "SELECT path FROM files
                 WHERE lower(path) LIKE ?1 ESCAPE '\\' OR lower(title) LIKE ?1 ESCAPE '\\'
                 LIMIT 100",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(params![like_pat], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?;
        for row in rows.flatten() {
            out.entry(row).or_insert(-0.5);
        }
    }

    // 4. For ultra-short ASCII substrings (1-2 chars) not caught as whole words, fall back to LIKE.
    if out.is_empty() && !has_cjk && char_count < 3 {
        let mut stmt = conn
            .prepare(
                "SELECT path FROM files
                 WHERE lower(content) LIKE ?1 ESCAPE '\\'
                 LIMIT 100",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(params![like_pat], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?;
        for row in rows.flatten() {
            out.entry(row).or_insert(0.0);
        }
    }

    Ok(out.into_iter().collect())
}

fn quote_fts_phrase(s: &str) -> String {
    let escaped = s.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c,
        '\u{3040}'..='\u{30FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
            | '\u{F900}'..='\u{FAFF}'
    )
}

fn space_cjk_for_fts(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 2);
    for ch in text.chars() {
        if is_cjk_char(ch) {
            out.push(' ');
            out.push(ch);
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn make_snippet_and_line(title: &str, content: &str, term: &str) -> (String, Option<usize>) {
    let needle = term.to_lowercase();
    let needle_char_len = needle.chars().count();

    for (idx, raw_line) in content.lines().enumerate() {
        let mut lower_line = String::with_capacity(raw_line.len());
        let mut orig_char_for_lower_byte: Vec<usize> = Vec::new();
        let line_chars: Vec<char> = raw_line.chars().collect();

        for (orig_idx, ch) in line_chars.iter().enumerate() {
            for lc in ch.to_lowercase() {
                let mut buf = [0u8; 4];
                let enc = lc.encode_utf8(&mut buf);
                for _ in 0..enc.len() {
                    orig_char_for_lower_byte.push(orig_idx);
                }
                lower_line.push(lc);
            }
        }

        if let Some(byte_pos) = lower_line.find(&needle) {
            let match_orig_start = orig_char_for_lower_byte
                .get(byte_pos)
                .copied()
                .unwrap_or(0)
                .min(line_chars.len());
            let end_byte = (byte_pos + needle.len()).saturating_sub(1);
            let match_orig_end = orig_char_for_lower_byte
                .get(end_byte)
                .map(|&i| i + 1)
                .unwrap_or(match_orig_start + needle_char_len)
                .min(line_chars.len());

            let end = (match_orig_end + 48).min(line_chars.len());
            let start = match_orig_start.saturating_sub(24).min(end);
            let mut snippet = String::new();
            if start > 0 {
                snippet.push('…');
            }
            for &ch in &line_chars[start..end] {
                snippet.push(ch);
            }
            if end < line_chars.len() {
                snippet.push('…');
            }
            return (snippet.trim().to_string(), Some(idx + 1));
        }
    }

    let fallback: String = content
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("---"))
        .unwrap_or(title)
        .chars()
        .take(80)
        .collect();
    (fallback, None)
}

/// Parses Obsidian `[[target|alias]]` and `![[embed|alias]]` links while skipping
/// fenced code blocks, inline backtick spans, and escaped `\[[` sequences.
fn parse_wikilinks(content: &str) -> Vec<ParsedLink> {
    let mut links = Vec::new();
    let mut in_fence: Option<(char, usize)> = None;

    for (line_idx, raw_line) in content.lines().enumerate() {
        let line_no = line_idx + 1;
        let trimmed = raw_line.trim_start();

        if let Some((fence_char, fence_len)) = in_fence {
            let run = trimmed.chars().take_while(|&c| c == fence_char).count();
            if run >= fence_len && trimmed[run..].trim().is_empty() {
                in_fence = None;
            }
            continue;
        }

        let leading_spaces = raw_line.len() - trimmed.len();
        if leading_spaces <= 3 {
            let first = trimmed.chars().next();
            if let Some(ch @ ('`' | '~')) = first {
                let run = trimmed.chars().take_while(|&c| c == ch).count();
                if run >= 3 {
                    in_fence = Some((ch, run));
                    continue;
                }
            }
        }

        let bytes = raw_line.as_bytes();
        let mut i = 0usize;
        let mut inline_tick_len = 0usize;

        while i < bytes.len() {
            if bytes[i] == b'`' {
                let start = i;
                while i < bytes.len() && bytes[i] == b'`' {
                    i += 1;
                }
                let run = i - start;
                if inline_tick_len == 0 {
                    inline_tick_len = run;
                } else if run == inline_tick_len {
                    inline_tick_len = 0;
                }
                continue;
            }

            if inline_tick_len > 0 {
                i += 1;
                continue;
            }

            // Skip backslash-escaped `\[[` or `\![[`.
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }

            let is_embed =
                bytes[i] == b'!' && i + 2 < bytes.len() && bytes[i + 1] == b'[' && bytes[i + 2] == b'[';
            let is_link = bytes[i] == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[';

            if is_embed || is_link {
                let open_len = if is_embed { 3 } else { 2 };
                let inner_start = i + open_len;
                if let Some(rel_close) = raw_line[inner_start..].find("]]") {
                    let inner = &raw_line[inner_start..inner_start + rel_close];
                    let trimmed_inner = inner.trim();
                    if !trimmed_inner.is_empty() && !trimmed_inner.contains('\n') {
                        let (target_part, alias) = match trimmed_inner.split_once('|') {
                            Some((t, a)) => (t.trim(), Some(a.trim().to_string()).filter(|s| !s.is_empty())),
                            None => (trimmed_inner, None),
                        };
                        if !target_part.is_empty() {
                            let target_key = extract_target_key(target_part);
                            links.push(ParsedLink {
                                raw_target: target_part.to_string(),
                                target_key,
                                alias,
                                embed: is_embed,
                                line: line_no,
                            });
                        }
                    }
                    i = inner_start + rel_close + 2;
                    continue;
                }
            }

            i += 1;
        }
    }

    links
}

fn extract_target_key(raw_target: &str) -> String {
    let trimmed = raw_target.trim().replace('\\', "/");
    let before_hash = trimmed.split('#').next().unwrap_or(&trimmed);
    let before_block = before_hash.split('^').next().unwrap_or(before_hash);
    normalize_key(before_block.trim())
}

fn normalize_key(s: &str) -> String {
    s.nfc().flat_map(char::to_lowercase).collect()
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        .unwrap_or(false)
}

fn sqlite_err(err: rusqlite::Error) -> CoreError {
    CoreError::Internal(format!("sqlite error: {err}"))
}
