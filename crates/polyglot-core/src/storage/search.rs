//! Unified trigram FTS5 fuzzy search index across messages, terms, attributes, translator
//! comments, resource comments and review annotations.

use crate::error::PolyglotError;
use crate::storage::{TranslationStore, now_epoch_ms};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

/// Kind of indexed content stored in `search_documents` and `search_index_fts`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SearchDocType {
    Message,
    Term,
    Attribute,
    Comment,
    ResourceComment,
    Annotation,
}

impl SearchDocType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Term => "term",
            Self::Attribute => "attribute",
            Self::Comment => "comment",
            Self::ResourceComment => "resource_comment",
            Self::Annotation => "annotation",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "message" => Some(Self::Message),
            "term" => Some(Self::Term),
            "attribute" => Some(Self::Attribute),
            "comment" => Some(Self::Comment),
            "resource_comment" => Some(Self::ResourceComment),
            "annotation" => Some(Self::Annotation),
            _ => None,
        }
    }
}

/// Single search match returned by [`TranslationStore::search_project`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub doc_type: SearchDocType,
    pub locale: String,
    pub entry_key: String,
    pub source_ref: String,
    pub content: String,
    pub rank: f64,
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
    conn.execute(
        "INSERT INTO search_documents (project_id, locale, doc_type, entry_key, source_ref, content, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(project_id, doc_type, source_ref) DO UPDATE SET
             locale = excluded.locale,
             entry_key = excluded.entry_key,
             content = excluded.content,
             updated_at = excluded.updated_at",
        params![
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

/// Deletes a single document from `search_documents` (trigger removes it from `search_index_fts`).
pub(crate) fn delete_search_doc(
    conn: &Connection,
    project_id: i64,
    doc_type: SearchDocType,
    source_ref: &str,
) -> Result<(), PolyglotError> {
    conn.execute(
        "DELETE FROM search_documents
         WHERE project_id = ?1 AND doc_type = ?2 AND source_ref = ?3",
        params![project_id, doc_type.as_str(), source_ref],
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

        if trimmed.chars().count() >= 3 {
            self.search_via_trigram(project_id, trimmed, locale_filter, doc_type_str, limit_i64)
        } else {
            self.search_via_like(project_id, trimmed, locale_filter, doc_type_str, limit_i64)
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
               AND d.project_id = ?2
               AND (?3 IS NULL OR d.locale = ?3)
               AND (?4 IS NULL OR d.doc_type = ?4)
             ORDER BY rank ASC, d.entry_key ASC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![fts_query, project_id, locale_filter, doc_type_str, limit],
            map_search_hit,
        )?;
        collect_search_hits(rows)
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
            "SELECT doc_type, locale, entry_key, source_ref, content, 0.0 AS rank
             FROM search_documents
             WHERE project_id = ?1
               AND (entry_key LIKE ?2 ESCAPE '\\' OR content LIKE ?2 ESCAPE '\\')
               AND (?3 IS NULL OR locale = ?3)
               AND (?4 IS NULL OR doc_type = ?4)
             ORDER BY entry_key ASC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![project_id, pattern, locale_filter, doc_type_str, limit],
            map_search_hit,
        )?;
        collect_search_hits(rows)
    }
}

fn map_search_hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHit> {
    let type_str: String = row.get(0)?;
    let doc_type = SearchDocType::parse(&type_str).unwrap_or(SearchDocType::Message);
    Ok(SearchHit {
        doc_type,
        locale: row.get(1)?,
        entry_key: row.get(2)?,
        source_ref: row.get(3)?,
        content: row.get(4)?,
        rank: row.get(5)?,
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
