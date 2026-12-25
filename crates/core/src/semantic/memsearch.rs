use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::error::{CoreError, CoreResult};
use crate::policy::path_guard::{AccessMode, PathGuard};
use crate::policy::walk_filter::{VaultWalkFilter, WalkPurpose};
use crate::project::embedded_index::EmbeddedRepoIndex;
use crate::project::glossary::GlossaryService;
use crate::vault::graph::{IndexStats, MarkdownGraphEngine, SearchHit};

pub const MEMSEARCH_CONFIG_NAME: &str = "memsearch-config.json";
pub const MEMSEARCH_DATA_DIR_NAME: &str = "memsearch-data";
const MAX_ARGS_PER_INDEX_BATCH: usize = 120;
const SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Lexical,
    Semantic,
    Hybrid,
}

impl FromStr for SearchMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "lexical" | "fts" | "fts5" => Ok(SearchMode::Lexical),
            "semantic" | "vector" => Ok(SearchMode::Semantic),
            "hybrid" => Ok(SearchMode::Hybrid),
            other => Err(format!("unknown search mode: {other}")),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemsearchConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_indexed_at_ms: Option<u64>,
    #[serde(default)]
    pub last_indexed_files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexStatus {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_path: Option<String>,
    pub milvus_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_indexed_at_ms: Option<u64>,
    pub last_indexed_files: usize,
    pub degraded: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReindexResult {
    pub fts_stats: IndexStats,
    pub memsearch_indexed: bool,
    pub whitelisted_files: usize,
    pub degraded: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticSearchResponse {
    pub hits: Vec<SearchHit>,
    pub mode_used: String,
    pub degraded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelatedNoteHit {
    pub path: String,
    pub title: String,
    pub snippet: String,
    pub score: f64,
    pub source: String,
}

#[derive(Debug, Deserialize)]
struct RawMemsearchHit {
    source: Option<String>,
    heading: Option<String>,
    content: Option<String>,
    score: Option<f64>,
}

pub struct MemsearchBridge {
    guard: Arc<PathGuard>,
    graph: Arc<MarkdownGraphEngine>,
    glossary: Arc<GlossaryService>,
    runtime_dir: PathBuf,
    config_dir: Option<PathBuf>,
    config: StdMutex<MemsearchConfig>,
    writer_lock: AsyncMutex<()>,
    embedded_index: Option<Arc<EmbeddedRepoIndex>>,
}

impl MemsearchBridge {
    pub fn new(
        guard: Arc<PathGuard>,
        graph: Arc<MarkdownGraphEngine>,
        glossary: Arc<GlossaryService>,
        runtime_dir: PathBuf,
    ) -> Self {
        let cfg = load_config(&runtime_dir);
        Self {
            guard,
            graph,
            glossary,
            runtime_dir,
            config_dir: None,
            config: StdMutex::new(cfg),
            writer_lock: AsyncMutex::new(()),
            embedded_index: None,
        }
    }

    /// Supplies a global runtime directory as the authoritative source for `binary_path`
    /// across Vault switches (migrating legacy per-vault `binary_path` once when the global
    /// config file does not yet exist) without leaking per-vault index counts or errors.
    pub fn with_config_dir(mut self, config_dir: PathBuf) -> Self {
        let global_path = config_dir.join(MEMSEARCH_CONFIG_NAME);
        if let Ok(mut guard) = self.config.lock() {
            if global_path.exists() {
                guard.binary_path = load_config(&config_dir).binary_path;
            } else if guard.binary_path.is_some() {
                let mut global_cfg = MemsearchConfig::default();
                global_cfg.binary_path = guard.binary_path.clone();
                let _ = save_config(&config_dir, &global_cfg);
            }
        }
        self.config_dir = Some(config_dir);
        self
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

    pub fn milvus_db_path(&self) -> PathBuf {
        self.runtime_dir
            .join(MEMSEARCH_DATA_DIR_NAME)
            .join("milvus.db")
    }

    pub fn get_config(&self) -> MemsearchConfig {
        self.config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    pub fn set_binary_path(&self, binary_path: Option<PathBuf>) -> CoreResult<MemsearchConfig> {
        let cleaned = binary_path
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| {
                let s = p.to_string_lossy();
                PathBuf::from(s.trim())
            });
        let updated = {
            let mut guard = self
                .config
                .lock()
                .map_err(|_| CoreError::Internal("memsearch config lock poisoned".into()))?;
            guard.binary_path = cleaned.clone();
            guard.last_error = None;
            guard.clone()
        };
        save_config(&self.runtime_dir, &updated)?;
        if let Some(cfg_dir) = &self.config_dir {
            let mut global_cfg = load_config(cfg_dir);
            global_cfg.binary_path = cleaned;
            global_cfg.last_indexed_at_ms = None;
            global_cfg.last_indexed_files = 0;
            global_cfg.last_error = None;
            save_config(cfg_dir, &global_cfg)?;
        }
        Ok(updated)
    }

    fn resolve_effective_binary(&self) -> (Option<PathBuf>, bool) {
        let configured = self.get_config().binary_path;
        if let Some(path) = configured {
            let ok = is_executable_file(&path);
            return (Some(path), ok);
        }
        if let Some(detected) = find_in_path("memsearch") {
            return (Some(detected), true);
        }
        (None, false)
    }

    pub async fn status(&self) -> IndexStatus {
        let cfg = self.get_config();
        let milvus_path = self.milvus_db_path().to_string_lossy().into_owned();
        let (bin_opt, exists) = self.resolve_effective_binary();

        let (degraded, message) = match (&bin_opt, exists, cfg.last_error.as_deref()) {
            (_, false, _) => (
                true,
                match &bin_opt {
                    None => "未配置或未检测到 memsearch，已无缝降级至 SQLite FTS5 + 术语同义词检索".to_string(),
                    Some(p) => format!(
                        "配置的 memsearch 不可执行（{}），已降级至 SQLite FTS5 检索",
                        p.display()
                    ),
                },
            ),
            (_, true, Some(err)) => (
                true,
                format!("memsearch 上次运行异常（{err}），已降级至 SQLite FTS5 检索"),
            ),
            (_, true, None) => (
                false,
                "memsearch 语义外挂就绪（单写者串行 + PathGuard 白名单）".to_string(),
            ),
        };

        IndexStatus {
            available: exists,
            binary_path: bin_opt.map(|p| p.to_string_lossy().into_owned()),
            milvus_path,
            last_indexed_at_ms: cfg.last_indexed_at_ms,
            last_indexed_files: cfg.last_indexed_files,
            degraded,
            message,
        }
    }

    /// Collects strictly canonicalized `.md`/`.markdown` files inside the Vault that pass
    /// `PathGuard::resolve_for_listing` + `AccessMode::Read`. Never returns hard-deny zones or
    /// the raw Vault root directory.
    pub fn collect_whitelisted_markdown_files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut visited_dirs = HashSet::new();
        self.walk_whitelist(self.guard.vault_root(), &mut visited_dirs, &mut out);
        out.sort();
        out
    }

    fn walk_whitelist(
        &self,
        dir: &Path,
        visited_dirs: &mut HashSet<PathBuf>,
        out: &mut Vec<PathBuf>,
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
            let file_name = item.file_name().to_string_lossy().into_owned();
            let raw_path = item.path();
            if self.guard.is_hard_denied_abs(&raw_path) {
                continue;
            }
            let Ok(sym_meta) = fs::symlink_metadata(&raw_path) else {
                continue;
            };
            let raw_is_dir = sym_meta.file_type().is_dir();
            if VaultWalkFilter::should_skip_entry(
                &file_name,
                raw_is_dir,
                WalkPurpose::IndexAndSleep,
                false,
            ) {
                continue;
            }
            let Some(safe_path) = self.guard.resolve_for_listing(&raw_path) else {
                continue;
            };
            let Ok(rel_entry) = self.guard.relative_path(&raw_path) else {
                continue;
            };
            if self.is_embedded(&rel_entry) {
                continue;
            }
            if safe_path.is_dir() {
                if sym_meta.file_type().is_symlink()
                    || VaultWalkFilter::should_skip_entry(
                        &file_name,
                        true,
                        WalkPurpose::IndexAndSleep,
                        false,
                    )
                {
                    continue;
                }
                self.walk_whitelist(&safe_path, visited_dirs, out);
            } else if safe_path.is_file() && is_markdown_file(&safe_path) {
                // Double-verify through relative_path + Read guard before whitelisting.
                if let Ok(rel) = self.guard.relative_path(&safe_path) {
                    if !self.is_embedded(&rel)
                        && self
                            .guard
                            .resolve_vault_path(&rel, AccessMode::Read)
                            .is_ok()
                        && !self.guard.is_hard_denied_abs(&safe_path)
                    {
                        out.push(safe_path);
                    }
                }
            }
        }
        visited_dirs.remove(&canon);
    }

    pub async fn reindex(&self, force: bool) -> CoreResult<ReindexResult> {
        let graph = Arc::clone(&self.graph);
        let fts_stats = tokio::task::spawn_blocking(move || graph.full_reindex())
            .await
            .map_err(|e| CoreError::Internal(format!("fts reindex task failed: {e}")))??;

        let whitelisted = self.collect_whitelisted_markdown_files();
        let (bin_opt, exists) = self.resolve_effective_binary();
        let Some(bin) = bin_opt.filter(|_| exists) else {
            return Ok(ReindexResult {
                fts_stats,
                memsearch_indexed: false,
                whitelisted_files: whitelisted.len(),
                degraded: true,
                message: "FTS5 已重建；未检测到 memsearch，保持 FTS5 模式运行".to_string(),
            });
        };

        let _lock = self.writer_lock.lock().await;
        let data_dir = self.runtime_dir.join(MEMSEARCH_DATA_DIR_NAME);
        fs::create_dir_all(&data_dir)?;
        let milvus_db = self.milvus_db_path();

        // On forced full reindex, remove the derived Milvus Lite DB strictly inside runtime_dir
        // so deleted notes are purged (explicit file-path indexing alone only does partial updates).
        if force && milvus_db.is_file() {
            let _ = fs::remove_file(&milvus_db);
        }

        let mut error_msg: Option<String> = None;
        if !whitelisted.is_empty() {
            for chunk in whitelisted.chunks(MAX_ARGS_PER_INDEX_BATCH) {
                let mut cmd = Command::new(&bin);
                cmd.arg("index");
                for path in chunk {
                    cmd.arg(path);
                }
                cmd.arg("--milvus-uri").arg(&milvus_db);
                if force {
                    cmd.arg("--force");
                }
                cmd.kill_on_drop(true);

                match tokio::time::timeout(SUBPROCESS_TIMEOUT, cmd.output()).await {
                    Ok(Ok(output)) if output.status.success() => {}
                    Ok(Ok(output)) => {
                        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                        let snippet = stderr.chars().take(180).collect::<String>();
                        error_msg = Some(format!(
                            "memsearch index exited with {}: {}",
                            output.status,
                            if snippet.is_empty() { "unknown error" } else { &snippet }
                        ));
                        break;
                    }
                    Ok(Err(e)) => {
                        error_msg = Some(format!("无法启动 memsearch: {e}"));
                        break;
                    }
                    Err(_) => {
                        error_msg = Some("memsearch index 执行超时".to_string());
                        break;
                    }
                }
            }
        }

        let updated = {
            let mut guard = self
                .config
                .lock()
                .map_err(|_| CoreError::Internal("memsearch config lock poisoned".into()))?;
            if error_msg.is_none() {
                guard.last_indexed_at_ms = Some(now_ms());
                guard.last_indexed_files = whitelisted.len();
                guard.last_error = None;
            } else {
                guard.last_error = error_msg.clone();
            }
            guard.clone()
        };
        let _ = save_config(&self.runtime_dir, &updated);

        if let Some(err) = error_msg {
            Ok(ReindexResult {
                fts_stats,
                memsearch_indexed: false,
                whitelisted_files: whitelisted.len(),
                degraded: true,
                message: format!("FTS5 已重建；memsearch 索引失败已平滑降级：{err}"),
            })
        } else {
            Ok(ReindexResult {
                fts_stats,
                memsearch_indexed: true,
                whitelisted_files: whitelisted.len(),
                degraded: false,
                message: format!(
                    "FTS5 与 memsearch 已完成同步索引（白名单 {} 篇 Markdown）",
                    whitelisted.len()
                ),
            })
        }
    }

    pub async fn search(
        &self,
        query: &str,
        mode: SearchMode,
        scope: Option<&str>,
        extra_synonyms: &[String],
        top_k: usize,
    ) -> CoreResult<SemanticSearchResponse> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(SemanticSearchResponse {
                hits: Vec::new(),
                mode_used: "lexical".to_string(),
                degraded: false,
                message: None,
            });
        }

        let limit = top_k.clamp(1, 50);
        let fts_hits = self.search_fts(trimmed, scope, extra_synonyms)?;

        if mode == SearchMode::Lexical {
            return Ok(SemanticSearchResponse {
                hits: fts_hits.into_iter().take(limit).collect(),
                mode_used: "lexical".to_string(),
                degraded: false,
                message: None,
            });
        }

        match self.search_memsearch(trimmed, scope, limit).await {
            Ok(sem_hits) => {
                let merged = if mode == SearchMode::Semantic {
                    sem_hits.into_iter().take(limit).collect()
                } else {
                    fuse_rrf(fts_hits, sem_hits, limit)
                };
                Ok(SemanticSearchResponse {
                    hits: merged,
                    mode_used: match mode {
                        SearchMode::Semantic => "semantic".to_string(),
                        SearchMode::Hybrid => "hybrid".to_string(),
                        SearchMode::Lexical => "lexical".to_string(),
                    },
                    degraded: false,
                    message: None,
                })
            }
            Err(reason) => Ok(SemanticSearchResponse {
                hits: fts_hits.into_iter().take(limit).collect(),
                mode_used: "lexical_fallback".to_string(),
                degraded: true,
                message: Some(format!("已降级至 SQLite FTS5：{reason}")),
            }),
        }
    }

    pub async fn related_notes(
        &self,
        note_path: &str,
        limit: usize,
    ) -> CoreResult<(Vec<RelatedNoteHit>, bool, Option<String>)> {
        let abs = self.guard.resolve_vault_path(note_path, AccessMode::Read)?;
        let canonical = self.guard.relative_path(&abs)?;
        let stem = Path::new(&canonical)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if stem.is_empty() {
            return Ok((Vec::new(), false, None));
        }
        let resp = self
            .search(&stem, SearchMode::Hybrid, None, &[], limit + 4)
            .await?;
        let source = if resp.degraded {
            "fts_fallback".to_string()
        } else {
            resp.mode_used.clone()
        };
        let hits = resp
            .hits
            .into_iter()
            .filter(|h| h.path != canonical)
            .take(limit)
            .map(|h| RelatedNoteHit {
                path: h.path,
                title: h.title,
                snippet: h.snippet,
                score: h.score,
                source: source.clone(),
            })
            .collect();
        Ok((hits, resp.degraded, resp.message))
    }

    fn search_fts(
        &self,
        query: &str,
        scope: Option<&str>,
        extra_synonyms: &[String],
    ) -> CoreResult<Vec<SearchHit>> {
        let mut merged = self.glossary.expand_search_terms(query).unwrap_or_default();
        for syn in extra_synonyms {
            let t = syn.trim();
            if !t.is_empty() && !merged.iter().any(|e| e.eq_ignore_ascii_case(t)) {
                merged.push(t.to_string());
            }
        }
        self.graph.search_lexical(query, scope, &merged)
    }

    async fn search_memsearch(
        &self,
        query: &str,
        scope: Option<&str>,
        top_k: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let (bin_opt, exists) = self.resolve_effective_binary();
        let Some(bin) = bin_opt.filter(|_| exists) else {
            return Err("memsearch 未安装或不可执行".to_string());
        };

        let _lock = self.writer_lock.lock().await;
        let milvus_db = self.milvus_db_path();
        let mut cmd = Command::new(&bin);
        cmd.arg("search")
            .arg("--milvus-uri")
            .arg(&milvus_db)
            .arg("--top-k")
            .arg(top_k.to_string())
            .arg("--json-output");
        if let Some(sc) = scope.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
            let abs_scope = self
                .guard
                .resolve_vault_path(sc, AccessMode::List)
                .map_err(|e| e.to_string())?;
            cmd.arg("--source-prefix").arg(abs_scope);
        }
        cmd.arg("--").arg(query);
        cmd.kill_on_drop(true);

        let output = match tokio::time::timeout(SUBPROCESS_TIMEOUT, cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => {
                let msg = format!("无法启动 memsearch: {e}");
                self.record_error(Some(msg.clone()));
                return Err(msg);
            }
            Err(_) => {
                let msg = "memsearch search 超时".to_string();
                self.record_error(Some(msg.clone()));
                return Err(msg);
            }
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let msg = format!(
                "memsearch exited {}: {}",
                output.status,
                stderr.chars().take(120).collect::<String>()
            );
            self.record_error(Some(msg.clone()));
            return Err(msg);
        }

        let raw: Vec<RawMemsearchHit> = match serde_json::from_slice(&output.stdout) {
            Ok(parsed) => parsed,
            Err(e) => {
                let msg = format!("memsearch 返回非 JSON 结果: {e}");
                self.record_error(Some(msg.clone()));
                return Err(msg);
            }
        };

        self.record_error(None);

        let mut hits = Vec::new();
        for item in raw {
            let Some(raw_src) = item.source else { continue };
            let rel_opt = self.normalize_and_guard_source(&raw_src);
            let Some(rel) = rel_opt else { continue };
            if let Some(sc) = scope.map(str::trim).filter(|s| !s.is_empty() && *s != ".") {
                let norm_sc = format!("{}/", sc.trim_matches('/'));
                if !rel.starts_with(&norm_sc) && rel != sc.trim_matches('/') {
                    continue;
                }
            }
            let title = item
                .heading
                .filter(|h| !h.trim().is_empty())
                .unwrap_or_else(|| {
                    Path::new(&rel)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&rel)
                        .to_string()
                });
            let snippet = item
                .content
                .unwrap_or_default()
                .chars()
                .take(180)
                .collect::<String>();
            hits.push(SearchHit {
                path: rel,
                title,
                snippet,
                score: item.score.unwrap_or(0.5),
                line: None,
            });
        }
        Ok(hits)
    }

    fn normalize_and_guard_source(&self, raw_src: &str) -> Option<String> {
        let p = Path::new(raw_src.trim());
        let rel = if p.is_absolute() {
            let canon = fs::canonicalize(p).ok()?;
            if self.guard.is_hard_denied_abs(&canon) {
                return None;
            }
            self.guard.relative_path(&canon).ok()?
        } else {
            raw_src.trim().replace('\\', "/")
        };
        let resolved = self.guard.resolve_vault_path(&rel, AccessMode::Read).ok()?;
        if !resolved.is_file() {
            return None;
        }
        let canon_rel = self.guard.relative_path(&resolved).ok()?;
        if self.is_embedded(&canon_rel)
            || VaultWalkFilter::should_skip_rel_path(
                &canon_rel,
                false,
                WalkPurpose::IndexAndSleep,
                false,
            )
        {
            return None;
        }
        Some(canon_rel)
    }

    fn record_error(&self, err: Option<String>) {
        let updated = {
            let Ok(mut guard) = self.config.lock() else {
                return;
            };
            if guard.last_error == err {
                return;
            }
            guard.last_error = err;
            guard.clone()
        };
        let _ = save_config(&self.runtime_dir, &updated);
    }
}

fn fuse_rrf(fts_hits: Vec<SearchHit>, sem_hits: Vec<SearchHit>, limit: usize) -> Vec<SearchHit> {
    const K: f64 = 60.0;
    let mut scores: HashMap<String, f64> = HashMap::new();
    let mut best: HashMap<String, SearchHit> = HashMap::new();

    for (rank, hit) in fts_hits.into_iter().enumerate() {
        *scores.entry(hit.path.clone()).or_insert(0.0) += 1.0 / (K + rank as f64 + 1.0);
        best.entry(hit.path.clone()).or_insert(hit);
    }
    for (rank, hit) in sem_hits.into_iter().enumerate() {
        *scores.entry(hit.path.clone()).or_insert(0.0) += 1.0 / (K + rank as f64 + 1.0);
        best.entry(hit.path.clone()).or_insert(hit);
    }

    let mut merged: Vec<SearchHit> = best
        .into_iter()
        .map(|(path, mut hit)| {
            hit.score = scores.get(&path).copied().unwrap_or(0.0) * 100.0;
            hit
        })
        .collect();
    merged.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.path.cmp(&b.path))
    });
    merged.truncate(limit);
    merged
}

fn is_markdown_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown"))
        .unwrap_or(false)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn load_config(runtime_dir: &Path) -> MemsearchConfig {
    let path = runtime_dir.join(MEMSEARCH_CONFIG_NAME);
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

fn save_config(runtime_dir: &Path, cfg: &MemsearchConfig) -> CoreResult<()> {
    fs::create_dir_all(runtime_dir)?;
    let path = runtime_dir.join(MEMSEARCH_CONFIG_NAME);
    let tmp = runtime_dir.join(format!(".memsearch-cfg.tmp.{}", Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(cfg)?;
    let res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true).mode(0o600);
        let mut file = opts.open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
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
