//! Review comments and discussion threads stored in per-locale Automerge documents and
//! projected into SQLite `annotations` and `search_documents`.

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use crate::storage::automerge_doc::AnnotationDocValue;
use crate::storage::search::{SearchDocType, upsert_search_doc};
use crate::storage::sync::{load_or_create_locale_doc, persist_locale_doc_commit};
use crate::storage::{TranslationStore, now_epoch_ms};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Review annotation or threaded reply attached to a message key.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnotationRecord {
    /// Stable UUIDv4 identifier for the annotation.
    pub id: String,
    /// Owning project ID in SQLite.
    pub project_id: i64,
    /// Target locale tag, or `None` when attached to the project source.
    pub locale: Option<String>,
    /// Message or term key this annotation references.
    pub entry_key: String,
    /// Parent annotation ID when this record is a threaded reply.
    pub parent_id: Option<String>,
    /// Person UUID of the author, when linked to a recorded person.
    pub author_person_id: Option<String>,
    /// Display name of the annotation author.
    pub author_label: String,
    /// Body text of the review comment.
    pub body: String,
    /// Whether this annotation thread has been marked resolved.
    pub resolved: bool,
    /// Creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

impl TranslationStore {
    /// Adds a review annotation (or threaded reply) to a project key, recording it in the
    /// target locale's Automerge document (or source locale's document when `locale` is `None`)
    /// and projecting it into SQLite `annotations` and `search_documents`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_annotation(
        &mut self,
        project_id: i64,
        source_format: SourceFormat,
        source_locale: &str,
        locale: Option<&str>,
        entry_key: &str,
        parent_id: Option<&str>,
        author_label_override: Option<&str>,
        body: &str,
    ) -> Result<AnnotationRecord, PolyglotError> {
        let now = now_epoch_ms();
        let id = Uuid::new_v4().to_string();
        let doc_locale = locale.unwrap_or(source_locale);
        let author_person_id = if author_label_override.is_none() {
            Some(self.local_person.id.clone())
        } else {
            None
        };
        let author_label = author_label_override
            .map(str::to_string)
            .unwrap_or_else(|| self.local_person.display_name.clone());

        let doc_val = AnnotationDocValue {
            id: id.clone(),
            entry_key: entry_key.to_string(),
            parent_id: parent_id.map(str::to_string),
            author_person_id: author_person_id.clone(),
            author_label: author_label.clone(),
            body: body.to_string(),
            resolved: false,
            created_at: now,
        };

        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project_id, doc_locale, source_format)?;
        locale_doc.upsert_annotation(&doc_val)?;
        let commit_msg = format!("Add annotation on {entry_key}");
        persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            author_person_id.as_deref(),
            Some(&author_label),
            Some(&commit_msg),
        )?;

        self.conn.execute(
            "INSERT INTO annotations (
                id, project_id, locale, entry_key, parent_id,
                author_person_id, author_label, body, resolved, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?9)",
            params![
                id,
                project_id,
                locale,
                entry_key,
                parent_id,
                author_person_id,
                author_label,
                body,
                now
            ],
        )?;

        let search_locale = locale.unwrap_or("");
        upsert_search_doc(
            &self.conn,
            project_id,
            search_locale,
            SearchDocType::Annotation,
            entry_key,
            &format!("annotation:{id}"),
            body,
        )?;

        Ok(AnnotationRecord {
            id,
            project_id,
            locale: locale.map(str::to_string),
            entry_key: entry_key.to_string(),
            parent_id: parent_id.map(str::to_string),
            author_person_id,
            author_label,
            body: body.to_string(),
            resolved: false,
            created_at: now,
            updated_at: now,
        })
    }

    /// Marks an annotation resolved or unresolved in both Automerge and SQLite.
    pub fn set_annotation_resolved(
        &mut self,
        project_id: i64,
        source_format: SourceFormat,
        source_locale: &str,
        annotation_id: &str,
        resolved: bool,
    ) -> Result<(), PolyglotError> {
        let locale: Option<String> = self.conn.query_row(
            "SELECT locale FROM annotations WHERE id = ?1 AND project_id = ?2",
            params![annotation_id, project_id],
            |row| row.get(0),
        )?;
        let doc_locale = locale.as_deref().unwrap_or(source_locale);
        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project_id, doc_locale, source_format)?;
        locale_doc.set_annotation_resolved(annotation_id, resolved)?;
        let msg = if resolved {
            "Resolve annotation"
        } else {
            "Reopen annotation"
        };
        persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            Some(&self.local_person.id),
            Some(&self.local_person.display_name),
            Some(msg),
        )?;

        let now = now_epoch_ms();
        self.conn.execute(
            "UPDATE annotations SET resolved = ?1, updated_at = ?2
             WHERE id = ?3 AND project_id = ?4",
            params![i64::from(resolved), now, annotation_id, project_id],
        )?;
        Ok(())
    }

    /// Lists annotations for a project, optionally filtered by `entry_key`, `locale` and
    /// `only_unresolved`.
    pub fn list_annotations(
        &self,
        project_id: i64,
        entry_key: Option<&str>,
        locale: Option<&str>,
        only_unresolved: bool,
    ) -> Result<Vec<AnnotationRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, project_id, locale, entry_key, parent_id,
                    author_person_id, author_label, body, resolved, created_at, updated_at
             FROM annotations
             WHERE project_id = ?1
               AND (?2 IS NULL OR entry_key = ?2)
               AND (?3 IS NULL OR locale = ?3 OR locale IS NULL)
               AND (?4 = 0 OR resolved = 0)
             ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(
            params![project_id, entry_key, locale, i64::from(only_unresolved)],
            |row| {
                Ok(AnnotationRecord {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    locale: row.get(2)?,
                    entry_key: row.get(3)?,
                    parent_id: row.get(4)?,
                    author_person_id: row.get(5)?,
                    author_label: row.get(6)?,
                    body: row.get(7)?,
                    resolved: row.get::<_, i64>(8)? != 0,
                    created_at: row.get(9)?,
                    updated_at: row.get(10)?,
                })
            },
        )?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}
