//! CAT Glossary storage (Protected Terms, Terminology and Forbidden Terms) backed by SQLite
//! and per-glossary Automerge CRDT documents, indexed in the unified FTS5 search table.

use crate::error::PolyglotError;
use crate::storage::automerge_doc::COMPACTION_THRESHOLD;
use crate::storage::glossary_doc::GlossaryDoc;
use crate::storage::search::{
    delete_all_glossary_search_docs, delete_glossary_search_doc, upsert_glossary_search_doc,
};
use crate::storage::sync::canonicalize_project_root;
use crate::storage::{TranslationStore, now_epoch_ms};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

/// CAT glossary category.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryKind {
    /// Non-translatable brand names, product names, acronyms and code/UI literals.
    #[default]
    Protected,
    /// Multilingual approved terminology with per-locale target translations.
    Terminology,
    /// Prohibited words/phrases with optional preferred replacements.
    Forbidden,
}

impl GlossaryKind {
    /// Returns the snake_case string representation of this glossary kind.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Protected => "protected",
            Self::Terminology => "terminology",
            Self::Forbidden => "forbidden",
        }
    }

    /// Parses a glossary kind from a case-insensitive string or common alias.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "protected" | "dnt" | "do_not_translate" | "non_translatable" => Some(Self::Protected),
            "terminology" | "termbase" | "bilingual" => Some(Self::Terminology),
            "forbidden" | "blacklist" | "prohibited" => Some(Self::Forbidden),
            _ => None,
        }
    }
}

/// Visibility scope of a glossary.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum GlossaryScope {
    /// Attached to one or more specific projects via `project_glossaries`.
    #[default]
    Project,
    /// Shared across all member projects under a workspace root directory.
    Workspace,
    /// Applies automatically to every project in the database.
    Global,
}

impl GlossaryScope {
    /// Returns the snake_case string representation of this glossary scope.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Workspace => "workspace",
            Self::Global => "global",
        }
    }

    /// Parses a glossary scope from a case-insensitive string.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "project" => Some(Self::Project),
            "workspace" => Some(Self::Workspace),
            "global" => Some(Self::Global),
            _ => None,
        }
    }
}

/// Top-level glossary metadata stored in `glossaries`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryRecord {
    /// Stable UUIDv4 identifier for the glossary.
    pub id: String,
    /// Human-readable glossary name.
    pub name: String,
    /// Category determining how terms in this glossary are enforced.
    pub kind: GlossaryKind,
    /// Source locale tag of the terms in this glossary.
    pub source_locale: String,
    /// Optional description of the glossary's purpose.
    pub description: Option<String>,
    /// Whether this glossary applies globally to all projects.
    pub is_global: bool,
    /// Canonical workspace root path when scoped to a workspace.
    pub workspace_root: Option<String>,
    /// Canonical path to the materialized `glossaries/*.json` file on disk, if materialized.
    pub disk_path: Option<String>,
    /// Number of terms currently stored in this glossary.
    pub term_count: usize,
    /// Creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

impl GlossaryRecord {
    /// Returns the effective visibility scope of this glossary.
    pub fn scope(&self) -> GlossaryScope {
        if self.is_global {
            GlossaryScope::Global
        } else if self.workspace_root.is_some() {
            GlossaryScope::Workspace
        } else {
            GlossaryScope::Project
        }
    }
}

/// Per-locale target translation for a glossary term.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryTranslationRecord {
    /// Target locale tag for this translation.
    pub locale: String,
    /// Approved target-locale rendering of the term.
    pub translation: String,
    /// Optional usage notes for this locale translation.
    pub notes: Option<String>,
}

/// Single glossary entry with optional per-locale translations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryTermRecord {
    /// Stable UUIDv4 identifier for the term.
    pub id: String,
    /// UUID of the parent glossary.
    pub glossary_id: String,
    /// Source-locale term text.
    pub term: String,
    /// Whether matching against this term is case-sensitive.
    pub case_sensitive: bool,
    /// Whether matching requires whole-word or exact boundaries.
    pub exact_match: bool,
    /// Optional grammatical part of speech.
    pub part_of_speech: Option<String>,
    /// Optional definition explaining the term's meaning.
    pub definition: Option<String>,
    /// Optional translator notes or usage guidance.
    pub notes: Option<String>,
    /// Optional preferred replacement when the glossary kind is [`GlossaryKind::Forbidden`].
    pub replacement: Option<String>,
    /// Per-locale approved translations keyed by locale tag.
    pub translations: IndexMap<String, GlossaryTranslationRecord>,
    /// Creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

/// Input payload for creating or updating a glossary term.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryTermUpsert {
    /// Source-locale term text.
    pub term: String,
    /// Whether matching against this term is case-sensitive.
    #[serde(default = "default_true")]
    pub case_sensitive: bool,
    /// Whether matching requires whole-word or exact boundaries.
    #[serde(default = "default_true")]
    pub exact_match: bool,
    /// Optional grammatical part of speech.
    #[serde(default)]
    pub part_of_speech: Option<String>,
    /// Optional definition explaining the term's meaning.
    #[serde(default)]
    pub definition: Option<String>,
    /// Optional translator notes or usage guidance.
    #[serde(default)]
    pub notes: Option<String>,
    /// Optional preferred replacement for forbidden terms.
    #[serde(default)]
    pub replacement: Option<String>,
    /// Map of target locale tags to approved translations.
    #[serde(default)]
    pub translations: IndexMap<String, String>,
}

fn default_true() -> bool {
    true
}

/// Compact summary of active glossaries injected into the AI assistant system prompt.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlossaryPromptSummary {
    /// Sample of active protected (do-not-translate) terms.
    pub protected_terms: Vec<String>,
    /// Total number of active protected terms across attached glossaries.
    pub total_protected_count: usize,
    /// Active forbidden terms paired with their optional preferred replacements.
    pub forbidden_terms: Vec<(String, Option<String>)>,
    /// Number of active terminology glossaries.
    pub terminology_glossary_count: usize,
    /// Total number of terms across active terminology glossaries.
    pub terminology_term_count: usize,
}

impl TranslationStore {
    /// Creates a new glossary with its initial per-glossary Automerge CRDT document,
    /// optionally attaching it to `project_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_glossary(
        &mut self,
        name: &str,
        kind: GlossaryKind,
        source_locale: &str,
        description: Option<&str>,
        is_global: bool,
        attach_project_id: Option<i64>,
    ) -> Result<GlossaryRecord, PolyglotError> {
        self.create_glossary_with_workspace(
            name,
            kind,
            source_locale,
            description,
            is_global,
            None,
            attach_project_id,
        )
    }

    /// Creates a new glossary scoped to a project, a workspace root or globally.
    #[allow(clippy::too_many_arguments)]
    pub fn create_glossary_with_workspace(
        &mut self,
        name: &str,
        kind: GlossaryKind,
        source_locale: &str,
        description: Option<&str>,
        is_global: bool,
        workspace_root: Option<&Path>,
        attach_project_id: Option<i64>,
    ) -> Result<GlossaryRecord, PolyglotError> {
        let mut created = self.create_glossary_db_only(
            None,
            name,
            kind,
            source_locale,
            description,
            is_global,
            workspace_root,
            attach_project_id,
        )?;
        if let Some(path) = self.materialize_glossary(&created.id)? {
            created.disk_path = Some(path.to_string_lossy().to_string());
        }
        Ok(created)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_glossary_db_only(
        &mut self,
        preferred_id: Option<&str>,
        name: &str,
        kind: GlossaryKind,
        source_locale: &str,
        description: Option<&str>,
        is_global: bool,
        workspace_root: Option<&Path>,
        attach_project_id: Option<i64>,
    ) -> Result<GlossaryRecord, PolyglotError> {
        let now = now_epoch_ms();
        let id = preferred_id
            .map(str::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            return Err(PolyglotError::Storage(
                "glossary name cannot be empty".to_string(),
            ));
        }
        let canon_ws = if is_global {
            None
        } else {
            workspace_root.map(canonicalize_project_root)
        };

        self.conn.execute(
            "INSERT INTO glossaries (id, name, kind, source_locale, description, is_global, workspace_root, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id,
                trimmed_name,
                kind.as_str(),
                source_locale,
                description,
                i64::from(is_global),
                canon_ws,
                now
            ],
        )?;

        let mut doc = GlossaryDoc::new(
            trimmed_name,
            kind,
            source_locale,
            description,
            is_global,
            canon_ws.as_deref(),
        )?;
        let (snapshot, heads) = doc.save_snapshot();
        self.conn.execute(
            "INSERT INTO glossary_automerge_docs (glossary_id, doc_snapshot, heads, change_count, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![id, snapshot, heads, now],
        )?;

        if !is_global
            && canon_ws.is_none()
            && let Some(pid) = attach_project_id
        {
            self.attach_glossary_to_project(pid, &id)?;
        }

        Ok(GlossaryRecord {
            id,
            name: trimmed_name.to_string(),
            kind,
            source_locale: source_locale.to_string(),
            description: description.map(str::to_string),
            is_global,
            workspace_root: canon_ws,
            disk_path: None,
            term_count: 0,
            created_at: now,
            updated_at: now,
        })
    }

    /// Moves a glossary between `Global`, `Workspace` and `Project` scope in both Automerge and SQLite.
    pub fn set_glossary_scope(
        &mut self,
        glossary_id: &str,
        scope: GlossaryScope,
        project_id: Option<i64>,
        workspace_root: Option<&Path>,
    ) -> Result<GlossaryRecord, PolyglotError> {
        let (is_global, canon_ws, attach_pid) = match scope {
            GlossaryScope::Global => (true, None, None),
            GlossaryScope::Workspace => {
                let ws = workspace_root.ok_or_else(|| {
                    PolyglotError::Storage("workspace_root is required for workspace scope".into())
                })?;
                (false, Some(canonicalize_project_root(ws)), None)
            }
            GlossaryScope::Project => {
                let pid = project_id.ok_or_else(|| {
                    PolyglotError::Storage("project_id is required for project scope".into())
                })?;
                (false, None, Some(pid))
            }
        };

        let old_disk_path = self.get_glossary(glossary_id)?.and_then(|g| g.disk_path);

        let (mut doc, change_count) = load_glossary_doc(&self.conn, glossary_id)?;
        doc.update_scope(is_global, canon_ws.as_deref())?;
        persist_glossary_doc_commit(
            &self.conn,
            glossary_id,
            &mut doc,
            change_count,
            Some(&self.local_person.id),
            Some(&self.local_person.display_name),
            Some(&format!("Change glossary scope to {}", scope.as_str())),
        )?;

        let now = now_epoch_ms();
        self.conn.execute(
            "UPDATE glossaries SET is_global = ?1, workspace_root = ?2, updated_at = ?3
             WHERE id = ?4",
            params![i64::from(is_global), canon_ws, now, glossary_id],
        )?;
        self.conn.execute(
            "DELETE FROM project_glossaries WHERE glossary_id = ?1",
            params![glossary_id],
        )?;
        if let Some(pid) = attach_pid {
            self.attach_glossary_to_project(pid, glossary_id)?;
        }

        if is_global {
            self.conn.execute(
                "UPDATE glossaries SET disk_path = NULL, disk_hash = NULL, disk_mtime_ms = NULL, disk_size = NULL
                 WHERE id = ?1",
                params![glossary_id],
            )?;
            if let Some(old_path) = old_disk_path {
                let _ = std::fs::remove_file(old_path);
            }
        } else {
            self.materialize_glossary(glossary_id)?;
        }

        self.get_glossary(glossary_id)?
            .ok_or_else(|| PolyglotError::Storage(format!("glossary '{glossary_id}' not found")))
    }

    /// Returns the sorted list of distinct non-empty locales seen across all synced projects.
    pub fn list_all_project_locales(&self) -> Result<Vec<String>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT locale FROM source_files
             UNION
             SELECT DISTINCT locale FROM entries
             ORDER BY locale ASC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut locales = Vec::new();
        for row in rows {
            let loc = row?;
            let trimmed = loc.trim();
            if !trimmed.is_empty() {
                locales.push(trimmed.to_string());
            }
        }
        Ok(locales)
    }

    /// Attaches an existing glossary to a project.
    pub fn attach_glossary_to_project(
        &self,
        project_id: i64,
        glossary_id: &str,
    ) -> Result<(), PolyglotError> {
        let now = now_epoch_ms();
        self.conn.execute(
            "INSERT INTO project_glossaries (project_id, glossary_id, enabled, attached_at)
             VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(project_id, glossary_id) DO UPDATE SET enabled = 1",
            params![project_id, glossary_id, now],
        )?;
        Ok(())
    }

    /// Updates a glossary's name, description or global scope in both Automerge and SQLite.
    pub fn update_glossary_metadata(
        &mut self,
        glossary_id: &str,
        name: &str,
        description: Option<&str>,
        is_global: bool,
    ) -> Result<GlossaryRecord, PolyglotError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(PolyglotError::Storage(
                "glossary name cannot be empty".to_string(),
            ));
        }
        let existing = self
            .get_glossary(glossary_id)?
            .ok_or_else(|| PolyglotError::Storage(format!("glossary '{glossary_id}' not found")))?;
        let ws = if is_global {
            None
        } else {
            existing.workspace_root.as_deref()
        };
        let (mut doc, change_count) = load_glossary_doc(&self.conn, glossary_id)?;
        doc.update_metadata(trimmed, description, is_global, ws)?;
        persist_glossary_doc_commit(
            &self.conn,
            glossary_id,
            &mut doc,
            change_count,
            Some(&self.local_person.id),
            Some(&self.local_person.display_name),
            Some("Update glossary metadata"),
        )?;
        let now = now_epoch_ms();
        self.conn.execute(
            "UPDATE glossaries SET name = ?1, description = ?2, is_global = ?3, workspace_root = ?4, updated_at = ?5
             WHERE id = ?6",
            params![trimmed, description, i64::from(is_global), ws, now, glossary_id],
        )?;
        if is_global {
            self.conn.execute(
                "UPDATE glossaries SET disk_path = NULL, disk_hash = NULL, disk_mtime_ms = NULL, disk_size = NULL
                 WHERE id = ?1",
                params![glossary_id],
            )?;
            if let Some(old_path) = existing.disk_path {
                let _ = std::fs::remove_file(old_path);
            }
        } else {
            self.materialize_glossary(glossary_id)?;
        }
        self.get_glossary(glossary_id)?
            .ok_or_else(|| PolyglotError::Storage(format!("glossary '{glossary_id}' not found")))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_glossary_from_disk_db_only(
        &mut self,
        glossary_id: &str,
        name: &str,
        kind: GlossaryKind,
        source_locale: &str,
        description: Option<&str>,
        workspace_root: Option<&str>,
        disk_path: &str,
        disk_hash: i64,
        disk_mtime_ms: i64,
        disk_size: i64,
    ) -> Result<(), PolyglotError> {
        let trimmed = name.trim();
        let effective_name = if trimmed.is_empty() {
            "Glossary"
        } else {
            trimmed
        };
        let (mut doc, change_count) = load_glossary_doc(&self.conn, glossary_id)?;
        doc.update_metadata(effective_name, description, false, workspace_root)?;
        persist_glossary_doc_commit(
            &self.conn,
            glossary_id,
            &mut doc,
            change_count,
            Some(&self.local_person.id),
            Some(&self.local_person.display_name),
            Some("Sync glossary metadata from disk"),
        )?;
        let now = now_epoch_ms();
        self.conn.execute(
            "UPDATE glossaries
             SET name = ?1, kind = ?2, source_locale = ?3, description = ?4,
                 is_global = 0, workspace_root = ?5,
                 disk_path = ?6, disk_hash = ?7, disk_mtime_ms = ?8, disk_size = ?9, updated_at = ?10
             WHERE id = ?11",
            params![
                effective_name,
                kind.as_str(),
                source_locale,
                description,
                workspace_root,
                disk_path,
                disk_hash,
                disk_mtime_ms,
                disk_size,
                now,
                glossary_id
            ],
        )?;
        Ok(())
    }

    /// Deletes a glossary, its Automerge document/changes, terms, FTS5 entries
    /// and its materialized on-disk JSON file (if present).
    pub fn delete_glossary(&self, glossary_id: &str) -> Result<(), PolyglotError> {
        let disk_path: Option<String> = self
            .conn
            .query_row(
                "SELECT disk_path FROM glossaries WHERE id = ?1",
                params![glossary_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        self.delete_glossary_db_only(glossary_id)?;
        if let Some(path) = disk_path {
            let _ = std::fs::remove_file(path);
        }
        Ok(())
    }

    pub(crate) fn delete_glossary_db_only(&self, glossary_id: &str) -> Result<(), PolyglotError> {
        delete_all_glossary_search_docs(&self.conn, glossary_id)?;
        self.conn
            .execute("DELETE FROM glossaries WHERE id = ?1", params![glossary_id])?;
        Ok(())
    }

    /// Looks up one glossary by UUID.
    pub fn get_glossary(&self, glossary_id: &str) -> Result<Option<GlossaryRecord>, PolyglotError> {
        let row = self
            .conn
            .query_row(
                "SELECT g.id, g.name, g.kind, g.source_locale, g.description, g.is_global,
                        g.workspace_root, g.disk_path,
                        (SELECT COUNT(*) FROM glossary_terms t WHERE t.glossary_id = g.id),
                        g.created_at, g.updated_at
                 FROM glossaries g WHERE g.id = ?1",
                params![glossary_id],
                map_glossary_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists all glossaries active for `project_id` (project-attached, workspace-scoped and global).
    pub fn list_glossaries_for_project(
        &self,
        project_id: i64,
    ) -> Result<Vec<GlossaryRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT g.id, g.name, g.kind, g.source_locale, g.description, g.is_global,
                    g.workspace_root, g.disk_path,
                    (SELECT COUNT(*) FROM glossary_terms t WHERE t.glossary_id = g.id),
                    g.created_at, g.updated_at,
                    CASE WHEN pg.project_id IS NOT NULL THEN 1 ELSE 0 END,
                    p.canonical_root
             FROM glossaries g
             LEFT JOIN project_glossaries pg
               ON pg.glossary_id = g.id AND pg.project_id = ?1 AND pg.enabled = 1
             LEFT JOIN projects p ON p.id = ?1
             WHERE g.is_global = 1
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
             ORDER BY g.kind ASC, g.name ASC",
        )?;
        let rows = stmt.query_map(params![project_id], |row| {
            let record = map_glossary_row(row)?;
            let is_attached: i64 = row.get(11)?;
            let project_root: Option<String> = row.get(12)?;
            Ok((record, is_attached != 0, project_root))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (record, is_attached, project_root) = r?;
            if !record.is_global
                && !is_attached
                && let Some(ws_root) = record.workspace_root.as_deref()
            {
                let belongs = project_root
                    .as_deref()
                    .is_some_and(|proj_root| project_belongs_to_workspace(proj_root, ws_root));
                if !belongs {
                    continue;
                }
            }
            out.push(record);
        }
        Ok(out)
    }

    /// Lists all glossaries explicitly scoped to `workspace_root`.
    pub fn list_glossaries_for_workspace(
        &self,
        workspace_root: &Path,
    ) -> Result<Vec<GlossaryRecord>, PolyglotError> {
        let canon = canonicalize_project_root(workspace_root);
        let mut stmt = self.conn.prepare(
            "SELECT g.id, g.name, g.kind, g.source_locale, g.description, g.is_global,
                    g.workspace_root, g.disk_path,
                    (SELECT COUNT(*) FROM glossary_terms t WHERE t.glossary_id = g.id),
                    g.created_at, g.updated_at
             FROM glossaries g
             WHERE g.workspace_root = ?1 AND g.is_global = 0
             ORDER BY g.kind ASC, g.name ASC",
        )?;
        let rows = stmt.query_map(params![canon], map_glossary_row)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Lists terms in a glossary, optionally filtered by substring `query`.
    pub fn list_glossary_terms(
        &self,
        glossary_id: &str,
        query: Option<&str>,
    ) -> Result<Vec<GlossaryTermRecord>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, glossary_id, term, case_sensitive, exact_match,
                    part_of_speech, definition, notes, replacement, created_at, updated_at
             FROM glossary_terms
             WHERE glossary_id = ?1
             ORDER BY lower(term) ASC",
        )?;
        let rows = stmt.query_map(params![glossary_id], |row| {
            Ok(GlossaryTermRecord {
                id: row.get(0)?,
                glossary_id: row.get(1)?,
                term: row.get(2)?,
                case_sensitive: row.get::<_, i64>(3)? != 0,
                exact_match: row.get::<_, i64>(4)? != 0,
                part_of_speech: row.get(5)?,
                definition: row.get(6)?,
                notes: row.get(7)?,
                replacement: row.get(8)?,
                translations: IndexMap::new(),
                created_at: row.get(9)?,
                updated_at: row.get(10)?,
            })
        })?;
        let needle = query
            .map(|q| q.trim().to_ascii_lowercase())
            .filter(|q| !q.is_empty());

        let mut out = Vec::new();
        for row in rows {
            let mut term = row?;
            term.translations = load_term_translations(&self.conn, &term.id)?;
            if let Some(ref q) = needle {
                let matches = term.term.to_ascii_lowercase().contains(q)
                    || term
                        .definition
                        .as_deref()
                        .is_some_and(|d| d.to_ascii_lowercase().contains(q))
                    || term
                        .notes
                        .as_deref()
                        .is_some_and(|n| n.to_ascii_lowercase().contains(q))
                    || term
                        .translations
                        .values()
                        .any(|tr| tr.translation.to_ascii_lowercase().contains(q));
                if !matches {
                    continue;
                }
            }
            out.push(term);
        }
        Ok(out)
    }

    /// Upserts one or more terms into a glossary, committing changes to its Automerge document,
    /// SQLite tables, unified FTS5 search index and materialized on-disk JSON file.
    pub fn upsert_glossary_terms(
        &mut self,
        glossary_id: &str,
        upserts: &[GlossaryTermUpsert],
        author_label_override: Option<&str>,
    ) -> Result<Vec<GlossaryTermRecord>, PolyglotError> {
        let saved =
            self.upsert_glossary_terms_db_only(glossary_id, upserts, author_label_override)?;
        if !saved.is_empty() {
            self.materialize_glossary(glossary_id)?;
        }
        Ok(saved)
    }

    /// Upserts one or more terms into SQLite, Automerge and FTS5 without rewriting the
    /// materialized JSON file on disk yet. Call [`Self::materialize_glossary`] afterwards
    /// (for example on a debounced background task) to persist the on-disk file.
    pub fn upsert_glossary_terms_deferred(
        &mut self,
        glossary_id: &str,
        upserts: &[GlossaryTermUpsert],
        author_label_override: Option<&str>,
    ) -> Result<Vec<GlossaryTermRecord>, PolyglotError> {
        self.upsert_glossary_terms_db_only(glossary_id, upserts, author_label_override)
    }

    pub(crate) fn upsert_glossary_terms_db_only(
        &mut self,
        glossary_id: &str,
        upserts: &[GlossaryTermUpsert],
        author_label_override: Option<&str>,
    ) -> Result<Vec<GlossaryTermRecord>, PolyglotError> {
        if upserts.is_empty() {
            return Ok(Vec::new());
        }
        let glossary = self
            .get_glossary(glossary_id)?
            .ok_or_else(|| PolyglotError::Storage(format!("glossary '{glossary_id}' not found")))?;
        let (mut doc, change_count) = load_glossary_doc(&self.conn, glossary_id)?;
        let now = now_epoch_ms();
        let mut saved = Vec::with_capacity(upserts.len());

        for item in upserts {
            let trimmed_term = item.term.trim();
            if trimmed_term.is_empty() {
                continue;
            }
            let existing_id: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM glossary_terms WHERE glossary_id = ?1 AND term = ?2",
                    params![glossary_id, trimmed_term],
                    |row| row.get(0),
                )
                .optional()?;
            let term_id = existing_id.unwrap_or_else(|| Uuid::new_v4().to_string());

            self.conn.execute(
                "INSERT INTO glossary_terms (
                    id, glossary_id, term, case_sensitive, exact_match,
                    part_of_speech, definition, notes, replacement, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
                 ON CONFLICT(glossary_id, term) DO UPDATE SET
                    case_sensitive = excluded.case_sensitive,
                    exact_match = excluded.exact_match,
                    part_of_speech = excluded.part_of_speech,
                    definition = excluded.definition,
                    notes = excluded.notes,
                    replacement = excluded.replacement,
                    updated_at = excluded.updated_at",
                params![
                    term_id,
                    glossary_id,
                    trimmed_term,
                    i64::from(item.case_sensitive),
                    i64::from(item.exact_match),
                    item.part_of_speech,
                    item.definition,
                    item.notes,
                    item.replacement,
                    now
                ],
            )?;

            let mut trans_map = IndexMap::new();
            for (loc, text) in &item.translations {
                let loc_trimmed = loc.trim();
                let text_trimmed = text.trim();
                if loc_trimmed.is_empty() {
                    continue;
                }
                if text_trimmed.is_empty() {
                    self.conn.execute(
                        "DELETE FROM glossary_translations WHERE term_id = ?1 AND locale = ?2",
                        params![term_id, loc_trimmed],
                    )?;
                    continue;
                }
                self.conn.execute(
                    "INSERT INTO glossary_translations (term_id, locale, translation, notes, updated_at)
                     VALUES (?1, ?2, ?3, NULL, ?4)
                     ON CONFLICT(term_id, locale) DO UPDATE SET
                        translation = excluded.translation,
                        updated_at = excluded.updated_at",
                    params![term_id, loc_trimmed, text_trimmed, now],
                )?;
                trans_map.insert(
                    loc_trimmed.to_string(),
                    GlossaryTranslationRecord {
                        locale: loc_trimmed.to_string(),
                        translation: text_trimmed.to_string(),
                        notes: None,
                    },
                );
            }

            let record = GlossaryTermRecord {
                id: term_id.clone(),
                glossary_id: glossary_id.to_string(),
                term: trimmed_term.to_string(),
                case_sensitive: item.case_sensitive,
                exact_match: item.exact_match,
                part_of_speech: item.part_of_speech.clone(),
                definition: item.definition.clone(),
                notes: item.notes.clone(),
                replacement: item.replacement.clone(),
                translations: trans_map,
                created_at: now,
                updated_at: now,
            };

            doc.upsert_term(&record)?;
            let searchable = build_glossary_searchable_text(&glossary.name, &record);
            upsert_glossary_search_doc(
                &self.conn,
                glossary_id,
                &record.id,
                &glossary.source_locale,
                &record.term,
                &searchable,
            )?;
            saved.push(record);
        }

        let author_person_id = if author_label_override.is_none() {
            Some(self.local_person.id.as_str())
        } else {
            None
        };
        let label = author_label_override.unwrap_or(self.local_person.display_name.as_str());
        let msg = format!("Upsert {} term(s) in '{}'", saved.len(), glossary.name);
        persist_glossary_doc_commit(
            &self.conn,
            glossary_id,
            &mut doc,
            change_count,
            author_person_id,
            Some(label),
            Some(&msg),
        )?;
        self.conn.execute(
            "UPDATE glossaries SET updated_at = ?1 WHERE id = ?2",
            params![now, glossary_id],
        )?;

        Ok(saved)
    }

    /// Deletes terms by exact term text from a glossary (updating Automerge, SQLite, FTS5
    /// and the materialized on-disk JSON file).
    pub fn delete_glossary_terms(
        &mut self,
        glossary_id: &str,
        terms: &[String],
        author_label_override: Option<&str>,
    ) -> Result<usize, PolyglotError> {
        let deleted =
            self.delete_glossary_terms_db_only(glossary_id, terms, author_label_override)?;
        if deleted > 0 {
            self.materialize_glossary(glossary_id)?;
        }
        Ok(deleted)
    }

    /// Deletes terms by exact term text from SQLite, Automerge and FTS5 without rewriting the
    /// materialized JSON file on disk yet. Call [`Self::materialize_glossary`] afterwards
    /// (for example on a debounced background task) to persist the on-disk file.
    pub fn delete_glossary_terms_deferred(
        &mut self,
        glossary_id: &str,
        terms: &[String],
        author_label_override: Option<&str>,
    ) -> Result<usize, PolyglotError> {
        self.delete_glossary_terms_db_only(glossary_id, terms, author_label_override)
    }

    pub(crate) fn delete_glossary_terms_db_only(
        &mut self,
        glossary_id: &str,
        terms: &[String],
        author_label_override: Option<&str>,
    ) -> Result<usize, PolyglotError> {
        if terms.is_empty() {
            return Ok(0);
        }
        let (mut doc, change_count) = load_glossary_doc(&self.conn, glossary_id)?;
        let mut deleted = 0usize;
        for t in terms {
            let existing: Option<String> = self
                .conn
                .query_row(
                    "SELECT id FROM glossary_terms WHERE glossary_id = ?1 AND term = ?2",
                    params![glossary_id, t.trim()],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(term_id) = existing {
                doc.delete_term(&term_id)?;
                delete_glossary_search_doc(&self.conn, glossary_id, &term_id)?;
                self.conn
                    .execute("DELETE FROM glossary_terms WHERE id = ?1", params![term_id])?;
                deleted += 1;
            }
        }
        if deleted > 0 {
            let author_person_id = if author_label_override.is_none() {
                Some(self.local_person.id.as_str())
            } else {
                None
            };
            let label = author_label_override.unwrap_or(self.local_person.display_name.as_str());
            let msg = format!("Delete {deleted} glossary term(s)");
            persist_glossary_doc_commit(
                &self.conn,
                glossary_id,
                &mut doc,
                change_count,
                author_person_id,
                Some(label),
                Some(&msg),
            )?;
            self.conn.execute(
                "UPDATE glossaries SET updated_at = ?1 WHERE id = ?2",
                params![now_epoch_ms(), glossary_id],
            )?;
        }
        Ok(deleted)
    }

    /// Builds a compact glossary summary for injecting into the AI assistant system prompt.
    pub fn build_glossary_prompt_summary(
        &self,
        project_id: i64,
        max_inline_protected: usize,
    ) -> Result<GlossaryPromptSummary, PolyglotError> {
        let glossaries = self.list_glossaries_for_project(project_id)?;
        let mut summary = GlossaryPromptSummary::default();
        for g in glossaries {
            match g.kind {
                GlossaryKind::Protected => {
                    let terms = self.list_glossary_terms(&g.id, None)?;
                    summary.total_protected_count += terms.len();
                    append_protected_terms(
                        &mut summary.protected_terms,
                        terms,
                        max_inline_protected,
                    );
                }
                GlossaryKind::Forbidden => {
                    let terms = self.list_glossary_terms(&g.id, None)?;
                    append_forbidden_terms(&mut summary.forbidden_terms, terms, 40);
                }
                GlossaryKind::Terminology => {
                    summary.terminology_glossary_count += 1;
                    summary.terminology_term_count += g.term_count;
                }
            }
        }
        Ok(summary)
    }

    /// Loads all active Protected Terms (`kind = 'protected'`) applicable to `project_root`
    /// (global, enclosing workspace or project-attached) into a fast `O(1)` in-memory matcher.
    pub fn protected_term_matcher_for_project(
        &self,
        project_root: &Path,
    ) -> Result<crate::status::ProtectedTermMatcher, PolyglotError> {
        let canonical = canonicalize_project_root(project_root);
        let project_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE canonical_root = ?1",
                params![canonical],
                |row| row.get(0),
            )
            .optional()?;
        self.load_protected_term_matcher(project_id, Some(&canonical))
    }

    /// Loads all active Protected Terms applicable to `project_id` into a fast in-memory matcher.
    pub fn protected_term_matcher_for_project_id(
        &self,
        project_id: i64,
    ) -> Result<crate::status::ProtectedTermMatcher, PolyglotError> {
        let canonical: Option<String> = self
            .conn
            .query_row(
                "SELECT canonical_root FROM projects WHERE id = ?1",
                params![project_id],
                |row| row.get(0),
            )
            .optional()?;
        self.load_protected_term_matcher(Some(project_id), canonical.as_deref())
    }

    fn load_protected_term_matcher(
        &self,
        project_id: Option<i64>,
        canonical_root: Option<&str>,
    ) -> Result<crate::status::ProtectedTermMatcher, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT t.term, t.case_sensitive, g.is_global,
                    CASE WHEN ?1 IS NOT NULL AND pg.project_id IS NOT NULL THEN 1 ELSE 0 END,
                    g.workspace_root
             FROM glossary_terms t
             JOIN glossaries g ON g.id = t.glossary_id
             LEFT JOIN project_glossaries pg
               ON pg.glossary_id = g.id AND pg.project_id = ?1 AND pg.enabled = 1
             WHERE g.kind = 'protected'
               AND (
                   g.is_global = 1
                   OR (?1 IS NOT NULL AND pg.project_id IS NOT NULL)
                   OR (
                       g.workspace_root IS NOT NULL
                       AND ?2 IS NOT NULL
                       AND (
                           ?2 = g.workspace_root
                           OR ?2 LIKE (g.workspace_root || '/%')
                           OR ?2 LIKE (g.workspace_root || '\\%')
                       )
                   )
               )",
        )?;
        let rows = stmt.query_map(params![project_id, canonical_root], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? != 0,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        let mut matcher = crate::status::ProtectedTermMatcher::new();
        for row in rows {
            let (term, case_sensitive, is_global, is_attached, ws_root) = row?;
            if !is_global
                && !is_attached
                && let Some(ws_root) = ws_root.as_deref()
            {
                let belongs = canonical_root
                    .is_some_and(|proj_root| project_belongs_to_workspace(proj_root, ws_root));
                if !belongs {
                    continue;
                }
            }
            matcher.insert(&term, case_sensitive);
        }
        Ok(matcher)
    }

    /// Loads all active `GlossaryKind::Terminology` terms applicable to `project_root` whose
    /// per-locale approved translation equals the source term (e.g. loan words/cognates like
    /// English `"Services"` → French `"Services"`).
    pub fn terminology_identical_matcher_for_project(
        &self,
        project_root: &Path,
    ) -> Result<crate::status::TerminologyIdenticalMatcher, PolyglotError> {
        let canonical = canonicalize_project_root(project_root);
        let project_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE canonical_root = ?1",
                params![canonical],
                |row| row.get(0),
            )
            .optional()?;
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT t.term, t.case_sensitive, tr.locale, tr.translation, g.is_global,
                    CASE WHEN ?1 IS NOT NULL AND pg.project_id IS NOT NULL THEN 1 ELSE 0 END,
                    g.workspace_root
             FROM glossary_terms t
             JOIN glossary_translations tr ON tr.term_id = t.id
             JOIN glossaries g ON g.id = t.glossary_id
             LEFT JOIN project_glossaries pg
               ON pg.glossary_id = g.id AND pg.project_id = ?1 AND pg.enabled = 1
             WHERE g.kind = 'terminology'
               AND (
                   g.is_global = 1
                   OR (?1 IS NOT NULL AND pg.project_id IS NOT NULL)
                   OR (
                       g.workspace_root IS NOT NULL
                       AND ?2 IS NOT NULL
                       AND (
                           ?2 = g.workspace_root
                           OR ?2 LIKE (g.workspace_root || '/%')
                           OR ?2 LIKE (g.workspace_root || '\\%')
                       )
                   )
               )",
        )?;
        let rows = stmt.query_map(params![project_id, Some(canonical.as_str())], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? != 0,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)? != 0,
                row.get::<_, i64>(5)? != 0,
                row.get::<_, Option<String>>(6)?,
            ))
        })?;
        let mut matcher = crate::status::TerminologyIdenticalMatcher::new();
        for row in rows {
            let (term, case_sensitive, locale, translation, is_global, is_attached, ws_root) = row?;
            if !is_global
                && !is_attached
                && let Some(ws_root) = ws_root.as_deref()
                && !project_belongs_to_workspace(&canonical, ws_root)
            {
                continue;
            }
            let same = if case_sensitive {
                translation.trim() == term.trim()
            } else {
                translation.trim().eq_ignore_ascii_case(term.trim())
            };
            if same {
                matcher.insert(&locale, &term, case_sensitive);
            }
        }
        Ok(matcher)
    }

    /// Records an identical per-locale loan word / cognate (`term -> { target_locale: term }`)
    /// into an existing project/workspace `Terminology` glossary (creating a `"Terminology"`
    /// glossary if none exists) and materializes `glossaries/<slug>.json` on disk.
    pub fn record_identical_loanword_in_terminology(
        &mut self,
        project_root: &Path,
        workspace_root: Option<&Path>,
        source_locale: &str,
        target_locale: &str,
        term: &str,
        author_label: Option<&str>,
    ) -> Result<String, PolyglotError> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Err(PolyglotError::Storage(
                "cannot record an empty loan word in terminology glossary".to_string(),
            ));
        }
        let canonical = canonicalize_project_root(project_root);
        let project_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE canonical_root = ?1",
                params![canonical],
                |row| row.get(0),
            )
            .optional()?;

        let existing = if let Some(ws_root) = workspace_root {
            self.list_glossaries_for_workspace(ws_root)?
                .into_iter()
                .find(|g| g.kind == GlossaryKind::Terminology)
        } else if let Some(pid) = project_id {
            self.list_glossaries_for_project(pid)?
                .into_iter()
                .find(|g| g.kind == GlossaryKind::Terminology && !g.is_global)
        } else {
            None
        };

        let glossary_id = if let Some(g) = existing {
            g.id
        } else if let Some(ws_root) = workspace_root {
            self.create_glossary_with_workspace(
                "Terminology",
                GlossaryKind::Terminology,
                source_locale,
                Some("Approved terminology and per-locale loan words"),
                false,
                Some(ws_root),
                None,
            )?
            .id
        } else {
            self.create_glossary(
                "Terminology",
                GlossaryKind::Terminology,
                source_locale,
                Some("Approved terminology and per-locale loan words"),
                false,
                project_id,
            )?
            .id
        };

        let existing_terms = self.list_glossary_terms(&glossary_id, None)?;
        let mut translations = IndexMap::new();
        let mut existing_def = None;
        let mut existing_pos = None;
        let mut existing_notes = None;
        let mut existing_case_sensitive = true;
        let mut existing_exact_match = true;
        if let Some(found) = existing_terms.into_iter().find(|t| t.term == trimmed) {
            existing_def = found.definition;
            existing_pos = found.part_of_speech;
            existing_notes = found.notes;
            existing_case_sensitive = found.case_sensitive;
            existing_exact_match = found.exact_match;
            for (loc, tr) in found.translations {
                translations.insert(loc, tr.translation);
            }
        }
        translations.insert(target_locale.to_string(), trimmed.to_string());

        let upsert = GlossaryTermUpsert {
            term: trimmed.to_string(),
            definition: existing_def,
            part_of_speech: existing_pos,
            notes: existing_notes,
            case_sensitive: existing_case_sensitive,
            exact_match: existing_exact_match,
            replacement: None,
            translations,
        };
        self.upsert_glossary_terms(&glossary_id, &[upsert], author_label)?;
        Ok(glossary_id)
    }

    /// Removes an identical `target_locale` mapping for `term` from any active non-global
    /// `Terminology` glossary for `project_root`, deleting the term if no locale translations
    /// remain and re-materializing `glossaries/<slug>.json`.
    pub fn remove_identical_loanword_from_terminology(
        &mut self,
        project_root: &Path,
        workspace_root: Option<&Path>,
        target_locale: &str,
        term: &str,
        author_label: Option<&str>,
    ) -> Result<(), PolyglotError> {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let canonical = canonicalize_project_root(project_root);
        let project_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE canonical_root = ?1",
                params![canonical],
                |row| row.get(0),
            )
            .optional()?;

        let mut glossaries = Vec::new();
        if let Some(ws_root) = workspace_root {
            glossaries.extend(self.list_glossaries_for_workspace(ws_root)?);
        }
        if let Some(pid) = project_id {
            glossaries.extend(self.list_glossaries_for_project(pid)?);
        }
        let mut seen = std::collections::HashSet::new();
        for g in glossaries {
            if g.kind != GlossaryKind::Terminology || g.is_global || !seen.insert(g.id.clone()) {
                continue;
            }
            let terms = self.list_glossary_terms(&g.id, None)?;
            let Some(found) = terms.into_iter().find(|t| t.term == trimmed) else {
                continue;
            };
            let mut translations = IndexMap::new();
            let mut removed_any = false;
            let mut remaining_non_empty = 0usize;
            for (loc, tr) in found.translations {
                if loc.eq_ignore_ascii_case(target_locale) && tr.translation.trim() == trimmed {
                    removed_any = true;
                    translations.insert(loc, String::new());
                } else {
                    remaining_non_empty += usize::from(!tr.translation.trim().is_empty());
                    translations.insert(loc, tr.translation);
                }
            }
            if !removed_any {
                continue;
            }
            if remaining_non_empty == 0 {
                self.delete_glossary_terms(&g.id, &[trimmed.to_string()], author_label)?;
            } else {
                let upsert = GlossaryTermUpsert {
                    term: found.term,
                    definition: found.definition,
                    part_of_speech: found.part_of_speech,
                    notes: found.notes,
                    case_sensitive: found.case_sensitive,
                    exact_match: found.exact_match,
                    replacement: found.replacement,
                    translations,
                };
                self.upsert_glossary_terms(&g.id, &[upsert], author_label)?;
            }
        }
        Ok(())
    }
}

/// Returns `true` when `project_canonical_root` belongs to the workspace at `workspace_root`.
///
/// When `<workspace_root>/polyglot.toml` exists and parses as a workspace manifest, membership is
/// verified strictly against its declared `[workspace].members` so standalone projects in
/// subdirectories (such as test fixtures) never inherit the parent workspace's glossaries. When no
/// workspace manifest exists on disk (such as in synthetic storage-only tests), falls back to
/// directory containment.
pub(crate) fn project_belongs_to_workspace(
    project_canonical_root: &str,
    workspace_root: &str,
) -> bool {
    let manifest_path = Path::new(workspace_root).join("polyglot.toml");
    if manifest_path.is_file()
        && let Ok(crate::config::PolyglotManifest::Workspace(ws)) =
            crate::config::PolyglotManifest::load(&manifest_path)
    {
        return ws.member_configs.iter().any(|member_cfg| {
            member_cfg
                .parent()
                .is_some_and(|dir| canonicalize_project_root(dir) == project_canonical_root)
        });
    }
    project_canonical_root == workspace_root
        || project_canonical_root.starts_with(&format!("{workspace_root}/"))
        || project_canonical_root.starts_with(&format!("{workspace_root}\\"))
}

fn append_protected_terms(
    dest: &mut Vec<String>,
    terms: Vec<GlossaryTermRecord>,
    max_inline: usize,
) {
    for t in terms {
        if dest.len() >= max_inline {
            break;
        }
        if !dest.contains(&t.term) {
            dest.push(t.term);
        }
    }
}

fn append_forbidden_terms(
    dest: &mut Vec<(String, Option<String>)>,
    terms: Vec<GlossaryTermRecord>,
    max_inline: usize,
) {
    for t in terms {
        if dest.len() >= max_inline {
            break;
        }
        dest.push((t.term, t.replacement));
    }
}

fn map_glossary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<GlossaryRecord> {
    let kind_str: String = row.get(2)?;
    Ok(GlossaryRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: GlossaryKind::parse(&kind_str).unwrap_or(GlossaryKind::Protected),
        source_locale: row.get(3)?,
        description: row.get(4)?,
        is_global: row.get::<_, i64>(5)? != 0,
        workspace_root: row.get(6)?,
        disk_path: row.get(7)?,
        term_count: row.get::<_, i64>(8)? as usize,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn load_term_translations(
    conn: &Connection,
    term_id: &str,
) -> Result<IndexMap<String, GlossaryTranslationRecord>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT locale, translation, notes FROM glossary_translations
         WHERE term_id = ?1 ORDER BY locale ASC",
    )?;
    let rows = stmt.query_map(params![term_id], |row| {
        Ok(GlossaryTranslationRecord {
            locale: row.get(0)?,
            translation: row.get(1)?,
            notes: row.get(2)?,
        })
    })?;
    let mut out = IndexMap::new();
    for r in rows {
        let tr = r?;
        out.insert(tr.locale.clone(), tr);
    }
    Ok(out)
}

fn build_glossary_searchable_text(glossary_name: &str, record: &GlossaryTermRecord) -> String {
    let mut parts = vec![record.term.clone(), glossary_name.to_string()];
    if let Some(d) = &record.definition
        && !d.trim().is_empty()
    {
        parts.push(d.trim().to_string());
    }
    if let Some(n) = &record.notes
        && !n.trim().is_empty()
    {
        parts.push(n.trim().to_string());
    }
    if let Some(r) = &record.replacement
        && !r.trim().is_empty()
    {
        parts.push(r.trim().to_string());
    }
    for tr in record.translations.values() {
        parts.push(tr.translation.clone());
    }
    parts.join(" — ")
}

pub(crate) fn load_glossary_doc(
    conn: &Connection,
    glossary_id: &str,
) -> Result<(GlossaryDoc, i64), PolyglotError> {
    let (snapshot, change_count): (Vec<u8>, i64) = conn.query_row(
        "SELECT doc_snapshot, change_count FROM glossary_automerge_docs WHERE glossary_id = ?1",
        params![glossary_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT change_bytes FROM glossary_automerge_changes
         WHERE glossary_id = ?1 ORDER BY id ASC",
    )?;
    let inc: Vec<Vec<u8>> = stmt
        .query_map(params![glossary_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let doc = GlossaryDoc::load_from_parts(&snapshot, &inc)?;
    Ok((doc, change_count))
}

fn persist_glossary_doc_commit(
    conn: &Connection,
    glossary_id: &str,
    doc: &mut GlossaryDoc,
    current_change_count: i64,
    author_person_id: Option<&str>,
    author_label: Option<&str>,
    message: Option<&str>,
) -> Result<(), PolyglotError> {
    let prev_change_hash: Option<Vec<u8>> = conn
        .query_row(
            "SELECT change_hash FROM glossary_automerge_changes WHERE glossary_id = ?1 ORDER BY id DESC LIMIT 1",
            params![glossary_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(commit) = doc.commit_incremental(message)? else {
        return Ok(());
    };
    let now = now_epoch_ms();
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO glossary_automerge_changes (
            glossary_id, change_hash, change_bytes, actor_id,
            author_person_id, author_label, message, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            glossary_id,
            commit.change_hash,
            commit.change_bytes,
            commit.actor_id,
            author_person_id,
            author_label,
            message,
            now
        ],
    )?;
    if inserted > 0 {
        let change_id = conn.last_insert_rowid();
        crate::storage::history::project_glossary_commit_history(
            conn,
            glossary_id,
            change_id,
            doc,
            prev_change_hash.as_deref(),
            &commit.change_hash,
            &commit.actor_id,
            author_person_id,
            author_label,
            message,
            now,
        )?;
    }

    let next_count = current_change_count + 1;
    if next_count >= COMPACTION_THRESHOLD {
        let (snapshot, heads) = doc.save_snapshot();
        conn.execute(
            "UPDATE glossary_automerge_docs
             SET doc_snapshot = ?1, heads = ?2, change_count = 0, updated_at = ?3
             WHERE glossary_id = ?4",
            params![snapshot, heads, now, glossary_id],
        )?;
    } else {
        conn.execute(
            "UPDATE glossary_automerge_docs
             SET heads = ?1, change_count = ?2, updated_at = ?3
             WHERE glossary_id = ?4",
            params![commit.heads, next_count, now, glossary_id],
        )?;
    }
    Ok(())
}
