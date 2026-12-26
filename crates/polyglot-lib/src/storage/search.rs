//! Unified trigram FTS5 fuzzy search index across messages, terms, attributes, translator
//! comments, resource comments and review annotations.

use crate::error::PolyglotError;
use crate::ir::{MessageEntry, TermEntry};
use crate::storage::{TranslationStore, now_epoch_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Kind of indexed content stored in `search_documents` and `search_index_fts`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SearchDocType {
    /// Localized message value.
    Message,
    /// Localized Fluent term value.
    Term,
    /// Message or term attribute value.
    Attribute,
    /// Translator comment attached to an entry.
    Comment,
    /// File-level resource comment.
    ResourceComment,
    /// Review annotation or threaded reply.
    Annotation,
    /// Glossary term entry.
    GlossaryTerm,
    /// Localized plain-text source document (`.md`, `.mdx`, `.txt`, `.rst`, `.adoc`).
    Document,
    /// Locale-specific translator note on a message or plain-text document line.
    Note,
}

impl SearchDocType {
    /// Returns the snake_case string representation of this document type.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Term => "term",
            Self::Attribute => "attribute",
            Self::Comment => "comment",
            Self::ResourceComment => "resource_comment",
            Self::Annotation => "annotation",
            Self::GlossaryTerm => "glossary_term",
            Self::Document => "document",
            Self::Note => "note",
        }
    }

    /// Parses a document type from its snake_case string representation.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "message" => Some(Self::Message),
            "term" => Some(Self::Term),
            "attribute" => Some(Self::Attribute),
            "comment" => Some(Self::Comment),
            "resource_comment" => Some(Self::ResourceComment),
            "annotation" => Some(Self::Annotation),
            "glossary_term" => Some(Self::GlossaryTerm),
            "document" => Some(Self::Document),
            "note" => Some(Self::Note),
            _ => None,
        }
    }
}

/// Single search match returned by [`TranslationStore::search_project`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    /// Kind of indexed document that matched.
    pub doc_type: SearchDocType,
    /// Locale tag associated with the match.
    pub locale: String,
    /// Message, term or glossary key that matched.
    pub entry_key: String,
    /// Internal reference identifying the backing row or glossary term.
    pub source_ref: String,
    /// Matched text content.
    pub content: String,
    /// Relevance score (BM25 rank from FTS5, or `0.0` for `LIKE` fallback).
    pub rank: f64,
    /// Resolved absolute path to the source file containing this definition, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_path: Option<PathBuf>,
    /// 1-based line number of the definition inside `file_path`, if available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// Glossary UUID when `doc_type == SearchDocType::GlossaryTerm`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glossary_id: Option<String>,
}

/// Upserts a document into `search_documents` (triggers keep `search_index_fts` in sync).
pub(crate) fn upsert_search_doc(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    doc_type: SearchDocType,
    entry_key: &str,
    source_ref: &str,
    content: &str,
) -> Result<(), PolyglotError> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        delete_search_doc(conn, project_id, doc_type, source_ref)?;
        return Ok(());
    }
    let now = now_epoch_ms();
    let scope_key = project_id.to_string();
    conn.execute(
        "INSERT INTO search_documents (scope_key, project_id, locale, doc_type, entry_key, source_ref, content, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(scope_key, doc_type, source_ref) DO UPDATE SET
             locale = excluded.locale,
             entry_key = excluded.entry_key,
             content = excluded.content,
             updated_at = excluded.updated_at",
        params![
            scope_key,
            project_id,
            locale,
            doc_type.as_str(),
            entry_key,
            source_ref,
            trimmed,
            now
        ],
    )?;
    Ok(())
}

/// Upserts a glossary term document into `search_documents` (`scope_key = 'glossary'`).
pub(crate) fn upsert_glossary_search_doc(
    conn: &Connection,
    glossary_id: &str,
    term_id: &str,
    locale: &str,
    term: &str,
    searchable_content: &str,
) -> Result<(), PolyglotError> {
    let source_ref = format!("glossary:{glossary_id}:{term_id}");
    let trimmed = searchable_content.trim();
    if trimmed.is_empty() {
        delete_glossary_search_doc(conn, glossary_id, term_id)?;
        return Ok(());
    }
    let now = now_epoch_ms();
    conn.execute(
        "INSERT INTO search_documents (scope_key, project_id, locale, doc_type, entry_key, source_ref, content, updated_at)
         VALUES ('glossary', NULL, ?1, 'glossary_term', ?2, ?3, ?4, ?5)
         ON CONFLICT(scope_key, doc_type, source_ref) DO UPDATE SET
             locale = excluded.locale,
             entry_key = excluded.entry_key,
             content = excluded.content,
             updated_at = excluded.updated_at",
        params![locale, term, source_ref, trimmed, now],
    )?;
    Ok(())
}

/// Removes a glossary term document from `search_documents`.
pub(crate) fn delete_glossary_search_doc(
    conn: &Connection,
    glossary_id: &str,
    term_id: &str,
) -> Result<(), PolyglotError> {
    let source_ref = format!("glossary:{glossary_id}:{term_id}");
    conn.execute(
        "DELETE FROM search_documents
         WHERE scope_key = 'glossary' AND doc_type = 'glossary_term' AND source_ref = ?1",
        params![source_ref],
    )?;
    Ok(())
}

/// Removes all search documents belonging to a deleted glossary.
pub(crate) fn delete_all_glossary_search_docs(
    conn: &Connection,
    glossary_id: &str,
) -> Result<(), PolyglotError> {
    conn.execute(
        "DELETE FROM search_documents
         WHERE scope_key = 'glossary' AND doc_type = 'glossary_term' AND source_ref LIKE ?1",
        params![format!("glossary:{glossary_id}:%")],
    )?;
    Ok(())
}

/// Deletes a single document from `search_documents` (trigger removes it from `search_index_fts`).
pub(crate) fn delete_search_doc(
    conn: &Connection,
    project_id: i64,
    doc_type: SearchDocType,
    source_ref: &str,
) -> Result<(), PolyglotError> {
    let scope_key = project_id.to_string();
    conn.execute(
        "DELETE FROM search_documents
         WHERE scope_key = ?1 AND doc_type = ?2 AND source_ref = ?3",
        params![scope_key, doc_type.as_str(), source_ref],
    )?;
    Ok(())
}

/// Escapes a user query into a safe FTS5 trigram literal phrase (`"..."`).
pub(crate) fn quote_fts5_literal(raw: &str) -> String {
    let escaped = raw.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

impl TranslationStore {
    /// Performs fuzzy substring search across messages, terms, attributes, comments and
    /// annotations for `project_id`, optionally filtered by `locale` and `doc_type`.
    ///
    /// Uses SQLite's FTS5 `trigram` tokenizer for queries of 3+ characters (supporting
    /// substring and CJK matching with BM25 ranking) and falls back to case-insensitive
    /// `LIKE` for 1-2 character queries.
    pub fn search_project(
        &self,
        project_id: i64,
        query: &str,
        locale_filter: Option<&str>,
        doc_type_filter: Option<SearchDocType>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, PolyglotError> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let doc_type_str = doc_type_filter.map(SearchDocType::as_str);
        let limit_i64 = i64::try_from(limit).unwrap_or(100);

        let mut hits = if trimmed.chars().count() >= 3 {
            self.search_via_trigram(project_id, trimmed, locale_filter, doc_type_str, limit_i64)?
        } else {
            self.search_via_like(project_id, trimmed, locale_filter, doc_type_str, limit_i64)?
        };
        enrich_search_hit_locations(&self.conn, project_id, &mut hits)?;
        Ok(hits)
    }

    /// Resolves the on-disk source file path and 1-based declaration line for `(locale, entry_key)`
    /// in `project_id`, returning `None` if no matching entry exists.
    pub fn resolve_entry_location(
        &self,
        project_id: i64,
        source_root: &Path,
        locale: &str,
        entry_key: &str,
    ) -> Result<Option<(PathBuf, Option<usize>)>, PolyglotError> {
        let entry_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM entries
                 WHERE project_id = ?1 AND locale = ?2 AND entry_key = ?3
                 LIMIT 1",
                params![project_id, locale, entry_key],
                |r| r.get(0),
            )
            .optional()?;
        match entry_id {
            Some(eid) => lookup_entry_location_by_id(&self.conn, source_root, eid),
            None => Ok(None),
        }
    }

    fn search_via_trigram(
        &self,
        project_id: i64,
        query: &str,
        locale_filter: Option<&str>,
        doc_type_str: Option<&str>,
        limit: i64,
    ) -> Result<Vec<SearchHit>, PolyglotError> {
        let fts_query = quote_fts5_literal(query);
        let mut stmt = self.conn.prepare(
            "SELECT d.doc_type, d.locale, d.entry_key, d.source_ref, d.content,
                    bm25(search_index_fts) AS rank
             FROM search_index_fts
             JOIN search_documents d ON d.id = search_index_fts.rowid
             WHERE search_index_fts MATCH ?1
               AND (
                   d.project_id = ?2
                   OR (
                       d.doc_type = 'glossary_term'
                       AND EXISTS (
                           SELECT 1 FROM glossaries g
                           LEFT JOIN project_glossaries pg
                             ON pg.glossary_id = g.id AND pg.project_id = ?2 AND pg.enabled = 1
                           LEFT JOIN projects p ON p.id = ?2
                           WHERE d.source_ref LIKE ('glossary:' || g.id || ':%')
                             AND (
                                 g.is_global = 1
                                 OR pg.project_id IS NOT NULL
                                 OR (
                                     g.workspace_root IS NOT NULL
                                     AND p.canonical_root IS NOT NULL
                                     AND (
                                         p.canonical_root = g.workspace_root
                                         OR p.canonical_root LIKE (g.workspace_root || '/%')
                                         OR p.canonical_root LIKE (g.workspace_root || '\\%')
                                     )
                                 )
                             )
                       )
                   )
               )
               AND (?3 IS NULL OR d.locale = ?3 OR d.doc_type = 'glossary_term')
               AND (?4 IS NULL OR d.doc_type = ?4)
             ORDER BY rank ASC, d.entry_key ASC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![fts_query, project_id, locale_filter, doc_type_str, limit],
            map_search_hit,
        )?;
        let hits = collect_search_hits(rows)?;
        self.filter_glossary_hits(project_id, hits)
    }

    fn search_via_like(
        &self,
        project_id: i64,
        query: &str,
        locale_filter: Option<&str>,
        doc_type_str: Option<&str>,
        limit: i64,
    ) -> Result<Vec<SearchHit>, PolyglotError> {
        let pattern = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = self.conn.prepare(
            "SELECT d.doc_type, d.locale, d.entry_key, d.source_ref, d.content, 0.0 AS rank
             FROM search_documents d
             WHERE (
                   d.project_id = ?1
                   OR (
                       d.doc_type = 'glossary_term'
                       AND EXISTS (
                           SELECT 1 FROM glossaries g
                           LEFT JOIN project_glossaries pg
                             ON pg.glossary_id = g.id AND pg.project_id = ?1 AND pg.enabled = 1
                           LEFT JOIN projects p ON p.id = ?1
                           WHERE d.source_ref LIKE ('glossary:' || g.id || ':%')
                             AND (
                                 g.is_global = 1
                                 OR pg.project_id IS NOT NULL
                                 OR (
                                     g.workspace_root IS NOT NULL
                                     AND p.canonical_root IS NOT NULL
                                     AND (
                                         p.canonical_root = g.workspace_root
                                         OR p.canonical_root LIKE (g.workspace_root || '/%')
                                         OR p.canonical_root LIKE (g.workspace_root || '\\%')
                                     )
                                 )
                             )
                       )
                   )
               )
               AND (d.entry_key LIKE ?2 ESCAPE '\\' OR d.content LIKE ?2 ESCAPE '\\')
               AND (?3 IS NULL OR d.locale = ?3 OR d.doc_type = 'glossary_term')
               AND (?4 IS NULL OR d.doc_type = ?4)
             ORDER BY d.entry_key ASC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![project_id, pattern, locale_filter, doc_type_str, limit],
            map_search_hit,
        )?;
        let hits = collect_search_hits(rows)?;
        self.filter_glossary_hits(project_id, hits)
    }

    fn filter_glossary_hits(
        &self,
        project_id: i64,
        mut hits: Vec<SearchHit>,
    ) -> Result<Vec<SearchHit>, PolyglotError> {
        if !hits
            .iter()
            .any(|h| h.doc_type == SearchDocType::GlossaryTerm)
        {
            return Ok(hits);
        }
        let allowed: std::collections::HashSet<String> = self
            .list_glossaries_for_project(project_id)?
            .into_iter()
            .map(|g| g.id)
            .collect();
        hits.retain(|h| {
            h.doc_type != SearchDocType::GlossaryTerm
                || h.glossary_id
                    .as_deref()
                    .is_some_and(|gid| allowed.contains(gid))
        });
        Ok(hits)
    }
}

fn map_search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHit> {
    let type_str: String = row.get(0)?;
    let doc_type = SearchDocType::parse(&type_str).unwrap_or(SearchDocType::Message);
    let source_ref: String = row.get(3)?;
    let glossary_id = if doc_type == SearchDocType::GlossaryTerm {
        source_ref
            .strip_prefix("glossary:")
            .and_then(|rest| rest.split(':').next())
            .map(str::to_string)
    } else {
        None
    };
    Ok(SearchHit {
        doc_type,
        locale: row.get(1)?,
        entry_key: row.get(2)?,
        source_ref,
        content: row.get(4)?,
        rank: row.get(5)?,
        file_path: None,
        line: None,
        glossary_id,
    })
}

fn collect_search_hits(
    rows: impl Iterator<Item = rusqlite::Result<SearchHit>>,
) -> Result<Vec<SearchHit>, PolyglotError> {
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn enrich_search_hit_locations(
    conn: &Connection,
    project_id: i64,
    hits: &mut [SearchHit],
) -> Result<(), PolyglotError> {
    if hits.is_empty() {
        return Ok(());
    }
    let Some((canonical_root, source_dir, source_locale)): Option<(String, String, String)> = conn
        .query_row(
            "SELECT canonical_root, source_dir, source_locale FROM projects WHERE id = ?1",
            params![project_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
    else {
        return Ok(());
    };
    let source_root = Path::new(&canonical_root).join(&source_dir);

    for hit in hits {
        if let Some((path, line)) =
            resolve_hit_location(conn, project_id, &source_root, &source_locale, hit)?
        {
            hit.file_path = Some(path);
            hit.line = line;
        }
    }
    Ok(())
}

fn resolve_hit_location(
    conn: &Connection,
    project_id: i64,
    source_root: &Path,
    source_locale: &str,
    hit: &SearchHit,
) -> Result<Option<(PathBuf, Option<usize>)>, PolyglotError> {
    if let Some(entry_id) = parse_entry_id_from_ref(&hit.source_ref) {
        let Some((path, entry_line)) = lookup_entry_location_by_id(conn, source_root, entry_id)?
        else {
            return Ok(None);
        };
        let resolved_line = if hit.doc_type == SearchDocType::Comment {
            find_comment_line(&path, entry_line, &hit.content).or(entry_line)
        } else {
            entry_line
        };
        return Ok(Some((path, resolved_line)));
    }
    if let Some(file_id_str) = hit.source_ref.strip_prefix("file_rc:")
        && let Ok(file_id) = file_id_str.parse::<i64>()
    {
        let row: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT locale, rel_path, is_flat_file FROM source_files WHERE id = ?1",
                params![file_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        return Ok(row.map(|(loc, rel, flat)| {
            let path = build_source_file_path(source_root, &loc, &rel, flat != 0);
            let line = find_resource_comment_line(&path, &hit.content).or(Some(1));
            (path, line)
        }));
    }
    if let Some(rest) = hit.source_ref.strip_prefix("doc:")
        && let Some((loc, rel)) = rest.split_once(':')
    {
        let nested = source_root.join(loc).join(rel);
        let path = if nested.is_file() {
            nested
        } else {
            source_root.join(rel)
        };
        return Ok(Some((path, Some(1))));
    }
    if let Some(note_id) = hit.source_ref.strip_prefix("note:doc:") {
        let row: Option<(String, String, Option<i64>)> = conn
            .query_row(
                "SELECT locale, target_key, line_number FROM locale_notes WHERE id = ?1",
                params![note_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        return Ok(row.map(|(loc, rel, line_num)| {
            let nested = source_root.join(&loc).join(&rel);
            let path = if nested.is_file() {
                nested
            } else {
                source_root.join(&rel)
            };
            let one_based = line_num
                .and_then(|n| usize::try_from(n).ok())
                .map(|n| n + 1)
                .unwrap_or(1);
            (path, Some(one_based))
        }));
    }
    if hit.source_ref.starts_with("annotation:") || hit.source_ref.starts_with("note:msg:") {
        let target_locale = if hit.locale.is_empty() {
            source_locale
        } else {
            hit.locale.as_str()
        };
        let entry_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM entries
                 WHERE project_id = ?1 AND locale = ?2 AND entry_key = ?3
                 LIMIT 1",
                params![project_id, target_locale, hit.entry_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(eid) = entry_id {
            return lookup_entry_location_by_id(conn, source_root, eid);
        }
    }
    Ok(None)
}

/// Finds the 1-based line number of the `# ...` comment immediately preceding `entry_line`
/// (or matching the first non-empty line of `comment_text`).
fn find_comment_line(
    file_path: &Path,
    entry_line: Option<usize>,
    comment_text: &str,
) -> Option<usize> {
    let raw = std::fs::read_to_string(file_path).ok()?;
    let lines: Vec<&str> = raw.lines().collect();
    let needle = comment_text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");

    if let Some(msg_line) = entry_line {
        let mut cursor = msg_line.saturating_sub(1);
        let mut first_comment_line: Option<usize> = None;
        while cursor > 0 {
            let trimmed = lines.get(cursor - 1).map(|s| s.trim()).unwrap_or("");
            if trimmed.starts_with('#') {
                first_comment_line = Some(cursor);
                if !needle.is_empty() && trimmed.contains(needle) {
                    return Some(cursor);
                }
                cursor -= 1;
            } else {
                break;
            }
        }
        if first_comment_line.is_some() {
            return first_comment_line;
        }
    }

    if !needle.is_empty() {
        for (ix, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') && trimmed.contains(needle) {
                return Some(ix + 1);
            }
        }
    }
    None
}

/// Finds the 1-based line number of a `### ...` resource comment in `file_path`.
fn find_resource_comment_line(file_path: &Path, comment_text: &str) -> Option<usize> {
    let raw = std::fs::read_to_string(file_path).ok()?;
    let needle = comment_text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    for (ix, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("###") && (needle.is_empty() || trimmed.contains(needle)) {
            return Some(ix + 1);
        }
    }
    None
}

fn parse_entry_id_from_ref(source_ref: &str) -> Option<i64> {
    if let Some(rest) = source_ref.strip_prefix("entry:") {
        return rest.parse::<i64>().ok();
    }
    if let Some(rest) = source_ref.strip_prefix("comment:") {
        return rest.parse::<i64>().ok();
    }
    if let Some(rest) = source_ref.strip_prefix("attr:") {
        return rest.split(':').next()?.parse::<i64>().ok();
    }
    None
}

fn lookup_entry_location_by_id(
    conn: &Connection,
    source_root: &Path,
    entry_id: i64,
) -> Result<Option<(PathBuf, Option<usize>)>, PolyglotError> {
    struct EntryLocationRow {
        locale: String,
        kind: String,
        rel_path: Option<String>,
        is_flat: Option<i64>,
        ir_bytes: Option<Vec<u8>>,
    }
    let row: Option<EntryLocationRow> = conn
        .query_row(
            "SELECT e.locale, e.entry_kind, sf.rel_path, sf.is_flat_file, e.ir_postcard
             FROM entries e
             LEFT JOIN source_files sf ON sf.id = e.file_id
             WHERE e.id = ?1",
            params![entry_id],
            |r| {
                Ok(EntryLocationRow {
                    locale: r.get(0)?,
                    kind: r.get(1)?,
                    rel_path: r.get(2)?,
                    is_flat: r.get(3)?,
                    ir_bytes: r.get(4)?,
                })
            },
        )
        .optional()?;
    let Some(EntryLocationRow {
        locale,
        kind,
        rel_path: Some(rel_path),
        is_flat,
        ir_bytes,
    }) = row
    else {
        return Ok(None);
    };
    let path = build_source_file_path(source_root, &locale, &rel_path, is_flat.unwrap_or(0) != 0);
    let line = ir_bytes.and_then(|bytes| {
        if kind == "term" {
            postcard::from_bytes::<TermEntry>(&bytes)
                .ok()
                .and_then(|t| t.span.line)
        } else {
            postcard::from_bytes::<MessageEntry>(&bytes)
                .ok()
                .and_then(|m| m.span.line)
        }
    });
    Ok(Some((path, line)))
}

fn build_source_file_path(
    source_root: &Path,
    locale: &str,
    rel_path: &str,
    is_flat: bool,
) -> PathBuf {
    if is_flat {
        source_root.join(rel_path)
    } else {
        source_root.join(locale).join(rel_path)
    }
}
