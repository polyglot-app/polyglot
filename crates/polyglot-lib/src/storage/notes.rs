//! Locale-specific collaborative notes attached 1:1 to messages or per-line to plain-text
//! documents, stored in per-locale Automerge documents and projected into SQLite `locale_notes`
//! and `search_documents` (FTS5).

use crate::config::PolyglotConfig;
use crate::error::PolyglotError;
use crate::storage::automerge_doc::{DocumentNoteDocValue, LocaleDoc, MessageNoteDocValue};
use crate::storage::search::{SearchDocType, delete_search_doc, upsert_search_doc};
use crate::storage::sync::{load_or_create_locale_doc, persist_locale_doc_commit};
use crate::storage::{TranslationStore, now_epoch_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

/// Target kind for a [`LocaleNoteRecord`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum NoteTargetKind {
    /// Note attached 1:1 to a message key in a locale.
    Message,
    /// Note attached to a specific 0-based line in a plain-text document in a locale.
    Document,
}

impl NoteTargetKind {
    /// Returns the snake_case string stored in SQLite.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Document => "document",
        }
    }

    /// Parses a target kind from its SQLite string value.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "message" => Some(Self::Message),
            "document" => Some(Self::Document),
            _ => None,
        }
    }
}

/// Materialized read-model record for a locale-specific note on a message or document line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocaleNoteRecord {
    /// Deterministic ID (`msg:<locale>:<key>`) for messages or UUIDv4 for document line notes.
    pub id: String,
    /// Owning project ID in SQLite.
    pub project_id: i64,
    /// Locale tag (e.g. `"en"`, `"fr"`).
    pub locale: String,
    /// Whether this note targets a message or a plain-text document line.
    pub target_kind: NoteTargetKind,
    /// Message key or relative document path (e.g. `"docs/guide.md"`).
    pub target_key: String,
    /// 0-based line number for document notes (`None` for message notes).
    pub line_number: Option<usize>,
    /// Serialized Automerge `Cursor` string for document notes.
    pub cursor_str: Option<String>,
    /// Note text body.
    pub body: String,
    /// Person UUID of the last editor, when recorded.
    pub author_person_id: Option<String>,
    /// Display name of the last editor.
    pub author_label: String,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

/// Deterministic SQLite row ID for a 1:1 message note.
pub(crate) fn message_note_id(locale: &str, entry_key: &str) -> String {
    format!("msg:{locale}:{entry_key}")
}

/// Deterministic `search_documents.source_ref` for a 1:1 message note.
pub(crate) fn message_note_search_ref(locale: &str, entry_key: &str) -> String {
    format!("note:msg:{locale}:{entry_key}")
}

/// Deterministic `search_documents.source_ref` for a document line note.
pub(crate) fn document_note_search_ref(note_id: &str) -> String {
    format!("note:doc:{note_id}")
}

/// Cascade-deletes SQLite note and FTS5 entries for a deleted message in `(project_id, locale)`.
pub(crate) fn delete_sqlite_message_note(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    entry_key: &str,
) -> Result<(), PolyglotError> {
    conn.execute(
        "DELETE FROM locale_notes
         WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'message' AND target_key = ?3",
        params![project_id, locale, entry_key],
    )?;
    delete_search_doc(
        conn,
        project_id,
        SearchDocType::Note,
        &message_note_search_ref(locale, entry_key),
    )?;
    Ok(())
}

/// Cascade-deletes SQLite notes and FTS5 entries for a deleted document in `(project_id, locale)`.
pub(crate) fn delete_sqlite_document_notes(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    rel_path: &str,
) -> Result<(), PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT id FROM locale_notes
         WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'document' AND target_key = ?3",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![project_id, locale, rel_path], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    conn.execute(
        "DELETE FROM locale_notes
         WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'document' AND target_key = ?3",
        params![project_id, locale, rel_path],
    )?;
    for id in ids {
        delete_search_doc(
            conn,
            project_id,
            SearchDocType::Note,
            &document_note_search_ref(&id),
        )?;
    }
    Ok(())
}

/// Re-resolves Automerge `Cursor`s for all notes belonging to `rel_path` in `locale_doc` and
/// updates `locale_notes.line_number` in SQLite so line indicators follow text edits cleanly.
pub(crate) fn reanchor_sqlite_document_notes(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    rel_path: &str,
    locale_doc: &LocaleDoc,
) -> Result<(), PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT id, line_number, cursor_str FROM locale_notes
         WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'document' AND target_key = ?3",
    )?;
    let rows: Vec<(String, Option<i64>, Option<String>)> = stmt
        .query_map(params![project_id, locale, rel_path], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    for (id, line_opt, cursor_str) in rows {
        let fallback = line_opt.and_then(|v| usize::try_from(v).ok()).unwrap_or(0);
        let resolved =
            locale_doc.resolve_document_cursor_line(rel_path, cursor_str.as_deref(), fallback)?;
        let resolved_i64 = i64::try_from(resolved).unwrap_or(0);
        if line_opt != Some(resolved_i64) {
            conn.execute(
                "UPDATE locale_notes SET line_number = ?1 WHERE id = ?2",
                params![resolved_i64, id],
            )?;
        }
    }
    Ok(())
}

impl TranslationStore {
    /// Returns `(noted_message_keys, noted_document_paths)` across all locales for `project_id`
    /// using a single indexed `SELECT DISTINCT` query.
    pub fn list_noted_target_keys(
        &self,
        project_id: i64,
    ) -> Result<(HashSet<String>, HashSet<String>), PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT target_kind, target_key
             FROM locale_notes
             WHERE project_id = ?1",
        )?;
        let mut messages = HashSet::new();
        let mut documents = HashSet::new();
        let rows = stmt.query_map(params![project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (kind, key) = row?;
            match kind.as_str() {
                "message" => {
                    messages.insert(key);
                }
                "document" => {
                    documents.insert(key);
                }
                _ => {}
            }
        }
        Ok((messages, documents))
    }

    /// Returns all locale notes attached to `entry_key` in `project_id`, keyed by locale tag.
    pub fn list_message_notes_for_key(
        &self,
        project_id: i64,
        entry_key: &str,
    ) -> Result<BTreeMap<String, LocaleNoteRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, locale, target_kind, target_key, line_number, cursor_str,
                    body, author_person_id, author_label, updated_at
             FROM locale_notes
             WHERE project_id = ?1 AND target_kind = 'message' AND target_key = ?2
             ORDER BY locale ASC",
        )?;
        let mut out = BTreeMap::new();
        let rows = stmt.query_map(params![project_id, entry_key], row_to_note_record)?;
        for row in rows {
            let rec = row?;
            out.insert(rec.locale.clone(), rec);
        }
        Ok(out)
    }

    /// Returns all message notes for `(project_id, locale)`, keyed by message key.
    pub fn list_notes_for_locale_messages(
        &self,
        project_id: i64,
        locale: &str,
    ) -> Result<HashMap<String, LocaleNoteRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, locale, target_kind, target_key, line_number, cursor_str,
                    body, author_person_id, author_label, updated_at
             FROM locale_notes
             WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'message'",
        )?;
        let mut out = HashMap::new();
        let rows = stmt.query_map(params![project_id, locale], row_to_note_record)?;
        for row in rows {
            let rec = row?;
            out.insert(rec.target_key.clone(), rec);
        }
        Ok(out)
    }

    /// Returns all per-line notes for a plain-text document `(project_id, locale, rel_path)`
    /// ordered by 0-based `line_number` ascending.
    pub fn list_document_notes(
        &self,
        project_id: i64,
        locale: &str,
        rel_path: &str,
    ) -> Result<Vec<LocaleNoteRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, locale, target_kind, target_key, line_number, cursor_str,
                    body, author_person_id, author_label, updated_at
             FROM locale_notes
             WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'document' AND target_key = ?3
             ORDER BY COALESCE(line_number, 0) ASC, updated_at ASC",
        )?;
        let rows = stmt.query_map(params![project_id, locale, rel_path], row_to_note_record)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Lists all locale notes for `project_id`, optionally filtered by `locale`, `target_kind`
    /// and a case-insensitive substring `query` matching `target_key`, `body` or `author_label`.
    ///
    /// Ordered by `updated_at DESC`, then `locale ASC`, `target_key ASC`, `line_number ASC`.
    pub fn list_project_notes(
        &self,
        project_id: i64,
        locale: Option<&str>,
        target_kind: Option<NoteTargetKind>,
        query: Option<&str>,
    ) -> Result<Vec<LocaleNoteRecord>, PolyglotError> {
        let kind_str = target_kind.map(NoteTargetKind::as_str);
        let q = query
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{}%", s.to_lowercase()));
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, locale, target_kind, target_key, line_number, cursor_str,
                    body, author_person_id, author_label, updated_at
             FROM locale_notes
             WHERE project_id = ?1
               AND (?2 IS NULL OR locale = ?2)
               AND (?3 IS NULL OR target_kind = ?3)
               AND (?4 IS NULL
                    OR LOWER(target_key) LIKE ?4
                    OR LOWER(body) LIKE ?4
                    OR LOWER(author_label) LIKE ?4)
             ORDER BY updated_at DESC, locale ASC, target_key ASC, COALESCE(line_number, 0) ASC",
        )?;
        let rows = stmt.query_map(params![project_id, locale, kind_str, q], row_to_note_record)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Creates, updates or deletes (when `body.trim().is_empty()`) the 1:1 locale note for a
    /// message key. Commits to the locale's Automerge document and updates SQLite + FTS5 without
    /// modifying any source files on disk.
    pub fn upsert_message_note(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        entry_key: &str,
        body: &str,
    ) -> Result<Option<LocaleNoteRecord>, PolyglotError> {
        let project = self.sync_project_config(project_root, config)?;
        let now = now_epoch_ms();
        let trimmed = body.trim();
        let author_person_id = Some(self.local_person.id.clone());
        let author_label = self.local_person.display_name.clone();

        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;

        if trimmed.is_empty() {
            locale_doc.delete_message_note(entry_key)?;
            let commit_msg = format!("Delete note on {entry_key}");
            persist_locale_doc_commit(
                &self.conn,
                doc_row_id,
                &mut locale_doc,
                change_count,
                author_person_id.as_deref(),
                Some(&author_label),
                Some(&commit_msg),
            )?;
            delete_sqlite_message_note(&self.conn, project.id, locale, entry_key)?;
            return Ok(None);
        }

        let doc_val = MessageNoteDocValue {
            body: body.to_string(),
            author_person_id: author_person_id.clone(),
            author_label: author_label.clone(),
            updated_at: now,
        };
        locale_doc.upsert_message_note(entry_key, &doc_val)?;
        let commit_msg = format!("Update note on {entry_key}");
        persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            author_person_id.as_deref(),
            Some(&author_label),
            Some(&commit_msg),
        )?;

        let id = message_note_id(locale, entry_key);
        self.conn.execute(
            "INSERT INTO locale_notes (
                id, project_id, locale, target_kind, target_key, line_number, cursor_str,
                body, author_person_id, author_label, updated_at
             ) VALUES (?1, ?2, ?3, 'message', ?4, NULL, NULL, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                body = excluded.body,
                author_person_id = excluded.author_person_id,
                author_label = excluded.author_label,
                updated_at = excluded.updated_at",
            params![
                id,
                project.id,
                locale,
                entry_key,
                body,
                author_person_id,
                author_label,
                now
            ],
        )?;
        upsert_search_doc(
            &self.conn,
            project.id,
            locale,
            SearchDocType::Note,
            entry_key,
            &message_note_search_ref(locale, entry_key),
            body,
        )?;

        Ok(Some(LocaleNoteRecord {
            id,
            project_id: project.id,
            locale: locale.to_string(),
            target_kind: NoteTargetKind::Message,
            target_key: entry_key.to_string(),
            line_number: None,
            cursor_str: None,
            body: body.to_string(),
            author_person_id,
            author_label,
            updated_at: now,
        }))
    }

    /// Creates, updates or deletes (when `body.trim().is_empty()`) a per-line note on a
    /// plain-text document. Anchors an Automerge `Cursor` to `line` in `documents.<rel_path>.content`
    /// so concurrent P2P edits shift the note cleanly.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_document_note(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        rel_path: &str,
        note_id: Option<&str>,
        line: usize,
        body: &str,
    ) -> Result<Option<LocaleNoteRecord>, PolyglotError> {
        let project = self.sync_project_config(project_root, config)?;
        let now = now_epoch_ms();
        let trimmed = body.trim();
        let author_person_id = Some(self.local_person.id.clone());
        let author_label = self.local_person.display_name.clone();

        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;

        // Reuse an existing note on this line when no explicit note_id was provided (1:1 per line).
        let existing_id: Option<String> = match note_id {
            Some(id) => Some(id.to_string()),
            None => self
                .conn
                .query_row(
                    "SELECT id FROM locale_notes
                     WHERE project_id = ?1 AND locale = ?2 AND target_kind = 'document'
                       AND target_key = ?3 AND line_number = ?4
                     LIMIT 1",
                    params![
                        project.id,
                        locale,
                        rel_path,
                        i64::try_from(line).unwrap_or(0)
                    ],
                    |row| row.get(0),
                )
                .optional()?,
        };

        if trimmed.is_empty() {
            if let Some(id) = existing_id {
                locale_doc.delete_document_note(&id)?;
                let commit_msg = format!("Delete note on {rel_path}:{}", line + 1);
                persist_locale_doc_commit(
                    &self.conn,
                    doc_row_id,
                    &mut locale_doc,
                    change_count,
                    author_person_id.as_deref(),
                    Some(&author_label),
                    Some(&commit_msg),
                )?;
                self.conn
                    .execute("DELETE FROM locale_notes WHERE id = ?1", params![id])?;
                delete_search_doc(
                    &self.conn,
                    project.id,
                    SearchDocType::Note,
                    &document_note_search_ref(&id),
                )?;
            }
            return Ok(None);
        }

        let id = existing_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        let cursor = locale_doc.anchor_document_line_cursor(rel_path, line)?;
        let doc_val = DocumentNoteDocValue {
            id: id.clone(),
            rel_path: rel_path.to_string(),
            line,
            cursor: cursor.clone(),
            body: body.to_string(),
            author_person_id: author_person_id.clone(),
            author_label: author_label.clone(),
            updated_at: now,
        };
        locale_doc.upsert_document_note(&doc_val)?;
        let commit_msg = format!("Update note on {rel_path}:{}", line + 1);
        persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            author_person_id.as_deref(),
            Some(&author_label),
            Some(&commit_msg),
        )?;

        let line_i64 = i64::try_from(line).unwrap_or(0);
        self.conn.execute(
            "INSERT INTO locale_notes (
                id, project_id, locale, target_kind, target_key, line_number, cursor_str,
                body, author_person_id, author_label, updated_at
             ) VALUES (?1, ?2, ?3, 'document', ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                line_number = excluded.line_number,
                cursor_str = excluded.cursor_str,
                body = excluded.body,
                author_person_id = excluded.author_person_id,
                author_label = excluded.author_label,
                updated_at = excluded.updated_at",
            params![
                id,
                project.id,
                locale,
                rel_path,
                line_i64,
                cursor,
                body,
                author_person_id,
                author_label,
                now
            ],
        )?;
        upsert_search_doc(
            &self.conn,
            project.id,
            locale,
            SearchDocType::Note,
            rel_path,
            &document_note_search_ref(&id),
            body,
        )?;

        Ok(Some(LocaleNoteRecord {
            id,
            project_id: project.id,
            locale: locale.to_string(),
            target_kind: NoteTargetKind::Document,
            target_key: rel_path.to_string(),
            line_number: Some(line),
            cursor_str: cursor,
            body: body.to_string(),
            author_person_id,
            author_label,
            updated_at: now,
        }))
    }
}

fn row_to_note_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<LocaleNoteRecord> {
    let kind_raw: String = row.get(3)?;
    let target_kind = NoteTargetKind::parse(&kind_raw).unwrap_or(NoteTargetKind::Message);
    let line_raw: Option<i64> = row.get(5)?;
    let line_number = line_raw.and_then(|v| usize::try_from(v).ok());
    Ok(LocaleNoteRecord {
        id: row.get(0)?,
        project_id: row.get(1)?,
        locale: row.get(2)?,
        target_kind,
        target_key: row.get(4)?,
        line_number,
        cursor_str: row.get(6)?,
        body: row.get(7)?,
        author_person_id: row.get(8)?,
        author_label: row.get(9)?,
        updated_at: row.get(10)?,
    })
}
