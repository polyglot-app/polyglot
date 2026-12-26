//! Bidirectional synchronization between on-disk `.mf2` source files, per-locale
//! Automerge documents and the SQLite materialized read-model (`entries` + `ir_postcard` +
//! `translation_state` + `tm_segments` + `search_documents`).

use crate::compiler::{discover_plain_text_files, discover_source_files};
use crate::config::{PlainTextFormat, PolyglotConfig, SourceFormat, parse_langid};
use crate::diagnostics::CompilerDiagnostic;
use crate::error::PolyglotError;
use crate::ir::{LocaleDocument, LocaleResource, MessageEntry, Pattern, ProjectCatalog, SpanInfo};
use crate::parser::parser_for;
use crate::status::{hash_pattern, preview_pattern};
use crate::storage::automerge_doc::{
    COMPACTION_THRESHOLD, ChangeSummary, DocumentDocValue, EntryDocValue, FileDocMeta, LocaleDoc,
    bytes_to_hex, parse_source_format_tag, source_format_tag,
};
use crate::storage::search::{SearchDocType, delete_search_doc, upsert_search_doc};
use crate::storage::{
    IR_SCHEMA_VERSION, TranslationStore, fnv1a_hash_i64, fnv1a_hash_lf_normalized_i64, now_epoch_ms,
};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Registered project metadata stored in SQLite `projects` table.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectRecord {
    /// Primary key of the project row in SQLite.
    pub id: i64,
    /// Canonicalized filesystem path to the project root directory.
    pub canonical_root: String,
    /// Human-readable project name from `polyglot.toml`.
    pub name: String,
    /// Source message format configured for the project.
    pub source_format: SourceFormat,
    /// Source locale tag configured for the project.
    pub source_locale: String,
    /// Relative path to the localization source directory.
    pub source_dir: String,
    /// Whether strict compiler diagnostics are enabled for the project.
    pub strict: bool,
    /// Schema version of serialized IR blobs stored for this project.
    pub ir_schema_version: i64,
    /// Creation timestamp in Unix epoch milliseconds.
    pub created_at: i64,
    /// Last modification timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

/// Summary of a disk-to-DB synchronization pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncReport {
    /// Project ID that was synchronized.
    pub project_id: i64,
    /// Total number of on-disk source files inspected.
    pub files_checked: usize,
    /// Number of modified or new files parsed and ingested.
    pub files_ingested: usize,
    /// Number of locales with changes committed.
    pub locales_updated: usize,
    /// Number of message and term entries upserted into SQLite.
    pub entries_upserted: usize,
    /// Number of target translations marked stale due to source changes.
    pub entries_marked_stale: usize,
}

/// Summary of a DB-to-disk materialization pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MaterializeReport {
    /// Project ID that was materialized.
    pub project_id: i64,
    /// Absolute paths of source files written to disk.
    pub files_written: Vec<PathBuf>,
}

/// Summary of database rows purged by [`TranslationStore::delete_workspace_data`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeleteWorkspaceDataReport {
    /// Number of project records removed (along with their Automerge docs, entries, state and annotations).
    pub projects_deleted: usize,
    /// Number of workspace-scoped or orphaned project glossaries removed.
    pub glossaries_deleted: usize,
    /// Number of translation memory segments removed (and purged from `tm_segments_fts`).
    pub tm_segments_deleted: usize,
    /// Number of search documents removed (and purged from `search_index_fts`).
    pub search_documents_deleted: usize,
}

/// Per-locale database summary returned by [`TranslationStore::db_project_status`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DbLocaleSummary {
    /// Locale tag summarized by this row.
    pub locale: String,
    /// Whether this locale is the project's source locale.
    pub is_source: bool,
    /// Total number of entries stored for this locale.
    pub entry_count: usize,
    /// Number of recorded Automerge changes for this locale.
    pub change_count: usize,
    /// Count of translated entries in this locale.
    pub translated_count: usize,
    /// Count of untranslated entries in this locale.
    pub untranslated_count: usize,
    /// Count of stale entries in this locale.
    pub stale_count: usize,
    /// Count of missing source keys in this locale.
    pub missing_count: usize,
}

/// Project-level database status summary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DbProjectStatus {
    /// Filesystem path of the backing SQLite database.
    pub db_path: String,
    /// Registered project metadata.
    pub project: ProjectRecord,
    /// Per-locale entry and translation state summaries.
    pub locales: Vec<DbLocaleSummary>,
}

/// Canonicalizes a project root path into a stable string key for `projects.canonical_root`.
pub fn canonicalize_project_root(project_root: &Path) -> String {
    let resolved = std::fs::canonicalize(project_root)
        .or_else(|_| std::path::absolute(project_root))
        .unwrap_or_else(|_| project_root.to_path_buf());
    resolved.to_string_lossy().to_string()
}

pub(crate) fn load_existing_locale_doc(
    conn: &Connection,
    project_id: i64,
    locale: &str,
) -> Result<Option<(i64, LocaleDoc, i64)>, PolyglotError> {
    let existing: Option<(i64, Vec<u8>, i64, i64)> = conn
        .query_row(
            "SELECT id, doc_snapshot, change_count, compacted_up_to_change_id
             FROM automerge_docs WHERE project_id = ?1 AND locale = ?2",
            params![project_id, locale],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    let Some((doc_id, snapshot, change_count, compacted_up_to)) = existing else {
        return Ok(None);
    };
    let mut stmt = conn.prepare(
        "SELECT change_bytes FROM automerge_changes
         WHERE doc_id = ?1 AND id > ?2 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![doc_id, compacted_up_to], |row| {
        row.get::<_, Vec<u8>>(0)
    })?;
    let mut inc = Vec::new();
    for r in rows {
        inc.push(r?);
    }
    let doc = LocaleDoc::load_from_parts(&snapshot, &inc)?;
    Ok(Some((doc_id, doc, change_count)))
}

pub(crate) fn load_or_create_locale_doc(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    source_format: SourceFormat,
) -> Result<(i64, LocaleDoc, i64), PolyglotError> {
    if let Some(existing) = load_existing_locale_doc(conn, project_id, locale)? {
        return Ok(existing);
    }

    let mut doc = LocaleDoc::new_with_actor(source_format, [0u8; 16])?;
    let mut local_actor = [1u8; 16];
    let random = automerge::ActorId::random();
    for (dst, src) in local_actor.iter_mut().zip(random.to_bytes()) {
        *dst = *src;
    }
    doc.set_actor(local_actor);
    let (snapshot, heads) = doc.save_snapshot();
    let now = now_epoch_ms();
    conn.execute(
        "INSERT INTO automerge_docs (project_id, locale, doc_snapshot, heads, change_count, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, ?5)",
        params![project_id, locale, snapshot, heads, now],
    )?;
    let doc_id = conn.last_insert_rowid();
    Ok((doc_id, doc, 0))
}

pub(crate) fn persist_locale_doc_commit(
    conn: &Connection,
    doc_id: i64,
    doc: &mut LocaleDoc,
    current_change_count: i64,
    author_person_id: Option<&str>,
    author_label: Option<&str>,
    message: Option<&str>,
) -> Result<Option<Vec<u8>>, PolyglotError> {
    let prev_change_hash: Option<Vec<u8>> = conn
        .query_row(
            "SELECT change_hash FROM automerge_changes WHERE doc_id = ?1 ORDER BY id DESC LIMIT 1",
            params![doc_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(commit) = doc.commit_incremental(message)? else {
        return Ok(None);
    };
    let now = now_epoch_ms();
    let inserted = conn.execute(
        "INSERT OR IGNORE INTO automerge_changes (
            doc_id, change_hash, change_bytes, actor_id,
            author_person_id, author_label, message, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            doc_id,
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
        crate::storage::history::project_locale_commit_history(
            conn,
            doc_id,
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
        let last_change_id: i64 = conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM automerge_changes WHERE doc_id = ?1",
            params![doc_id],
            |r| r.get(0),
        )?;
        conn.execute(
            "UPDATE automerge_docs
             SET doc_snapshot = ?1, heads = ?2, change_count = 0,
                 compacted_up_to_change_id = ?3, updated_at = ?4
             WHERE id = ?5",
            params![snapshot, heads, last_change_id, now, doc_id],
        )?;
    } else {
        conn.execute(
            "UPDATE automerge_docs
             SET heads = ?1, change_count = ?2, updated_at = ?3
             WHERE id = ?4",
            params![commit.heads, next_count, now, doc_id],
        )?;
    }

    Ok(Some(commit.change_hash))
}

impl TranslationStore {
    /// Registers or updates a project row in `projects` so SQLite stays in sync with
    /// `polyglot.toml` (called on open, init and whenever the config editor saves).
    pub fn sync_project_config(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<ProjectRecord, PolyglotError> {
        let canonical_root = canonicalize_project_root(project_root);
        let now = now_epoch_ms();
        let format_tag = source_format_tag(config.project.source_format);
        let source_dir = config.project.source_dir.to_string_lossy().to_string();
        let strict_int = i64::from(config.project.strict);

        self.conn.execute(
            "INSERT INTO projects (
                canonical_root, name, source_format, source_locale, source_dir,
                strict, ir_schema_version, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
             ON CONFLICT(canonical_root) DO UPDATE SET
                name = excluded.name,
                source_format = excluded.source_format,
                source_locale = excluded.source_locale,
                source_dir = excluded.source_dir,
                strict = excluded.strict,
                updated_at = excluded.updated_at",
            params![
                canonical_root,
                config.project.name,
                format_tag,
                config.project.source_locale,
                source_dir,
                strict_int,
                IR_SCHEMA_VERSION,
                now
            ],
        )?;

        self.get_project_by_root(project_root)?
            .ok_or_else(|| PolyglotError::Storage("failed to load synced project row".to_string()))
    }

    /// Looks up a registered project by its root directory.
    pub fn get_project_by_root(
        &self,
        project_root: &Path,
    ) -> Result<Option<ProjectRecord>, PolyglotError> {
        let canonical_root = canonicalize_project_root(project_root);
        let row = self
            .conn
            .query_row(
                "SELECT id, canonical_root, name, source_format, source_locale, source_dir,
                        strict, ir_schema_version, created_at, updated_at
                 FROM projects WHERE canonical_root = ?1",
                params![canonical_root],
                map_project_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Purges all SQLite data for a project or workspace rooted at `root`.
    ///
    /// Deletes every registered project whose `canonical_root` equals or lives under `root`,
    /// along with its Automerge documents/changes, source files, entries, translation states,
    /// annotations, translation memory segments (`tm_segments` + `tm_segments_fts`), search
    /// index documents (`search_documents` + `search_index_fts`), workspace-scoped glossaries
    /// and project-only glossaries not attached to any remaining project.
    ///
    /// Source files on disk are never modified.
    pub fn delete_workspace_data(
        &mut self,
        root: &Path,
    ) -> Result<DeleteWorkspaceDataReport, PolyglotError> {
        let canon_root = canonicalize_project_root(root);
        let root_path = Path::new(&canon_root);
        let tx = self.conn.transaction()?;

        let matched_project_ids = collect_project_ids_under_root(&tx, root_path)?;
        let matched_glossary_ids =
            collect_glossary_ids_for_purge(&tx, root_path, &matched_project_ids)?;

        let mut report = DeleteWorkspaceDataReport::default();

        for &project_id in &matched_project_ids {
            report.search_documents_deleted += tx.execute(
                "DELETE FROM search_documents WHERE project_id = ?1",
                params![project_id],
            )?;
            report.tm_segments_deleted += tx.execute(
                "DELETE FROM tm_segments WHERE project_id = ?1",
                params![project_id],
            )?;
            report.projects_deleted +=
                tx.execute("DELETE FROM projects WHERE id = ?1", params![project_id])?;
        }

        for glossary_id in &matched_glossary_ids {
            report.search_documents_deleted += tx.execute(
                "DELETE FROM search_documents
                 WHERE scope_key = 'glossary' AND doc_type = 'glossary_term' AND source_ref LIKE ?1",
                params![format!("glossary:{glossary_id}:%")],
            )?;
            report.glossaries_deleted +=
                tx.execute("DELETE FROM glossaries WHERE id = ?1", params![glossary_id])?;
        }

        tx.commit()?;
        Ok(report)
    }

    /// Initializes or reconciles a project in SQLite from its on-disk `.mf2` files.
    ///
    /// Unchanged files (matching `disk_mtime_ms` and `disk_hash`) are skipped for fast
    /// repeated calls. Changed files are parsed and diff-committed into per-locale Automerge
    /// documents, updating `entries` (with `ir_postcard`), `translation_state`, `tm_segments`
    /// and `search_documents`.
    pub fn sync_project_from_disk(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<SyncReport, PolyglotError> {
        self.sync_project_from_disk_impl(project_root, config, false)
    }

    /// Synchronizes on-disk source files and documents into SQLite, bypassing the 1-second
    /// `(mtime, size)` fast-skip so every file's content hash is verified directly from disk.
    pub fn sync_project_from_disk_fresh(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<SyncReport, PolyglotError> {
        self.sync_project_from_disk_impl(project_root, config, true)
    }

    fn sync_project_from_disk_impl(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        force_rehash: bool,
    ) -> Result<SyncReport, PolyglotError> {
        let project = self.sync_project_config(project_root, config)?;
        let files_by_locale = discover_source_files(project_root, config)?;
        let plain_by_locale = discover_plain_text_files(project_root, config)?;
        let source_root = project_root.join(&config.project.source_dir);

        let mut report = SyncReport {
            project_id: project.id,
            ..SyncReport::default()
        };

        let mut source_locale_changed = false;
        let mut changed_locales = HashSet::new();

        for (loc, paths) in &files_by_locale {
            let locale_str = loc.to_string();
            let files_changed = self.sync_locale_files(
                &project,
                &locale_str,
                &source_root,
                paths,
                force_rehash,
                &mut report,
            )?;
            let plain_paths = plain_by_locale.get(loc).map(Vec::as_slice).unwrap_or(&[]);
            let docs_changed = self.sync_locale_documents(
                &project,
                &locale_str,
                &source_root,
                plain_paths,
                &mut report,
            )?;
            if files_changed || docs_changed {
                report.locales_updated += 1;
                changed_locales.insert(locale_str.clone());
                if locale_str == project.source_locale {
                    source_locale_changed = true;
                }
            }
        }

        if source_locale_changed || !changed_locales.is_empty() {
            let filter = if source_locale_changed {
                None
            } else {
                Some(&changed_locales)
            };
            let stale_count = refresh_translation_states(&self.conn, &project, filter)?;
            report.entries_marked_stale = stale_count;
            let _ = refresh_document_states(&self.conn, &project, config, filter)?;
        }

        let _ = self.sync_project_glossaries_from_disk(project_root, config)?;

        Ok(report)
    }

    /// Convenience alias for initializing a project database from on-disk message files.
    pub fn init_project_from_disk(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<SyncReport, PolyglotError> {
        self.sync_project_from_disk(project_root, config)
    }

    fn sync_locale_files(
        &mut self,
        project: &ProjectRecord,
        locale: &str,
        source_root: &Path,
        paths: &[PathBuf],
        force_rehash: bool,
        report: &mut SyncReport,
    ) -> Result<bool, PolyglotError> {
        let existing_files = load_source_file_fingerprints(&self.conn, project.id, locale)?;
        let mut seen_rel_paths = HashSet::new();
        let mut files_to_ingest = Vec::new();
        let now_ms = now_epoch_ms();

        for path in paths {
            report.files_checked += 1;
            let (rel_path, is_flat) = compute_rel_path(source_root, locale, path);
            seen_rel_paths.insert(rel_path.clone());
            let (mtime_ms, size_bytes) = file_stat(path).unwrap_or((0, 0));

            // Fast O(1) stat() pre-check with 1s racy-git guard: skip reading unchanged files
            // when both mtime and byte size match SQLite and the file is at least 1s old.
            if !force_rehash
                && let Some(prev) = existing_files.get(&rel_path)
                && prev.disk_hash.is_some()
                && prev.disk_mtime_ms == Some(mtime_ms)
                && prev.disk_size == Some(size_bytes)
                && now_ms.saturating_sub(mtime_ms) >= 1_000
            {
                continue;
            }

            let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
                path: path.clone(),
                source,
            })?;
            let content_size = content.len() as i64;
            let content_hash = fnv1a_hash_lf_normalized_i64(content.as_bytes());
            if let Some(prev) = existing_files.get(&rel_path)
                && prev.disk_hash == Some(content_hash)
            {
                update_file_stat(&self.conn, prev.id, mtime_ms, content_size)?;
                continue;
            }

            files_to_ingest.push(PendingDiskFile {
                abs_path: path.clone(),
                rel_path,
                is_flat,
                content,
                content_hash,
                mtime_ms,
                size_bytes: content_size,
            });
        }

        let removed_paths: Vec<(i64, String)> = existing_files
            .iter()
            .filter(|(rel, _)| !seen_rel_paths.contains(*rel))
            .map(|(rel, fp)| (fp.id, rel.clone()))
            .collect();

        if files_to_ingest.is_empty() && removed_paths.is_empty() {
            return Ok(false);
        }

        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;

        let mut pending_entries = Vec::new();
        for file in &files_to_ingest {
            report.files_ingested += 1;
            let parsed_bundle = parse_disk_file(project.source_format, locale, file);
            let file_id =
                upsert_source_file_row(&self.conn, project.id, locale, file, &parsed_bundle)?;
            locale_doc.upsert_file_meta(
                &file.rel_path,
                &FileDocMeta {
                    is_flat_file: file.is_flat,
                    resource_comments: parsed_bundle.resource_comments.clone(),
                    entry_order: parsed_bundle.entry_order.clone(),
                },
            )?;
            sync_resource_comment_search(
                &self.conn,
                project.id,
                locale,
                file_id,
                &parsed_bundle.resource_comments,
            )?;
            apply_file_entries_to_doc(&mut locale_doc, &file.rel_path, &parsed_bundle)?;
            pending_entries.push((file_id, file.rel_path.clone(), parsed_bundle));
        }

        for (removed_file_id, _rel) in &removed_paths {
            remove_deleted_file_entries(&self.conn, &mut locale_doc, project.id, *removed_file_id)?;
        }

        let commit_msg = format!(
            "Sync {} file(s) from disk ({locale})",
            files_to_ingest.len()
        );
        let change_hash = persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            Some(&self.local_person.id),
            Some("disk-sync"),
            Some(&commit_msg),
        )?;

        for (file_id, _rel_path, bundle) in pending_entries {
            let count = upsert_parsed_entries_sql(
                &self.conn,
                project.id,
                locale,
                file_id,
                &bundle,
                change_hash.as_deref(),
            )?;
            report.entries_upserted += count;
        }

        Ok(true)
    }

    fn sync_locale_documents(
        &mut self,
        project: &ProjectRecord,
        locale: &str,
        source_root: &Path,
        paths: &[PathBuf],
        report: &mut SyncReport,
    ) -> Result<bool, PolyglotError> {
        let mut disk_docs: IndexMap<String, DocumentDocValue> = IndexMap::new();
        for path in paths {
            let Some(fmt) = PlainTextFormat::from_path(path) else {
                continue;
            };
            report.files_checked += 1;
            let (rel_path, is_flat) = compute_rel_path(source_root, locale, path);
            let raw = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
                path: path.clone(),
                source,
            })?;
            let content = raw.replace("\r\n", "\n");
            disk_docs.insert(
                rel_path,
                DocumentDocValue {
                    kind: fmt.tag().to_string(),
                    is_flat_file: is_flat,
                    content,
                    source_hash_at_translation: None,
                    updated_at: None,
                    origin: None,
                },
            );
        }

        let existing_doc_opt = load_existing_locale_doc(&self.conn, project.id, locale)?;
        let existing_docs = match &existing_doc_opt {
            Some((_, doc, _)) => doc.read_documents()?,
            None => IndexMap::new(),
        };

        if disk_docs.is_empty() && existing_docs.is_empty() {
            return Ok(false);
        }

        let mut changed_paths = Vec::new();
        for (rel, val) in &disk_docs {
            let content_changed = existing_docs.get(rel).is_none_or(|old| {
                old.kind != val.kind
                    || old.is_flat_file != val.is_flat_file
                    || old.content != val.content
            });
            if content_changed {
                changed_paths.push(rel.clone());
            }
        }
        let mut removed_paths = Vec::new();
        for rel in existing_docs.keys() {
            if !disk_docs.contains_key(rel) {
                removed_paths.push(rel.clone());
            }
        }

        if changed_paths.is_empty() && removed_paths.is_empty() {
            return Ok(false);
        }

        let (doc_row_id, mut locale_doc, change_count) = match existing_doc_opt {
            Some(existing) => existing,
            None => {
                load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?
            }
        };

        for rel in &changed_paths {
            if let Some(val) = disk_docs.get(rel) {
                report.files_ingested += 1;
                locale_doc.upsert_document(rel, val)?;
                crate::storage::notes::reanchor_sqlite_document_notes(
                    &self.conn,
                    project.id,
                    locale,
                    rel,
                    &locale_doc,
                )?;
                let source_ref = format!("doc:{locale}:{rel}");
                upsert_search_doc(
                    &self.conn,
                    project.id,
                    locale,
                    SearchDocType::Document,
                    rel,
                    &source_ref,
                    &val.content,
                )?;
            }
        }
        for rel in &removed_paths {
            locale_doc.delete_document(rel)?;
            crate::storage::notes::delete_sqlite_document_notes(
                &self.conn, project.id, locale, rel,
            )?;
            let source_ref = format!("doc:{locale}:{rel}");
            delete_search_doc(&self.conn, project.id, SearchDocType::Document, &source_ref)?;
        }

        let commit_msg = format!(
            "Sync {} document(s) from disk ({locale})",
            changed_paths.len() + removed_paths.len()
        );
        persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            Some(&self.local_person.id),
            Some("disk-sync"),
            Some(&commit_msg),
        )?;

        Ok(true)
    }

    /// Loads a [`ProjectCatalog`] directly from SQLite's `entries.ir_postcard` cache.
    ///
    /// Runs a fast `mtime`-based disk sync first so external edits are always picked up while
    /// warm compiles perform zero `.mf2` parsing.
    pub fn load_catalog_from_store(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<ProjectCatalog, PolyglotError> {
        let _sync = self.sync_project_from_disk(project_root, config)?;
        let project = self
            .get_project_by_root(project_root)?
            .ok_or_else(|| PolyglotError::Storage("project missing after sync".to_string()))?;

        let source_format = config.project.source_format;
        let source_locale = config.parsed_source_locale()?;
        let configured_locales = config.parsed_locales()?;
        let source_root = project_root.join(&config.project.source_dir);

        let mut locales = IndexMap::new();
        let mut diagnostics = Vec::new();
        let parser = parser_for(source_format);

        for loc in configured_locales {
            let loc_str = loc.to_string();
            let mut resource = hydrate_locale_resource(
                &self.conn,
                project.id,
                &loc,
                &loc_str,
                source_format,
                &source_root,
                &mut diagnostics,
            )?;
            if let Some((_, locale_doc, _)) =
                load_existing_locale_doc(&self.conn, project.id, &loc_str)?
            {
                for (rel_key, doc_val) in locale_doc.read_documents()? {
                    let format = PlainTextFormat::from_tag(&doc_val.kind)
                        .or_else(|| PlainTextFormat::from_path(Path::new(&rel_key)))
                        .unwrap_or(PlainTextFormat::PlainText);
                    resource.documents.insert(
                        rel_key.clone(),
                        LocaleDocument {
                            relative_path: PathBuf::from(&rel_key),
                            format,
                            content: doc_val.content,
                        },
                    );
                }
            }
            diagnostics.extend(parser.validate_locale(&loc, &resource));
            locales.insert(loc, resource);
        }

        Ok(ProjectCatalog {
            source_format,
            source_locale,
            locales,
            diagnostics,
        })
    }

    /// Materializes `.mf2` message files from the SQLite database to disk.
    ///
    /// Preserves flat vs. nested file layout, resource comments, translator comments and
    /// deterministic `entry_order`, then updates `disk_hash` and `disk_mtime_ms`.
    pub fn materialize_project_to_disk(
        &self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale_filter: Option<&str>,
    ) -> Result<MaterializeReport, PolyglotError> {
        let Some(project) = self.get_project_by_root(project_root)? else {
            return Err(PolyglotError::Storage(format!(
                "project at {} is not initialized in the database",
                project_root.display()
            )));
        };
        let sandbox = crate::path_sandbox::PathSandbox::new(project_root)?;
        let source_root = project_root.join(&config.project.source_dir);
        let files = load_all_source_files(&self.conn, project.id, locale_filter)?;
        let mut written = Vec::new();

        for sf in files {
            let out_path =
                resolve_disk_path(&source_root, &sf.locale, &sf.rel_path, sf.is_flat_file);
            let safe_out =
                sandbox.ensure_within_root(&out_path, crate::path_sandbox::SandboxMode::Write)?;
            let content = render_source_file(&self.conn, &project, &sf)?;
            let hash = fnv1a_hash_i64(content.as_bytes());
            let size_bytes = content.len() as i64;

            // Skip rewriting files whose rendered content and on-disk fingerprint are unchanged.
            // `sf.disk_hash` is LF-normalized, so a CRLF file with identical semantic content
            // whose on-disk `(mtime, size)` matches the last sync does not need rewriting.
            if sf.disk_hash == Some(hash)
                && let Some((disk_mtime, disk_size)) = file_stat(&safe_out)
                && sf.disk_mtime_ms == Some(disk_mtime)
                && sf.disk_size == Some(disk_size)
            {
                continue;
            }

            let mtime = write_source_file_atomic(&safe_out, content.as_bytes())?;
            self.conn.execute(
                "UPDATE source_files
                 SET disk_hash = ?1, disk_mtime_ms = ?2, disk_size = ?3, updated_at = ?4
                 WHERE id = ?5",
                params![hash, mtime, size_bytes, now_epoch_ms(), sf.id],
            )?;
            written.push(out_path);
        }

        materialize_locale_documents(
            &self.conn,
            project.id,
            &sandbox,
            &source_root,
            config,
            locale_filter,
            &mut written,
        )?;

        Ok(MaterializeReport {
            project_id: project.id,
            files_written: written,
        })
    }

    /// Loads the hydrated [`LocaleDoc`] for `(project_id, locale)`, if present.
    pub fn load_locale_doc(
        &self,
        project_id: i64,
        locale: &str,
    ) -> Result<Option<LocaleDoc>, PolyglotError> {
        Ok(load_existing_locale_doc(&self.conn, project_id, locale)?.map(|(_, doc, _)| doc))
    }

    /// Applies remote Automerge snapshot or incremental change bytes for `(project_id, locale)`,
    /// reconciles any concurrently created entry maps, persists the merged document, projects
    /// touched messages/files into SQLite, and returns the touched relative file paths.
    pub fn apply_remote_locale_changes(
        &mut self,
        project_id: i64,
        locale: &str,
        source_format: SourceFormat,
        change_bytes: &[u8],
    ) -> Result<Vec<String>, PolyglotError> {
        let now = now_epoch_ms();
        let (doc_id, mut doc, _) =
            load_or_create_locale_doc(&self.conn, project_id, locale, source_format)?;
        let before_heads = doc.heads();
        doc.load_incremental(change_bytes)?;
        let _ = doc.reconcile_concurrent_entries()?;
        let _ = doc.commit_incremental(Some("reconcile remote merge"))?;
        let after_heads = doc.heads();

        let touched = doc.diff_touched_keys(&before_heads, &after_heads);
        let (snapshot, heads) = doc.save_snapshot();
        let last_change_id: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM automerge_changes WHERE doc_id = ?1",
            params![doc_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "UPDATE automerge_docs
             SET doc_snapshot = ?1, heads = ?2, change_count = 0,
                 compacted_up_to_change_id = ?3, updated_at = ?4
             WHERE id = ?5",
            params![snapshot, heads, last_change_id, now, doc_id],
        )?;

        let mut touched_files: HashSet<String> = touched.files.iter().cloned().collect();
        let files_map = doc.read_files()?;
        for (rel_path, meta) in &files_map {
            let comments_json = serde_json::to_string(&meta.resource_comments)?;
            let order_json = serde_json::to_string(&meta.entry_order)?;
            self.conn.execute(
                "INSERT INTO source_files (
                    project_id, locale, rel_path, is_flat_file,
                    resource_comments_json, entry_order_json, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(project_id, locale, rel_path) DO UPDATE SET
                    is_flat_file = excluded.is_flat_file,
                    resource_comments_json = excluded.resource_comments_json,
                    entry_order_json = excluded.entry_order_json,
                    updated_at = excluded.updated_at",
                params![
                    project_id,
                    locale,
                    rel_path,
                    i64::from(meta.is_flat_file),
                    comments_json,
                    order_json,
                    now
                ],
            )?;
        }

        let messages = doc.read_messages()?;
        for key in &touched.messages {
            if let Some(entry) = messages.get(key) {
                touched_files.insert(entry.file.clone());
                let file_id: Option<i64> = self
                    .conn
                    .query_row(
                        "SELECT id FROM source_files
                         WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
                        params![project_id, locale, entry.file],
                        |r| r.get(0),
                    )
                    .optional()?;
                let attrs_json = serde_json::to_string(&entry.attributes)?;
                let hash = fnv1a_hash_lf_normalized_i64(entry.body.as_bytes());
                let preview = entry.body.chars().take(120).collect::<String>();
                let is_empty = i64::from(entry.body.trim().is_empty());
                self.conn.execute(
                    "INSERT INTO entries (
                        project_id, locale, entry_kind, entry_key, file_id,
                        raw_body, attributes_json, comment, semantic_hash,
                        preview, is_empty, approved_identical_source_hash, updated_at
                     ) VALUES (?1, ?2, 'message', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                     ON CONFLICT(project_id, locale, entry_kind, entry_key) DO UPDATE SET
                        file_id = excluded.file_id,
                        raw_body = excluded.raw_body,
                        attributes_json = excluded.attributes_json,
                        comment = excluded.comment,
                        semantic_hash = excluded.semantic_hash,
                        preview = excluded.preview,
                        is_empty = excluded.is_empty,
                        approved_identical_source_hash = excluded.approved_identical_source_hash,
                        updated_at = excluded.updated_at",
                    params![
                        project_id,
                        locale,
                        key,
                        file_id,
                        entry.body,
                        attrs_json,
                        entry.comment,
                        hash,
                        preview,
                        is_empty,
                        entry.approved_identical_source_hash,
                        now
                    ],
                )?;
            } else {
                self.conn.execute(
                    "DELETE FROM entries
                     WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                    params![project_id, locale, key],
                )?;
            }
        }

        let mut out: Vec<String> = touched_files
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect();
        out.sort();
        Ok(out)
    }

    /// Materializes only the specified `rel_paths` for `locale` to disk using atomic temp-file
    /// renames and updates `source_files` fingerprints in SQLite so filesystem watchers skip
    /// re-ingesting our own materialized output.
    pub fn materialize_touched_files(
        &self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        rel_paths: &[String],
    ) -> Result<MaterializeReport, PolyglotError> {
        let Some(project) = self.get_project_by_root(project_root)? else {
            return Err(PolyglotError::Storage(format!(
                "project at {} is not initialized in the database",
                project_root.display()
            )));
        };
        let target_set: HashSet<&str> = rel_paths.iter().map(String::as_str).collect();
        let sandbox = crate::path_sandbox::PathSandbox::new(project_root)?;
        let source_root = project_root.join(&config.project.source_dir);
        let files = load_all_source_files(&self.conn, project.id, Some(locale))?;
        let mut written = Vec::new();

        for sf in files {
            if !target_set.is_empty() && !target_set.contains(sf.rel_path.as_str()) {
                continue;
            }
            let out_path =
                resolve_disk_path(&source_root, &sf.locale, &sf.rel_path, sf.is_flat_file);
            let safe_out =
                sandbox.ensure_within_root(&out_path, crate::path_sandbox::SandboxMode::Write)?;
            let content = render_source_file(&self.conn, &project, &sf)?;
            let hash = fnv1a_hash_i64(content.as_bytes());
            let size_bytes = content.len() as i64;
            let mtime = write_source_file_atomic(&safe_out, content.as_bytes())?;
            self.conn.execute(
                "UPDATE source_files
                 SET disk_hash = ?1, disk_mtime_ms = ?2, disk_size = ?3, updated_at = ?4
                 WHERE id = ?5",
                params![hash, mtime, size_bytes, now_epoch_ms(), sf.id],
            )?;
            written.push(out_path);
        }

        Ok(MaterializeReport {
            project_id: project.id,
            files_written: written,
        })
    }

    /// Upserts a single localized plain-text document into the locale's Automerge CRDT
    /// (`documents.<rel_path>.content` via `ObjType::Text` `update_text`), updates `document_state`
    /// with translation provenance (`source_hash_at_translation`, `updated_at`, `origin`), updates
    /// the FTS5 search index and atomically materializes the file to
    /// `<source_dir>/<locale>/<rel_path>`.
    pub fn upsert_document_and_materialize(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        rel_path: &str,
        content: &str,
        origin: crate::storage::TranslationOrigin,
    ) -> Result<PathBuf, PolyglotError> {
        self.upsert_document_and_materialize_with_meta(
            project_root,
            config,
            locale,
            rel_path,
            content,
            false,
            origin,
            Some("document-upsert"),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upsert_document_and_materialize_with_meta(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        rel_path: &str,
        content: &str,
        is_flat_file: bool,
        origin: crate::storage::TranslationOrigin,
        author_label: Option<&str>,
        commit_message: Option<&str>,
    ) -> Result<PathBuf, PolyglotError> {
        let validated_locale = crate::path_sandbox::validate_locale_segment(locale)?;
        let locale = validated_locale.as_str();
        let clean_rel = crate::path_sandbox::validate_relative_path(rel_path).map_err(|_| {
            PolyglotError::Storage(format!("invalid relative document path: '{rel_path}'"))
        })?;
        let normalized_rel = clean_rel.to_string_lossy().replace('\\', "/");
        let fmt = PlainTextFormat::from_path(Path::new(&normalized_rel)).ok_or_else(|| {
            PolyglotError::Storage(format!(
                "unsupported plain-text document extension for '{normalized_rel}'"
            ))
        })?;
        let sandbox = crate::path_sandbox::PathSandbox::new(project_root)?;
        let source_root = project_root.join(&config.project.source_dir);
        let out_path = resolve_disk_path(&source_root, locale, &normalized_rel, is_flat_file);
        let safe_out =
            sandbox.ensure_within_root(&out_path, crate::path_sandbox::SandboxMode::Write)?;
        let project = self.sync_project_config(project_root, config)?;
        let now = now_epoch_ms();
        let lf_content = content.replace("\r\n", "\n");
        let tgt_trimmed = lf_content.trim();
        let tgt_hash = fnv1a_hash_lf_normalized_i64(tgt_trimmed.as_bytes());
        let is_source = locale == project.source_locale;

        let source_hash_at_translation = if is_source {
            Some(tgt_hash)
        } else {
            load_source_document_hash(
                &self.conn,
                project.id,
                &project.source_locale,
                &normalized_rel,
                project_root,
                config,
            )
        };

        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;
        let doc_val = DocumentDocValue {
            kind: fmt.tag().to_string(),
            is_flat_file,
            content: lf_content.clone(),
            source_hash_at_translation,
            updated_at: Some(now),
            origin: Some(origin.as_str().to_string()),
        };
        locale_doc.upsert_document(&normalized_rel, &doc_val)?;
        crate::storage::notes::reanchor_sqlite_document_notes(
            &self.conn,
            project.id,
            locale,
            &normalized_rel,
            &locale_doc,
        )?;
        let source_ref = format!("doc:{locale}:{normalized_rel}");
        upsert_search_doc(
            &self.conn,
            project.id,
            locale,
            SearchDocType::Document,
            &normalized_rel,
            &source_ref,
            &lf_content,
        )?;
        let default_msg = format!("Update document {normalized_rel} ({locale})");
        let commit_msg = commit_message.unwrap_or(default_msg.as_str());
        persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            Some(&self.local_person.id),
            author_label,
            Some(commit_msg),
        )?;

        let state_str = if is_source {
            "translated"
        } else if tgt_trimmed.is_empty() || source_hash_at_translation == Some(tgt_hash) {
            "untranslated"
        } else {
            "translated"
        };
        self.conn.execute(
            "INSERT INTO document_state (
                project_id, locale, rel_path, state, origin,
                source_hash_at_translation, target_hash, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(project_id, locale, rel_path) DO UPDATE SET
                state = excluded.state,
                origin = excluded.origin,
                source_hash_at_translation = excluded.source_hash_at_translation,
                target_hash = excluded.target_hash,
                updated_at = excluded.updated_at",
            params![
                project.id,
                locale,
                normalized_rel,
                state_str,
                origin.as_str(),
                source_hash_at_translation,
                tgt_hash,
                now
            ],
        )?;

        if is_source {
            let _ = refresh_document_states(&self.conn, &project, config, None)?;
        }

        let _ = write_source_file_atomic(&safe_out, lf_content.as_bytes())?;
        Ok(out_path)
    }

    /// Loads all persisted [`crate::status::StoredDocumentState`] rows for `project_id`, keyed by
    /// `(locale, rel_path)`.
    pub fn load_document_states(
        &self,
        project_id: i64,
    ) -> Result<HashMap<(String, String), crate::status::StoredDocumentState>, PolyglotError> {
        let mut stmt = self.conn.prepare(
            "SELECT locale, rel_path, state, origin, source_hash_at_translation, target_hash, updated_at
             FROM document_state WHERE project_id = ?1",
        )?;
        let rows = stmt.query_map(params![project_id], |row| {
            let locale: String = row.get(0)?;
            let rel_path: String = row.get(1)?;
            let state: String = row.get(2)?;
            let origin_str: String = row.get(3)?;
            let origin = crate::storage::TranslationOrigin::parse(&origin_str)
                .unwrap_or(crate::storage::TranslationOrigin::Import);
            Ok((
                (locale, rel_path),
                crate::status::StoredDocumentState {
                    state,
                    origin,
                    source_hash_at_translation: row.get(4)?,
                    target_hash: row.get(5)?,
                    updated_at: row.get(6)?,
                },
            ))
        })?;
        let mut out = HashMap::new();
        for r in rows {
            let (k, v) = r?;
            out.insert(k, v);
        }
        Ok(out)
    }

    /// Marks a stale target-locale plain-text document as up to date with the current source
    /// document hash (for minor source edits such as typo or formatting fixes that do not require
    /// changing the target document).
    pub fn mark_document_up_to_date(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        rel_path: &str,
    ) -> Result<(), PolyglotError> {
        let normalized_rel = rel_path.trim().replace('\\', "/");
        if normalized_rel.is_empty()
            || normalized_rel.starts_with('/')
            || normalized_rel
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return Err(PolyglotError::Storage(format!(
                "invalid relative document path: '{rel_path}'"
            )));
        }
        let project = self.sync_project_config(project_root, config)?;
        let canonical_locale = parse_langid(locale)
            .map(|l| l.to_string())
            .unwrap_or_else(|_| locale.trim().to_string());
        let locale = canonical_locale.as_str();
        if locale == project.source_locale {
            return Err(PolyglotError::Storage(format!(
                "cannot mark source locale '{locale}' document '{normalized_rel}' as up to date"
            )));
        }
        let Some(src_hash) = load_source_document_hash(
            &self.conn,
            project.id,
            &project.source_locale,
            &normalized_rel,
            project_root,
            config,
        ) else {
            return Err(PolyglotError::Storage(format!(
                "source document '{normalized_rel}' not found in locale '{}'",
                project.source_locale
            )));
        };

        let now = now_epoch_ms();
        if let Some((doc_row_id, mut locale_doc, change_count)) =
            load_existing_locale_doc(&self.conn, project.id, locale)?
        {
            let docs = locale_doc.read_documents()?;
            if let Some(existing) = docs.get(&normalized_rel) {
                let updated = DocumentDocValue {
                    kind: existing.kind.clone(),
                    is_flat_file: existing.is_flat_file,
                    content: existing.content.clone(),
                    source_hash_at_translation: Some(src_hash),
                    updated_at: Some(now),
                    origin: existing.origin.clone(),
                };
                locale_doc.upsert_document(&normalized_rel, &updated)?;
                let commit_msg = format!("Mark document {normalized_rel} ({locale}) up to date");
                persist_locale_doc_commit(
                    &self.conn,
                    doc_row_id,
                    &mut locale_doc,
                    change_count,
                    Some(&self.local_person.id),
                    Some("document-mark-up-to-date"),
                    Some(&commit_msg),
                )?;
            }
        }

        self.conn.execute(
            "UPDATE document_state
             SET state = 'translated',
                 source_hash_at_translation = ?1,
                 updated_at = ?2
             WHERE project_id = ?3 AND locale = ?4 AND rel_path = ?5 AND state = 'stale'",
            params![src_hash, now, project.id, locale, normalized_rel],
        )?;
        Ok(())
    }

    /// Returns database status for a project (entry counts, Automerge change counts and
    /// translated/untranslated/stale/missing counts per locale).
    pub fn db_project_status(
        &self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<DbProjectStatus, PolyglotError> {
        let project = self.get_project_by_root(project_root)?.ok_or_else(|| {
            PolyglotError::Storage("project not initialized in database".to_string())
        })?;

        let source_count: usize = self.conn.query_row(
            "SELECT COUNT(*) FROM entries
             WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message'",
            params![project.id, project.source_locale],
            |row| row.get::<_, i64>(0),
        )? as usize;

        let mut locale_summaries = Vec::new();
        for loc in config.parsed_locales()? {
            let loc_str = loc.to_string();
            let is_source = loc_str == project.source_locale;
            let entry_count = self.conn.query_row(
                "SELECT COUNT(*) FROM entries WHERE project_id = ?1 AND locale = ?2",
                params![project.id, loc_str],
                |row| row.get::<_, i64>(0),
            )? as usize;
            let change_count = self.conn.query_row(
                "SELECT COUNT(*) FROM automerge_changes c
                 JOIN automerge_docs d ON d.id = c.doc_id
                 WHERE d.project_id = ?1 AND d.locale = ?2",
                params![project.id, loc_str],
                |row| row.get::<_, i64>(0),
            )? as usize;

            let (translated, untranslated, stale, missing) = if is_source {
                (source_count, 0, 0, 0)
            } else {
                count_locale_states(&self.conn, project.id, &loc_str, source_count)?
            };

            locale_summaries.push(DbLocaleSummary {
                locale: loc_str,
                is_source,
                entry_count,
                change_count,
                translated_count: translated,
                untranslated_count: untranslated,
                stale_count: stale,
                missing_count: missing,
            });
        }

        Ok(DbProjectStatus {
            db_path: self
                .db_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| ":memory:".to_string()),
            project,
            locales: locale_summaries,
        })
    }

    /// Lists Automerge commit history for a project, optionally filtered by locale.
    pub fn list_history(
        &self,
        project_id: i64,
        locale_filter: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ChangeSummary>, PolyglotError> {
        let limit_i64 = i64::try_from(limit).unwrap_or(50);
        let mut stmt = self.conn.prepare(
            "SELECT d.locale, c.change_hash, c.actor_id, c.author_person_id,
                    c.author_label, c.message, c.created_at
             FROM automerge_changes c
             JOIN automerge_docs d ON d.id = c.doc_id
             WHERE d.project_id = ?1
               AND (?2 IS NULL OR d.locale = ?2)
             ORDER BY c.created_at DESC, c.id DESC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![project_id, locale_filter, limit_i64], |row| {
            let hash_bytes: Vec<u8> = row.get(1)?;
            Ok(ChangeSummary {
                locale: row.get(0)?,
                change_hash_hex: bytes_to_hex(&hash_bytes),
                actor_id: row.get(2)?,
                author_person_id: row.get(3)?,
                author_label: row.get(4)?,
                message: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

struct SourceFileFingerprint {
    id: i64,
    disk_hash: Option<i64>,
    disk_mtime_ms: Option<i64>,
    disk_size: Option<i64>,
}

struct StoredSourceFile {
    id: i64,
    locale: String,
    rel_path: String,
    is_flat_file: bool,
    resource_comments: Vec<String>,
    entry_order: Vec<String>,
    disk_hash: Option<i64>,
    disk_mtime_ms: Option<i64>,
    disk_size: Option<i64>,
}

struct PendingDiskFile {
    abs_path: PathBuf,
    rel_path: String,
    is_flat: bool,
    content: String,
    content_hash: i64,
    mtime_ms: i64,
    size_bytes: i64,
}

struct ParsedEntryRecord {
    kind: &'static str,
    key: String,
    raw_body: String,
    attributes: IndexMap<String, String>,
    comment: Option<String>,
    semantic_hash: i64,
    preview: String,
    is_empty: bool,
    ir_postcard: Option<Vec<u8>>,
    diagnostics: Vec<CompilerDiagnostic>,
}

struct ParsedDiskBundle {
    resource_comments: Vec<String>,
    entry_order: Vec<String>,
    entries: Vec<ParsedEntryRecord>,
}

fn map_project_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectRecord> {
    let fmt: String = row.get(3)?;
    Ok(ProjectRecord {
        id: row.get(0)?,
        canonical_root: row.get(1)?,
        name: row.get(2)?,
        source_format: parse_source_format_tag(&fmt),
        source_locale: row.get(4)?,
        source_dir: row.get(5)?,
        strict: row.get::<_, i64>(6)? != 0,
        ir_schema_version: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn load_source_file_fingerprints(
    conn: &Connection,
    project_id: i64,
    locale: &str,
) -> Result<HashMap<String, SourceFileFingerprint>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT id, rel_path, disk_hash, disk_mtime_ms, disk_size
         FROM source_files WHERE project_id = ?1 AND locale = ?2",
    )?;
    let rows = stmt.query_map(params![project_id, locale], |row| {
        Ok((
            row.get::<_, String>(1)?,
            SourceFileFingerprint {
                id: row.get(0)?,
                disk_hash: row.get(2)?,
                disk_mtime_ms: row.get(3)?,
                disk_size: row.get(4)?,
            },
        ))
    })?;
    let mut out = HashMap::new();
    for row in rows {
        let (k, v) = row?;
        out.insert(k, v);
    }
    Ok(out)
}

fn update_file_stat(
    conn: &Connection,
    file_id: i64,
    mtime_ms: i64,
    size_bytes: i64,
) -> Result<(), PolyglotError> {
    conn.execute(
        "UPDATE source_files SET disk_mtime_ms = ?1, disk_size = ?2 WHERE id = ?3",
        params![mtime_ms, size_bytes, file_id],
    )?;
    Ok(())
}

fn compute_rel_path(source_root: &Path, locale: &str, path: &Path) -> (String, bool) {
    let locale_dir = source_root.join(locale);
    if let Ok(rel) = path.strip_prefix(&locale_dir) {
        return (rel.to_string_lossy().replace('\\', "/"), false);
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| format!("{locale}.mf2"));
    (name, true)
}

fn resolve_disk_path(source_root: &Path, locale: &str, rel_path: &str, is_flat: bool) -> PathBuf {
    if is_flat {
        source_root.join(rel_path)
    } else {
        source_root.join(locale).join(rel_path)
    }
}

fn file_stat(path: &Path) -> Option<(i64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(UNIX_EPOCH).ok()?;
    Some((dur.as_millis() as i64, meta.len() as i64))
}

fn write_source_file_atomic(path: &Path, bytes: &[u8]) -> Result<i64, PolyglotError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| PolyglotError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_name = format!(
        ".polyglot-source-{}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);
    std::fs::write(&tmp_path, bytes).map_err(|source| PolyglotError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    if let Err(source) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(PolyglotError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(file_stat(path).map(|(m, _)| m).unwrap_or_else(now_epoch_ms))
}

fn parse_disk_file(format: SourceFormat, locale: &str, file: &PendingDiskFile) -> ParsedDiskBundle {
    let parser = parser_for(format);
    let parsed = parser.parse_file(&file.content, &file.abs_path, locale);
    let raw_map = extract_raw_bodies(format, &file.content);

    let mut diag_by_key: HashMap<String, Vec<CompilerDiagnostic>> = HashMap::new();
    for d in parsed.diagnostics {
        let k = d.message_id.clone().unwrap_or_default();
        diag_by_key.entry(k).or_default().push(d);
    }

    let mut entry_order = Vec::new();
    let mut entries = Vec::new();

    for (id, msg) in parsed.messages {
        entry_order.push(id.clone());
        let raw_body = raw_map
            .messages
            .get(&id)
            .map(|r| r.body.clone())
            .unwrap_or_else(|| fallback_pattern_text(msg.value.as_ref()));
        let (semantic_hash, preview, is_empty) =
            compute_entry_metrics(msg.value.as_ref(), &raw_body);
        let ir_postcard = postcard::to_allocvec(&msg).ok();
        let diagnostics = diag_by_key.remove(&id).unwrap_or_default();

        entries.push(ParsedEntryRecord {
            kind: "message",
            key: id,
            raw_body,
            attributes: IndexMap::new(),
            comment: msg.comment,
            semantic_hash,
            preview,
            is_empty,
            ir_postcard,
            diagnostics,
        });
    }

    ParsedDiskBundle {
        resource_comments: parsed.resource_comments,
        entry_order,
        entries,
    }
}

pub(crate) fn compute_entry_metrics(
    value: Option<&Pattern>,
    raw_body: &str,
) -> (i64, String, bool) {
    match value {
        Some(pat) => {
            let h = hash_pattern(pat) as i64;
            let prev = preview_pattern(pat, 120);
            let empty = pat.is_empty();
            (h, prev, empty)
        }
        None => {
            let trimmed = raw_body.trim();
            let h = fnv1a_hash_i64(trimmed.as_bytes());
            let prev: String = trimmed.chars().take(120).collect();
            (h, prev, trimmed.is_empty())
        }
    }
}

fn fallback_pattern_text(value: Option<&Pattern>) -> String {
    value.map(|p| preview_pattern(p, 4096)).unwrap_or_default()
}

#[derive(Default)]
pub(crate) struct RawEntrySlice {
    pub(crate) body: String,
    pub(crate) attributes: IndexMap<String, String>,
}

#[derive(Default)]
pub(crate) struct RawFileSlices {
    pub(crate) messages: IndexMap<String, RawEntrySlice>,
}

/// Extracts raw native entry bodies directly from `.mf2` source text so Automerge
/// preserves exact native syntax (including `.local` / `.input` and formatting).
pub(crate) fn extract_raw_bodies(format: SourceFormat, source: &str) -> RawFileSlices {
    match format {
        SourceFormat::IcuV2 => extract_raw_mf2_bodies(source),
    }
}

fn extract_raw_mf2_bodies(source: &str) -> RawFileSlices {
    let mut out = RawFileSlices::default();
    let lines: Vec<&str> = source.lines().collect();
    let mut ix = 0usize;

    while ix < lines.len() {
        let line = lines[ix];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            ix += 1;
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            ix += 1;
            continue;
        };
        let key = lhs.trim();
        if key.is_empty() || line.starts_with(char::is_whitespace) {
            ix += 1;
            continue;
        }
        let mut body_lines = Vec::new();
        let first_rhs = rhs.trim();
        if !first_rhs.is_empty() {
            body_lines.push(first_rhs.to_string());
        }
        ix += 1;
        while ix < lines.len() {
            let cont = lines[ix];
            if cont.starts_with(' ') || cont.starts_with('\t') {
                let stripped = cont
                    .strip_prefix("    ")
                    .unwrap_or_else(|| cont.trim_start());
                body_lines.push(stripped.to_string());
                ix += 1;
            } else {
                break;
            }
        }
        out.messages.insert(
            key.to_string(),
            RawEntrySlice {
                body: body_lines.join("\n"),
                attributes: IndexMap::new(),
            },
        );
    }
    out
}

fn upsert_source_file_row(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    file: &PendingDiskFile,
    bundle: &ParsedDiskBundle,
) -> Result<i64, PolyglotError> {
    let rc_json = serde_json::to_string(&bundle.resource_comments)?;
    let order_json = serde_json::to_string(&bundle.entry_order)?;
    let now = now_epoch_ms();
    conn.execute(
        "INSERT INTO source_files (
            project_id, locale, rel_path, is_flat_file,
            resource_comments_json, entry_order_json,
            disk_hash, disk_mtime_ms, disk_size, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(project_id, locale, rel_path) DO UPDATE SET
            is_flat_file = excluded.is_flat_file,
            resource_comments_json = excluded.resource_comments_json,
            entry_order_json = excluded.entry_order_json,
            disk_hash = excluded.disk_hash,
            disk_mtime_ms = excluded.disk_mtime_ms,
            disk_size = excluded.disk_size,
            updated_at = excluded.updated_at",
        params![
            project_id,
            locale,
            file.rel_path,
            i64::from(file.is_flat),
            rc_json,
            order_json,
            file.content_hash,
            file.mtime_ms,
            file.size_bytes,
            now
        ],
    )?;
    let id: i64 = conn.query_row(
        "SELECT id FROM source_files WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
        params![project_id, locale, file.rel_path],
        |row| row.get(0),
    )?;
    Ok(id)
}

fn sync_resource_comment_search(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    file_id: i64,
    resource_comments: &[String],
) -> Result<(), PolyglotError> {
    let combined = resource_comments.join("\n");
    upsert_search_doc(
        conn,
        project_id,
        locale,
        SearchDocType::ResourceComment,
        "",
        &format!("file_rc:{file_id}"),
        &combined,
    )
}

fn apply_file_entries_to_doc(
    doc: &mut LocaleDoc,
    rel_path: &str,
    bundle: &ParsedDiskBundle,
) -> Result<(), PolyglotError> {
    let new_msg_keys: HashSet<&str> = bundle
        .entries
        .iter()
        .filter(|e| e.kind == "message")
        .map(|e| e.key.as_str())
        .collect();

    let mut existing_approved: HashMap<String, Option<i64>> = HashMap::new();
    for (existing_key, val) in doc.read_messages()? {
        existing_approved.insert(existing_key.clone(), val.approved_identical_source_hash);
        if val.file == rel_path && !new_msg_keys.contains(existing_key.as_str()) {
            doc.delete_message(&existing_key)?;
        }
    }

    for entry in &bundle.entries {
        let doc_val = EntryDocValue {
            file: rel_path.to_string(),
            body: entry.raw_body.clone(),
            attributes: entry.attributes.clone(),
            comment: entry.comment.clone(),
            approved_identical_source_hash: existing_approved.get(&entry.key).copied().flatten(),
        };
        doc.upsert_message(&entry.key, &doc_val)?;
    }
    Ok(())
}

fn remove_deleted_file_entries(
    conn: &Connection,
    doc: &mut LocaleDoc,
    project_id: i64,
    file_id: i64,
) -> Result<(), PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT id, locale, entry_key FROM entries WHERE project_id = ?1 AND file_id = ?2",
    )?;
    let rows = stmt.query_map(params![project_id, file_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    for row in rows {
        let (entry_id, locale, key) = row?;
        doc.delete_message(&key)?;
        delete_entry_search_docs(conn, project_id, entry_id)?;
        crate::storage::notes::delete_sqlite_message_note(conn, project_id, &locale, &key)?;
    }
    conn.execute("DELETE FROM entries WHERE file_id = ?1", params![file_id])?;
    delete_search_doc(
        conn,
        project_id,
        SearchDocType::ResourceComment,
        &format!("file_rc:{file_id}"),
    )?;
    conn.execute("DELETE FROM source_files WHERE id = ?1", params![file_id])?;
    Ok(())
}

fn upsert_parsed_entries_sql(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    file_id: i64,
    bundle: &ParsedDiskBundle,
    change_hash: Option<&[u8]>,
) -> Result<usize, PolyglotError> {
    let kept_keys: HashSet<(&str, &str)> = bundle
        .entries
        .iter()
        .map(|e| (e.kind, e.key.as_str()))
        .collect();

    // Remove entries previously in this file that were deleted on disk
    let mut prev_stmt = conn.prepare(
        "SELECT id, entry_kind, entry_key FROM entries WHERE project_id = ?1 AND file_id = ?2",
    )?;
    let prev_rows: Vec<(i64, String, String)> = prev_stmt
        .query_map(params![project_id, file_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    for (old_id, old_kind, old_key) in prev_rows {
        if !kept_keys.contains(&(old_kind.as_str(), old_key.as_str())) {
            delete_entry_search_docs(conn, project_id, old_id)?;
            conn.execute("DELETE FROM entries WHERE id = ?1", params![old_id])?;
            if old_kind == "message" {
                crate::storage::notes::delete_sqlite_message_note(
                    conn, project_id, locale, &old_key,
                )?;
            }
        }
    }

    let now = now_epoch_ms();
    let mut count = 0usize;
    for entry in &bundle.entries {
        let attrs_json = serde_json::to_string(&entry.attributes)?;
        let diags_json = serde_json::to_string(&entry.diagnostics)?;
        conn.execute(
            "INSERT INTO entries (
                project_id, locale, entry_kind, entry_key, file_id,
                raw_body, attributes_json, comment, semantic_hash, preview,
                is_empty, ir_postcard, diagnostics_json, last_change_hash, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(project_id, locale, entry_kind, entry_key) DO UPDATE SET
                file_id = excluded.file_id,
                raw_body = excluded.raw_body,
                attributes_json = excluded.attributes_json,
                comment = excluded.comment,
                semantic_hash = excluded.semantic_hash,
                preview = excluded.preview,
                is_empty = excluded.is_empty,
                ir_postcard = excluded.ir_postcard,
                diagnostics_json = excluded.diagnostics_json,
                last_change_hash = excluded.last_change_hash,
                updated_at = excluded.updated_at",
            params![
                project_id,
                locale,
                entry.kind,
                entry.key,
                file_id,
                entry.raw_body,
                attrs_json,
                entry.comment,
                entry.semantic_hash,
                entry.preview,
                i64::from(entry.is_empty),
                entry.ir_postcard,
                diags_json,
                change_hash,
                now
            ],
        )?;
        let entry_id: i64 = conn.query_row(
            "SELECT id FROM entries
             WHERE project_id = ?1 AND locale = ?2 AND entry_kind = ?3 AND entry_key = ?4",
            params![project_id, locale, entry.kind, entry.key],
            |row| row.get(0),
        )?;
        index_entry_for_search(conn, project_id, locale, entry_id, entry)?;
        count += 1;
    }
    Ok(count)
}

fn index_entry_for_search(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    entry_id: i64,
    entry: &ParsedEntryRecord,
) -> Result<(), PolyglotError> {
    let doc_type = if entry.kind == "term" {
        SearchDocType::Term
    } else {
        SearchDocType::Message
    };
    upsert_search_doc(
        conn,
        project_id,
        locale,
        doc_type,
        &entry.key,
        &format!("entry:{entry_id}"),
        &entry.raw_body,
    )?;

    let comment_ref = format!("comment:{entry_id}");
    if let Some(comment) = &entry.comment {
        upsert_search_doc(
            conn,
            project_id,
            locale,
            SearchDocType::Comment,
            &entry.key,
            &comment_ref,
            comment,
        )?;
    } else {
        delete_search_doc(conn, project_id, SearchDocType::Comment, &comment_ref)?;
    }

    Ok(())
}

pub(crate) fn delete_entry_search_docs(
    conn: &Connection,
    project_id: i64,
    entry_id: i64,
) -> Result<(), PolyglotError> {
    let entry_ref = format!("entry:{entry_id}");
    delete_search_doc(conn, project_id, SearchDocType::Message, &entry_ref)?;
    delete_search_doc(conn, project_id, SearchDocType::Term, &entry_ref)?;
    delete_search_doc(
        conn,
        project_id,
        SearchDocType::Comment,
        &format!("comment:{entry_id}"),
    )?;
    conn.execute(
        "DELETE FROM search_documents
         WHERE project_id = ?1 AND doc_type = 'attribute' AND source_ref LIKE ?2",
        params![project_id, format!("attr:{entry_id}:%")],
    )?;
    Ok(())
}

pub(crate) fn refresh_translation_states(
    conn: &Connection,
    project: &ProjectRecord,
    target_locales_filter: Option<&HashSet<String>>,
) -> Result<usize, PolyglotError> {
    let source_entries = load_locale_entry_hashes(
        conn,
        project.id,
        &project.source_locale,
        project.source_format,
    )?;
    let target_locales = list_project_target_locales(conn, project.id, &project.source_locale)?;
    let now = now_epoch_ms();
    let format_tag = source_format_tag(project.source_format);
    let mut marked_stale = 0usize;

    for locale in target_locales {
        if let Some(filter) = target_locales_filter
            && !filter.contains(&locale)
        {
            continue;
        }
        let target_entries =
            load_locale_entry_hashes(conn, project.id, &locale, project.source_format)?;
        for (key, src) in &source_entries {
            let Some(tgt) = target_entries.get(key) else {
                conn.execute(
                    "DELETE FROM translation_state
                     WHERE project_id = ?1 AND locale = ?2 AND entry_key = ?3",
                    params![project.id, locale, key],
                )?;
                continue;
            };

            let prev: Option<PrevTranslationStateRow> = conn
                .query_row(
                    "SELECT state, source_hash_at_translation, source_body_at_translation, target_hash
                     FROM translation_state
                     WHERE project_id = ?1 AND locale = ?2 AND entry_key = ?3",
                    params![project.id, locale, key],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;

            let (new_state, recorded_src_hash, recorded_src_body, approved_identical) =
                classify_translation_state(src, tgt, prev.as_ref());
            if new_state == "stale" {
                marked_stale += 1;
            }

            conn.execute(
                "INSERT INTO translation_state (
                    project_id, locale, entry_key, state, origin,
                    source_hash_at_translation, source_body_at_translation,
                    target_hash, approved_identical, source_change_hash, target_change_hash, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, 'import', ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(project_id, locale, entry_key) DO UPDATE SET
                    state = excluded.state,
                    source_hash_at_translation = excluded.source_hash_at_translation,
                    source_body_at_translation = excluded.source_body_at_translation,
                    target_hash = excluded.target_hash,
                    approved_identical = excluded.approved_identical,
                    source_change_hash = excluded.source_change_hash,
                    target_change_hash = excluded.target_change_hash,
                    updated_at = excluded.updated_at",
                params![
                    project.id,
                    locale,
                    key,
                    new_state,
                    recorded_src_hash,
                    recorded_src_body,
                    tgt.semantic_hash,
                    i64::from(approved_identical),
                    src.last_change_hash,
                    tgt.last_change_hash,
                    now
                ],
            )?;

            if new_state == "translated" && !src.raw_body.trim().is_empty() {
                conn.execute(
                    "INSERT INTO tm_segments (
                        source_locale, target_locale, source_format, source_hash,
                        source_text, target_text, origin, project_id, usage_count, last_used_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'import', ?7, 1, ?8)
                     ON CONFLICT(source_locale, target_locale, source_format, source_hash, target_text)
                     DO UPDATE SET usage_count = usage_count + 1, last_used_at = excluded.last_used_at",
                    params![
                        project.source_locale,
                        locale,
                        format_tag,
                        src.semantic_hash,
                        src.raw_body,
                        tgt.raw_body,
                        project.id,
                        now
                    ],
                )?;
            }
        }
    }
    Ok(marked_stale)
}

struct EntryHashRow {
    raw_body: String,
    semantic_hash: i64,
    is_empty: bool,
    approved_identical_source_hash: Option<i64>,
    last_change_hash: Option<Vec<u8>>,
}

fn load_locale_entry_hashes(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    _source_format: SourceFormat,
) -> Result<HashMap<String, EntryHashRow>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT entry_key, raw_body, semantic_hash, is_empty, approved_identical_source_hash, last_change_hash
         FROM entries WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message'",
    )?;
    let rows = stmt.query_map(params![project_id, locale], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)? != 0,
            row.get::<_, Option<i64>>(4)?,
            row.get::<_, Option<Vec<u8>>>(5)?,
        ))
    })?;
    let mut out = HashMap::new();
    for r in rows {
        let (
            key,
            raw_body,
            semantic_hash,
            is_empty,
            approved_identical_source_hash,
            last_change_hash,
        ) = r?;
        out.insert(
            key,
            EntryHashRow {
                raw_body,
                semantic_hash,
                is_empty,
                approved_identical_source_hash,
                last_change_hash,
            },
        );
    }
    Ok(out)
}

fn list_project_target_locales(
    conn: &Connection,
    project_id: i64,
    source_locale: &str,
) -> Result<Vec<String>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT locale FROM entries
         WHERE project_id = ?1 AND locale != ?2 ORDER BY locale ASC",
    )?;
    let rows = stmt.query_map(params![project_id, source_locale], |row| row.get(0))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

type PrevTranslationStateRow = (String, Option<i64>, Option<String>, Option<i64>);

struct RenderedEntryRow {
    body: String,
    attributes: IndexMap<String, String>,
    comment: Option<String>,
}

fn classify_translation_state(
    src: &EntryHashRow,
    tgt: &EntryHashRow,
    prev: Option<&PrevTranslationStateRow>,
) -> (&'static str, Option<i64>, Option<String>, bool) {
    if tgt.is_empty {
        return (
            "untranslated",
            Some(src.semantic_hash),
            Some(src.raw_body.clone()),
            false,
        );
    }
    if tgt.semantic_hash == src.semantic_hash {
        if tgt.approved_identical_source_hash == Some(src.semantic_hash) {
            return (
                "translated",
                Some(src.semantic_hash),
                Some(src.raw_body.clone()),
                true,
            );
        }
        return (
            "untranslated",
            Some(src.semantic_hash),
            Some(src.raw_body.clone()),
            false,
        );
    }
    if let Some((prev_state, prev_src_hash, prev_src_body, prev_tgt_hash)) = prev {
        let target_changed = *prev_tgt_hash != Some(tgt.semantic_hash);
        if !target_changed && *prev_src_hash != Some(src.semantic_hash) {
            return ("stale", *prev_src_hash, prev_src_body.clone(), false);
        }
        if !target_changed && *prev_src_hash == Some(src.semantic_hash) {
            if prev_state == "draft" {
                return ("draft", *prev_src_hash, prev_src_body.clone(), false);
            }
            if prev_state == "needs_review" {
                return ("needs_review", *prev_src_hash, prev_src_body.clone(), false);
            }
        }
    }
    (
        "translated",
        Some(src.semantic_hash),
        Some(src.raw_body.clone()),
        false,
    )
}

fn hydrate_locale_resource(
    conn: &Connection,
    project_id: i64,
    locale: &unic_langid::LanguageIdentifier,
    locale_str: &str,
    source_format: SourceFormat,
    source_root: &Path,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<LocaleResource, PolyglotError> {
    let mut resource = LocaleResource::new(locale.clone(), source_format);
    let files = load_all_source_files(conn, project_id, Some(locale_str))?;
    let mut file_paths: HashMap<i64, PathBuf> = HashMap::new();

    for sf in &files {
        let abs = resolve_disk_path(source_root, locale_str, &sf.rel_path, sf.is_flat_file);
        resource.files.push(abs.clone());
        resource
            .resource_comments
            .extend(sf.resource_comments.iter().cloned());
        file_paths.insert(sf.id, abs);
    }

    let mut stmt = conn.prepare(
        "SELECT entry_kind, entry_key, file_id, ir_postcard, diagnostics_json
         FROM entries WHERE project_id = ?1 AND locale = ?2 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![project_id, locale_str], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<Vec<u8>>>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;

    for row in rows {
        let (_kind, key, file_id, ir_bytes, diags_json) = row?;
        if let Ok(entry_diags) = serde_json::from_str::<Vec<CompilerDiagnostic>>(&diags_json) {
            diagnostics.extend(entry_diags);
        }
        let Some(bytes) = ir_bytes else {
            continue;
        };
        let fallback_file = file_id.and_then(|fid| file_paths.get(&fid).cloned());
        if let Ok(mut msg) = postcard::from_bytes::<MessageEntry>(&bytes) {
            if msg.span.file.is_none() {
                msg.span.file = fallback_file;
            }
            resource.messages.insert(key, msg);
        }
    }

    Ok(resource)
}

fn load_all_source_files(
    conn: &Connection,
    project_id: i64,
    locale_filter: Option<&str>,
) -> Result<Vec<StoredSourceFile>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT id, locale, rel_path, is_flat_file, resource_comments_json, entry_order_json,
                disk_hash, disk_mtime_ms, disk_size
         FROM source_files
         WHERE project_id = ?1 AND (?2 IS NULL OR locale = ?2)
         ORDER BY locale ASC, rel_path ASC",
    )?;
    let rows = stmt.query_map(params![project_id, locale_filter], |row| {
        let rc_json: String = row.get(4)?;
        let order_json: String = row.get(5)?;
        Ok(StoredSourceFile {
            id: row.get(0)?,
            locale: row.get(1)?,
            rel_path: row.get(2)?,
            is_flat_file: row.get::<_, i64>(3)? != 0,
            resource_comments: serde_json::from_str(&rc_json).unwrap_or_default(),
            entry_order: serde_json::from_str(&order_json).unwrap_or_default(),
            disk_hash: row.get(6)?,
            disk_mtime_ms: row.get(7)?,
            disk_size: row.get(8)?,
        })
    })?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn render_source_file(
    conn: &Connection,
    project: &ProjectRecord,
    sf: &StoredSourceFile,
) -> Result<String, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT entry_kind, entry_key, raw_body, attributes_json, comment
         FROM entries WHERE project_id = ?1 AND file_id = ?2 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![project.id, sf.id], |row| {
        let attrs_json: String = row.get(3)?;
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            serde_json::from_str::<IndexMap<String, String>>(&attrs_json).unwrap_or_default(),
            row.get::<_, Option<String>>(4)?,
        ))
    })?;

    let mut by_order_key: IndexMap<String, RenderedEntryRow> = IndexMap::new();
    for row in rows {
        let (kind, key, body, attrs, comment) = row?;
        let order_key = if kind == "term" {
            format!("-{key}")
        } else {
            key
        };
        by_order_key.insert(
            order_key,
            RenderedEntryRow {
                body,
                attributes: attrs,
                comment,
            },
        );
    }

    let mut ordered_keys = Vec::with_capacity(by_order_key.len());
    let mut emitted = HashSet::new();
    for k in &sf.entry_order {
        if by_order_key.contains_key(k) {
            ordered_keys.push(k.clone());
            emitted.insert(k.clone());
        }
    }
    for k in by_order_key.keys() {
        if !emitted.contains(k) {
            ordered_keys.push(k.clone());
        }
    }

    let mut out = String::new();
    for rc in &sf.resource_comments {
        for line in rc.lines() {
            if line.trim().is_empty() {
                out.push_str("###\n");
            } else {
                out.push_str(&format!("### {line}\n"));
            }
        }
        out.push('\n');
    }

    let mut prev_was_multiline = false;
    for (ix, order_key) in ordered_keys.iter().enumerate() {
        let Some(entry) = by_order_key.get(order_key) else {
            continue;
        };
        let has_comment = entry
            .comment
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());
        let is_multiline = entry.body.contains('\n');
        if ix > 0 && (has_comment || is_multiline || prev_was_multiline) {
            out.push('\n');
        }
        if let Some(c) = &entry.comment
            && !c.trim().is_empty()
        {
            for line in c.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    out.push_str("#\n");
                } else {
                    out.push_str(&format!("# {trimmed}\n"));
                }
            }
        }
        write_rendered_entry(
            &mut out,
            project.source_format,
            order_key,
            &entry.body,
            &entry.attributes,
        );
        prev_was_multiline = is_multiline;
    }

    Ok(out)
}

fn write_rendered_entry(
    out: &mut String,
    format: SourceFormat,
    order_key: &str,
    body: &str,
    _attrs: &IndexMap<String, String>,
) {
    if body.contains('\n') {
        out.push_str(order_key);
        out.push_str(" =\n");
        for line in body.lines() {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
    } else if body.is_empty() {
        out.push_str(order_key);
        match format {
            SourceFormat::IcuV2 => out.push_str(" = {{}}\n"),
        }
    } else {
        out.push_str(order_key);
        out.push_str(" = ");
        out.push_str(body);
        out.push('\n');
    }
}

fn collect_project_ids_under_root(
    conn: &Connection,
    root_path: &Path,
) -> Result<Vec<i64>, PolyglotError> {
    let mut stmt = conn.prepare("SELECT id, canonical_root FROM projects")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut matched = Vec::new();
    for row in rows {
        let (id, canon) = row?;
        if Path::new(&canon).starts_with(root_path) {
            matched.push(id);
        }
    }
    Ok(matched)
}

fn collect_glossary_ids_for_purge(
    conn: &Connection,
    root_path: &Path,
    matched_project_ids: &[i64],
) -> Result<Vec<String>, PolyglotError> {
    let matched_set: HashSet<i64> = matched_project_ids.iter().copied().collect();
    let mut glossary_ids = Vec::new();
    let mut seen = HashSet::new();

    let mut ws_stmt = conn.prepare(
        "SELECT id, workspace_root FROM glossaries
         WHERE is_global = 0 AND workspace_root IS NOT NULL",
    )?;
    let ws_rows = ws_stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in ws_rows {
        let (id, ws_root) = row?;
        if Path::new(&ws_root).starts_with(root_path) && seen.insert(id.clone()) {
            glossary_ids.push(id);
        }
    }

    if matched_set.is_empty() {
        return Ok(glossary_ids);
    }

    let mut proj_stmt =
        conn.prepare("SELECT id FROM glossaries WHERE is_global = 0 AND workspace_root IS NULL")?;
    let candidate_ids: Vec<String> = proj_stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;

    let mut link_stmt =
        conn.prepare("SELECT project_id FROM project_glossaries WHERE glossary_id = ?1")?;
    for gid in candidate_ids {
        let attached: Vec<i64> = link_stmt
            .query_map(params![&gid], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let has_matched = attached.iter().any(|pid| matched_set.contains(pid));
        let has_other = attached.iter().any(|pid| !matched_set.contains(pid));
        if has_matched && !has_other && seen.insert(gid.clone()) {
            glossary_ids.push(gid);
        }
    }

    Ok(glossary_ids)
}

fn count_locale_states(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    total_source: usize,
) -> Result<(usize, usize, usize, usize), PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT state, COUNT(*) FROM translation_state
         WHERE project_id = ?1 AND locale = ?2 GROUP BY state",
    )?;
    let rows = stmt.query_map(params![project_id, locale], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
    })?;
    let mut translated = 0usize;
    let mut untranslated = 0usize;
    let mut stale = 0usize;
    let mut tracked = 0usize;
    for r in rows {
        let (st, count) = r?;
        tracked += count;
        match st.as_str() {
            "translated" | "approved" | "needs_review" | "draft" => translated += count,
            "untranslated" => untranslated += count,
            "stale" => stale += count,
            _ => {}
        }
    }
    let missing = total_source.saturating_sub(tracked);
    Ok((translated, untranslated, stale, missing))
}

#[allow(dead_code)]
fn _ensure_langid_imported(raw: &str) -> Result<unic_langid::LanguageIdentifier, PolyglotError> {
    parse_langid(raw)
}

#[allow(dead_code)]
fn _default_span() -> SpanInfo {
    SpanInfo::default()
}

fn materialize_locale_documents(
    conn: &Connection,
    project_id: i64,
    sandbox: &crate::path_sandbox::PathSandbox,
    source_root: &Path,
    config: &PolyglotConfig,
    locale_filter: Option<&str>,
    written: &mut Vec<PathBuf>,
) -> Result<(), PolyglotError> {
    for loc in config.parsed_locales()? {
        let loc_str = loc.to_string();
        if let Some(filter) = locale_filter
            && filter != loc_str
        {
            continue;
        }
        let Some((_, locale_doc, _)) = load_existing_locale_doc(conn, project_id, &loc_str)? else {
            continue;
        };
        for (rel_path, doc_val) in locale_doc.read_documents()? {
            let out_path =
                resolve_disk_path(source_root, &loc_str, &rel_path, doc_val.is_flat_file);
            let safe_out =
                sandbox.ensure_within_root(&out_path, crate::path_sandbox::SandboxMode::Write)?;
            let unchanged = std::fs::read_to_string(&safe_out)
                .is_ok_and(|existing| existing.replace("\r\n", "\n") == doc_val.content);
            if unchanged {
                continue;
            }
            let _ = write_source_file_atomic(&safe_out, doc_val.content.as_bytes())?;
            written.push(out_path);
        }
    }
    Ok(())
}

fn load_source_document_hash(
    conn: &Connection,
    project_id: i64,
    source_locale: &str,
    rel_path: &str,
    project_root: &Path,
    config: &PolyglotConfig,
) -> Option<i64> {
    if let Ok(Some((_, doc, _))) = load_existing_locale_doc(conn, project_id, source_locale)
        && let Ok(docs) = doc.read_documents()
        && let Some(src) = docs.get(rel_path)
    {
        return Some(fnv1a_hash_lf_normalized_i64(src.content.trim().as_bytes()));
    }
    let disk_path = project_root
        .join(&config.project.source_dir)
        .join(source_locale)
        .join(rel_path);
    let raw = std::fs::read_to_string(disk_path).ok()?;
    let norm = raw.replace("\r\n", "\n");
    Some(fnv1a_hash_lf_normalized_i64(norm.trim().as_bytes()))
}

type PrevDocStateRow = (String, String, Option<i64>, Option<i64>, i64);

fn classify_document_state_row(
    src_hash: i64,
    tgt_content: &str,
    prev: Option<&PrevDocStateRow>,
    now: i64,
) -> (&'static str, String, Option<i64>, i64, i64) {
    let trimmed = tgt_content.trim();
    let tgt_hash = fnv1a_hash_lf_normalized_i64(trimmed.as_bytes());
    if trimmed.is_empty() || tgt_hash == src_hash {
        let origin = prev.map_or_else(|| "import".to_string(), |p| p.1.clone());
        let updated_at = prev.map_or(now, |p| if p.3 == Some(tgt_hash) { p.4 } else { now });
        return ("untranslated", origin, Some(src_hash), tgt_hash, updated_at);
    }
    if let Some((_prev_state, prev_origin, prev_src_hash, prev_tgt_hash, prev_updated_at)) = prev {
        let target_changed = *prev_tgt_hash != Some(tgt_hash);
        if !target_changed && *prev_src_hash != Some(src_hash) {
            return (
                "stale",
                prev_origin.clone(),
                *prev_src_hash,
                tgt_hash,
                *prev_updated_at,
            );
        }
        if !target_changed {
            return (
                "translated",
                prev_origin.clone(),
                Some(src_hash),
                tgt_hash,
                *prev_updated_at,
            );
        }
    }
    (
        "translated",
        "import".to_string(),
        Some(src_hash),
        tgt_hash,
        now,
    )
}

fn refresh_document_states(
    conn: &Connection,
    project: &ProjectRecord,
    config: &PolyglotConfig,
    target_locales_filter: Option<&HashSet<String>>,
) -> Result<usize, PolyglotError> {
    let source_docs = match load_existing_locale_doc(conn, project.id, &project.source_locale)? {
        Some((_, doc, _)) => doc.read_documents()?,
        None => IndexMap::new(),
    };
    let source_hashes: HashMap<String, i64> = source_docs
        .iter()
        .map(|(rel, d)| {
            (
                rel.clone(),
                fnv1a_hash_lf_normalized_i64(d.content.trim().as_bytes()),
            )
        })
        .collect();
    let now = now_epoch_ms();
    let mut marked_stale = 0usize;

    for loc in config.parsed_locales()? {
        let locale = loc.to_string();
        if locale == project.source_locale {
            continue;
        }
        if let Some(filter) = target_locales_filter
            && !filter.contains(&locale)
        {
            continue;
        }
        let target_docs = match load_existing_locale_doc(conn, project.id, &locale)? {
            Some((_, doc, _)) => doc.read_documents()?,
            None => IndexMap::new(),
        };
        marked_stale += reconcile_locale_document_states(
            conn,
            project.id,
            &locale,
            &source_hashes,
            &target_docs,
            now,
        )?;
    }
    Ok(marked_stale)
}

fn reconcile_locale_document_states(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    source_hashes: &HashMap<String, i64>,
    target_docs: &IndexMap<String, DocumentDocValue>,
    now: i64,
) -> Result<usize, PolyglotError> {
    let mut marked_stale = 0usize;
    for (rel, &src_hash) in source_hashes {
        let Some(tgt_doc) = target_docs.get(rel) else {
            conn.execute(
                "DELETE FROM document_state
                 WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
                params![project_id, locale, rel],
            )?;
            continue;
        };
        let prev: Option<PrevDocStateRow> = conn
            .query_row(
                "SELECT state, origin, source_hash_at_translation, target_hash, updated_at
                 FROM document_state
                 WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
                params![project_id, locale, rel],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?;
        let (new_state, origin, recorded_src_hash, tgt_hash, updated_at) =
            classify_document_state_row(src_hash, &tgt_doc.content, prev.as_ref(), now);
        if new_state == "stale" {
            marked_stale += 1;
        }
        conn.execute(
            "INSERT INTO document_state (
                project_id, locale, rel_path, state, origin,
                source_hash_at_translation, target_hash, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(project_id, locale, rel_path) DO UPDATE SET
                state = excluded.state,
                origin = excluded.origin,
                source_hash_at_translation = excluded.source_hash_at_translation,
                target_hash = excluded.target_hash,
                updated_at = excluded.updated_at",
            params![
                project_id,
                locale,
                rel,
                new_state,
                origin,
                recorded_src_hash,
                tgt_hash,
                updated_at
            ],
        )?;
    }

    // Remove state rows for documents no longer in target_docs or source_hashes.
    let mut existing_stmt =
        conn.prepare("SELECT rel_path FROM document_state WHERE project_id = ?1 AND locale = ?2")?;
    let existing_paths: Vec<String> = existing_stmt
        .query_map(params![project_id, locale], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    for rel in existing_paths {
        if !source_hashes.contains_key(&rel) || !target_docs.contains_key(&rel) {
            conn.execute(
                "DELETE FROM document_state
                 WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
                params![project_id, locale, rel],
            )?;
        }
    }
    Ok(marked_stale)
}
