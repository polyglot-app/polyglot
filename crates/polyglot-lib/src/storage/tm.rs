//! Translation Memory (TM), semantic diffs and atomic entry upserts for token-efficient
//! AI assistant workflows and incremental GUI edits.

use crate::config::{PolyglotConfig, SourceFormat};
use crate::error::PolyglotError;
use crate::ir::MessageEntry;
use crate::parser::parser_for;
use crate::status::{
    ProtectedTermMatcher, exact_plain_text, hash_pattern, is_pattern_effectively_empty,
};
use crate::storage::annotations::AnnotationRecord;
use crate::storage::automerge_doc::{EntryDocValue, source_format_tag};
use crate::storage::search::{
    SearchDocType, delete_search_doc, quote_fts5_literal, upsert_search_doc,
};
use crate::storage::sync::{
    ProjectRecord, compute_entry_metrics, delete_entry_search_docs, load_or_create_locale_doc,
    persist_locale_doc_commit, refresh_translation_states,
};
use crate::storage::{TranslationStore, now_epoch_ms};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Translation lifecycle state stored in `translation_state.state`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TranslationStateKind {
    /// Key exists in the source locale but is absent from the target locale.
    Missing,
    /// Key exists in the target locale but is empty or identical to the source text.
    Untranslated,
    /// Preliminary translation that has not yet been finalized.
    Draft,
    /// Translated entry that matches the current source revision.
    Translated,
    /// Target translation whose source text has changed since it was last translated.
    Stale,
    /// Translation flagged for human review.
    NeedsReview,
    /// Translation explicitly approved during review.
    Approved,
}

impl TranslationStateKind {
    /// Returns the snake_case string representation of this translation state.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Untranslated => "untranslated",
            Self::Draft => "draft",
            Self::Translated => "translated",
            Self::Stale => "stale",
            Self::NeedsReview => "needs_review",
            Self::Approved => "approved",
        }
    }

    /// Parses a translation state from its snake_case string representation.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "missing" => Some(Self::Missing),
            "untranslated" => Some(Self::Untranslated),
            "draft" => Some(Self::Draft),
            "translated" => Some(Self::Translated),
            "stale" => Some(Self::Stale),
            "needs_review" => Some(Self::NeedsReview),
            "approved" => Some(Self::Approved),
            _ => None,
        }
    }
}

/// Origin of a translation update.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TranslationOrigin {
    /// Authored or edited manually by a human translator.
    #[default]
    Human,
    /// Generated or suggested by an AI assistant.
    Ai,
    /// Imported from an external file or localization tool.
    Import,
    /// Seeded automatically during initial project ingestion.
    Seed,
}

impl TranslationOrigin {
    /// Returns the snake_case string representation of this translation origin.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Ai => "ai",
            Self::Import => "import",
            Self::Seed => "seed",
        }
    }

    /// Parses a translation origin from its snake_case string representation.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "human" => Some(Self::Human),
            "ai" => Some(Self::Ai),
            "import" => Some(Self::Import),
            "seed" => Some(Self::Seed),
            _ => None,
        }
    }
}

/// Suggested translation from `tm_segments`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TmSuggestion {
    /// Source-locale text stored in Translation Memory.
    pub source_text: String,
    /// Target-locale translation stored in Translation Memory.
    pub target_text: String,
    /// Whether this suggestion matched the exact source hash rather than a fuzzy query.
    pub exact_match: bool,
    /// Origin label recorded for this TM segment.
    pub origin: String,
    /// Number of times this TM segment has been recorded or reused.
    pub usage_count: i64,
}

/// Single key requiring translation attention in a [`SemanticDiffReport`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SemanticDiffItem {
    /// Message key requiring attention.
    pub key: String,
    /// Current translation lifecycle state of the key.
    pub state: TranslationStateKind,
    /// Current source-locale raw body text.
    pub source_body: String,
    /// Previous source-locale body text when `state` is [`TranslationStateKind::Stale`].
    pub previous_source_body: Option<String>,
    /// Existing target-locale body text, if present.
    pub current_target_body: Option<String>,
    /// Translator comment from the source locale, if present.
    pub source_comment: Option<String>,
    /// Relative path of the source file defining this key, if known.
    pub target_file: Option<String>,
    /// Unresolved review annotations attached to this key.
    pub annotations: Vec<AnnotationRecord>,
    /// Top Translation Memory suggestions for this source text.
    pub tm_suggestions: Vec<TmSuggestion>,
}

/// Token-efficient semantic diff report for one target locale.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SemanticDiffReport {
    /// Project ID in SQLite.
    pub project_id: i64,
    /// Project source locale tag.
    pub source_locale: String,
    /// Target locale tag being compared.
    pub target_locale: String,
    /// Total number of message keys in the source locale.
    pub total_source_keys: usize,
    /// Total number of keys matching the requested state filter before pagination.
    pub total_matching_items: usize,
    /// Count of keys in [`TranslationStateKind::Missing`] state.
    pub missing_count: usize,
    /// Count of keys in [`TranslationStateKind::Untranslated`] state.
    pub untranslated_count: usize,
    /// Count of keys in [`TranslationStateKind::Stale`] state.
    pub stale_count: usize,
    /// Paginated list of matching diff items.
    pub items: Vec<SemanticDiffItem>,
}

/// Single entry update passed to [`TranslationStore::upsert_entries`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EntryUpsert {
    /// Message key to insert or update.
    pub key: String,
    /// Raw `.mf2` or `.ftl` body text for the entry.
    pub body: String,
    /// Optional attributes map for the entry.
    #[serde(default)]
    pub attributes: IndexMap<String, String>,
    /// Optional translator comment for the entry.
    #[serde(default)]
    pub comment: Option<String>,
    /// Optional target file relative path; defaults to the source key's file or primary locale file.
    #[serde(default)]
    pub file: Option<String>,
    /// When `true`, marks this target entry as intentionally identical to the source text
    /// (e.g. a loan word or cognate) for the current source semantic hash.
    #[serde(default)]
    pub approved_identical: bool,
}

/// Summary of reverting translated exact-match protected terms back to their source text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnforceProtectedReport {
    /// Total number of target locale entries (message values and attributes) reverted.
    pub reverted_translations: usize,
    /// Distinct message keys (including `message.attr` keys) that had at least one locale reverted.
    pub affected_messages: usize,
    /// Target locales that were updated on disk.
    pub affected_locales: Vec<String>,
    /// Files written to disk during materialization.
    pub written_files: Vec<PathBuf>,
}

/// Summary of removing stale (target-only) keys that do not exist in the source locale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoveStaleKeysReport {
    /// Number of stale target-only keys (message values and attributes) deleted across target locales.
    pub deleted_keys: usize,
    /// Target locales that were updated on disk.
    pub affected_locales: Vec<String>,
    /// Files written to disk during materialization.
    pub written_files: Vec<PathBuf>,
}

/// Summary of synchronizing target locale keys with the source locale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncTargetKeysReport {
    /// Number of missing keys (message values and attributes) added across target locales.
    pub added_keys: usize,
    /// Number of extraneous target-only keys (message values and attributes) deleted across target locales.
    pub deleted_keys: usize,
    /// Target locales that were updated on disk.
    pub affected_locales: Vec<String>,
    /// Files written to disk during materialization.
    pub written_files: Vec<PathBuf>,
}

struct SourceSyncEntry {
    key: String,
    raw_body: String,
    attributes: IndexMap<String, String>,
    comment: Option<String>,
    has_value: bool,
}

struct TargetSyncEntry {
    id: i64,
    key: String,
    attributes: IndexMap<String, String>,
    file_id: i64,
    has_value: bool,
}

struct SourceProtectedEntry {
    raw_body: String,
    value_hash: u64,
}

struct TargetEntryRow {
    key: String,
    ir_postcard: Option<Vec<u8>>,
    rel_path: Option<String>,
}

impl TranslationStore {
    /// Computes a semantic diff for `target_locale` against the project's source locale,
    /// returning only keys whose state matches `states_filter` (defaults to `missing`,
    /// `untranslated` and `stale`).
    pub fn compute_semantic_diff(
        &self,
        project_id: i64,
        target_locale: &str,
        states_filter: Option<&[TranslationStateKind]>,
        limit: usize,
        offset: usize,
    ) -> Result<SemanticDiffReport, PolyglotError> {
        let project = load_project_by_id(&self.conn, project_id)?;
        let canonical_target = canonicalize_locale_tag(target_locale);
        let allowed: HashSet<TranslationStateKind> = match states_filter {
            Some(list) if !list.is_empty() => list.iter().copied().collect(),
            _ => [
                TranslationStateKind::Missing,
                TranslationStateKind::Untranslated,
                TranslationStateKind::Stale,
            ]
            .into_iter()
            .collect(),
        };

        let source_rows = load_flat_diff_source_entries(
            &self.conn,
            project_id,
            &project.source_locale,
            project.source_format,
        )?;
        let target_map = load_flat_diff_target_entries(
            &self.conn,
            project_id,
            &canonical_target,
            project.source_format,
        )?;

        let protected = self
            .protected_term_matcher_for_project_id(project_id)
            .unwrap_or_default();
        let default_ext = project
            .source_format
            .extensions()
            .first()
            .copied()
            .unwrap_or("mf2");
        let total_source_keys = source_rows.len();
        let mut missing_count = 0usize;
        let mut untranslated_count = 0usize;
        let mut stale_count = 0usize;
        let mut all_matching = Vec::new();

        for src in source_rows {
            let target_entry = target_map.get(&src.key);
            let ts_row: Option<(String, Option<String>)> = self
                .conn
                .query_row(
                    "SELECT state, source_body_at_translation FROM translation_state
                     WHERE project_id = ?1 AND locale = ?2 AND entry_key = ?3",
                    params![project_id, canonical_target, src.key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;

            let is_protected_match = !protected.is_empty()
                && src
                    .plain_text
                    .as_deref()
                    .is_some_and(|text| protected.is_exact_match(text));
            let (state, prev_src_body) = match (target_entry, ts_row) {
                (None, _) => (TranslationStateKind::Missing, None),
                (Some(tgt), Some((st_str, prev_body))) => {
                    let mut st = TranslationStateKind::parse(&st_str)
                        .unwrap_or(TranslationStateKind::Translated);
                    if st == TranslationStateKind::Untranslated
                        && is_protected_match
                        && !tgt.is_empty
                        && tgt.semantic_hash == src.semantic_hash
                    {
                        st = TranslationStateKind::Translated;
                    }
                    let prev = if st == TranslationStateKind::Stale {
                        prev_body
                    } else {
                        None
                    };
                    (st, prev)
                }
                (Some(tgt), None) => {
                    if tgt.is_empty
                        || (tgt.semantic_hash == src.semantic_hash && !is_protected_match)
                    {
                        (TranslationStateKind::Untranslated, None)
                    } else {
                        (TranslationStateKind::Translated, None)
                    }
                }
            };

            match state {
                TranslationStateKind::Missing => missing_count += 1,
                TranslationStateKind::Untranslated => untranslated_count += 1,
                TranslationStateKind::Stale => stale_count += 1,
                _ => {}
            }

            if allowed.contains(&state) {
                let fallback_file = if src.is_flat_file {
                    Some(format!("{canonical_target}.{default_ext}"))
                } else {
                    src.rel_path.clone()
                };
                let target_file = target_entry
                    .and_then(|t| t.rel_path.clone())
                    .or(fallback_file);
                all_matching.push((
                    src.key,
                    state,
                    src.raw_body,
                    src.semantic_hash,
                    prev_src_body,
                    target_entry.map(|t| t.raw_body.clone()),
                    src.comment,
                    target_file,
                ));
            }
        }

        let total_matching_items = all_matching.len();
        let page = all_matching.into_iter().skip(offset).take(limit);
        let mut items = Vec::new();
        for (
            key,
            state,
            src_body,
            src_hash,
            prev_src_body,
            target_body,
            src_comment,
            target_file,
        ) in page
        {
            let annotations =
                self.list_annotations(project_id, Some(&key), Some(&canonical_target), true)?;
            let mut tm_suggestions = self.lookup_tm_exact(
                &project.source_locale,
                &canonical_target,
                project.source_format,
                src_hash,
                3,
            )?;
            if tm_suggestions.is_empty() && src_body.chars().count() >= 3 {
                tm_suggestions = self.lookup_tm_fuzzy(
                    &project.source_locale,
                    &canonical_target,
                    project.source_format,
                    &src_body,
                    3,
                )?;
            }

            items.push(SemanticDiffItem {
                key,
                state,
                source_body: src_body,
                previous_source_body: prev_src_body,
                current_target_body: target_body,
                source_comment: src_comment,
                target_file,
                annotations,
                tm_suggestions,
            });
        }

        Ok(SemanticDiffReport {
            project_id,
            source_locale: project.source_locale,
            target_locale: canonical_target,
            total_source_keys,
            total_matching_items,
            missing_count,
            untranslated_count,
            stale_count,
            items,
        })
    }

    /// Looks up exact Translation Memory matches by canonical `source_hash`.
    pub fn lookup_tm_exact(
        &self,
        source_locale: &str,
        target_locale: &str,
        source_format: SourceFormat,
        source_hash: i64,
        limit: usize,
    ) -> Result<Vec<TmSuggestion>, PolyglotError> {
        let fmt = source_format_tag(source_format);
        let limit_i64 = i64::try_from(limit).unwrap_or(5);
        let mut stmt = self.conn.prepare(
            "SELECT source_text, target_text, origin, usage_count
             FROM tm_segments
             WHERE source_locale = ?1 AND target_locale = ?2
               AND source_format = ?3 AND source_hash = ?4
             ORDER BY usage_count DESC, last_used_at DESC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![source_locale, target_locale, fmt, source_hash, limit_i64],
            |row| {
                Ok(TmSuggestion {
                    source_text: row.get(0)?,
                    target_text: row.get(1)?,
                    exact_match: true,
                    origin: row.get(2)?,
                    usage_count: row.get(3)?,
                })
            },
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Looks up fuzzy Translation Memory suggestions via `tm_segments_fts` (trigram FTS5).
    pub fn lookup_tm_fuzzy(
        &self,
        source_locale: &str,
        target_locale: &str,
        source_format: SourceFormat,
        query: &str,
        limit: usize,
    ) -> Result<Vec<TmSuggestion>, PolyglotError> {
        let trimmed = query.trim();
        if trimmed.chars().count() < 3 || limit == 0 {
            return Ok(Vec::new());
        }
        let fmt = source_format_tag(source_format);
        let fts_query = quote_fts5_literal(trimmed);
        let limit_i64 = i64::try_from(limit).unwrap_or(5);
        let mut stmt = self.conn.prepare(
            "SELECT t.source_text, t.target_text, t.origin, t.usage_count
             FROM tm_segments_fts
             JOIN tm_segments t ON t.id = tm_segments_fts.rowid
             WHERE tm_segments_fts MATCH ?1
               AND t.source_locale = ?2
               AND t.target_locale = ?3
               AND t.source_format = ?4
             ORDER BY bm25(tm_segments_fts) ASC, t.usage_count DESC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![fts_query, source_locale, target_locale, fmt, limit_i64],
            |row| {
                Ok(TmSuggestion {
                    source_text: row.get(0)?,
                    target_text: row.get(1)?,
                    exact_match: false,
                    origin: row.get(2)?,
                    usage_count: row.get(3)?,
                })
            },
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Atomically upserts one or more translation entries into the locale's Automerge document,
    /// parses each entry incrementally into `entries.ir_postcard`, updates `translation_state`,
    /// `tm_segments` and `search_documents`, and write-through materializes affected `.mf2`/`.ftl`
    /// files on disk.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_entries(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        updates: &[EntryUpsert],
        origin: TranslationOrigin,
        author_label: Option<&str>,
        commit_message: Option<&str>,
    ) -> Result<Vec<PathBuf>, PolyglotError> {
        if updates.is_empty() {
            return Ok(Vec::new());
        }
        let project = self.sync_project_config(project_root, config)?;
        let validated_locale = crate::path_sandbox::validate_locale_segment(locale)?;
        let canonical_locale = canonicalize_locale_tag(&validated_locale);
        let locale = canonical_locale.as_str();
        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;

        let mut prepared = Vec::with_capacity(updates.len());
        for u in updates {
            let rel_path = resolve_target_rel_path(&self.conn, &project, locale, u)?;
            let file_id =
                ensure_target_source_file(&self.conn, &project, locale, &rel_path, &u.key)?;
            let effective_comment = match &u.comment {
                Some(c) if c.trim().is_empty() => None,
                Some(c) => Some(c.clone()),
                None => self
                    .conn
                    .query_row(
                        "SELECT comment FROM entries
                         WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                        params![project.id, locale, u.key],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()?
                    .flatten(),
            };
            let approved_hash = if u.approved_identical && locale != project.source_locale {
                self.conn
                    .query_row(
                        "SELECT semantic_hash FROM entries
                         WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                        params![project.id, project.source_locale, u.key],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()?
            } else {
                None
            };
            let doc_val = EntryDocValue {
                file: rel_path.clone(),
                body: u.body.clone(),
                attributes: u.attributes.clone(),
                comment: effective_comment.clone(),
                approved_identical_source_hash: approved_hash,
            };
            locale_doc.upsert_message(&u.key, &doc_val)?;
            prepared.push((file_id, rel_path, u, effective_comment, approved_hash));
        }

        let default_msg = format!("Update {} key(s) in {locale}", updates.len());
        let msg = commit_message.unwrap_or(&default_msg);
        let author_person_id = if origin == TranslationOrigin::Human {
            Some(self.local_person.id.as_str())
        } else {
            None
        };
        let label = author_label.unwrap_or(self.local_person.display_name.as_str());
        let change_hash = persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            author_person_id,
            Some(label),
            Some(msg),
        )?;

        let now = now_epoch_ms();
        let parser = parser_for(project.source_format);
        for (file_id, rel_path, u, effective_comment, approved_hash) in prepared {
            let synthetic_src = format_single_entry_for_parse(project.source_format, u);
            let synthetic_path = PathBuf::from(&rel_path);
            let parsed = parser.parse_file(&synthetic_src, &synthetic_path, locale);
            let msg_entry = parsed.messages.get(&u.key);
            let (semantic_hash, preview, is_empty) =
                compute_entry_metrics(msg_entry.and_then(|m| m.value.as_ref()), &u.body);
            let ir_postcard = msg_entry.and_then(|m| postcard::to_allocvec(m).ok());
            let attrs_json = serde_json::to_string(&u.attributes)?;
            let diags_json = serde_json::to_string(&parsed.diagnostics)?;

            self.conn.execute(
                "INSERT INTO entries (
                    project_id, locale, entry_kind, entry_key, file_id,
                    raw_body, attributes_json, comment, semantic_hash, preview,
                    is_empty, approved_identical_source_hash, ir_postcard, diagnostics_json,
                    last_change_hash, updated_at
                 ) VALUES (?1, ?2, 'message', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(project_id, locale, entry_kind, entry_key) DO UPDATE SET
                    file_id = excluded.file_id,
                    raw_body = excluded.raw_body,
                    attributes_json = excluded.attributes_json,
                    comment = excluded.comment,
                    semantic_hash = excluded.semantic_hash,
                    preview = excluded.preview,
                    is_empty = excluded.is_empty,
                    approved_identical_source_hash = excluded.approved_identical_source_hash,
                    ir_postcard = excluded.ir_postcard,
                    diagnostics_json = excluded.diagnostics_json,
                    last_change_hash = excluded.last_change_hash,
                    updated_at = excluded.updated_at",
                params![
                    project.id,
                    locale,
                    u.key,
                    file_id,
                    u.body,
                    attrs_json,
                    effective_comment,
                    semantic_hash,
                    preview,
                    i64::from(is_empty),
                    approved_hash,
                    ir_postcard,
                    diags_json,
                    change_hash,
                    now
                ],
            )?;

            let entry_id: i64 = self.conn.query_row(
                "SELECT id FROM entries
                 WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                params![project.id, locale, u.key],
                |row| row.get(0),
            )?;
            upsert_search_doc(
                &self.conn,
                project.id,
                locale,
                SearchDocType::Message,
                &u.key,
                &format!("entry:{entry_id}"),
                &u.body,
            )?;
            if let Some(c) = &effective_comment {
                upsert_search_doc(
                    &self.conn,
                    project.id,
                    locale,
                    SearchDocType::Comment,
                    &u.key,
                    &format!("comment:{entry_id}"),
                    c,
                )?;
            } else {
                delete_search_doc(
                    &self.conn,
                    project.id,
                    SearchDocType::Comment,
                    &format!("comment:{entry_id}"),
                )?;
            }
        }

        let mut changed = HashSet::new();
        changed.insert(locale.to_string());
        let filter = if locale == project.source_locale {
            None
        } else {
            Some(&changed)
        };
        refresh_translation_states(&self.conn, &project, filter)?;

        // Update origin on explicitly upserted target keys
        if locale != project.source_locale {
            for u in updates {
                self.conn.execute(
                    "UPDATE translation_state SET origin = ?1
                     WHERE project_id = ?2 AND locale = ?3 AND entry_key = ?4",
                    params![origin.as_str(), project.id, locale, u.key],
                )?;
            }
        }

        // Write-through materialize the modified locale to disk
        let mat = self.materialize_project_to_disk(project_root, config, Some(locale))?;
        Ok(mat.files_written)
    }

    /// Marks or unmarks a target-locale message entry as intentionally identical to the source
    /// text (e.g. loan words or cognates such as `"Services"` in French), binding the approval
    /// to the current source semantic hash in both the Automerge document and SQLite.
    pub fn set_entry_approved_identical(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        entry_key: &str,
        approved: bool,
        author_label: Option<&str>,
    ) -> Result<(), PolyglotError> {
        let project = self.sync_project_config(project_root, config)?;
        let validated_locale = crate::path_sandbox::validate_locale_segment(locale)?;
        let canonical_locale = canonicalize_locale_tag(&validated_locale);
        let locale = canonical_locale.as_str();
        if locale == project.source_locale {
            return Err(PolyglotError::Storage(format!(
                "cannot mark source locale '{locale}' entry '{entry_key}' as approved identical"
            )));
        }

        let base_key = entry_key.split('.').next().unwrap_or(entry_key);
        let approved_hash = if approved {
            let src_hash: Option<i64> = self
                .conn
                .query_row(
                    "SELECT semantic_hash FROM entries
                     WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                    params![project.id, project.source_locale, base_key],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(h) = src_hash else {
                return Err(PolyglotError::Storage(format!(
                    "source entry '{base_key}' not found in locale '{}'",
                    project.source_locale
                )));
            };
            Some(h)
        } else {
            None
        };

        let (doc_row_id, mut locale_doc, change_count) =
            load_or_create_locale_doc(&self.conn, project.id, locale, project.source_format)?;
        let messages = locale_doc.read_messages()?;
        let Some(mut doc_val) = messages.get(base_key).cloned() else {
            return Err(PolyglotError::Storage(format!(
                "target entry '{base_key}' not found in locale '{locale}'"
            )));
        };
        doc_val.approved_identical_source_hash = approved_hash;
        locale_doc.upsert_message(base_key, &doc_val)?;

        let msg = if approved {
            format!("Accept identical translation '{base_key}' in {locale}")
        } else {
            format!("Mark '{base_key}' as untranslated in {locale}")
        };
        let label = author_label.unwrap_or(self.local_person.display_name.as_str());
        let change_hash = persist_locale_doc_commit(
            &self.conn,
            doc_row_id,
            &mut locale_doc,
            change_count,
            Some(self.local_person.id.as_str()),
            Some(label),
            Some(&msg),
        )?;

        self.conn.execute(
            "UPDATE entries
             SET approved_identical_source_hash = ?1, last_change_hash = ?2, updated_at = ?3
             WHERE project_id = ?4 AND locale = ?5 AND entry_kind = 'message' AND entry_key = ?6",
            params![
                approved_hash,
                change_hash,
                now_epoch_ms(),
                project.id,
                locale,
                base_key
            ],
        )?;

        let mut changed = HashSet::new();
        changed.insert(locale.to_string());
        refresh_translation_states(&self.conn, &project, Some(&changed))?;
        Ok(())
    }

    /// Returns all `(locale_lowercase, entry_key) -> source_semantic_hash` pairs that have been
    /// explicitly accepted as intentionally identical to the source text for `project_root`.
    pub fn list_approved_identical(
        &self,
        project_root: &Path,
    ) -> Result<HashMap<(String, String), u64>, PolyglotError> {
        let root_str = crate::storage::sync::canonicalize_project_root(project_root);
        let project_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE canonical_root = ?1",
                params![root_str],
                |row| row.get(0),
            )
            .optional()?;
        let Some(project_id) = project_id else {
            return Ok(HashMap::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT locale, entry_key, approved_identical_source_hash
             FROM entries
             WHERE project_id = ?1 AND entry_kind = 'message'
               AND approved_identical_source_hash IS NOT NULL",
        )?;
        let rows = stmt.query_map(params![project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = HashMap::new();
        for r in rows {
            let (locale, key, hash) = r?;
            out.insert((locale.to_ascii_lowercase(), key), hash as u64);
        }
        Ok(out)
    }

    /// Returns all `(locale_lowercase, entry_key)` pairs currently marked `'stale'` in
    /// `translation_state` for `project_root` (using the partial stale index for fast O(k) reads).
    pub fn list_stale_entries(
        &self,
        project_root: &Path,
    ) -> Result<HashSet<(String, String)>, PolyglotError> {
        let root_str = crate::storage::sync::canonicalize_project_root(project_root);
        let project_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM projects WHERE canonical_root = ?1",
                params![root_str],
                |row| row.get(0),
            )
            .optional()?;
        let Some(project_id) = project_id else {
            return Ok(HashSet::new());
        };
        let mut stmt = self.conn.prepare(
            "SELECT locale, entry_key
             FROM translation_state
             WHERE project_id = ?1 AND state = 'stale'",
        )?;
        let rows = stmt.query_map(params![project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = HashSet::new();
        for r in rows {
            let (locale, key) = r?;
            out.insert((locale.to_ascii_lowercase(), key));
        }
        Ok(out)
    }

    /// Marks a stale target-locale entry as up to date with the current source semantic hash
    /// (for minor source edits such as typo or punctuation fixes that do not require changing
    /// the target translation).
    pub fn mark_entry_up_to_date(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
        locale: &str,
        entry_key: &str,
    ) -> Result<(), PolyglotError> {
        let project = self.sync_project_config(project_root, config)?;
        let validated_locale = crate::path_sandbox::validate_locale_segment(locale)?;
        let canonical_locale = canonicalize_locale_tag(&validated_locale);
        let locale = canonical_locale.as_str();
        if locale == project.source_locale {
            return Err(PolyglotError::Storage(format!(
                "cannot mark source locale '{locale}' entry '{entry_key}' as up to date"
            )));
        }
        let base_key = entry_key.split('.').next().unwrap_or(entry_key);
        let src: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT semantic_hash, raw_body FROM entries
                 WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message' AND entry_key = ?3",
                params![project.id, project.source_locale, base_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((src_hash, src_body)) = src else {
            return Err(PolyglotError::Storage(format!(
                "source entry '{base_key}' not found in locale '{}'",
                project.source_locale
            )));
        };
        self.conn.execute(
            "UPDATE translation_state
             SET state = 'translated',
                 source_hash_at_translation = ?1,
                 source_body_at_translation = ?2,
                 updated_at = ?3
             WHERE project_id = ?4 AND locale = ?5 AND entry_key = ?6 AND state = 'stale'",
            params![
                src_hash,
                src_body,
                now_epoch_ms(),
                project.id,
                locale,
                base_key
            ],
        )?;
        Ok(())
    }

    /// Reverts existing target locale translations back to the verbatim source text for all
    /// messages (and attributes) whose entire source value exactly matches an active Protected
    /// Term.
    ///
    /// Missing keys and missing attributes are intentionally left untouched. Existing comments
    /// and non-protected attributes on affected messages are preserved.
    pub fn enforce_protected_terms(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<EnforceProtectedReport, PolyglotError> {
        self.sync_project_from_disk(project_root, config)?;
        let project = self.sync_project_config(project_root, config)?;
        let protected = self.protected_term_matcher_for_project_id(project.id)?;
        if protected.is_empty() {
            return Ok(EnforceProtectedReport::default());
        }

        let source_protected = collect_source_protected_entries(
            &self.conn,
            project.id,
            &project.source_locale,
            &protected,
        )?;
        if source_protected.is_empty() {
            return Ok(EnforceProtectedReport::default());
        }

        let target_locales =
            list_project_target_locales(&self.conn, project.id, &project.source_locale)?;
        let mut report = EnforceProtectedReport::default();
        let mut affected_keys: HashSet<String> = HashSet::new();

        for locale in target_locales {
            let (updates, reverted_in_locale) = build_enforce_updates_for_locale(
                &self.conn,
                project.id,
                &locale,
                &source_protected,
                &mut affected_keys,
            )?;
            if updates.is_empty() {
                continue;
            }
            let written = self.upsert_entries(
                project_root,
                config,
                &locale,
                &updates,
                TranslationOrigin::Human,
                None,
                Some("Enforce protected terms"),
            )?;
            report.reverted_translations += reverted_in_locale;
            report.affected_locales.push(locale);
            report.written_files.extend(written);
        }

        report.affected_messages = affected_keys.len();
        Ok(report)
    }

    /// Synchronizes all target locales with the source locale by adding any missing keys
    /// (seeded from the source text) and removing any extraneous target-only keys that no
    /// longer exist in the source locale.
    pub fn sync_target_keys(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<SyncTargetKeysReport, PolyglotError> {
        self.sync_project_from_disk(project_root, config)?;
        let project = self.sync_project_config(project_root, config)?;

        let source_entries =
            collect_source_sync_entries(&self.conn, project.id, &project.source_locale)?;
        let source_map: HashMap<&str, &SourceSyncEntry> =
            source_entries.iter().map(|e| (e.key.as_str(), e)).collect();

        let mut target_locales: BTreeSet<String> = config
            .project
            .locales
            .iter()
            .filter(|loc| loc.as_str() != project.source_locale)
            .cloned()
            .collect();
        target_locales.extend(list_project_target_locales(
            &self.conn,
            project.id,
            &project.source_locale,
        )?);

        let mut report = SyncTargetKeysReport::default();

        for locale in target_locales {
            let target_entries = collect_target_sync_entries(&self.conn, project.id, &locale)?;
            let plan = plan_locale_key_sync(&source_entries, &source_map, &target_entries, true);
            if plan.upserts.is_empty() && plan.deletes.is_empty() {
                continue;
            }

            if !plan.deletes.is_empty() {
                delete_locale_messages(
                    &self.conn,
                    &project,
                    &locale,
                    &plan.deletes,
                    &self.local_person.id,
                    &self.local_person.display_name,
                )?;
            }

            let written = if !plan.upserts.is_empty() {
                self.upsert_entries(
                    project_root,
                    config,
                    &locale,
                    &plan.upserts,
                    TranslationOrigin::Human,
                    None,
                    Some("Sync missing keys"),
                )?
            } else {
                self.materialize_project_to_disk(project_root, config, Some(&locale))?
                    .files_written
            };

            report.added_keys += plan.added_keys;
            report.deleted_keys += plan.deleted_keys;
            report.affected_locales.push(locale);
            report.written_files.extend(written);
        }

        Ok(report)
    }

    /// Removes stale target-only keys (and attributes) that do not exist in the source locale,
    /// leaving missing keys untouched.
    pub fn remove_stale_keys(
        &mut self,
        project_root: &Path,
        config: &PolyglotConfig,
    ) -> Result<RemoveStaleKeysReport, PolyglotError> {
        self.sync_project_from_disk(project_root, config)?;
        let project = self.sync_project_config(project_root, config)?;

        let source_entries =
            collect_source_sync_entries(&self.conn, project.id, &project.source_locale)?;
        let source_map: HashMap<&str, &SourceSyncEntry> =
            source_entries.iter().map(|e| (e.key.as_str(), e)).collect();

        let target_locales =
            list_project_target_locales(&self.conn, project.id, &project.source_locale)?;
        let mut report = RemoveStaleKeysReport::default();

        for locale in target_locales {
            let target_entries = collect_target_sync_entries(&self.conn, project.id, &locale)?;
            let plan = plan_locale_key_sync(&source_entries, &source_map, &target_entries, false);
            if plan.upserts.is_empty() && plan.deletes.is_empty() {
                continue;
            }

            if !plan.deletes.is_empty() {
                delete_locale_messages(
                    &self.conn,
                    &project,
                    &locale,
                    &plan.deletes,
                    &self.local_person.id,
                    &self.local_person.display_name,
                )?;
            }

            let written = if !plan.upserts.is_empty() {
                self.upsert_entries(
                    project_root,
                    config,
                    &locale,
                    &plan.upserts,
                    TranslationOrigin::Human,
                    None,
                    Some("Remove stale keys"),
                )?
            } else {
                self.materialize_project_to_disk(project_root, config, Some(&locale))?
                    .files_written
            };

            report.deleted_keys += plan.deleted_keys;
            report.affected_locales.push(locale);
            report.written_files.extend(written);
        }

        Ok(report)
    }
}

fn load_project_by_id(conn: &Connection, project_id: i64) -> Result<ProjectRecord, PolyglotError> {
    let row = conn.query_row(
        "SELECT id, canonical_root, name, source_format, source_locale, source_dir,
                strict, ir_schema_version, created_at, updated_at
         FROM projects WHERE id = ?1",
        params![project_id],
        |row| {
            let fmt: String = row.get(3)?;
            Ok(ProjectRecord {
                id: row.get(0)?,
                canonical_root: row.get(1)?,
                name: row.get(2)?,
                source_format: crate::storage::automerge_doc::parse_source_format_tag(&fmt),
                source_locale: row.get(4)?,
                source_dir: row.get(5)?,
                strict: row.get::<_, i64>(6)? != 0,
                ir_schema_version: row.get(7)?,
                created_at: row.get(8)?,
                updated_at: row.get(9)?,
            })
        },
    )?;
    Ok(row)
}

fn canonicalize_locale_tag(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .parse::<unic_langid::LanguageIdentifier>()
        .map(|id| id.to_string())
        .unwrap_or_else(|_| trimmed.to_string())
}

struct FlatDiffSourceEntry {
    key: String,
    raw_body: String,
    semantic_hash: i64,
    plain_text: Option<String>,
    comment: Option<String>,
    rel_path: Option<String>,
    is_flat_file: bool,
}

struct FlatDiffTargetEntry {
    raw_body: String,
    semantic_hash: i64,
    is_empty: bool,
    rel_path: Option<String>,
}

fn load_flat_diff_source_entries(
    conn: &Connection,
    project_id: i64,
    source_locale: &str,
    source_format: SourceFormat,
) -> Result<Vec<FlatDiffSourceEntry>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT e.entry_key, e.raw_body, e.attributes_json, e.semantic_hash, e.comment,
                e.ir_postcard, sf.rel_path, sf.is_flat_file
         FROM entries e
         LEFT JOIN source_files sf ON sf.id = e.file_id
         WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_kind = 'message'
         ORDER BY e.id ASC",
    )?;
    let rows = stmt.query_map(params![project_id, source_locale], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<Vec<u8>>>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<i64>>(7)?.unwrap_or(0) != 0,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (key, raw_body, _attrs_json, semantic_hash, comment, ir_bytes, rel_path, is_flat_file) =
            row?;
        let msg: Option<MessageEntry> = ir_bytes
            .as_deref()
            .and_then(|b| postcard::from_bytes(b).ok());
        let plain_text = msg
            .as_ref()
            .and_then(|m| m.value.as_ref())
            .and_then(exact_plain_text)
            .or_else(|| Some(raw_body.trim().to_string()));
        out.push(FlatDiffSourceEntry {
            key,
            raw_body,
            semantic_hash,
            plain_text,
            comment,
            rel_path,
            is_flat_file,
        });
    }
    let _ = source_format;
    Ok(out)
}

fn load_flat_diff_target_entries(
    conn: &Connection,
    project_id: i64,
    target_locale: &str,
    _source_format: SourceFormat,
) -> Result<HashMap<String, FlatDiffTargetEntry>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT e.entry_key, e.raw_body, e.semantic_hash, e.is_empty, sf.rel_path
         FROM entries e
         LEFT JOIN source_files sf ON sf.id = e.file_id
         WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_kind = 'message'",
    )?;
    let rows = stmt.query_map(params![project_id, target_locale], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)? != 0,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;

    let mut out = HashMap::new();
    for row in rows {
        let (key, raw_body, semantic_hash, is_empty, rel_path) = row?;
        out.insert(
            key,
            FlatDiffTargetEntry {
                raw_body,
                semantic_hash,
                is_empty,
                rel_path,
            },
        );
    }
    Ok(out)
}

fn resolve_target_rel_path(
    conn: &Connection,
    project: &ProjectRecord,
    locale: &str,
    u: &EntryUpsert,
) -> Result<String, PolyglotError> {
    if let Some(explicit) = &u.file
        && !explicit.trim().is_empty()
    {
        let clean = crate::path_sandbox::validate_relative_path(explicit)?;
        let allowed_exts = project.source_format.extensions();
        let ext = clean.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !allowed_exts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(ext))
        {
            return Err(PolyglotError::Storage(format!(
                "invalid source file extension for '{}' (expected .{})",
                explicit.trim(),
                allowed_exts.join(", .")
            )));
        }
        return Ok(clean.to_string_lossy().replace('\\', "/"));
    }
    let existing_in_locale: Option<String> = conn
        .query_row(
            "SELECT sf.rel_path FROM entries e
             JOIN source_files sf ON sf.id = e.file_id
             WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_key = ?3",
            params![project.id, locale, u.key],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(rel) = existing_in_locale {
        return Ok(rel);
    }
    let from_source: Option<(String, i64)> = conn
        .query_row(
            "SELECT sf.rel_path, sf.is_flat_file FROM entries e
             JOIN source_files sf ON sf.id = e.file_id
             WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_key = ?3",
            params![project.id, project.source_locale, u.key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((src_rel, is_flat)) = from_source {
        if is_flat != 0 {
            let ext = project
                .source_format
                .extensions()
                .first()
                .copied()
                .unwrap_or("mf2");
            return Ok(format!("{locale}.{ext}"));
        }
        return Ok(src_rel);
    }
    let ext = project
        .source_format
        .extensions()
        .first()
        .copied()
        .unwrap_or("mf2");
    Ok(format!("messages.{ext}"))
}

fn ensure_target_source_file(
    conn: &Connection,
    project: &ProjectRecord,
    locale: &str,
    rel_path: &str,
    entry_key: &str,
) -> Result<i64, PolyglotError> {
    let existing: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, entry_order_json FROM source_files
             WHERE project_id = ?1 AND locale = ?2 AND rel_path = ?3",
            params![project.id, locale, rel_path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    let now = now_epoch_ms();
    if let Some((id, order_json)) = existing {
        let mut order: Vec<String> = serde_json::from_str(&order_json).unwrap_or_default();
        if !order.iter().any(|k| k == entry_key) {
            order.push(entry_key.to_string());
            let updated_json = serde_json::to_string(&order)?;
            conn.execute(
                "UPDATE source_files SET entry_order_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![updated_json, now, id],
            )?;
        }
        return Ok(id);
    }

    let ext = project
        .source_format
        .extensions()
        .first()
        .copied()
        .unwrap_or("mf2");
    let is_flat = i64::from(rel_path == format!("{locale}.{ext}"));
    let order_json = serde_json::to_string(&vec![entry_key.to_string()])?;
    conn.execute(
        "INSERT INTO source_files (
            project_id, locale, rel_path, is_flat_file,
            resource_comments_json, entry_order_json, updated_at
         ) VALUES (?1, ?2, ?3, ?4, '[]', ?5, ?6)",
        params![project.id, locale, rel_path, is_flat, order_json, now],
    )?;
    Ok(conn.last_insert_rowid())
}

fn format_single_entry_for_parse(format: SourceFormat, u: &EntryUpsert) -> String {
    let mut out = String::new();
    if let Some(c) = &u.comment
        && !c.trim().is_empty()
    {
        for line in c.lines() {
            out.push_str("# ");
            out.push_str(line.trim());
            out.push('\n');
        }
    }
    if u.body.contains('\n') {
        out.push_str(&u.key);
        out.push_str(" =\n");
        for line in u.body.lines() {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
    } else if u.body.is_empty() && format == SourceFormat::IcuV2 {
        out.push_str(&u.key);
        out.push_str(" = {{}}\n");
    } else {
        out.push_str(&u.key);
        out.push_str(" = ");
        out.push_str(&u.body);
        out.push('\n');
    }
    out
}

fn collect_source_protected_entries(
    conn: &Connection,
    project_id: i64,
    source_locale: &str,
    protected: &ProtectedTermMatcher,
) -> Result<HashMap<String, SourceProtectedEntry>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT entry_key, raw_body, ir_postcard
         FROM entries
         WHERE project_id = ?1 AND locale = ?2 AND entry_kind = 'message'",
    )?;
    let rows = stmt.query_map(params![project_id, source_locale], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<Vec<u8>>>(2)?,
        ))
    })?;

    let mut map = HashMap::new();
    for row in rows {
        let (key, raw_body, ir_bytes) = row?;
        let Some(entry) = extract_source_protected_entry(raw_body, ir_bytes.as_deref(), protected)
        else {
            continue;
        };
        map.insert(key, entry);
    }
    Ok(map)
}

fn extract_source_protected_entry(
    raw_body: String,
    ir_bytes: Option<&[u8]>,
    protected: &ProtectedTermMatcher,
) -> Option<SourceProtectedEntry> {
    let msg: MessageEntry = ir_bytes.and_then(|b| postcard::from_bytes(b).ok())?;
    let val = msg.value.as_ref()?;
    let text = exact_plain_text(val)?;
    let value_hash = protected.is_exact_match(&text).then(|| hash_pattern(val))?;

    Some(SourceProtectedEntry {
        raw_body,
        value_hash,
    })
}

fn list_project_target_locales(
    conn: &Connection,
    project_id: i64,
    source_locale: &str,
) -> Result<Vec<String>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT locale FROM entries
         WHERE project_id = ?1 AND locale != ?2 AND entry_kind = 'message'
         ORDER BY locale ASC",
    )?;
    let rows = stmt.query_map(params![project_id, source_locale], |row| row.get(0))?;
    let mut locales = Vec::new();
    for row in rows {
        locales.push(row?);
    }
    Ok(locales)
}

fn build_enforce_updates_for_locale(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    source_protected: &HashMap<String, SourceProtectedEntry>,
    affected_keys: &mut HashSet<String>,
) -> Result<(Vec<EntryUpsert>, usize), PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT e.entry_key, e.ir_postcard, sf.rel_path
         FROM entries e
         LEFT JOIN source_files sf ON sf.id = e.file_id
         WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_kind = 'message'",
    )?;
    let rows = stmt.query_map(params![project_id, locale], |row| {
        Ok(TargetEntryRow {
            key: row.get(0)?,
            ir_postcard: row.get(1)?,
            rel_path: row.get(2)?,
        })
    })?;

    let mut updates = Vec::new();
    let mut reverted = 0usize;
    for row in rows {
        let target = row?;
        let Some(src) = source_protected.get(&target.key) else {
            continue;
        };
        if let Some((upsert, count)) = build_enforce_entry_upsert(&target, src, affected_keys) {
            updates.push(upsert);
            reverted += count;
        }
    }
    Ok((updates, reverted))
}

fn build_enforce_entry_upsert(
    target: &TargetEntryRow,
    src: &SourceProtectedEntry,
    affected_keys: &mut HashSet<String>,
) -> Option<(EntryUpsert, usize)> {
    let trg_msg: Option<MessageEntry> = target
        .ir_postcard
        .as_deref()
        .and_then(|b| postcard::from_bytes(b).ok());

    let trg_val = trg_msg.as_ref().and_then(|m| m.value.as_ref())?;
    if !is_pattern_effectively_empty(trg_val) && hash_pattern(trg_val) == src.value_hash {
        return None;
    }

    affected_keys.insert(target.key.clone());
    Some((
        EntryUpsert {
            key: target.key.clone(),
            body: src.raw_body.clone(),
            attributes: IndexMap::new(),
            comment: None,
            file: target.rel_path.clone(),
            approved_identical: false,
        },
        1,
    ))
}

struct LocaleKeySyncPlan {
    upserts: Vec<EntryUpsert>,
    deletes: Vec<(i64, String, i64)>,
    added_keys: usize,
    deleted_keys: usize,
}

fn entry_has_value(ir_bytes: Option<&[u8]>, raw_body: &str) -> bool {
    ir_bytes
        .and_then(|b| postcard::from_bytes::<MessageEntry>(b).ok())
        .map(|m| m.value.is_some())
        .unwrap_or_else(|| !raw_body.is_empty())
}

fn collect_source_sync_entries(
    conn: &Connection,
    project_id: i64,
    source_locale: &str,
) -> Result<Vec<SourceSyncEntry>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT e.entry_key, e.raw_body, e.attributes_json, e.comment, e.ir_postcard
         FROM entries e
         LEFT JOIN source_files sf ON sf.id = e.file_id
         WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_kind = 'message'
         ORDER BY sf.rel_path ASC, e.id ASC",
    )?;
    let rows = stmt.query_map(params![project_id, source_locale], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<Vec<u8>>>(4)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (key, raw_body, attrs_json, comment, ir_bytes) = row?;
        let attributes: IndexMap<String, String> =
            serde_json::from_str(&attrs_json).unwrap_or_default();
        let has_value = entry_has_value(ir_bytes.as_deref(), &raw_body);
        out.push(SourceSyncEntry {
            key,
            raw_body,
            attributes,
            comment,
            has_value,
        });
    }
    Ok(out)
}

fn collect_target_sync_entries(
    conn: &Connection,
    project_id: i64,
    locale: &str,
) -> Result<Vec<TargetSyncEntry>, PolyglotError> {
    let mut stmt = conn.prepare(
        "SELECT e.id, e.entry_key, e.raw_body, e.attributes_json, e.file_id, e.ir_postcard
         FROM entries e
         WHERE e.project_id = ?1 AND e.locale = ?2 AND e.entry_kind = 'message'
         ORDER BY e.id ASC",
    )?;
    let rows = stmt.query_map(params![project_id, locale], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, Option<Vec<u8>>>(5)?,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (id, key, raw_body, attrs_json, file_id, ir_bytes) = row?;
        let attributes: IndexMap<String, String> =
            serde_json::from_str(&attrs_json).unwrap_or_default();
        let has_value = entry_has_value(ir_bytes.as_deref(), &raw_body);
        out.push(TargetSyncEntry {
            id,
            key,
            attributes,
            file_id,
            has_value,
        });
    }
    Ok(out)
}

fn plan_locale_key_sync(
    source_entries: &[SourceSyncEntry],
    source_map: &HashMap<&str, &SourceSyncEntry>,
    target_entries: &[TargetSyncEntry],
    include_missing: bool,
) -> LocaleKeySyncPlan {
    let target_map: HashMap<&str, &TargetSyncEntry> =
        target_entries.iter().map(|e| (e.key.as_str(), e)).collect();

    let mut upserts = Vec::new();
    let mut added_keys = 0usize;
    let mut deleted_keys = 0usize;

    for src in source_entries {
        if !target_map.contains_key(src.key.as_str()) && include_missing {
            added_keys += usize::from(src.has_value) + src.attributes.len();
            upserts.push(EntryUpsert {
                key: src.key.clone(),
                body: src.raw_body.clone(),
                attributes: src.attributes.clone(),
                comment: src.comment.clone(),
                file: None,
                approved_identical: false,
            });
        }
    }

    let mut deletes = Vec::new();
    for trg in target_entries {
        if !source_map.contains_key(trg.key.as_str()) {
            deleted_keys += usize::from(trg.has_value) + trg.attributes.len();
            deletes.push((trg.id, trg.key.clone(), trg.file_id));
        }
    }

    LocaleKeySyncPlan {
        upserts,
        deletes,
        added_keys,
        deleted_keys,
    }
}

fn delete_locale_messages(
    conn: &Connection,
    project: &ProjectRecord,
    locale: &str,
    deletes: &[(i64, String, i64)],
    author_person_id: &str,
    author_label: &str,
) -> Result<(), PolyglotError> {
    let (doc_row_id, mut locale_doc, change_count) =
        load_or_create_locale_doc(conn, project.id, locale, project.source_format)?;

    let mut deleted_by_file: HashMap<i64, HashSet<&str>> = HashMap::new();
    for (entry_id, key, file_id) in deletes {
        locale_doc.delete_message(key)?;
        delete_entry_search_docs(conn, project.id, *entry_id)?;
        conn.execute("DELETE FROM entries WHERE id = ?1", params![entry_id])?;
        deleted_by_file
            .entry(*file_id)
            .or_default()
            .insert(key.as_str());
    }

    let now = now_epoch_ms();
    for (file_id, removed_keys) in deleted_by_file {
        let order_json: Option<String> = conn
            .query_row(
                "SELECT entry_order_json FROM source_files WHERE id = ?1",
                params![file_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(json) = order_json {
            let mut order: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
            order.retain(|k| !removed_keys.contains(k.as_str()));
            let updated_json = serde_json::to_string(&order)?;
            conn.execute(
                "UPDATE source_files SET entry_order_json = ?1, updated_at = ?2 WHERE id = ?3",
                params![updated_json, now, file_id],
            )?;
        }
    }

    let msg = format!("Remove {} extraneous key(s) in {locale}", deletes.len());
    persist_locale_doc_commit(
        conn,
        doc_row_id,
        &mut locale_doc,
        change_count,
        Some(author_person_id),
        Some(author_label),
        Some(&msg),
    )?;
    let mut filter = HashSet::with_capacity(1);
    filter.insert(locale.to_string());
    refresh_translation_states(conn, project, Some(&filter))?;
    Ok(())
}
