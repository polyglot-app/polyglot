//! Materialized SQLite history projections, transactional commit indexing,
//! O(1) lazy backfill and keyset-paginated SQL queries for locale, workspace
//! and glossary history.

use crate::error::PolyglotError;
use crate::storage::TranslationStore;
use crate::storage::automerge_doc::{LocaleDoc, bytes_to_hex};
use crate::storage::glossary_doc::GlossaryDoc;
use crate::storage::history::{
    ChangeRowMeta, GlossaryHistoryItem, GlossaryHistoryPage, HistoryChangeAction, HistoryItemKind,
    LocaleHistoryItem, LocaleHistoryPage, extract_glossary_commit_slice,
    extract_locale_commit_slice, format_glossary_file_label, resolve_revert_target_hash,
};
use rusqlite::{Connection, OptionalExtension, params};

const MAX_PREVIEW_CHARS: usize = 200;

/// Filter and keyset pagination parameters for SQL-backed locale and workspace history queries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleHistoryQuery {
    /// Optional list of item kinds to include (`None` or empty includes all locale kinds).
    pub kinds: Option<Vec<HistoryItemKind>>,
    /// When `true`, omits untouched initial-commit entries while retaining initial commits
    /// for keys that were subsequently modified or deleted.
    pub edited_only: bool,
    /// Optional exact `entry_key` filter (used by "Show message history" / "Show document history").
    pub entry_key: Option<String>,
    /// Optional case-insensitive substring query across key, file path, previews and author.
    pub search_query: Option<String>,
    /// Keyset pagination cursor: return only rows with `id < before_row_id`.
    pub before_row_id: Option<i64>,
    /// Maximum number of items to return.
    pub page_size: usize,
}

/// Workspace history item tagged with its owning `project_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceHistoryItemRecord {
    /// Owning project ID in SQLite `projects`.
    pub project_id: i64,
    /// Historical item record.
    pub item: LocaleHistoryItem,
}

/// Single keyset-paginated page of workspace-wide locale history items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceHistoryPage {
    /// Historical items ordered newest-first across all workspace member projects.
    pub items: Vec<WorkspaceHistoryItemRecord>,
    /// Keyset cursor (`id` of the last returned row) for fetching the next older page.
    pub next_before_row_id: Option<i64>,
    /// `true` when additional older matching items exist.
    pub has_more: bool,
}

/// Ensures materialized history tables and indexes exist on pre-existing dev databases
/// created before `V1__initial_schema.sql` added them.
pub(crate) fn ensure_history_projection_tables(conn: &Connection) -> Result<(), PolyglotError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS locale_history_items (
            id                INTEGER PRIMARY KEY AUTOINCREMENT,
            project_id        INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            doc_id            INTEGER NOT NULL REFERENCES automerge_docs(id) ON DELETE CASCADE,
            change_id         INTEGER NOT NULL REFERENCES automerge_changes(id) ON DELETE CASCADE,
            change_hash       BLOB    NOT NULL,
            locale            TEXT    NOT NULL,
            file_path         TEXT    NOT NULL,
            entry_key         TEXT    NOT NULL,
            attribute_name    TEXT,
            kind              TEXT    NOT NULL CHECK (
                kind IN ('message', 'attribute', 'term', 'comment', 'resource_comment', 'document', 'note')
            ),
            action            TEXT    NOT NULL CHECK (
                action IN ('added', 'modified', 'deleted')
            ),
            is_initial_commit INTEGER NOT NULL DEFAULT 0,
            previous_preview  TEXT,
            value_preview     TEXT,
            is_truncated      INTEGER NOT NULL DEFAULT 0,
            author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
            author_label      TEXT    NOT NULL DEFAULT '',
            actor_id          TEXT    NOT NULL DEFAULT '',
            commit_message    TEXT,
            created_at        INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_locale_history_proj_order
            ON locale_history_items (project_id, id DESC);
        CREATE INDEX IF NOT EXISTS idx_locale_history_proj_locale_order
            ON locale_history_items (project_id, locale, id DESC);
        CREATE INDEX IF NOT EXISTS idx_locale_history_proj_locale_kind
            ON locale_history_items (project_id, locale, kind, id DESC);
        CREATE INDEX IF NOT EXISTS idx_locale_history_proj_locale_entry
            ON locale_history_items (project_id, locale, entry_key, id DESC);
        CREATE INDEX IF NOT EXISTS idx_locale_history_change
            ON locale_history_items (change_id);
        CREATE INDEX IF NOT EXISTS idx_locale_history_doc_change
            ON locale_history_items (doc_id, change_id DESC);

        CREATE TABLE IF NOT EXISTS glossary_history_items (
            id                INTEGER PRIMARY KEY AUTOINCREMENT,
            glossary_id       TEXT    NOT NULL REFERENCES glossaries(id) ON DELETE CASCADE,
            change_id         INTEGER NOT NULL REFERENCES glossary_automerge_changes(id) ON DELETE CASCADE,
            change_hash       BLOB    NOT NULL,
            term_id           TEXT    NOT NULL,
            term_label        TEXT    NOT NULL,
            locale            TEXT,
            kind              TEXT    NOT NULL CHECK (
                kind IN ('glossary_term', 'glossary_translation')
            ),
            action            TEXT    NOT NULL CHECK (
                action IN ('added', 'modified', 'deleted')
            ),
            is_initial_commit INTEGER NOT NULL DEFAULT 0,
            previous_preview  TEXT,
            value_preview     TEXT,
            is_truncated      INTEGER NOT NULL DEFAULT 0,
            author_person_id  TEXT    REFERENCES people(id) ON DELETE SET NULL,
            author_label      TEXT    NOT NULL DEFAULT '',
            actor_id          TEXT    NOT NULL DEFAULT '',
            commit_message    TEXT,
            created_at        INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_glossary_history_order
            ON glossary_history_items (glossary_id, id DESC);
        CREATE INDEX IF NOT EXISTS idx_glossary_history_term
            ON glossary_history_items (glossary_id, term_id, id DESC);
        CREATE INDEX IF NOT EXISTS idx_glossary_history_change
            ON glossary_history_items (change_id);
        CREATE INDEX IF NOT EXISTS idx_glossary_history_glossary_change
            ON glossary_history_items (glossary_id, change_id DESC);",
    )?;
    Ok(())
}

/// Formats a raw historical value into a single-line preview capped at 200 characters,
/// returning `(preview, is_truncated)` where `is_truncated` is `true` whenever `preview`
/// differs from the exact raw text (multi-line, trimmed or length-capped).
pub fn format_history_preview(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    let mut lines = trimmed.lines();
    let first_line = lines.next().unwrap_or("").trim_end();
    let has_more_lines = lines.any(|l| !l.trim().is_empty());
    let mut chars = first_line.chars();
    let snippet: String = chars.by_ref().take(MAX_PREVIEW_CHARS).collect();
    let has_more_chars = chars.next().is_some();
    let preview = if (has_more_lines || has_more_chars) && !snippet.ends_with('…') {
        format!("{snippet}…")
    } else {
        snippet
    };
    let is_truncated = has_more_lines || has_more_chars || preview != raw;
    (preview, is_truncated)
}

fn kind_to_db_str(kind: HistoryItemKind) -> &'static str {
    match kind {
        HistoryItemKind::Message => "message",
        HistoryItemKind::Attribute => "attribute",
        HistoryItemKind::Term => "term",
        HistoryItemKind::Comment => "comment",
        HistoryItemKind::ResourceComment => "resource_comment",
        HistoryItemKind::Document => "document",
        HistoryItemKind::Note => "note",
        HistoryItemKind::GlossaryTerm => "glossary_term",
        HistoryItemKind::GlossaryTranslation => "glossary_translation",
    }
}

fn kind_from_db_str(s: &str) -> HistoryItemKind {
    match s {
        "attribute" => HistoryItemKind::Attribute,
        "term" => HistoryItemKind::Term,
        "comment" => HistoryItemKind::Comment,
        "resource_comment" => HistoryItemKind::ResourceComment,
        "document" => HistoryItemKind::Document,
        "note" => HistoryItemKind::Note,
        "glossary_term" => HistoryItemKind::GlossaryTerm,
        "glossary_translation" => HistoryItemKind::GlossaryTranslation,
        _ => HistoryItemKind::Message,
    }
}

fn action_to_db_str(action: HistoryChangeAction) -> &'static str {
    match action {
        HistoryChangeAction::Added => "added",
        HistoryChangeAction::Modified => "modified",
        HistoryChangeAction::Deleted => "deleted",
    }
}

fn action_from_db_str(s: &str) -> HistoryChangeAction {
    match s {
        "added" => HistoryChangeAction::Added,
        "deleted" => HistoryChangeAction::Deleted,
        _ => HistoryChangeAction::Modified,
    }
}

fn resolve_author_label(author_label: Option<&str>, actor_id: &str) -> String {
    author_label
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if actor_id.len() >= 8 {
                actor_id[..8].to_string()
            } else {
                "Local User".to_string()
            }
        })
}

/// Projects a single newly persisted locale Automerge commit into `locale_history_items`
/// using the already-in-memory `LocaleDoc` (zero extra Automerge deserialization).
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_locale_commit_history(
    conn: &Connection,
    doc_id: i64,
    change_id: i64,
    doc: &mut LocaleDoc,
    prev_change_hash: Option<&[u8]>,
    new_change_hash: &[u8],
    actor_id: &str,
    author_person_id: Option<&str>,
    author_label: Option<&str>,
    commit_message: Option<&str>,
    created_at: i64,
) -> Result<(), PolyglotError> {
    let Some((project_id, locale)): Option<(i64, String)> = conn
        .query_row(
            "SELECT project_id, locale FROM automerge_docs WHERE id = ?1",
            params![doc_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(());
    };

    let after_hash = automerge::ChangeHash::try_from(new_change_hash)
        .map_err(|_| PolyglotError::Storage("invalid 32-byte Automerge change hash".into()))?;
    let before_vec: Vec<automerge::ChangeHash> = match prev_change_hash {
        Some(prev_bytes) => {
            vec![automerge::ChangeHash::try_from(prev_bytes).map_err(|_| {
                PolyglotError::Storage("invalid 32-byte Automerge change hash".into())
            })?]
        }
        None => Vec::new(),
    };
    let is_initial_commit = before_vec.is_empty();
    let after_slice = [after_hash];
    let meta = ChangeRowMeta {
        change_hash: new_change_hash.to_vec(),
        change_bytes: Vec::new(),
        actor_id: actor_id.to_string(),
        author_person_id: author_person_id.map(str::to_string),
        author_label: resolve_author_label(author_label, actor_id),
        commit_message: commit_message.map(str::to_string),
        created_at,
    };

    let touched = doc.diff_touched_keys(&before_vec, &after_slice);
    let mut items = Vec::new();
    let _ = extract_locale_commit_slice(
        doc,
        &touched,
        &before_vec,
        &after_slice,
        &meta,
        &locale,
        1,
        0,
        usize::MAX,
        &mut items,
    )?;

    insert_projected_locale_items(
        conn,
        project_id,
        doc_id,
        change_id,
        new_change_hash,
        is_initial_commit,
        &items,
    )
}

fn insert_projected_locale_items(
    conn: &Connection,
    project_id: i64,
    doc_id: i64,
    change_id: i64,
    change_hash: &[u8],
    is_initial_commit: bool,
    items: &[LocaleHistoryItem],
) -> Result<(), PolyglotError> {
    if items.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO locale_history_items (
            project_id, doc_id, change_id, change_hash, locale, file_path,
            entry_key, attribute_name, kind, action, is_initial_commit,
            previous_preview, value_preview, is_truncated,
            author_person_id, author_label, actor_id, commit_message, created_at
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11,
            ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19
         )",
    )?;
    let init_int = i64::from(is_initial_commit);
    for item in items {
        let (prev_preview, prev_trunc) = match item.previous_value.as_deref() {
            Some(v) => {
                let (p, t) = format_history_preview(v);
                (Some(p), t)
            }
            None => (None, false),
        };
        let (val_preview, val_trunc) = match item.value.as_deref() {
            Some(v) => {
                let (p, t) = format_history_preview(v);
                (Some(p), t)
            }
            None => (None, false),
        };
        let is_trunc = i64::from(prev_trunc || val_trunc);
        stmt.execute(params![
            project_id,
            doc_id,
            change_id,
            change_hash,
            item.locale,
            item.file_path,
            item.entry_key,
            item.attribute_name,
            kind_to_db_str(item.kind),
            action_to_db_str(item.action),
            init_int,
            prev_preview,
            val_preview,
            is_trunc,
            item.author_person_id,
            item.author_label,
            item.actor_id,
            item.commit_message,
            item.created_at,
        ])?;
    }
    Ok(())
}

/// Projects a single newly persisted glossary Automerge commit into `glossary_history_items`
/// using the already-in-memory `GlossaryDoc`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn project_glossary_commit_history(
    conn: &Connection,
    glossary_id: &str,
    change_id: i64,
    doc: &mut GlossaryDoc,
    prev_change_hash: Option<&[u8]>,
    new_change_hash: &[u8],
    actor_id: &str,
    author_person_id: Option<&str>,
    author_label: Option<&str>,
    commit_message: Option<&str>,
    created_at: i64,
) -> Result<(), PolyglotError> {
    let disk_path: Option<String> = conn
        .query_row(
            "SELECT disk_path FROM glossaries WHERE id = ?1",
            params![glossary_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let file_label = format_glossary_file_label(disk_path.as_deref());

    let after_hash = automerge::ChangeHash::try_from(new_change_hash)
        .map_err(|_| PolyglotError::Storage("invalid 32-byte Automerge change hash".into()))?;
    let before_vec: Vec<automerge::ChangeHash> = match prev_change_hash {
        Some(prev_bytes) => {
            vec![automerge::ChangeHash::try_from(prev_bytes).map_err(|_| {
                PolyglotError::Storage("invalid 32-byte Automerge change hash".into())
            })?]
        }
        None => Vec::new(),
    };
    let is_initial_commit = before_vec.is_empty();
    let after_slice = [after_hash];
    let meta = ChangeRowMeta {
        change_hash: new_change_hash.to_vec(),
        change_bytes: Vec::new(),
        actor_id: actor_id.to_string(),
        author_person_id: author_person_id.map(str::to_string),
        author_label: resolve_author_label(author_label, actor_id),
        commit_message: commit_message.map(str::to_string),
        created_at,
    };

    let touched = doc.diff_touched_term_ids(&before_vec, &after_slice);
    let mut items = Vec::new();
    let _ = extract_glossary_commit_slice(
        doc,
        &touched,
        &before_vec,
        &after_slice,
        &meta,
        glossary_id,
        &file_label,
        1,
        0,
        usize::MAX,
        &mut items,
    )?;

    insert_projected_glossary_items(
        conn,
        glossary_id,
        change_id,
        new_change_hash,
        is_initial_commit,
        &items,
    )
}

fn insert_projected_glossary_items(
    conn: &Connection,
    glossary_id: &str,
    change_id: i64,
    change_hash: &[u8],
    is_initial_commit: bool,
    items: &[GlossaryHistoryItem],
) -> Result<(), PolyglotError> {
    if items.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO glossary_history_items (
            glossary_id, change_id, change_hash, term_id, term_label, locale,
            kind, action, is_initial_commit, previous_preview, value_preview,
            is_truncated, author_person_id, author_label, actor_id, commit_message, created_at
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17
         )",
    )?;
    let init_int = i64::from(is_initial_commit);
    for item in items {
        let (prev_preview, prev_trunc) = match item.previous_value.as_deref() {
            Some(v) => {
                let (p, t) = format_history_preview(v);
                (Some(p), t)
            }
            None => (None, false),
        };
        let (val_preview, val_trunc) = match item.value.as_deref() {
            Some(v) => {
                let (p, t) = format_history_preview(v);
                (Some(p), t)
            }
            None => (None, false),
        };
        let is_trunc = i64::from(prev_trunc || val_trunc);
        stmt.execute(params![
            glossary_id,
            change_id,
            change_hash,
            item.term_id,
            item.term_label,
            item.locale,
            kind_to_db_str(item.kind),
            action_to_db_str(item.action),
            init_int,
            prev_preview,
            val_preview,
            is_trunc,
            item.author_person_id,
            item.author_label,
            item.actor_id,
            item.commit_message,
            item.created_at,
        ])?;
    }
    Ok(())
}

struct IndexedChangeRow {
    id: i64,
    meta: ChangeRowMeta,
}

fn ensure_project_history_indexed(conn: &Connection, project_id: i64) -> Result<(), PolyglotError> {
    let mut stmt = conn.prepare("SELECT locale FROM automerge_docs WHERE project_id = ?1")?;
    let locales: Vec<String> = stmt
        .query_map(params![project_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for loc in locales {
        ensure_locale_doc_history_indexed(conn, project_id, &loc)?;
    }
    Ok(())
}

fn ensure_locale_doc_history_indexed(
    conn: &Connection,
    project_id: i64,
    locale: &str,
) -> Result<(), PolyglotError> {
    let Some((doc_id, snapshot)): Option<(i64, Vec<u8>)> = conn
        .query_row(
            "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
            params![project_id, locale],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(());
    };

    let max_change_id: Option<i64> = conn
        .query_row(
            "SELECT MAX(id) FROM automerge_changes WHERE doc_id = ?1",
            params![doc_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(max_change_id) = max_change_id else {
        return Ok(());
    };

    let max_indexed: Option<i64> = conn
        .query_row(
            "SELECT MAX(change_id) FROM locale_history_items WHERE doc_id = ?1",
            params![doc_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if max_indexed.is_some_and(|m| m >= max_change_id) {
        return Ok(());
    }

    let mut stmt = conn.prepare(
        "SELECT id, change_hash, change_bytes, actor_id, author_person_id, author_label, message, created_at
         FROM automerge_changes WHERE doc_id = ?1 ORDER BY id ASC",
    )?;
    let rows: Vec<IndexedChangeRow> = stmt
        .query_map(params![doc_id], |r| {
            let actor_id: String = r.get(3)?;
            let author_label: Option<String> = r.get(5)?;
            Ok(IndexedChangeRow {
                id: r.get(0)?,
                meta: ChangeRowMeta {
                    change_hash: r.get(1)?,
                    change_bytes: r.get(2)?,
                    author_label: resolve_author_label(author_label.as_deref(), &actor_id),
                    actor_id,
                    author_person_id: r.get(4)?,
                    commit_message: r.get(6)?,
                    created_at: r.get(7)?,
                },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(());
    }

    let hashes: Vec<automerge::ChangeHash> = rows
        .iter()
        .map(|r| {
            automerge::ChangeHash::try_from(r.meta.change_hash.as_slice())
                .map_err(|_| PolyglotError::Storage("invalid 32-byte Automerge change hash".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.meta.change_bytes.clone()).collect();
    let mut full_doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;
    let last_indexed = max_indexed.unwrap_or(0);

    for (idx, row) in rows.iter().enumerate() {
        if row.id <= last_indexed {
            continue;
        }
        let before = if idx == 0 {
            &[][..]
        } else {
            &hashes[idx - 1..idx]
        };
        let after = &hashes[idx..=idx];
        let touched = full_doc.diff_touched_keys(before, after);
        let mut items = Vec::new();
        let _ = extract_locale_commit_slice(
            &full_doc,
            &touched,
            before,
            after,
            &row.meta,
            locale,
            idx + 1,
            0,
            usize::MAX,
            &mut items,
        )?;
        insert_projected_locale_items(
            conn,
            project_id,
            doc_id,
            row.id,
            &row.meta.change_hash,
            idx == 0,
            &items,
        )?;
    }
    Ok(())
}

fn ensure_glossary_history_indexed(
    conn: &Connection,
    glossary_id: &str,
) -> Result<Option<String>, PolyglotError> {
    let Some((snapshot, disk_path)): Option<(Vec<u8>, Option<String>)> = conn
        .query_row(
            "SELECT d.doc_snapshot, g.disk_path
             FROM glossary_automerge_docs d
             JOIN glossaries g ON g.id = d.glossary_id
             WHERE d.glossary_id = ?1",
            params![glossary_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let file_label = format_glossary_file_label(disk_path.as_deref());

    let max_change_id: Option<i64> = conn
        .query_row(
            "SELECT MAX(id) FROM glossary_automerge_changes WHERE glossary_id = ?1",
            params![glossary_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(max_change_id) = max_change_id else {
        return Ok(Some(file_label));
    };

    let max_indexed: Option<i64> = conn
        .query_row(
            "SELECT MAX(change_id) FROM glossary_history_items WHERE glossary_id = ?1",
            params![glossary_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if max_indexed.is_some_and(|m| m >= max_change_id) {
        return Ok(Some(file_label));
    }

    let mut stmt = conn.prepare(
        "SELECT id, change_hash, change_bytes, actor_id, author_person_id, author_label, message, created_at
         FROM glossary_automerge_changes WHERE glossary_id = ?1 ORDER BY id ASC",
    )?;
    let rows: Vec<IndexedChangeRow> = stmt
        .query_map(params![glossary_id], |r| {
            let actor_id: String = r.get(3)?;
            let author_label: Option<String> = r.get(5)?;
            Ok(IndexedChangeRow {
                id: r.get(0)?,
                meta: ChangeRowMeta {
                    change_hash: r.get(1)?,
                    change_bytes: r.get(2)?,
                    author_label: resolve_author_label(author_label.as_deref(), &actor_id),
                    actor_id,
                    author_person_id: r.get(4)?,
                    commit_message: r.get(6)?,
                    created_at: r.get(7)?,
                },
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return Ok(Some(file_label));
    }

    let hashes: Vec<automerge::ChangeHash> = rows
        .iter()
        .map(|r| {
            automerge::ChangeHash::try_from(r.meta.change_hash.as_slice())
                .map_err(|_| PolyglotError::Storage("invalid 32-byte Automerge change hash".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let all_bytes: Vec<Vec<u8>> = rows.iter().map(|r| r.meta.change_bytes.clone()).collect();
    let mut full_doc = GlossaryDoc::load_from_parts(&snapshot, &all_bytes)?;
    let last_indexed = max_indexed.unwrap_or(0);

    for (idx, row) in rows.iter().enumerate() {
        if row.id <= last_indexed {
            continue;
        }
        let before = if idx == 0 {
            &[][..]
        } else {
            &hashes[idx - 1..idx]
        };
        let after = &hashes[idx..=idx];
        let touched = full_doc.diff_touched_term_ids(before, after);
        let mut items = Vec::new();
        let _ = extract_glossary_commit_slice(
            &full_doc,
            &touched,
            before,
            after,
            &row.meta,
            glossary_id,
            &file_label,
            idx + 1,
            0,
            usize::MAX,
            &mut items,
        )?;
        insert_projected_glossary_items(
            conn,
            glossary_id,
            row.id,
            &row.meta.change_hash,
            idx == 0,
            &items,
        )?;
    }
    Ok(Some(file_label))
}

fn build_locale_history_where(
    query: &LocaleHistoryQuery,
    sql: &mut String,
    bind_values: &mut Vec<rusqlite::types::Value>,
) {
    if let Some(ref kinds) = query.kinds
        && !kinds.is_empty()
    {
        sql.push_str(" AND h.kind IN (");
        for (i, kind) in kinds.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
            bind_values.push(rusqlite::types::Value::Text(
                kind_to_db_str(*kind).to_string(),
            ));
        }
        sql.push(')');
    }
    if let Some(ref entry_key) = query.entry_key {
        sql.push_str(" AND h.entry_key = ?");
        bind_values.push(rusqlite::types::Value::Text(entry_key.clone()));
    }
    if query.edited_only && query.entry_key.is_none() {
        sql.push_str(
            " AND (h.is_initial_commit = 0 OR EXISTS (
                SELECT 1 FROM locale_history_items h2
                WHERE h2.project_id = h.project_id
                  AND h2.locale = h.locale
                  AND h2.entry_key = h.entry_key
                  AND h2.kind = h.kind
                  AND COALESCE(h2.attribute_name, '') = COALESCE(h.attribute_name, '')
                  AND h2.is_initial_commit = 0
            ))",
        );
    }
    if let Some(ref search) = query.search_query {
        let trimmed = search.trim().to_lowercase();
        if !trimmed.is_empty() {
            let pattern = format!("%{trimmed}%");
            sql.push_str(
                " AND (
                    LOWER(h.entry_key) LIKE ? OR
                    LOWER(h.file_path) LIKE ? OR
                    LOWER(h.author_label) LIKE ? OR
                    LOWER(COALESCE(h.value_preview, '')) LIKE ? OR
                    LOWER(COALESCE(h.previous_preview, '')) LIKE ?
                )",
            );
            for _ in 0..5 {
                bind_values.push(rusqlite::types::Value::Text(pattern.clone()));
            }
        }
    }
    if let Some(before_id) = query.before_row_id {
        sql.push_str(" AND h.id < ?");
        bind_values.push(rusqlite::types::Value::Integer(before_id));
    }
}

fn map_projected_locale_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, LocaleHistoryItem)> {
    let row_id: i64 = row.get(0)?;
    let project_id: i64 = row.get(1)?;
    let change_hash: Vec<u8> = row.get(2)?;
    let locale: String = row.get(3)?;
    let file_path: String = row.get(4)?;
    let entry_key: String = row.get(5)?;
    let attribute_name: Option<String> = row.get(6)?;
    let kind_str: String = row.get(7)?;
    let action_str: String = row.get(8)?;
    let previous_value: Option<String> = row.get(9)?;
    let value: Option<String> = row.get(10)?;
    let is_truncated: i64 = row.get(11)?;
    let author_person_id: Option<String> = row.get(12)?;
    let author_label: String = row.get(13)?;
    let actor_id: String = row.get(14)?;
    let commit_message: Option<String> = row.get(15)?;
    let created_at: i64 = row.get(16)?;
    Ok((
        project_id,
        LocaleHistoryItem {
            row_id,
            is_truncated: is_truncated != 0,
            change_hash_hex: bytes_to_hex(&change_hash),
            created_at,
            author_label,
            author_person_id,
            actor_id,
            commit_message,
            locale,
            file_path,
            entry_key,
            attribute_name,
            kind: kind_from_db_str(&kind_str),
            action: action_from_db_str(&action_str),
            previous_value,
            value,
        },
    ))
}

impl TranslationStore {
    /// Queries a single keyset-paginated page of locale history directly from the materialized
    /// `locale_history_items` SQLite table with SQL-side kind, `edited_only`, `entry_key` and
    /// substring search filtering (zero Automerge deserialization on the hot path).
    ///
    /// Pass `locale = None` to query across all languages in the project.
    pub fn query_locale_history_page(
        &self,
        project_id: i64,
        locale: Option<&str>,
        query: &LocaleHistoryQuery,
    ) -> Result<LocaleHistoryPage, PolyglotError> {
        if query.page_size == 0 {
            return Ok(LocaleHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: query.before_row_id,
                has_more: false,
            });
        }
        match locale {
            Some(loc) => ensure_locale_doc_history_indexed(&self.conn, project_id, loc)?,
            None => ensure_project_history_indexed(&self.conn, project_id)?,
        }

        let mut sql = String::from(
            "SELECT h.id, h.project_id, h.change_hash, h.locale, h.file_path,
                    h.entry_key, h.attribute_name, h.kind, h.action,
                    h.previous_preview, h.value_preview, h.is_truncated,
                    h.author_person_id, h.author_label, h.actor_id,
                    h.commit_message, h.created_at
             FROM locale_history_items h
             WHERE h.project_id = ?",
        );
        let mut bind_values: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(project_id)];
        if let Some(loc) = locale {
            sql.push_str(" AND h.locale = ?");
            bind_values.push(rusqlite::types::Value::Text(loc.to_string()));
        }
        build_locale_history_where(query, &mut sql, &mut bind_values);
        sql.push_str(" ORDER BY h.id DESC LIMIT ?");
        bind_values.push(rusqlite::types::Value::Integer(
            (query.page_size.saturating_add(1)) as i64,
        ));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(bind_values.iter()),
                map_projected_locale_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = rows.len() > query.page_size;
        let items: Vec<LocaleHistoryItem> = rows
            .into_iter()
            .take(query.page_size)
            .map(|(_, item)| item)
            .collect();
        let next_before_row_id = has_more.then(|| items.last().map(|i| i.row_id)).flatten();
        Ok(LocaleHistoryPage {
            items,
            next_cursor: None,
            next_before_row_id,
            has_more,
        })
    }

    /// Queries a single keyset-paginated page of workspace-wide locale history across all
    /// `project_ids` in a single indexed SQLite query. Pass `locale = None` for all languages.
    pub fn query_workspace_history_page(
        &self,
        project_ids: &[i64],
        locale: Option<&str>,
        query: &LocaleHistoryQuery,
    ) -> Result<WorkspaceHistoryPage, PolyglotError> {
        if query.page_size == 0 || project_ids.is_empty() {
            return Ok(WorkspaceHistoryPage {
                items: Vec::new(),
                next_before_row_id: query.before_row_id,
                has_more: false,
            });
        }
        for &pid in project_ids {
            match locale {
                Some(loc) => ensure_locale_doc_history_indexed(&self.conn, pid, loc)?,
                None => ensure_project_history_indexed(&self.conn, pid)?,
            }
        }

        let mut sql = String::from(
            "SELECT h.id, h.project_id, h.change_hash, h.locale, h.file_path,
                    h.entry_key, h.attribute_name, h.kind, h.action,
                    h.previous_preview, h.value_preview, h.is_truncated,
                    h.author_person_id, h.author_label, h.actor_id,
                    h.commit_message, h.created_at
             FROM locale_history_items h
             WHERE h.project_id IN (",
        );
        let mut bind_values: Vec<rusqlite::types::Value> = Vec::new();
        for (i, &pid) in project_ids.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
            bind_values.push(rusqlite::types::Value::Integer(pid));
        }
        sql.push(')');
        if let Some(loc) = locale {
            sql.push_str(" AND h.locale = ?");
            bind_values.push(rusqlite::types::Value::Text(loc.to_string()));
        }
        build_locale_history_where(query, &mut sql, &mut bind_values);
        sql.push_str(" ORDER BY h.id DESC LIMIT ?");
        bind_values.push(rusqlite::types::Value::Integer(
            (query.page_size.saturating_add(1)) as i64,
        ));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(bind_values.iter()),
                map_projected_locale_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = rows.len() > query.page_size;
        let items: Vec<WorkspaceHistoryItemRecord> = rows
            .into_iter()
            .take(query.page_size)
            .map(|(project_id, item)| WorkspaceHistoryItemRecord { project_id, item })
            .collect();
        let next_before_row_id = has_more
            .then(|| items.last().map(|r| r.item.row_id))
            .flatten();
        Ok(WorkspaceHistoryPage {
            items,
            next_before_row_id,
            has_more,
        })
    }

    /// Returns deduplicated glossary IDs attached to any of `project_ids` (including workspace
    /// and global glossaries).
    pub fn list_glossary_ids_for_projects(
        &self,
        project_ids: &[i64],
    ) -> Result<Vec<String>, PolyglotError> {
        let mut seen = std::collections::HashSet::new();
        let mut ids = Vec::new();
        for &pid in project_ids {
            for g in self.list_glossaries_for_project(pid)? {
                if seen.insert(g.id.clone()) {
                    ids.push(g.id);
                }
            }
        }
        Ok(ids)
    }

    /// Queries a single keyset-paginated page of glossary history directly from the materialized
    /// `glossary_history_items` SQLite table.
    pub fn query_glossary_history_page(
        &self,
        glossary_id: &str,
        edited_only: bool,
        search_query: Option<&str>,
        before_row_id: Option<i64>,
        page_size: usize,
    ) -> Result<GlossaryHistoryPage, PolyglotError> {
        self.query_glossaries_history_page(
            &[glossary_id.to_string()],
            None,
            edited_only,
            search_query,
            before_row_id,
            page_size,
        )
    }

    /// Queries a single keyset-paginated page of glossary history across multiple `glossary_ids`
    /// in one indexed SQLite query. When `locale` is `Some(loc)`, includes term-level edits
    /// (`locale IS NULL`) and translations for `loc`.
    pub fn query_glossaries_history_page(
        &self,
        glossary_ids: &[String],
        locale: Option<&str>,
        edited_only: bool,
        search_query: Option<&str>,
        before_row_id: Option<i64>,
        page_size: usize,
    ) -> Result<GlossaryHistoryPage, PolyglotError> {
        if page_size == 0 || glossary_ids.is_empty() {
            return Ok(GlossaryHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: before_row_id,
                has_more: false,
            });
        }
        let mut file_labels: std::collections::HashMap<String, String> =
            std::collections::HashMap::with_capacity(glossary_ids.len());
        let mut valid_ids: Vec<&str> = Vec::with_capacity(glossary_ids.len());
        for gid in glossary_ids {
            if let Some(label) = ensure_glossary_history_indexed(&self.conn, gid)? {
                file_labels.insert(gid.clone(), label);
                valid_ids.push(gid.as_str());
            }
        }
        if valid_ids.is_empty() {
            return Ok(GlossaryHistoryPage {
                items: Vec::new(),
                next_cursor: None,
                next_before_row_id: None,
                has_more: false,
            });
        }

        let mut sql = String::from(
            "SELECT h.id, h.glossary_id, h.change_hash, h.term_id, h.term_label, h.locale,
                    h.kind, h.action, h.previous_preview, h.value_preview, h.is_truncated,
                    h.author_person_id, h.author_label, h.actor_id, h.commit_message, h.created_at
             FROM glossary_history_items h
             WHERE h.glossary_id IN (",
        );
        let mut bind_values: Vec<rusqlite::types::Value> = Vec::new();
        for (i, &gid) in valid_ids.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push('?');
            bind_values.push(rusqlite::types::Value::Text(gid.to_string()));
        }
        sql.push(')');
        if let Some(loc) = locale {
            sql.push_str(" AND (h.locale IS NULL OR h.locale = ?)");
            bind_values.push(rusqlite::types::Value::Text(loc.to_string()));
        }
        if edited_only {
            sql.push_str(
                " AND (h.is_initial_commit = 0 OR EXISTS (
                    SELECT 1 FROM glossary_history_items h2
                    WHERE h2.glossary_id = h.glossary_id
                      AND h2.term_id = h.term_id
                      AND h2.kind = h.kind
                      AND COALESCE(h2.locale, '') = COALESCE(h.locale, '')
                      AND h2.is_initial_commit = 0
                ))",
            );
        }
        if let Some(search) = search_query {
            let trimmed = search.trim().to_lowercase();
            if !trimmed.is_empty() {
                let pattern = format!("%{trimmed}%");
                sql.push_str(
                    " AND (
                        LOWER(h.term_label) LIKE ? OR
                        LOWER(COALESCE(h.locale, '')) LIKE ? OR
                        LOWER(h.author_label) LIKE ? OR
                        LOWER(COALESCE(h.value_preview, '')) LIKE ? OR
                        LOWER(COALESCE(h.previous_preview, '')) LIKE ?
                    )",
                );
                for _ in 0..5 {
                    bind_values.push(rusqlite::types::Value::Text(pattern.clone()));
                }
            }
        }
        if let Some(before_id) = before_row_id {
            sql.push_str(" AND h.id < ?");
            bind_values.push(rusqlite::types::Value::Integer(before_id));
        }
        sql.push_str(" ORDER BY h.id DESC LIMIT ?");
        bind_values.push(rusqlite::types::Value::Integer(
            (page_size.saturating_add(1)) as i64,
        ));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_values.iter()), |r| {
                let row_id: i64 = r.get(0)?;
                let gid: String = r.get(1)?;
                let change_hash: Vec<u8> = r.get(2)?;
                let term_id: String = r.get(3)?;
                let term_label: String = r.get(4)?;
                let locale: Option<String> = r.get(5)?;
                let kind_str: String = r.get(6)?;
                let action_str: String = r.get(7)?;
                let previous_value: Option<String> = r.get(8)?;
                let value: Option<String> = r.get(9)?;
                let is_truncated: i64 = r.get(10)?;
                let author_person_id: Option<String> = r.get(11)?;
                let author_label: String = r.get(12)?;
                let actor_id: String = r.get(13)?;
                let commit_message: Option<String> = r.get(14)?;
                let created_at: i64 = r.get(15)?;
                let file_label = file_labels.get(&gid).cloned().unwrap_or_default();
                Ok(GlossaryHistoryItem {
                    row_id,
                    is_truncated: is_truncated != 0,
                    change_hash_hex: bytes_to_hex(&change_hash),
                    created_at,
                    author_label,
                    author_person_id,
                    actor_id,
                    commit_message,
                    glossary_id: gid,
                    file_label,
                    term_id,
                    term_label,
                    locale,
                    kind: kind_from_db_str(&kind_str),
                    action: action_from_db_str(&action_str),
                    previous_value,
                    value,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let has_more = rows.len() > page_size;
        let items: Vec<GlossaryHistoryItem> = rows.into_iter().take(page_size).collect();
        let next_before_row_id = has_more.then(|| items.last().map(|i| i.row_id)).flatten();
        Ok(GlossaryHistoryPage {
            items,
            next_cursor: None,
            next_before_row_id,
            has_more,
        })
    }

    /// Lazily reads the exact full (untruncated) historical value of a single locale item at
    /// `change_hash_hex` (or its immediate predecessor when `restore_deleted_previous` is `true`)
    /// for **Compare with current** and **Copy value**.
    #[allow(clippy::too_many_arguments)]
    pub fn read_historical_locale_item_value(
        &self,
        project_id: i64,
        locale: &str,
        entry_key: &str,
        attribute_name: Option<&str>,
        kind: HistoryItemKind,
        change_hash_hex: &str,
        restore_deleted_previous: bool,
    ) -> Result<Option<String>, PolyglotError> {
        let Some((doc_id, snapshot)): Option<(i64, Vec<u8>)> = self
            .conn
            .query_row(
                "SELECT id, doc_snapshot FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
                params![project_id, locale],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let target_bytes = resolve_revert_target_hash(
            &self.conn,
            "SELECT change_hash FROM automerge_changes WHERE doc_id = ?1 ORDER BY id ASC",
            params![doc_id],
            change_hash_hex,
            restore_deleted_previous,
        )?;
        let target_hash = automerge::ChangeHash::try_from(target_bytes.as_slice())
            .map_err(|_| PolyglotError::Storage("invalid 32-byte Automerge change hash".into()))?;
        let mut stmt = self.conn.prepare(
            "SELECT change_bytes FROM automerge_changes WHERE doc_id = ?1 ORDER BY id ASC",
        )?;
        let all_bytes: Vec<Vec<u8>> = stmt
            .query_map(params![doc_id], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let doc = LocaleDoc::load_from_parts(&snapshot, &all_bytes)?;
        let heads = [target_hash];

        match kind {
            HistoryItemKind::Message => {
                let sec = doc.section_map_at("messages", &heads)?;
                Ok(doc
                    .read_entry_history_fields_in_section_at(sec.as_ref(), entry_key, &heads)?
                    .map(|e| e.body))
            }
            HistoryItemKind::Comment => {
                let sec = doc.section_map_at("messages", &heads)?;
                Ok(doc
                    .read_entry_history_fields_in_section_at(sec.as_ref(), entry_key, &heads)?
                    .and_then(|e| e.comment))
            }
            HistoryItemKind::ResourceComment => {
                let sec = doc.section_map_at("files", &heads)?;
                Ok(doc
                    .read_file_in_section_at(sec.as_ref(), entry_key, &heads)?
                    .filter(|f| !f.resource_comments.is_empty())
                    .map(|f| f.resource_comments.join("\n")))
            }
            HistoryItemKind::Document => {
                let sec = doc.section_map_at("documents", &heads)?;
                Ok(doc
                    .read_document_in_section_at(sec.as_ref(), entry_key, &heads)?
                    .map(|d| d.content))
            }
            HistoryItemKind::Note => {
                if let Some(note_id) = attribute_name {
                    let sec = doc.section_map_at("document_notes", &heads)?;
                    Ok(doc
                        .read_document_note_in_section_at(sec.as_ref(), note_id, &heads)?
                        .map(|n| n.body))
                } else {
                    let sec = doc.section_map_at("message_notes", &heads)?;
                    Ok(doc
                        .read_message_note_in_section_at(sec.as_ref(), entry_key, &heads)?
                        .map(|n| n.body))
                }
            }
            HistoryItemKind::Attribute
            | HistoryItemKind::Term
            | HistoryItemKind::GlossaryTerm
            | HistoryItemKind::GlossaryTranslation => Ok(None),
        }
    }
}
