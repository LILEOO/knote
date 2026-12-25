use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::error::CoreResult;
use crate::project::glossary::{count_term_matches, replace_all_with_boundary, GlossaryService};
use crate::proposal::types::GlossaryEntry;

#[derive(Debug, Clone, Default)]
pub struct DoubaoCleanOptions {
    pub title: Option<String>,
    pub apply_glossary: bool,
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryHint {
    pub canonical: String,
    pub matched_alias: String,
    pub occurrences: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub applied: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanedTranscript {
    pub suggested_title: String,
    pub markdown: String,
    pub removed_duplicates: usize,
    pub block_count: usize,
    pub glossary_hints: Vec<GlossaryHint>,
}

#[derive(Debug, Clone)]
struct ParsedBlock {
    speaker: Option<String>,
    timestamp: Option<String>,
    timestamp_sec: Option<u64>,
    text: String,
}

/// Cleans raw Yuanbao/Doubao/meeting transcript exports into Knote Markdown.
/// - Parses speaker-tagged headers (`项目负责人  00:12`, `@说话人 1  00:17`, `发言人2 01:05`)
///   and untagged timestamp headers (`00:00`, `[00:17]`).
/// - Removes untagged paragraphs whose normalized text substantially duplicates a nearby
///   speaker-tagged paragraph (within ±3 blocks or ±30s).
/// - Applies `.agent-kb/glossary.yaml` speaker/term corrections cleanly while preserving
///   ASCII word boundaries (e.g. `java -> Jira` never mutates `javascript`).
pub fn clean_doubao_transcript(
    raw_text: &str,
    glossary: &GlossaryService,
    options: &DoubaoCleanOptions,
) -> CoreResult<CleanedTranscript> {
    let entries = glossary
        .list(options.project_id.as_deref())
        .unwrap_or_default();
    Ok(clean_doubao_with_entries(raw_text, &entries, options))
}

pub fn clean_doubao_with_entries(
    raw_text: &str,
    glossary_entries: &[GlossaryEntry],
    options: &DoubaoCleanOptions,
) -> CleanedTranscript {
    let normalized = raw_text.replace("\r\n", "\n").replace('\r', "\n");
    let (leading_title, raw_blocks) = parse_transcript_blocks(&normalized);

    let (deduped_blocks, removed_duplicates) = deduplicate_blocks(raw_blocks);

    // Build speaker & term hint maps
    let mut hints_map: BTreeMap<(String, String), GlossaryHint> = BTreeMap::new();
    let mut processed_blocks: Vec<ParsedBlock> = Vec::with_capacity(deduped_blocks.len());

    let mut term_entries: Vec<&GlossaryEntry> = glossary_entries
        .iter()
        .filter(|e| e.kind.as_deref() != Some("speaker"))
        .collect();
    term_entries.sort_by_key(|e| {
        std::cmp::Reverse(e.aliases.iter().map(|a| a.chars().count()).max().unwrap_or(0))
    });

    let speaker_entries: Vec<&GlossaryEntry> = glossary_entries
        .iter()
        .filter(|e| e.kind.as_deref() == Some("speaker"))
        .collect();

    for mut block in deduped_blocks {
        // 1. Apply speaker glossary mapping
        if let Some(ref speaker) = block.speaker {
            let speaker_key = norm_key(speaker);
            for entry in &speaker_entries {
                if let Some(matched_alias) = entry
                    .aliases
                    .iter()
                    .find(|a| norm_key(a) == speaker_key)
                {
                    let key = (entry.canonical.clone(), matched_alias.clone());
                    let hint = hints_map.entry(key).or_insert_with(|| GlossaryHint {
                        canonical: entry.canonical.clone(),
                        matched_alias: matched_alias.clone(),
                        occurrences: 0,
                        kind: entry.kind.clone(),
                        description: entry.description.clone(),
                        applied: options.apply_glossary,
                    });
                    hint.occurrences += 1;
                    if options.apply_glossary {
                        block.speaker = Some(entry.canonical.clone());
                    }
                    break;
                }
            }
        }

        // 2. Apply term glossary mapping / collect hints
        for entry in &term_entries {
            let canon = entry.canonical.trim();
            if canon.is_empty() {
                continue;
            }
            let mut aliases: Vec<&str> = entry
                .aliases
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && norm_key(s) != norm_key(canon))
                .collect();
            aliases.sort_by_key(|a| std::cmp::Reverse(a.chars().count()));

            for alias in aliases {
                let count = if options.apply_glossary {
                    let (replaced, hits) = replace_all_with_boundary(&block.text, alias, canon);
                    if hits > 0 {
                        block.text = replaced;
                    }
                    hits
                } else {
                    count_term_matches(&block.text, alias)
                };
                if count > 0 {
                    let key = (canon.to_string(), alias.to_string());
                    let hint = hints_map.entry(key).or_insert_with(|| GlossaryHint {
                        canonical: canon.to_string(),
                        matched_alias: alias.to_string(),
                        occurrences: 0,
                        kind: entry.kind.clone(),
                        description: entry.description.clone(),
                        applied: options.apply_glossary,
                    });
                    hint.occurrences += count;
                }
            }
        }

        processed_blocks.push(block);
    }

    let today = current_utc_date();
    let suggested_title = options
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(leading_title)
        .unwrap_or_else(|| format!("转写纪要-{today}"));

    let block_count = processed_blocks.len();
    let markdown = render_markdown(&suggested_title, &today, &processed_blocks);

    CleanedTranscript {
        suggested_title,
        markdown,
        removed_duplicates,
        block_count,
        glossary_hints: hints_map.into_values().collect(),
    }
}

fn parse_transcript_blocks(text: &str) -> (Option<String>, Vec<ParsedBlock>) {
    let mut leading_lines: Vec<String> = Vec::new();
    let mut blocks: Vec<ParsedBlock> = Vec::new();
    let mut current: Option<ParsedBlock> = None;

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if let Some(ref mut blk) = current {
                // Keep internal separation marker only if more text follows for the same block;
                // flush untagged plain-prose blocks on blank lines.
                if blk.timestamp.is_none() && blk.speaker.is_none() && !blk.text.is_empty() {
                    blocks.push(current.take().unwrap());
                }
            }
            continue;
        }

        if let Some((speaker, ts, ts_sec, inline_text)) = parse_header_line(trimmed) {
            if let Some(prev) = current.take() {
                if !prev.text.trim().is_empty() {
                    blocks.push(prev);
                }
            }
            current = Some(ParsedBlock {
                speaker,
                timestamp: Some(ts),
                timestamp_sec: Some(ts_sec),
                text: inline_text.unwrap_or_default(),
            });
            continue;
        }

        if let Some(ref mut blk) = current {
            if !blk.text.is_empty() {
                blk.text.push('\n');
            }
            blk.text.push_str(trimmed);
        } else {
            leading_lines.push(trimmed.to_string());
        }
    }

    if let Some(prev) = current.take() {
        if !prev.text.trim().is_empty() {
            blocks.push(prev);
        }
    }

    let leading_title = if blocks.is_empty() {
        // Pure prose without timestamp headers: treat first line as title if short, keep full body as blocks.
        let title = leading_lines
            .first()
            .map(|s| s.trim_start_matches('#').trim().to_string())
            .filter(|s| !s.is_empty() && s.chars().count() <= 48);
        let body = leading_lines.join("\n\n");
        if !body.trim().is_empty() {
            blocks.push(ParsedBlock {
                speaker: None,
                timestamp: None,
                timestamp_sec: None,
                text: body,
            });
        }
        title
    } else {
        leading_lines
            .first()
            .map(|s| s.trim_start_matches('#').trim().to_string())
            .filter(|s| !s.is_empty() && s.chars().count() <= 64)
    };

    (leading_title, blocks)
}

/// Parses lines like:
/// - `00:00`
/// - `[00:12]`
/// - `00:12 你好世界`
/// - `[00:12] 说话人 1：你好世界`
/// - `项目负责人  00:12`
/// - `@说话人 1  00:17`
/// - `发言人2 01:05`
/// - `说话人 1 01:02:03 正文`
fn parse_header_line(line: &str) -> Option<(Option<String>, String, u64, Option<String>)> {
    // Case 1: Timestamp-only line (`00:00`, `[00:12]`, `1:02:03`)
    if let Some((norm, sec)) = parse_timestamp_token(line) {
        return Some((None, norm, sec, None));
    }

    // Case 2: Leading timestamp (`[00:12] ...` or `00:12 ...`)
    let mut parts = line.splitn(2, |c: char| c.is_whitespace());
    if let Some(first) = parts.next() {
        if let Some((norm, sec)) = parse_timestamp_token(first) {
            let rest = parts.next().unwrap_or("").trim();
            if rest.is_empty() {
                return Some((None, norm, sec, None));
            }
            // Check if rest starts with `**speaker**：...` or `speaker：...`
            if let Some((spk, body)) = split_inline_speaker(rest) {
                return Some((Some(spk), norm, sec, Some(body)));
            }
            return Some((None, norm, sec, Some(rest.to_string())));
        }
    }

    // Case 3: Speaker followed by timestamp (`项目负责人  00:12`, `@说话人 1  00:17`, `发言人2 01:05 正文`)
    let tokens: Vec<(usize, usize, &str)> = scan_tokens(line);
    if tokens.len() < 2 {
        return None;
    }

    // Look for the first timestamp token after a short speaker prefix (1..=3 tokens).
    for (idx, &(start, end, tok)) in tokens.iter().enumerate().take(4).skip(1) {
        if let Some((norm, sec)) = parse_timestamp_token(tok) {
            let raw_speaker = line[..start].trim();
            if raw_speaker.is_empty() || raw_speaker.chars().count() > 24 {
                return None;
            }
            // Reject ordinary sentences ending in punctuation before a time mention.
            if raw_speaker.contains('。')
                || raw_speaker.contains('，')
                || raw_speaker.contains(',')
                || raw_speaker.contains('？')
                || raw_speaker.contains('！')
            {
                return None;
            }
            let speaker = normalize_speaker_name(raw_speaker);
            let tail = line[end..].trim().trim_start_matches([':', '：', '-', ' ']);
            let inline = if tail.is_empty() {
                None
            } else {
                Some(tail.to_string())
            };
            let _ = idx;
            return Some((Some(speaker), norm, sec, inline));
        }
    }

    None
}

fn scan_tokens(line: &str) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    let mut in_tok = false;
    let mut start = 0usize;
    for (idx, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if in_tok {
                out.push((start, idx, &line[start..idx]));
                in_tok = false;
            }
        } else if !in_tok {
            start = idx;
            in_tok = true;
        }
    }
    if in_tok {
        out.push((start, line.len(), &line[start..]));
    }
    out
}

fn split_inline_speaker(rest: &str) -> Option<(String, String)> {
    let sep_idx = rest.find('：').or_else(|| rest.find(':'))?;
    let sep_len = rest[sep_idx..].chars().next()?.len_utf8();
    let left = rest[..sep_idx].trim().trim_matches('*').trim();
    let right = rest[sep_idx + sep_len..].trim();
    if left.is_empty() || left.chars().count() > 20 || right.is_empty() {
        return None;
    }
    if left.contains('。') || left.contains('，') || left.contains(',') {
        return None;
    }
    Some((normalize_speaker_name(left), right.to_string()))
}

fn parse_timestamp_token(raw: &str) -> Option<(String, u64)> {
    let s = raw
        .trim()
        .trim_matches(|c| matches!(c, '[' | ']' | '(' | ')' | '`' | '：' | ':'));
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        return None;
    }
    let parts: Vec<&str> = s.split(':').collect();
    match parts.as_slice() {
        [mm, ss] if mm.len() <= 3 && ss.len() == 2 => {
            let m: u64 = mm.parse().ok()?;
            let sec: u64 = ss.parse().ok()?;
            if sec >= 60 {
                return None;
            }
            Some((format!("{m:02}:{sec:02}"), m * 60 + sec))
        }
        [hh, mm, ss] if hh.len() <= 2 && mm.len() == 2 && ss.len() == 2 => {
            let h: u64 = hh.parse().ok()?;
            let m: u64 = mm.parse().ok()?;
            let sec: u64 = ss.parse().ok()?;
            if m >= 60 || sec >= 60 {
                return None;
            }
            Some((format!("{h:02}:{m:02}:{sec:02}"), h * 3600 + m * 60 + sec))
        }
        _ => None,
    }
}

fn normalize_speaker_name(raw: &str) -> String {
    let stripped = raw.trim().trim_start_matches('@').trim_matches(':').trim_matches('：').trim();
    let collapsed: String = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    for prefix in ["发言人", "说话人"] {
        if let Some(rest) = collapsed.strip_prefix(prefix) {
            let num = rest.trim();
            if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                return format!("说话人 {num}");
            }
        }
    }
    collapsed
}

fn deduplicate_blocks(blocks: Vec<ParsedBlock>) -> (Vec<ParsedBlock>, usize) {
    let norm_texts: Vec<String> = blocks.iter().map(|b| normalize_for_dedup(&b.text)).collect();
    let mut keep = vec![true; blocks.len()];
    let mut removed = 0usize;

    for i in 0..blocks.len() {
        if norm_texts[i].is_empty() {
            keep[i] = false;
            continue;
        }

        // Remove untagged block when a nearby speaker-tagged block has substantially identical text.
        if blocks[i].speaker.is_none() {
            let is_dup = blocks.iter().enumerate().any(|(j, other)| {
                if i == j || !keep[j] || other.speaker.is_none() {
                    return false;
                }
                let index_close = i.abs_diff(j) <= 3;
                let time_close = match (blocks[i].timestamp_sec, other.timestamp_sec) {
                    (Some(a), Some(b)) => a.abs_diff(b) <= 30,
                    _ => false,
                };
                (index_close || time_close) && is_substantial_duplicate(&norm_texts[i], &norm_texts[j])
            });
            if is_dup {
                keep[i] = false;
                removed += 1;
                continue;
            }
        }

        // Also collapse consecutive exact duplicates (same speaker + same timestamp + same normalized text).
        if i > 0 && keep[i - 1] {
            let prev = &blocks[i - 1];
            let cur = &blocks[i];
            if prev.speaker == cur.speaker
                && prev.timestamp == cur.timestamp
                && !norm_texts[i].is_empty()
                && norm_texts[i] == norm_texts[i - 1]
            {
                keep[i] = false;
                removed += 1;
            }
        }
    }

    let kept = blocks
        .into_iter()
        .zip(keep)
        .filter_map(|(blk, k)| k.then_some(blk))
        .collect();
    (kept, removed)
}

fn normalize_for_dedup(s: &str) -> String {
    s.nfc()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn is_substantial_duplicate(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let a_len = a.chars().count();
    let b_len = b.chars().count();
    let (shorter, longer) = (a_len.min(b_len), a_len.max(b_len));
    if shorter >= 6 && (a.contains(b) || b.contains(a)) && (shorter as f64 / longer as f64) >= 0.7 {
        return true;
    }
    if shorter >= 8 {
        let dice = char_bigram_dice(a, b);
        if dice >= 0.85 {
            return true;
        }
    }
    false
}

fn char_bigram_dice(a: &str, b: &str) -> f64 {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    if ac.len() < 2 || bc.len() < 2 {
        return 0.0;
    }
    let mut counts: BTreeMap<(char, char), usize> = BTreeMap::new();
    for pair in ac.windows(2) {
        *counts.entry((pair[0], pair[1])).or_insert(0) += 1;
    }
    let mut overlap = 0usize;
    for pair in bc.windows(2) {
        if let Some(c) = counts.get_mut(&(pair[0], pair[1])) {
            if *c > 0 {
                *c -= 1;
                overlap += 1;
            }
        }
    }
    (2.0 * overlap as f64) / ((ac.len() - 1 + bc.len() - 1) as f64)
}

fn render_markdown(title: &str, date_str: &str, blocks: &[ParsedBlock]) -> String {
    let title_yaml = format_yaml_scalar(title);
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("title: {title_yaml}\n"));
    out.push_str("source: doubao\n");
    out.push_str(&format!("imported_at: {date_str}\n"));
    out.push_str("tags:\n");
    out.push_str("  - 转写\n");
    out.push_str("---\n\n");
    out.push_str(&format!("# {title}\n"));

    for blk in blocks {
        let text = blk.text.trim();
        if text.is_empty() {
            continue;
        }
        out.push('\n');
        match (&blk.speaker, &blk.timestamp) {
            (Some(spk), Some(ts)) => {
                out.push_str(&format!("**{spk}** `[{ts}]`\n{text}\n"));
            }
            (None, Some(ts)) => {
                out.push_str(&format!("`[{ts}]`\n{text}\n"));
            }
            (Some(spk), None) => {
                out.push_str(&format!("**{spk}**\n{text}\n"));
            }
            (None, None) => {
                out.push_str(&format!("{text}\n"));
            }
        }
    }

    out
}

fn norm_key(s: &str) -> String {
    s.trim().nfc().flat_map(char::to_lowercase).collect()
}

fn format_yaml_scalar(value: &str) -> String {
    let trimmed = value.trim();
    let needs_quote = trimmed.is_empty()
        || trimmed.contains(':')
        || trimmed.contains('#')
        || trimmed.contains('\n')
        || trimmed.starts_with('"')
        || trimmed.starts_with('\'')
        || trimmed.starts_with('[')
        || trimmed.starts_with('{');
    if needs_quote {
        serde_json::to_string(trimmed).unwrap_or_else(|_| format!("\"{trimmed}\""))
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn current_utc_date() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub(crate) fn current_utc_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let day_secs = secs % 86_400;
    let hh = day_secs / 3600;
    let mm = (day_secs % 3600) / 60;
    let ss = day_secs % 60;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}{m:02}{d:02}-{hh:02}{mm:02}{ss:02}")
}

/// Howard Hinnant's civil-from-days conversion (days since 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}
