//! Item-level Automerge history extraction and forward-commit time-travel revert APIs
//! for per-locale documents and CAT glossaries.

use crate::config::PolyglotConfig;
use crate::error::PolyglotError;
use crate::storage::automerge_doc::{
    DocumentDocValue, EntryDocValue, FileDocMeta, LocaleDoc, bytes_to_hex,
};
use crate::storage::glossary::{GlossaryTermUpsert, load_glossary_doc};
use crate::storage::glossary_doc::GlossaryTermSnapshot;
use crate::storage::sync::{load_or_create_locale_doc, persist_locale_doc_commit};
use crate::storage::tm::{EntryUpsert, TranslationOrigin};
use crate::storage::{TranslationStore, now_epoch_ms};
use indexmap::IndexMap;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use crate::storage::history_index::{
    LocaleHistoryQuery, WorkspaceHistoryItemRecord, WorkspaceHistoryPage, format_history_preview,
};
pub(crate) use crate::storage::history_index::{
    ensure_history_projection_tables, project_glossary_commit_history,
    project_locale_commit_history,
};

/// Category of an item-level historical change (extensible for future `Note` support).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryItemKind {
    /// Message value (`messages.<id>.body`).
    Message,
    /// Fluent message or term attribute (`messages.<id>.attributes.<attr>`).
    Attribute,
    /// Fluent term value (`terms.<id>.body`).
    Term,
    /// Entry-level translator comment (`messages.<id>.comment` or `terms.<id>.comment`).
    Comment,
    /// File-level resource comments (`files.<rel_path>.resource_comments`).
    ResourceComment,
    /// Plain-text document file (`documents.<rel_path>.content`, e.g. `.md` or `.txt`).
    Document,
    /// Locale-specific collaborative note on a message or document line.
    Note,
    /// Glossary term definition or metadata edit.
    GlossaryTerm,
    /// Glossary per-locale target translation edit.
    GlossaryTranslation,
}

/// Kind of mutation recorded for a historical item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryChangeAction {
    /// Entry or field did not exist before this commit.
    Added,
    /// Entry or field value changed from `previous_value` to `value`.
    Modified,
    /// Entry or field was removed in this commit.
    Deleted,
}

/// Single item-level historical edit in a per-locale Automerge document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocaleHistoryItem {
    /// Materialized SQLite row ID when loaded from `locale_history_items` (`0` for unindexed reads).
    #[serde(default)]
    pub row_id: i64,
    /// `true` when `value` or `previous_value` is a single-line preview and the full text
    /// should be loaded lazily via `read_historical_locale_item_value`.
    #[serde(default)]
    pub is_truncated: bool,
    /// Hex-encoded 32-byte Automerge `ChangeHash` of the commit.
    pub change_hash_hex: String,
    /// Commit timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Human-readable author label recorded on the commit.
    pub author_label: String,
    /// Optional UUID of the author in `people`.
    pub author_person_id: Option<String>,
    /// Hex-encoded Automerge actor ID.
    pub actor_id: String,
    /// Optional commit message.
    pub commit_message: Option<String>,
    /// Locale tag (e.g. `"en"`, `"fr"`).
    pub locale: String,
    /// Relative source file path (e.g. `"ui.mf2"`).
    pub file_path: String,
    /// Entry key (message ID, term ID without leading `-` or file path for resource comments).
    pub entry_key: String,
    /// Attribute name when `kind == HistoryItemKind::Attribute`.
    pub attribute_name: Option<String>,
    /// Kind of item that changed.
    pub kind: HistoryItemKind,
    /// Whether the item was added, modified or deleted.
    pub action: HistoryChangeAction,
    /// Value immediately prior to this commit (`None` if added).
    pub previous_value: Option<String>,
    /// Value at this commit (`None` if deleted).
    pub value: Option<String>,
}

/// Single item-level historical edit in a glossary Automerge document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryHistoryItem {
    /// Materialized SQLite row ID when loaded from `glossary_history_items` (`0` for unindexed reads).
    #[serde(default)]
    pub row_id: i64,
    /// `true` when `value` or `previous_value` is a single-line preview.
    #[serde(default)]
    pub is_truncated: bool,
    /// Hex-encoded 32-byte Automerge `ChangeHash` of the commit.
    pub change_hash_hex: String,
    /// Commit timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Human-readable author label recorded on the commit.
    pub author_label: String,
    /// Optional UUID of the author in `people`.
    pub author_person_id: Option<String>,
    /// Hex-encoded Automerge actor ID.
    pub actor_id: String,
    /// Optional commit message.
    pub commit_message: Option<String>,
    /// Glossary UUID.
    pub glossary_id: String,
    /// File path label (relative `glossaries/<slug>.json` or `"Global glossary"`).
    pub file_label: String,
    /// Glossary term UUID.
    pub term_id: String,
    /// Source-locale term text at this commit (or previous text if deleted).
    pub term_label: String,
    /// Target locale tag when `kind == HistoryItemKind::GlossaryTranslation`.
    pub locale: Option<String>,
    /// Kind of glossary item that changed.
    pub kind: HistoryItemKind,
    /// Whether the item was added, modified or deleted.
    pub action: HistoryChangeAction,
    /// Value immediately prior to this commit (`None` if added).
    pub previous_value: Option<String>,
    /// Value at this commit (`None` if deleted).
    pub value: Option<String>,
}

/// Kind of line in a unified historical-vs-current diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffLineKind {
    /// Unchanged line present in both versions.
    Context,
    /// Line present only in the newer/current version.
    Added,
    /// Line present only in the older/historical version.
    Removed,
}

/// Single line entry produced by [`compute_line_diff`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    /// Whether this line is unchanged context, added or removed.
    pub kind: DiffLineKind,
    /// 1-based line number in the older (historical) text, if present.
    pub old_line: Option<usize>,
    /// 1-based line number in the newer (current) text, if present.
    pub new_line: Option<usize>,
    /// Line content without trailing newline.
    pub text: String,
}

/// Computes a line-level diff transforming `old_text` (historical) into `new_text` (current).
pub fn compute_line_diff(old_text: &str, new_text: &str) -> Vec<DiffLine> {
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mut out = Vec::with_capacity(old_lines.len().max(new_lines.len()));
    for (i, line) in old_lines[..prefix].iter().enumerate() {
        out.push(DiffLine {
            kind: DiffLineKind::Context,
            old_line: Some(i + 1),
            new_line: Some(i + 1),
            text: (*line).to_string(),
        });
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];
    diff_middle_lines(old_mid, new_mid, prefix, &mut out);

    let old_tail_start = old_lines.len() - suffix;
    let new_tail_start = new_lines.len() - suffix;
    for i in 0..suffix {
        out.push(DiffLine {
            kind: DiffLineKind::Context,
            old_line: Some(old_tail_start + i + 1),
            new_line: Some(new_tail_start + i + 1),
            text: old_lines[old_tail_start + i].to_string(),
        });
    }
    out
}

fn diff_middle_lines(old_mid: &[&str], new_mid: &[&str], offset: usize, out: &mut Vec<DiffLine>) {
    let n = old_mid.len();
    let m = new_mid.len();
    if n == 0 {
        emit_all_added(new_mid, offset, out);
        return;
    }
    if m == 0 {
        emit_all_removed(old_mid, offset, out);
        return;
    }

    let (old_ids, new_ids) = intern_lines(old_mid, new_mid);
    let max_d = (n + m).min(4_096);
    let Some(trace) = myers_forward(&old_ids, &new_ids, max_d) else {
        emit_all_removed(old_mid, offset, out);
        emit_all_added(new_mid, offset, out);
        return;
    };
    myers_backtrack(&trace, old_mid, new_mid, offset, out);
}

fn emit_all_removed(old_mid: &[&str], offset: usize, out: &mut Vec<DiffLine>) {
    for (i, line) in old_mid.iter().enumerate() {
        out.push(DiffLine {
            kind: DiffLineKind::Removed,
            old_line: Some(offset + i + 1),
            new_line: None,
            text: (*line).to_string(),
        });
    }
}

fn emit_all_added(new_mid: &[&str], offset: usize, out: &mut Vec<DiffLine>) {
    for (j, line) in new_mid.iter().enumerate() {
        out.push(DiffLine {
            kind: DiffLineKind::Added,
            old_line: None,
            new_line: Some(offset + j + 1),
            text: (*line).to_string(),
        });
    }
}

fn intern_lines<'a>(old_mid: &[&'a str], new_mid: &[&'a str]) -> (Vec<u32>, Vec<u32>) {
    let mut table: std::collections::HashMap<&'a str, u32> =
        std::collections::HashMap::with_capacity(old_mid.len() + new_mid.len());
    let mut next_id = 0u32;
    let mut intern = |line: &'a str| -> u32 {
        if let Some(&id) = table.get(line) {
            id
        } else {
            let id = next_id;
            next_id = next_id.saturating_add(1);
            table.insert(line, id);
            id
        }
    };
    let old_ids = old_mid.iter().map(|l| intern(l)).collect();
    let new_ids = new_mid.iter().map(|l| intern(l)).collect();
    (old_ids, new_ids)
}

fn myers_forward(a: &[u32], b: &[u32], max_d: usize) -> Option<Vec<Vec<usize>>> {
    let n = a.len();
    let m = b.len();
    let mut v = vec![0usize; 2 * max_d + 1];
    let mut trace: Vec<Vec<usize>> = Vec::new();
    let offset = max_d as isize;

    for d in 0..=max_d {
        if d > 0 {
            let prev_d = d - 1;
            trace.push(v[(max_d - prev_d)..=(max_d + prev_d)].to_vec());
        }
        let d_isize = d as isize;
        let mut k = -d_isize;
        while k <= d_isize {
            let idx = (k + offset) as usize;
            let go_down = k == -d_isize || (k != d_isize && v[idx - 1] < v[idx + 1]);
            let mut x = if go_down { v[idx + 1] } else { v[idx - 1] + 1 };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && a[x] == b[y] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                return Some(trace);
            }
            k += 2;
        }
    }
    None
}

fn myers_backtrack(
    trace: &[Vec<usize>],
    old_mid: &[&str],
    new_mid: &[&str],
    offset: usize,
    out: &mut Vec<DiffLine>,
) {
    let mut rev_lines: Vec<DiffLine> = Vec::with_capacity(old_mid.len().max(new_mid.len()));
    let mut x = old_mid.len();
    let mut y = new_mid.len();

    for d in (1..=trace.len()).rev() {
        let prev_v = &trace[d - 1];
        let prev_offset = (d - 1) as isize;
        let d_isize = d as isize;
        let k = x as isize - y as isize;
        let go_down = k == -d_isize
            || (k != d_isize
                && prev_v[(k - 1 + prev_offset) as usize] < prev_v[(k + 1 + prev_offset) as usize]);
        let prev_k = if go_down { k + 1 } else { k - 1 };
        let prev_x = prev_v[(prev_k + prev_offset) as usize];
        let prev_y = (prev_x as isize - prev_k) as usize;

        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            rev_lines.push(DiffLine {
                kind: DiffLineKind::Context,
                old_line: Some(offset + x + 1),
                new_line: Some(offset + y + 1),
                text: old_mid[x].to_string(),
            });
        }
        if x == prev_x && y > prev_y {
            y -= 1;
            rev_lines.push(DiffLine {
                kind: DiffLineKind::Added,
                old_line: None,
                new_line: Some(offset + y + 1),
                text: new_mid[y].to_string(),
            });
        } else if x > prev_x {
            x -= 1;
            rev_lines.push(DiffLine {
                kind: DiffLineKind::Removed,
                old_line: Some(offset + x + 1),
                new_line: None,
                text: old_mid[x].to_string(),
            });
        }
    }

    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        rev_lines.push(DiffLine {
            kind: DiffLineKind::Context,
            old_line: Some(offset + x + 1),
            new_line: Some(offset + y + 1),
            text: old_mid[x].to_string(),
        });
    }

    rev_lines.reverse();
    out.extend(rev_lines);
}

/// Formats a Unix epoch millisecond timestamp as a concise human-readable UTC date/time
/// string (`YYYY-MM-DD HH:MM`) for history lists and CLI output.
pub fn format_history_timestamp(epoch_ms: i64) -> String {
    match jiff::Timestamp::from_millisecond(epoch_ms) {
        Ok(ts) => ts.strftime("%Y-%m-%d %H:%M").to_string(),
        Err(_) => epoch_ms.to_string(),
    }
}

/// Summary returned after reverting a historical item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertResult {
    /// Hex-encoded Automerge change hash of the new forward revert commit (if state changed).
    pub change_hash_hex: Option<String>,
    /// On-disk files materialized as a result of the revert.
    pub materialized_paths: Vec<PathBuf>,
}

/// Cursor identifying where to resume paginated newest-first history extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPageCursor {
    /// Exclusive upper bound on commit index (walks backwards newest -> oldest).
    pub next_commit_end: usize,
    /// Number of touched keys already processed within commit `next_commit_end - 1`.
    pub key_offset_in_commit: usize,
}

/// Single page of newest-first locale history items with a cursor for lazy pagination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleHistoryPage {
    /// Historical items in this page, ordered newest-first.
    pub items: Vec<LocaleHistoryItem>,
    /// Cursor to pass to the next `list_locale_history_page` call, if more history remains.
    pub next_cursor: Option<HistoryPageCursor>,
    /// Keyset pagination cursor (`row_id` of the last item) for `query_locale_history_page`.
    pub next_before_row_id: Option<i64>,
    /// `true` when additional older history items exist beyond this page.
    pub has_more: bool,
}

/// Single page of newest-first glossary history items with a cursor for lazy pagination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryHistoryPage {
    /// Historical items in this page, ordered newest-first.
    pub items: Vec<GlossaryHistoryItem>,
    /// Cursor to pass to the next `list_glossary_history_page` call, if more history remains.
    pub next_cursor: Option<HistoryPageCursor>,
    /// Keyset pagination cursor (`row_id` of the last item) for `query_glossary_history_page`.
    pub next_before_row_id: Option<i64>,
    /// `true` when additional older history items exist beyond this page.
    pub has_more: bool,
}

#[derive(Clone, Copy)]
enum LocaleTouchedSection {
    Message,
    File,
    Document,
    MessageNote,
    DocumentNote,
}

pub(crate) struct ChangeRowMeta {
    pub(crate) change_hash: Vec<u8>,
    pub(crate) change_bytes: Vec<u8>,
    pub(crate) actor_id: String,
    pub(crate) author_person_id: Option<String>,
    pub(crate) author_label: String,
    pub(crate) commit_message: Option<String>,
    pub(crate) created_at: i64,
}

fn parse_change_hashes(
    rows: &[ChangeRowMeta],
) -> Result<Vec<automerge::ChangeHash>, PolyglotError> {
    rows.iter()
        .map(|row| {
            automerge::ChangeHash::try_from(row.change_hash.as_slice()).map_err(|_| {
                PolyglotError::Storage("invalid 32-byte Automerge change hash".to_string())
            })
        })
        .collect()
}

impl TranslationStore {
    /// Extracts a single page of up to `page_size` newest-first locale history items, resuming from
    /// `cursor` when loading subsequent pages on scroll.
    ///
    /// When `edited_only` is `true`, skips locales with only an initial commit (zero Automerge
    /// deserialization) and restricts commit #0 to keys that were subsequently modified or deleted,
    /// avoiding reading untouched initial-sync entries.
    pub fn list_locale_history_page(
        &self,
        project_id: i64,
        locale: &str,
        cursor: Option<HistoryPageCursor>,
        page_size: usize,
        edited_only: bool,
    ) -> Result<LocaleHistoryPage, PolyglotError> {
        if page_size == 0 {
            return Ok(LocaleHistoryPage {
                items: Vec::new(),
                next_cursor: cursor,
                next_before_row_id: None,
                has_more: false,
            });
        }
        let doc_row: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
                params![project_id, locale],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((doc_id, snapshot)) = doc_row else {
            return Ok(LocaleHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: None,
                has_more: false,
            });
        };

        let rows = load_locale_change_rows(&self.conn, doc_id)?;
        if rows.is_empty() || (edited_only && rows.len() <= 1) {
            return Ok(LocaleHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: None,
                has_more: false,
            });
        }

        let hashes = parse_change_hashes(&rows)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let mut full_doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;
        let edited_keys = edited_only.then(|| collect_edited_locale_keys(&mut full_doc, &hashes));

        let mut commit_end = cursor.map_or(rows.len(), |c| c.next_commit_end.min(rows.len()));
        let mut key_offset = cursor.map_or(0, |c| c.key_offset_in_commit);
        let mut items = Vec::with_capacity(page_size);

        while commit_end > 0 {
            let idx = commit_end - 1;
            let before = if idx == 0 {
                &[][..]
            } else {
                &hashes[idx - 1..idx]
            };
            let after = &hashes[idx..=idx];
            let mut touched = full_doc.diff_touched_keys(before, after);
            if idx == 0
                && let Some(ref allowed) = edited_keys
            {
                touched.messages.retain(|k| allowed.messages.contains(k));
                touched.terms.retain(|k| allowed.terms.contains(k));
                touched.files.retain(|k| allowed.files.contains(k));
                touched.documents.retain(|k| allowed.documents.contains(k));
                touched
                    .message_notes
                    .retain(|k| allowed.message_notes.contains(k));
                touched
                    .document_notes
                    .retain(|k| allowed.document_notes.contains(k));
            }
            let next_cursor = extract_locale_commit_slice(
                &full_doc, &touched, before, after, &rows[idx], locale, commit_end, key_offset,
                page_size, &mut items,
            )?;
            if items.len() >= page_size {
                return Ok(LocaleHistoryPage {
                    items,
                    has_more: next_cursor.is_some(),
                    next_cursor,
                    next_before_row_id: None,
                });
            }
            commit_end = idx;
            key_offset = 0;
        }

        Ok(LocaleHistoryPage {
            items,
            next_cursor: None,
            next_before_row_id: None,
            has_more: false,
        })
    }

    /// Extracts item-level historical edits (messages, attributes, terms, comments and resource
    /// comments) for `(project_id, locale)`, ordered newest-first, covering up to `limit_changes`
    /// most recent Automerge commits.
    pub fn list_locale_history_items(
        &self,
        project_id: i64,
        locale: &str,
        limit_changes: usize,
    ) -> Result<Vec<LocaleHistoryItem>, PolyglotError> {
        if limit_changes == 0 {
            return Ok(Vec::new());
        }
        let doc_row: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
                params![project_id, locale],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((doc_id, snapshot)) = doc_row else {
            return Ok(Vec::new());
        };

        let rows = load_locale_change_rows(&self.conn, doc_id)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let hashes = parse_change_hashes(&rows)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let mut full_doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;

        let start_ix = rows.len().saturating_sub(limit_changes);
        let mut items = Vec::new();
        for idx in (start_ix..rows.len()).rev() {
            let before = if idx == 0 {
                &[][..]
            } else {
                &hashes[idx - 1..idx]
            };
            let after = &hashes[idx..=idx];
            let touched = full_doc.diff_touched_keys(before, after);
            let _ = extract_locale_commit_slice(
                &full_doc,
                &touched,
                before,
                after,
                &rows[idx],
                locale,
                idx + 1,
                0,
                usize::MAX,
                &mut items,
            )?;
        }

        Ok(items)
    }

    /// Extracts the complete newest-first history (message body and translator comment edits)
    /// for a single `entry_key` in `(project_id, locale)` without running full-document diffs.
    pub fn list_locale_entry_history(
        &self,
        project_id: i64,
        locale: &str,
        entry_key: &str,
    ) -> Result<Vec<LocaleHistoryItem>, PolyglotError> {
        let doc_row: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
                params![project_id, locale],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((doc_id, snapshot)) = doc_row else {
            return Ok(Vec::new());
        };

        let rows = load_locale_change_rows(&self.conn, doc_id)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let hashes = parse_change_hashes(&rows)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let full_doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;

        let mut per_commit: Vec<Vec<LocaleHistoryItem>> = Vec::new();
        let mut prev_entry: Option<EntryDocValue> = None;

        for (idx, meta) in rows.iter().enumerate() {
            let heads = &hashes[idx..=idx];
            let msgs_id = full_doc.section_map_at("messages", heads)?;
            let curr_entry = full_doc.read_entry_history_fields_in_section_at(
                msgs_id.as_ref(),
                entry_key,
                heads,
            )?;
            let mut commit_items = Vec::new();
            diff_single_entry(
                entry_key,
                prev_entry.as_ref(),
                curr_entry.as_ref(),
                HistoryItemKind::Message,
                meta,
                locale,
                &mut commit_items,
            );
            if !commit_items.is_empty() {
                per_commit.push(commit_items);
            }
            prev_entry = curr_entry;
        }

        let mut items = Vec::with_capacity(per_commit.iter().map(Vec::len).sum());
        for batch in per_commit.into_iter().rev() {
            items.extend(batch);
        }
        Ok(items)
    }

    /// Extracts the complete newest-first history for a single plain-text document (`rel_path`)
    /// in `(project_id, locale)` without running full-document diffs across unrelated items.
    pub fn list_locale_document_history(
        &self,
        project_id: i64,
        locale: &str,
        rel_path: &str,
    ) -> Result<Vec<LocaleHistoryItem>, PolyglotError> {
        let doc_row: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
                params![project_id, locale],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((doc_id, snapshot)) = doc_row else {
            return Ok(Vec::new());
        };

        let rows = load_locale_change_rows(&self.conn, doc_id)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let hashes = parse_change_hashes(&rows)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let full_doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;

        let mut per_commit: Vec<Vec<LocaleHistoryItem>> = Vec::new();
        let mut prev_doc: Option<DocumentDocValue> = None;

        for (idx, meta) in rows.iter().enumerate() {
            let heads = &hashes[idx..=idx];
            let docs_id = full_doc.section_map_at("documents", heads)?;
            let curr_doc =
                full_doc.read_document_in_section_at(docs_id.as_ref(), rel_path, heads)?;
            let mut commit_items = Vec::new();
            diff_single_document(
                rel_path,
                prev_doc.as_ref(),
                curr_doc.as_ref(),
                meta,
                locale,
                &mut commit_items,
            );
            if !commit_items.is_empty() {
                per_commit.push(commit_items);
            }
            prev_doc = curr_doc;
        }

        let mut items = Vec::with_capacity(per_commit.iter().map(Vec::len).sum());
        for batch in per_commit.into_iter().rev() {
            items.extend(batch);
        }
        Ok(items)
    }

    /// Reads the current live value for a locale item (document, message, comment or resource
    /// comment) for historical-vs-current diff comparisons.
    ///
    /// Uses O(1) indexed SQLite projections (`entries`, `source_files`, `search_documents`) first
    /// to avoid replaying the full Automerge change log on every diff open, falling back to a
    /// single-key Automerge read only when the projection row is absent.
    pub fn read_current_locale_item_value(
        &self,
        project_id: i64,
        locale: &str,
        entry_key: &str,
        kind: HistoryItemKind,
    ) -> Result<Option<String>, PolyglotError> {
        match kind {
            HistoryItemKind::Message => {
                let row: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT raw_body FROM entries
                         WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                        params![project_id, locale, entry_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                return Ok(row);
            }
            HistoryItemKind::Comment => {
                let row: Option<Option<String>> = self
                    .conn
                    .query_row(
                        "SELECT comment FROM entries
                         WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                        params![project_id, locale, entry_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                return Ok(row.flatten());
            }
            HistoryItemKind::ResourceComment => {
                let raw: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT resource_comments_json FROM source_files
                         WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
                        params![project_id, locale, entry_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                let comments: Vec<String> = raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                return Ok((!comments.is_empty()).then(|| comments.join("\n")));
            }
            HistoryItemKind::Document => {}
            HistoryItemKind::Note => {
                let msg_body: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT body FROM locale_notes
                         WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'message' AND target_key = ?3",
                        params![project_id, locale, entry_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                if msg_body.is_some() {
                    return Ok(msg_body);
                }
                let doc_body: Option<String> = self
                    .conn
                    .query_row(
                        "SELECT body FROM locale_notes
                         WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'document'
                           AND (target_key = ?3 OR id = ?3)
                         LIMIT 1",
                        params![project_id, locale, entry_key],
                        |r| r.get(0),
                    )
                    .optional()?;
                return Ok(doc_body);
            }
            HistoryItemKind::Attribute
            | HistoryItemKind::Term
            | HistoryItemKind::GlossaryTerm
            | HistoryItemKind::GlossaryTranslation => return Ok(None),
        }

        let doc_row: Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
                params![project_id, locale],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((doc_id, snapshot)) = doc_row else {
            return Ok(None);
        };
        let rows = load_locale_change_rows(&self.conn, doc_id)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let live_doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;
        live_doc.read_document_content(entry_key)
    }

    /// Extracts a single page of up to `page_size` newest-first glossary history items, resuming
    /// from `cursor` when loading subsequent pages on scroll.
    ///
    /// When `edited_only` is `true`, skips glossaries with only an initial commit and restricts
    /// commit #0 to term IDs touched in subsequent commits.
    pub fn list_glossary_history_page(
        &self,
        glossary_id: &str,
        cursor: Option<HistoryPageCursor>,
        page_size: usize,
        edited_only: bool,
    ) -> Result<GlossaryHistoryPage, PolyglotError> {
        if page_size == 0 {
            return Ok(GlossaryHistoryPage {
                items: Vec::new(),
                next_cursor: cursor,
                next_before_row_id: None,
                has_more: false,
            });
        }
        let doc_row: Option<(Vec<u8>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT d.doc_snapshot, g.disk_path
                 FROM glossary_automerge_docs d
                 JOIN glossaries g ON g.id = d.glossary_id
                 WHERE d.glossary_id = ?1",
                params![glossary_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((snapshot, disk_path)) = doc_row else {
            return Ok(GlossaryHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: None,
                has_more: false,
            });
        };

        let file_label = format_glossary_file_label(disk_path.as_deref());
        let rows = load_glossary_change_rows(&self.conn, glossary_id)?;
        if rows.is_empty() || (edited_only && rows.len() <= 1) {
            return Ok(GlossaryHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: None,
                has_more: false,
            });
        }

        let hashes = parse_change_hashes(&rows)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let mut full_doc =
            crate::storage::glossary_doc::GlossaryDoc::load_from_parts(&snapshot, &all_bytes)?;
        let edited_terms =
            edited_only.then(|| collect_edited_glossary_terms(&mut full_doc, &hashes));

        let mut commit_end = cursor.map_or(rows.len(), |c| c.next_commit_end.min(rows.len()));
        let mut key_offset = cursor.map_or(0, |c| c.key_offset_in_commit);
        let mut items = Vec::with_capacity(page_size);

        while commit_end > 0 {
            let idx = commit_end - 1;
            let before = if idx == 0 {
                &[][..]
            } else {
                &hashes[idx - 1..idx]
            };
            let after = &hashes[idx..=idx];
            let mut touched = full_doc.diff_touched_term_ids(before, after);
            if idx == 0
                && let Some(ref allowed) = edited_terms
            {
                touched.retain(|id| allowed.contains(id));
            }
            let next_cursor = extract_glossary_commit_slice(
                &full_doc,
                &touched,
                before,
                after,
                &rows[idx],
                glossary_id,
                &file_label,
                commit_end,
                key_offset,
                page_size,
                &mut items,
            )?;
            if items.len() >= page_size {
                return Ok(GlossaryHistoryPage {
                    items,
                    has_more: next_cursor.is_some(),
                    next_cursor,
                    next_before_row_id: None,
                });
            }
            commit_end = idx;
            key_offset = 0;
        }

        Ok(GlossaryHistoryPage {
            items,
            next_cursor: None,
            next_before_row_id: None,
            has_more: false,
        })
    }

    /// Extracts item-level historical edits (terms and per-locale translations) for `glossary_id`,
    /// ordered newest-first, covering up to `limit_changes` most recent Automerge commits.
    pub fn list_glossary_history_items(
        &self,
        glossary_id: &str,
        limit_changes: usize,
    ) -> Result<Vec<GlossaryHistoryItem>, PolyglotError> {
        if limit_changes == 0 {
            return Ok(Vec::new());
        }
        let doc_row: Option<(Vec<u8>, Option<String>)> = self
            .conn
            .query_row(
                "SELECT d.doc_snapshot, g.disk_path
                 FROM glossary_automerge_docs d
                 JOIN glossaries g ON g.id = d.glossary_id
                 WHERE d.glossary_id = ?1",
                params![glossary_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((snapshot, disk_path)) = doc_row else {
            return Ok(Vec::new());
        };

        let file_label = format_glossary_file_label(disk_path.as_deref());
        let rows = load_glossary_change_rows(&self.conn, glossary_id)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let hashes = parse_change_hashes(&rows)?;
        let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.change_bytes.clone()).collect();
        let mut full_doc =
            crate::storage::glossary_doc::GlossaryDoc::load_from_parts(&snapshot, &all_bytes)?;

        let start_ix = rows.len().saturating_sub(limit_changes);
        let mut items = Vec::new();
        for idx in (start_ix..rows.len()).rev() {
            let before = if idx == 0 {
                &[][..]
            } else {
                &hashes[idx - 1..idx]
            };
            let after = &hashes[idx..=idx];
            let touched = full_doc.diff_touched_term_ids(before, after);
            let _ = extract_glossary_commit_slice(
                &full_doc,
                &touched,
                before,
                after,
                &rows[idx],
                glossary_id,
                &file_label,
                idx + 1,
                0,
                usize::MAX,
                &mut items,
            )?;
        }

        Ok(items)
    }

    /// Reverts a single locale item (message, attribute, term, entry comment or resource comment)
    /// to its historical state at `target_change_hash_hex`, committing a new forward Automerge
    /// change, updating SQLite/FTS5 and materializing the affected source file to disk.
    #[allow(clippy::too_many_arguments)]
    pub fn revert_locale_history_item(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        entry_key: &str,
        attribute_name: Option<&str>,
        kind: HistoryItemKind,
        target_change_hash_hex: &str,
        restore_deleted_previous: bool,
    ) -> Result<RevertResult, PolyglotError> {
        let project = self.sync_project_config(project_root, config)?;
        let (doc_id, mut live_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;

        let target_hash = resolve_revert_target_hash(
            &self.conn,
            "SELECT change_hash FROM automerge_changes WHERE doc_id = ?1 ORDER BY id ASC",
            params![doc_id],
            target_change_hash_hex,
            restore_deleted_previous,
        )?;
        let hist_doc = live_doc.fork_at_hash(&target_hash)?;
        let short_hash = &target_change_hash_hex[..target_change_hash_hex.len().min(7)];

        match kind {
            HistoryItemKind::Message | HistoryItemKind::Comment => self.revert_message_field(
                project_root,
                config,
                locale,
                entry_key,
                attribute_name,
                kind,
                &live_doc,
                &hist_doc,
                short_hash,
            ),
            HistoryItemKind::ResourceComment => self.revert_resource_comments(
                project_root,
                config,
                project.id,
                doc_id,
                change_count,
                locale,
                entry_key,
                &mut live_doc,
                &hist_doc,
                short_hash,
            ),
            HistoryItemKind::Document => self.revert_document(
                project_root,
                config,
                locale,
                entry_key,
                &hist_doc,
                short_hash,
            ),
            HistoryItemKind::Note => self.revert_note(
                project_root,
                config,
                locale,
                entry_key,
                attribute_name,
                &hist_doc,
                short_hash,
            ),
            HistoryItemKind::Attribute
            | HistoryItemKind::Term
            | HistoryItemKind::GlossaryTerm
            | HistoryItemKind::GlossaryTranslation => Err(PolyglotError::Storage(
                "use revert_glossary_history_item for glossary history entries".into(),
            )),
        }
    }

    /// Reverts a single glossary term (or restores a deleted term) to its historical state at
    /// `target_change_hash_hex`, committing a new forward Automerge change, updating SQLite/FTS5
    /// and materializing `glossaries/<slug>.json` if materialized.
    pub fn revert_glossary_history_item(
        &mut self,
        glossary_id: &str,
        term_id: &str,
        target_change_hash_hex: &str,
        restore_deleted_previous: bool,
    ) -> Result<RevertResult, PolyglotError> {
        let (mut live_doc, _) = load_glossary_doc(&self.conn, glossary_id)?;
        let target_hash = resolve_revert_target_hash(
            &self.conn,
            "SELECT change_hash FROM glossary_automerge_changes WHERE glossary_id = ?1 ORDER BY id ASC",
            params![glossary_id],
            target_change_hash_hex,
            restore_deleted_previous,
        )?;
        let hist_doc = live_doc.fork_at_hash(&target_hash)?;
        let hist_terms = hist_doc.read_terms()?;
        let short_hash = &target_change_hash_hex[..target_change_hash_hex.len().min(7)];

        let Some(snap) = hist_terms.get(term_id) else {
            let current_term: Option<String> = self
                .conn
                .query_row(
                    "SELECT term FROM glossary_terms WHERE id = ?1",
                    params![term_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(term_text) = current_term {
                self.delete_glossary_terms(glossary_id, &[term_text], None)?;
            }
            let mat = self
                .materialize_glossary(glossary_id)?
                .into_iter()
                .collect();
            return Ok(RevertResult {
                change_hash_hex: latest_glossary_change_hex(&self.conn, glossary_id)?,
                materialized_paths: mat,
            });
        };

        let translations: IndexMap<String, String> = snap
            .translations
            .iter()
            .map(|(loc, tr)| (loc.clone(), tr.translation.clone()))
            .collect();
        let upsert = GlossaryTermUpsert {
            term: snap.term.clone(),
            case_sensitive: snap.case_sensitive,
            exact_match: snap.exact_match,
            part_of_speech: snap.part_of_speech.clone(),
            definition: snap.definition.clone(),
            notes: snap.notes.clone(),
            replacement: snap.replacement.clone(),
            translations,
        };
        let _ = short_hash;
        self.upsert_glossary_terms(glossary_id, &[upsert], None)?;
        let mat = self
            .materialize_glossary(glossary_id)?
            .into_iter()
            .collect();
        Ok(RevertResult {
            change_hash_hex: latest_glossary_change_hex(&self.conn, glossary_id)?,
            materialized_paths: mat,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn revert_message_field(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        entry_key: &str,
        attribute_name: Option<&str>,
        kind: HistoryItemKind,
        live_doc: &LocaleDoc,
        hist_doc: &LocaleDoc,
        short_hash: &str,
    ) -> Result<RevertResult, PolyglotError> {
        let hist_msgs = hist_doc.read_messages()?;
        let live_msgs = live_doc.read_messages()?;
        let Some(hist_entry) = hist_msgs.get(entry_key) else {
            return Err(PolyglotError::Storage(format!(
                "message '{entry_key}' did not exist at revision {short_hash}"
            )));
        };

        let mut next = live_msgs
            .get(entry_key)
            .cloned()
            .unwrap_or_else(|| hist_entry.clone());

        match kind {
            HistoryItemKind::Message => {
                next.body = hist_entry.body.clone();
            }
            HistoryItemKind::Comment => {
                next.comment = hist_entry.comment.clone();
            }
            _ => {}
        }

        let upsert = EntryUpsert {
            key: entry_key.to_string(),
            body: next.body,
            attributes: next.attributes,
            // Pass `Some("")` to explicitly clear a comment when reverting to `None`.
            comment: Some(next.comment.unwrap_or_default()),
            file: Some(next.file),
            approved_identical: next.approved_identical_source_hash.is_some(),
        };
        let label = match kind {
            HistoryItemKind::Comment => format!("{entry_key} comment"),
            _ => entry_key.to_string(),
        };
        let _ = attribute_name;
        let msg = format!("Revert {label} to {short_hash}");
        let written = self.upsert_entries(
            project_root,
            config,
            locale,
            &[upsert],
            TranslationOrigin::Human,
            None,
            Some(&msg),
        )?;
        let project = self.sync_project_config(project_root, config)?;
        let hash_hex = latest_locale_change_hex(&self.conn, project.id, locale)?;
        Ok(RevertResult {
            change_hash_hex: hash_hex,
            materialized_paths: written,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn revert_resource_comments(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        project_id: i64,
        doc_id: i64,
        change_count: i64,
        locale: &str,
        rel_path: &str,
        live_doc: &mut LocaleDoc,
        hist_doc: &LocaleDoc,
        short_hash: &str,
    ) -> Result<RevertResult, PolyglotError> {
        let hist_files = hist_doc.read_files()?;
        let live_files = live_doc.read_files()?;
        let hist_comments = hist_files
            .get(rel_path)
            .map(|f| f.resource_comments.clone())
            .unwrap_or_default();
        let mut next_meta = live_files.get(rel_path).cloned().unwrap_or_default();
        next_meta.resource_comments = hist_comments.clone();
        live_doc.upsert_file_meta(rel_path, &next_meta)?;

        let msg = format!("Revert {rel_path} resource comments to {short_hash}");
        let label = self.local_person.display_name.clone();
        let pid = self.local_person.id.clone();
        let change_hash = persist_locale_doc_commit(
            &self.conn,
            doc_id,
            live_doc,
            change_count,
            Some(&pid),
            Some(&label),
            Some(&msg),
        )?;

        let comments_json = serde_json::to_string(&hist_comments)?;
        self.conn.execute(
            "UPDATE source_files SET resource_comments_json = ?1, updated_at = ?2
             WHERE project_id = ?3 AND locale = ?4 AND rel_path = ?5",
            params![comments_json, now_epoch_ms(), project_id, locale, rel_path],
        )?;

        let mat = self.materialize_project_to_disk(project_root, config, Some(locale))?;
        Ok(RevertResult {
            change_hash_hex: change_hash.as_deref().map(bytes_to_hex),
            materialized_paths: mat.files_written,
        })
    }

    fn revert_document(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        rel_path: &str,
        hist_doc: &LocaleDoc,
        short_hash: &str,
    ) -> Result<RevertResult, PolyglotError> {
        let hist_docs = hist_doc.read_documents()?;
        let Some(hist_entry) = hist_docs.get(rel_path) else {
            return Err(PolyglotError::Storage(format!(
                "document '{rel_path}' did not exist at revision {short_hash}"
            )));
        };
        let msg = format!("Revert document {rel_path} to {short_hash}");
        let author = self.local_person.display_name.clone();
        let out_path = self.upsert_document_and_materialize_with_meta(
            project_root,
            config,
            locale,
            rel_path,
            &hist_entry.content,
            hist_entry.is_flat_file,
            TranslationOrigin::Human,
            Some(&author),
            Some(&msg),
        )?;
        let project = self.sync_project_config(project_root, config)?;
        let hash_hex = latest_locale_change_hex(&self.conn, project.id, locale)?;
        Ok(RevertResult {
            change_hash_hex: hash_hex,
            materialized_paths: vec![out_path],
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn revert_note(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        entry_key: &str,
        attribute_name: Option<&str>,
        hist_doc: &LocaleDoc,
        short_hash: &str,
    ) -> Result<RevertResult, PolyglotError> {
        if let Some(note_id) = attribute_name {
            let hist_notes = hist_doc.read_document_notes()?;
            let Some(hist_note) = hist_notes.into_iter().find(|n| n.id == note_id) else {
                return Err(PolyglotError::Storage(format!(
                    "document note '{note_id}' did not exist at revision {short_hash}"
                )));
            };
            self.upsert_document_note(
                project_root,
                config,
                locale,
                &hist_note.rel_path,
                Some(note_id),
                hist_note.line,
                &hist_note.body,
            )?;
        } else {
            let hist_notes = hist_doc.read_message_notes()?;
            let Some(hist_note) = hist_notes.get(entry_key) else {
                return Err(PolyglotError::Storage(format!(
                    "message note '{entry_key}' did not exist at revision {short_hash}"
                )));
            };
            self.upsert_message_note(project_root, config, locale, entry_key, &hist_note.body)?;
        }
        let project = self.sync_project_config(project_root, config)?;
        let hash_hex = latest_locale_change_hex(&self.conn, project.id, locale)?;
        Ok(RevertResult {
            change_hash_hex: hash_hex,
            materialized_paths: Vec::new(),
        })
    }
}

fn load_locale_change_rows(
    conn: &rusqlite::Connection,
    doc_id: i64,
) -> Result<Vec<ChangeRowMeta>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT change_hash, change_bytes, actor_id, author_person_id, author_label, message, created_at
         FROM automerge_changes WHERE doc_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![doc_id], map_change_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn load_glossary_change_rows(
    conn: &rusqlite::Connection,
    glossary_id: &str,
) -> Result<Vec<ChangeRowMeta>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT change_hash, change_bytes, actor_id, author_person_id, author_label, message, created_at
         FROM glossary_automerge_changes WHERE glossary_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![glossary_id], map_change_row)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
}

fn map_change_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChangeRowMeta> {
    let actor_id: String = row.get(2)?;
    let author_label: Option<String> = row.get(4)?;
    let fallback = if actor_id.len() >= 8 {
        actor_id[..8].to_string()
    } else {
        "Local User".to_string()
    };
    Ok(ChangeRowMeta {
        change_hash: row.get(0)?,
        change_bytes: row.get(1)?,
        actor_id,
        author_person_id: row.get(3)?,
        author_label: author_label
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback),
        commit_message: row.get(5)?,
        created_at: row.get(6)?,
    })
}

pub(crate) fn resolve_revert_target_hash<P: rusqlite::Params>(
    conn: &rusqlite::Connection,
    sql: &str,
    params: P,
    target_hex: &str,
    restore_deleted_previous: bool,
) -> Result<Vec<u8>, PolyglotError> {
    let target_bytes = hex_to_bytes(target_hex)?;
    if !restore_deleted_previous {
        return Ok(target_bytes);
    }
    let mut stmt = conn.prepare(sql)?;
    let hashes: Vec<Vec<u8>> = stmt
        .query_map(params, |r| r.get::<_, Vec<u8>>(0))?
        .collect::<Result<_, _>>()?;
    let Some(pos) = hashes.iter().position(|h| h == &target_bytes) else {
        return Err(PolyglotError::Storage(format!(
            "change hash '{target_hex}' not found in history"
        )));
    };
    if pos == 0 {
        return Err(PolyglotError::Storage(
            "cannot restore previous version before the first commit".into(),
        ));
    }
    Ok(hashes[pos - 1].clone())
}

fn collect_edited_locale_keys(
    full_doc: &mut LocaleDoc,
    hashes: &[automerge::ChangeHash],
) -> crate::storage::automerge_doc::LocaleTouchedKeys {
    let mut edited = crate::storage::automerge_doc::LocaleTouchedKeys::default();
    for idx in 1..hashes.len() {
        let touched = full_doc.diff_touched_keys(&hashes[idx - 1..idx], &hashes[idx..=idx]);
        edited.messages.extend(touched.messages);
        edited.terms.extend(touched.terms);
        edited.files.extend(touched.files);
        edited.documents.extend(touched.documents);
        edited.message_notes.extend(touched.message_notes);
        edited.document_notes.extend(touched.document_notes);
    }
    edited
}

fn collect_edited_glossary_terms(
    full_doc: &mut crate::storage::glossary_doc::GlossaryDoc,
    hashes: &[automerge::ChangeHash],
) -> indexmap::IndexSet<String> {
    let mut edited = indexmap::IndexSet::new();
    for idx in 1..hashes.len() {
        edited.extend(full_doc.diff_touched_term_ids(&hashes[idx - 1..idx], &hashes[idx..=idx]));
    }
    edited
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_locale_commit_slice(
    full_doc: &LocaleDoc,
    touched: &crate::storage::automerge_doc::LocaleTouchedKeys,
    before: &[automerge::ChangeHash],
    after: &[automerge::ChangeHash],
    meta: &ChangeRowMeta,
    locale: &str,
    commit_end: usize,
    key_offset: usize,
    page_size: usize,
    out: &mut Vec<LocaleHistoryItem>,
) -> Result<Option<HistoryPageCursor>, PolyglotError> {
    let total_keys = touched.messages.len()
        + touched.files.len()
        + touched.documents.len()
        + touched.message_notes.len()
        + touched.document_notes.len();
    if key_offset >= total_keys {
        return Ok(None);
    }

    let prev_msgs = if !touched.messages.is_empty() {
        full_doc.section_map_at("messages", before)?
    } else {
        None
    };
    let curr_msgs = if !touched.messages.is_empty() {
        full_doc.section_map_at("messages", after)?
    } else {
        None
    };
    let prev_files = if !touched.files.is_empty() {
        full_doc.section_map_at("files", before)?
    } else {
        None
    };
    let curr_files = if !touched.files.is_empty() {
        full_doc.section_map_at("files", after)?
    } else {
        None
    };
    let prev_docs = if !touched.documents.is_empty() {
        full_doc.section_map_at("documents", before)?
    } else {
        None
    };
    let curr_docs = if !touched.documents.is_empty() {
        full_doc.section_map_at("documents", after)?
    } else {
        None
    };
    let prev_msg_notes = if !touched.message_notes.is_empty() {
        full_doc.section_map_at("message_notes", before)?
    } else {
        None
    };
    let curr_msg_notes = if !touched.message_notes.is_empty() {
        full_doc.section_map_at("message_notes", after)?
    } else {
        None
    };
    let prev_doc_notes = if !touched.document_notes.is_empty() {
        full_doc.section_map_at("document_notes", before)?
    } else {
        None
    };
    let curr_doc_notes = if !touched.document_notes.is_empty() {
        full_doc.section_map_at("document_notes", after)?
    } else {
        None
    };

    let mut ordered_keys: Vec<(LocaleTouchedSection, &str)> = Vec::with_capacity(total_keys);
    ordered_keys.extend(
        touched
            .messages
            .iter()
            .map(|k| (LocaleTouchedSection::Message, k.as_str())),
    );
    ordered_keys.extend(
        touched
            .files
            .iter()
            .map(|k| (LocaleTouchedSection::File, k.as_str())),
    );
    ordered_keys.extend(
        touched
            .documents
            .iter()
            .map(|k| (LocaleTouchedSection::Document, k.as_str())),
    );
    ordered_keys.extend(
        touched
            .message_notes
            .iter()
            .map(|k| (LocaleTouchedSection::MessageNote, k.as_str())),
    );
    ordered_keys.extend(
        touched
            .document_notes
            .iter()
            .map(|k| (LocaleTouchedSection::DocumentNote, k.as_str())),
    );

    for (k_ix, (section, key)) in ordered_keys.iter().enumerate().skip(key_offset) {
        match section {
            LocaleTouchedSection::Message => {
                let prev = full_doc.read_entry_in_section_at(prev_msgs.as_ref(), key, before)?;
                let curr = full_doc.read_entry_in_section_at(curr_msgs.as_ref(), key, after)?;
                diff_single_entry(
                    key,
                    prev.as_ref(),
                    curr.as_ref(),
                    HistoryItemKind::Message,
                    meta,
                    locale,
                    out,
                );
            }
            LocaleTouchedSection::File => {
                let prev = full_doc.read_file_in_section_at(prev_files.as_ref(), key, before)?;
                let curr = full_doc.read_file_in_section_at(curr_files.as_ref(), key, after)?;
                diff_single_file_comments(key, prev.as_ref(), curr.as_ref(), meta, locale, out);
            }
            LocaleTouchedSection::Document => {
                let prev = full_doc.read_document_in_section_at(prev_docs.as_ref(), key, before)?;
                let curr = full_doc.read_document_in_section_at(curr_docs.as_ref(), key, after)?;
                diff_single_document(key, prev.as_ref(), curr.as_ref(), meta, locale, out);
            }
            LocaleTouchedSection::MessageNote => {
                let prev = full_doc.read_message_note_in_section_at(
                    prev_msg_notes.as_ref(),
                    key,
                    before,
                )?;
                let curr = full_doc.read_message_note_in_section_at(
                    curr_msg_notes.as_ref(),
                    key,
                    after,
                )?;
                diff_single_message_note(key, prev.as_ref(), curr.as_ref(), meta, locale, out);
            }
            LocaleTouchedSection::DocumentNote => {
                let prev = full_doc.read_document_note_in_section_at(
                    prev_doc_notes.as_ref(),
                    key,
                    before,
                )?;
                let curr = full_doc.read_document_note_in_section_at(
                    curr_doc_notes.as_ref(),
                    key,
                    after,
                )?;
                diff_single_document_note(key, prev.as_ref(), curr.as_ref(), meta, locale, out);
            }
        }
        if out.len() >= page_size {
            let next_cursor = if k_ix + 1 < total_keys {
                Some(HistoryPageCursor {
                    next_commit_end: commit_end,
                    key_offset_in_commit: k_ix + 1,
                })
            } else if commit_end > 1 {
                Some(HistoryPageCursor {
                    next_commit_end: commit_end - 1,
                    key_offset_in_commit: 0,
                })
            } else {
                None
            };
            return Ok(next_cursor);
        }
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_glossary_commit_slice(
    full_doc: &crate::storage::glossary_doc::GlossaryDoc,
    touched: &indexmap::IndexSet<String>,
    before: &[automerge::ChangeHash],
    after: &[automerge::ChangeHash],
    meta: &ChangeRowMeta,
    glossary_id: &str,
    file_label: &str,
    commit_end: usize,
    key_offset: usize,
    page_size: usize,
    out: &mut Vec<GlossaryHistoryItem>,
) -> Result<Option<HistoryPageCursor>, PolyglotError> {
    let total_keys = touched.len();
    if key_offset >= total_keys {
        return Ok(None);
    }
    let prev_terms = full_doc.terms_map_at(before)?;
    let curr_terms = full_doc.terms_map_at(after)?;

    for (k_ix, term_id) in touched.iter().enumerate().skip(key_offset) {
        let prev = full_doc.read_term_in_section_at(prev_terms.as_ref(), term_id, before)?;
        let curr = full_doc.read_term_in_section_at(curr_terms.as_ref(), term_id, after)?;
        diff_single_glossary_term(
            term_id,
            prev.as_ref(),
            curr.as_ref(),
            meta,
            glossary_id,
            file_label,
            out,
        );
        if out.len() >= page_size {
            let next_cursor = if k_ix + 1 < total_keys {
                Some(HistoryPageCursor {
                    next_commit_end: commit_end,
                    key_offset_in_commit: k_ix + 1,
                })
            } else if commit_end > 1 {
                Some(HistoryPageCursor {
                    next_commit_end: commit_end - 1,
                    key_offset_in_commit: 0,
                })
            } else {
                None
            };
            return Ok(next_cursor);
        }
    }
    Ok(None)
}

fn diff_single_entry(
    key: &str,
    prev: Option<&EntryDocValue>,
    curr: Option<&EntryDocValue>,
    primary_kind: HistoryItemKind,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    match (prev, curr) {
        (None, Some(curr_entry)) => {
            push_added_entry(key, curr_entry, primary_kind, meta, locale, out);
        }
        (Some(prev_entry), Some(curr_entry)) => {
            push_modified_entry(key, prev_entry, curr_entry, primary_kind, meta, locale, out);
        }
        (Some(prev_entry), None) => {
            out.push(make_locale_item(
                meta,
                locale,
                &prev_entry.file,
                key,
                None,
                primary_kind,
                HistoryChangeAction::Deleted,
                Some(prev_entry.body.clone()),
                None,
            ));
        }
        (None, None) => {}
    }
}

fn push_added_entry(
    key: &str,
    entry: &EntryDocValue,
    primary_kind: HistoryItemKind,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    out.push(make_locale_item(
        meta,
        locale,
        &entry.file,
        key,
        None,
        primary_kind,
        HistoryChangeAction::Added,
        None,
        Some(entry.body.clone()),
    ));
    if let Some(ref c) = entry.comment {
        out.push(make_locale_item(
            meta,
            locale,
            &entry.file,
            key,
            None,
            HistoryItemKind::Comment,
            HistoryChangeAction::Added,
            None,
            Some(c.clone()),
        ));
    }
}

fn push_modified_entry(
    key: &str,
    prev: &EntryDocValue,
    curr: &EntryDocValue,
    primary_kind: HistoryItemKind,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    if prev.body != curr.body {
        out.push(make_locale_item(
            meta,
            locale,
            &curr.file,
            key,
            None,
            primary_kind,
            HistoryChangeAction::Modified,
            Some(prev.body.clone()),
            Some(curr.body.clone()),
        ));
    }
    if prev.comment != curr.comment {
        let action = match (&prev.comment, &curr.comment) {
            (None, Some(_)) => HistoryChangeAction::Added,
            (Some(_), None) => HistoryChangeAction::Deleted,
            _ => HistoryChangeAction::Modified,
        };
        out.push(make_locale_item(
            meta,
            locale,
            &curr.file,
            key,
            None,
            HistoryItemKind::Comment,
            action,
            prev.comment.clone(),
            curr.comment.clone(),
        ));
    }
}

fn diff_single_file_comments(
    rel_path: &str,
    prev: Option<&FileDocMeta>,
    curr: Option<&FileDocMeta>,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    let Some(curr_meta) = curr else {
        return;
    };
    let prev_comments = prev.map(|m| m.resource_comments.as_slice()).unwrap_or(&[]);
    if prev_comments == curr_meta.resource_comments.as_slice() {
        return;
    }
    let prev_text = (!prev_comments.is_empty()).then(|| prev_comments.join("\n"));
    let curr_text =
        (!curr_meta.resource_comments.is_empty()).then(|| curr_meta.resource_comments.join("\n"));
    let action = match (&prev_text, &curr_text) {
        (None, Some(_)) => HistoryChangeAction::Added,
        (Some(_), None) => HistoryChangeAction::Deleted,
        _ => HistoryChangeAction::Modified,
    };
    out.push(make_locale_item(
        meta,
        locale,
        rel_path,
        rel_path,
        None,
        HistoryItemKind::ResourceComment,
        action,
        prev_text,
        curr_text,
    ));
}

fn diff_single_document(
    rel_path: &str,
    prev: Option<&DocumentDocValue>,
    curr: Option<&DocumentDocValue>,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    match (prev, curr) {
        (None, Some(curr_doc)) => {
            out.push(make_locale_item(
                meta,
                locale,
                rel_path,
                rel_path,
                None,
                HistoryItemKind::Document,
                HistoryChangeAction::Added,
                None,
                Some(curr_doc.content.clone()),
            ));
        }
        (Some(prev_doc), Some(curr_doc)) => {
            if prev_doc.content != curr_doc.content {
                out.push(make_locale_item(
                    meta,
                    locale,
                    rel_path,
                    rel_path,
                    None,
                    HistoryItemKind::Document,
                    HistoryChangeAction::Modified,
                    Some(prev_doc.content.clone()),
                    Some(curr_doc.content.clone()),
                ));
            }
        }
        (Some(prev_doc), None) => {
            out.push(make_locale_item(
                meta,
                locale,
                rel_path,
                rel_path,
                None,
                HistoryItemKind::Document,
                HistoryChangeAction::Deleted,
                Some(prev_doc.content.clone()),
                None,
            ));
        }
        (None, None) => {}
    }
}

fn diff_single_message_note(
    entry_key: &str,
    prev: Option<&crate::storage::automerge_doc::MessageNoteDocValue>,
    curr: Option<&crate::storage::automerge_doc::MessageNoteDocValue>,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    match (prev, curr) {
        (None, Some(curr_note)) => {
            out.push(make_locale_item(
                meta,
                locale,
                "",
                entry_key,
                None,
                HistoryItemKind::Note,
                HistoryChangeAction::Added,
                None,
                Some(curr_note.body.clone()),
            ));
        }
        (Some(prev_note), Some(curr_note)) => {
            if prev_note.body != curr_note.body {
                out.push(make_locale_item(
                    meta,
                    locale,
                    "",
                    entry_key,
                    None,
                    HistoryItemKind::Note,
                    HistoryChangeAction::Modified,
                    Some(prev_note.body.clone()),
                    Some(curr_note.body.clone()),
                ));
            }
        }
        (Some(prev_note), None) => {
            out.push(make_locale_item(
                meta,
                locale,
                "",
                entry_key,
                None,
                HistoryItemKind::Note,
                HistoryChangeAction::Deleted,
                Some(prev_note.body.clone()),
                None,
            ));
        }
        (None, None) => {}
    }
}

fn diff_single_document_note(
    note_id: &str,
    prev: Option<&crate::storage::automerge_doc::DocumentNoteDocValue>,
    curr: Option<&crate::storage::automerge_doc::DocumentNoteDocValue>,
    meta: &ChangeRowMeta,
    locale: &str,
    out: &mut Vec<LocaleHistoryItem>,
) {
    match (prev, curr) {
        (None, Some(curr_note)) => {
            out.push(make_locale_item(
                meta,
                locale,
                &curr_note.rel_path,
                &curr_note.rel_path,
                Some(note_id.to_string()),
                HistoryItemKind::Note,
                HistoryChangeAction::Added,
                None,
                Some(curr_note.body.clone()),
            ));
        }
        (Some(prev_note), Some(curr_note)) => {
            if prev_note.body != curr_note.body {
                out.push(make_locale_item(
                    meta,
                    locale,
                    &curr_note.rel_path,
                    &curr_note.rel_path,
                    Some(note_id.to_string()),
                    HistoryItemKind::Note,
                    HistoryChangeAction::Modified,
                    Some(prev_note.body.clone()),
                    Some(curr_note.body.clone()),
                ));
            }
        }
        (Some(prev_note), None) => {
            out.push(make_locale_item(
                meta,
                locale,
                &prev_note.rel_path,
                &prev_note.rel_path,
                Some(note_id.to_string()),
                HistoryItemKind::Note,
                HistoryChangeAction::Deleted,
                Some(prev_note.body.clone()),
                None,
            ));
        }
        (None, None) => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn make_locale_item(
    meta: &ChangeRowMeta,
    locale: &str,
    file_path: &str,
    entry_key: &str,
    attribute_name: Option<String>,
    kind: HistoryItemKind,
    action: HistoryChangeAction,
    previous_value: Option<String>,
    value: Option<String>,
) -> LocaleHistoryItem {
    LocaleHistoryItem {
        row_id: 0,
        is_truncated: false,
        change_hash_hex: bytes_to_hex(&meta.change_hash),
        created_at: meta.created_at,
        author_label: meta.author_label.clone(),
        author_person_id: meta.author_person_id.clone(),
        actor_id: meta.actor_id.clone(),
        commit_message: meta.commit_message.clone(),
        locale: locale.to_string(),
        file_path: file_path.to_string(),
        entry_key: entry_key.to_string(),
        attribute_name,
        kind,
        action,
        previous_value,
        value,
    }
}

fn diff_single_glossary_term(
    term_id: &str,
    prev: Option<&GlossaryTermSnapshot>,
    curr: Option<&GlossaryTermSnapshot>,
    meta: &ChangeRowMeta,
    glossary_id: &str,
    file_label: &str,
    out: &mut Vec<GlossaryHistoryItem>,
) {
    match (prev, curr) {
        (None, Some(curr_term)) => {
            out.push(make_glossary_item(
                meta,
                glossary_id,
                file_label,
                term_id,
                &curr_term.term,
                None,
                HistoryItemKind::GlossaryTerm,
                HistoryChangeAction::Added,
                None,
                Some(format_glossary_term_summary(curr_term)),
            ));
            for (loc, tr) in &curr_term.translations {
                out.push(make_glossary_item(
                    meta,
                    glossary_id,
                    file_label,
                    term_id,
                    &curr_term.term,
                    Some(loc.clone()),
                    HistoryItemKind::GlossaryTranslation,
                    HistoryChangeAction::Added,
                    None,
                    Some(tr.translation.clone()),
                ));
            }
        }
        (Some(prev_term), Some(curr_term)) => {
            let prev_summary = format_glossary_term_summary(prev_term);
            let curr_summary = format_glossary_term_summary(curr_term);
            if prev_summary != curr_summary {
                out.push(make_glossary_item(
                    meta,
                    glossary_id,
                    file_label,
                    term_id,
                    &curr_term.term,
                    None,
                    HistoryItemKind::GlossaryTerm,
                    HistoryChangeAction::Modified,
                    Some(prev_summary),
                    Some(curr_summary),
                ));
            }
            diff_glossary_translations(
                prev_term,
                curr_term,
                meta,
                glossary_id,
                file_label,
                term_id,
                out,
            );
        }
        (Some(prev_term), None) => {
            out.push(make_glossary_item(
                meta,
                glossary_id,
                file_label,
                term_id,
                &prev_term.term,
                None,
                HistoryItemKind::GlossaryTerm,
                HistoryChangeAction::Deleted,
                Some(format_glossary_term_summary(prev_term)),
                None,
            ));
        }
        (None, None) => {}
    }
}

fn diff_glossary_translations(
    prev_term: &GlossaryTermSnapshot,
    curr_term: &GlossaryTermSnapshot,
    meta: &ChangeRowMeta,
    glossary_id: &str,
    file_label: &str,
    term_id: &str,
    out: &mut Vec<GlossaryHistoryItem>,
) {
    for (loc, tr) in &curr_term.translations {
        match prev_term.translations.get(loc) {
            None => out.push(make_glossary_item(
                meta,
                glossary_id,
                file_label,
                term_id,
                &curr_term.term,
                Some(loc.clone()),
                HistoryItemKind::GlossaryTranslation,
                HistoryChangeAction::Added,
                None,
                Some(tr.translation.clone()),
            )),
            Some(old) if old.translation != tr.translation => out.push(make_glossary_item(
                meta,
                glossary_id,
                file_label,
                term_id,
                &curr_term.term,
                Some(loc.clone()),
                HistoryItemKind::GlossaryTranslation,
                HistoryChangeAction::Modified,
                Some(old.translation.clone()),
                Some(tr.translation.clone()),
            )),
            _ => {}
        }
    }
    for (loc, old) in &prev_term.translations {
        if !curr_term.translations.contains_key(loc) {
            out.push(make_glossary_item(
                meta,
                glossary_id,
                file_label,
                term_id,
                &curr_term.term,
                Some(loc.clone()),
                HistoryItemKind::GlossaryTranslation,
                HistoryChangeAction::Deleted,
                Some(old.translation.clone()),
                None,
            ));
        }
    }
}

fn format_glossary_term_summary(snap: &GlossaryTermSnapshot) -> String {
    let mut parts = vec![snap.term.clone()];
    if let Some(ref def) = snap.definition {
        parts.push(def.clone());
    }
    if let Some(ref repl) = snap.replacement {
        parts.push(format!("-> {repl}"));
    }
    if let Some(ref notes) = snap.notes {
        parts.push(notes.clone());
    }
    parts.join(" — ")
}

#[allow(clippy::too_many_arguments)]
fn make_glossary_item(
    meta: &ChangeRowMeta,
    glossary_id: &str,
    file_label: &str,
    term_id: &str,
    term_label: &str,
    locale: Option<String>,
    kind: HistoryItemKind,
    action: HistoryChangeAction,
    previous_value: Option<String>,
    value: Option<String>,
) -> GlossaryHistoryItem {
    GlossaryHistoryItem {
        row_id: 0,
        is_truncated: false,
        change_hash_hex: bytes_to_hex(&meta.change_hash),
        created_at: meta.created_at,
        author_label: meta.author_label.clone(),
        author_person_id: meta.author_person_id.clone(),
        actor_id: meta.actor_id.clone(),
        commit_message: meta.commit_message.clone(),
        glossary_id: glossary_id.to_string(),
        file_label: file_label.to_string(),
        term_id: term_id.to_string(),
        term_label: term_label.to_string(),
        locale,
        kind,
        action,
        previous_value,
        value,
    }
}

pub(crate) fn format_glossary_file_label(disk_path: Option<&str>) -> String {
    let Some(raw) = disk_path else {
        return "Global glossary".to_string();
    };
    let path = Path::new(raw);
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if let Some(parent) = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
        {
            return format!("{parent}/{name}");
        }
        return name.to_string();
    }
    raw.to_string()
}

fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, PolyglotError> {
    let s = hex.trim();
    if !s.len().is_multiple_of(2) {
        return Err(PolyglotError::Storage(format!(
            "invalid hex change hash length: {}",
            s.len()
        )));
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in s.as_bytes().as_chunks::<2>().0 {
        let pair_str = std::str::from_utf8(pair)
            .map_err(|_| PolyglotError::Storage("non-ASCII hex change hash".into()))?;
        let byte = u8::from_str_radix(pair_str, 16)
            .map_err(|_| PolyglotError::Storage(format!("invalid hex byte '{pair_str}'")))?;
        out.push(byte);
    }
    Ok(out)
}

fn latest_locale_change_hex(
    conn: &rusqlite::Connection,
    project_id: i64,
    locale: &str,
) -> Result<Option<String>, PolyglotError> {
    let bytes: Option<Vec<u8>> = conn
        .query_row(
            "SELECT c.change_hash FROM automerge_changes c
             JOIN automerge_docs d ON d.id = c.doc_id
             WHERE d.project_id = ?1 AND d.locale = ?2
             ORDER BY c.id DESC LIMIT 1",
            params![project_id, locale],
            |r| r.get(0),
        )
        .optional()?;
    Ok(bytes.as_deref().map(bytes_to_hex))
}

fn latest_glossary_change_hex(
    conn: &rusqlite::Connection,
    glossary_id: &str,
) -> Result<Option<String>, PolyglotError> {
    let bytes: Option<Vec<u8>> = conn
        .query_row(
            "SELECT change_hash FROM glossary_automerge_changes
             WHERE glossary_id = ?1 ORDER BY id DESC LIMIT 1",
            params![glossary_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(bytes.as_deref().map(bytes_to_hex))
}
