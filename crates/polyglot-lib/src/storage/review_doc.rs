//! Per-(project, locale) Review Automerge document (`ReviewDoc`) holding translator notes
//! (`message_notes`, `document_notes`) and per-entry review approval state (`reviews`).
//!
//! Separating `ReviewDoc` from `LocaleDoc` gives a clean document-level authorization boundary
//! (Reviewers can write `ReviewDoc` without write access to `LocaleDoc`) and allows translation
//! approval states to synchronize across peers.

use crate::error::PolyglotError;
use crate::storage::automerge_doc::{
    COMPACTION_THRESHOLD, DocumentNoteDocValue, IncrementalCommit, MessageNoteDocValue,
    encode_heads,
};
use crate::storage::tm::TranslationStateKind;
use crate::storage::{TranslationStore, now_epoch_ms};
use automerge::sync::SyncDoc;
use automerge::transaction::{CommitOptions, Transactable};
use automerge::{
    ActorId, AutoCommit, ChangeHash, ObjId, ObjType, ROOT, ReadDoc, ScalarValue, Value,
};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// Canonical Automerge schema version for [`ReviewDoc`].
pub const REVIEW_DOC_SCHEMA_VERSION: u64 = 1;

/// Per-entry review and approval metadata stored under `reviews.<entry_key>` in a [`ReviewDoc`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewEntryState {
    /// Review status (`"draft"`, `"translated"`, `"needs_review"`, `"approved"`).
    pub state: TranslationStateKind,
    /// Source-locale semantic hash at the time this review state was recorded.
    #[serde(default)]
    pub source_hash_at_translation: Option<i64>,
    /// Person UUID of the reviewer, when recorded.
    #[serde(default)]
    pub reviewed_by: Option<String>,
    /// Timestamp in Unix epoch milliseconds when this review state was recorded.
    #[serde(default)]
    pub reviewed_at: i64,
}

/// Typed wrapper around `automerge::AutoCommit` for one `(project, locale)` review document.
pub struct ReviewDoc {
    doc: AutoCommit,
}

impl ReviewDoc {
    /// Creates a new empty [`ReviewDoc`] initialized with canonical root maps.
    pub fn new() -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new();
        init_review_doc_roots(&mut doc)?;
        Ok(Self { doc })
    }

    /// Creates a new [`ReviewDoc`] with a deterministic genesis actor and timestamp `0` so peers
    /// concurrently initializing the same locale produce a byte-identical genesis change.
    pub fn new_with_actor(genesis_actor: [u8; 16]) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new().with_actor(ActorId::from(genesis_actor));
        init_review_doc_roots(&mut doc)?;
        doc.commit_with(CommitOptions::default().with_time(0));
        Ok(Self { doc })
    }

    /// Hydrates a [`ReviewDoc`] from a compacted snapshot plus incremental change blobs.
    pub fn load_from_parts(
        snapshot: &[u8],
        incremental_changes: &[Vec<u8>],
    ) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::load(snapshot).map_err(am_err)?;
        for bytes in incremental_changes {
            doc.load_incremental(bytes).map_err(am_err)?;
        }
        Ok(Self { doc })
    }

    /// Sets the Automerge actor ID used for subsequent local commits.
    pub fn set_actor(&mut self, actor: [u8; 16]) {
        self.doc.set_actor(ActorId::from(actor));
    }

    /// Returns the current Automerge head hashes.
    pub fn heads(&mut self) -> Vec<ChangeHash> {
        self.doc.get_heads()
    }

    /// Applies incremental Automerge change bytes received from a remote peer.
    pub fn load_incremental(&mut self, bytes: &[u8]) -> Result<(), PolyglotError> {
        self.doc.load_incremental(bytes).map_err(am_err)?;
        Ok(())
    }

    /// Generates the next incremental Automerge sync message for `state`, if any.
    pub fn generate_sync_message(&mut self, state: &mut automerge::sync::State) -> Option<Vec<u8>> {
        self.doc
            .sync()
            .generate_sync_message(state)
            .map(automerge::sync::Message::encode)
    }

    /// Applies an incoming Automerge sync message encoded with `Message::encode`.
    pub fn receive_sync_message(
        &mut self,
        state: &mut automerge::sync::State,
        bytes: &[u8],
    ) -> Result<(), PolyglotError> {
        let msg = automerge::sync::Message::decode(bytes).map_err(|err| {
            PolyglotError::Storage(format!("invalid review automerge sync message: {err}"))
        })?;
        self.doc
            .sync()
            .receive_sync_message(state, msg)
            .map_err(am_err)
    }

    /// Returns `(change_hash, raw_change_bytes)` for all changes since `heads`.
    pub fn changes_since(&mut self, heads: &[ChangeHash]) -> Vec<(Vec<u8>, Vec<u8>)> {
        self.doc
            .get_changes(heads)
            .into_iter()
            .map(|c| (c.hash().0.to_vec(), c.raw_bytes().to_vec()))
            .collect()
    }

    /// Upserts the review/approval state for `entry_key` under `reviews.<entry_key>`.
    pub fn upsert_review_state(
        &mut self,
        entry_key: &str,
        review: &ReviewEntryState,
    ) -> Result<(), PolyglotError> {
        let reviews_id = self.ensure_root_map("reviews")?;
        let obj = self.ensure_child_map(&reviews_id, entry_key)?;
        put_str_if_changed(&mut self.doc, &obj, "state", review.state.as_str())?;
        put_opt_i64_if_changed(
            &mut self.doc,
            &obj,
            "source_hash_at_translation",
            review.source_hash_at_translation,
        )?;
        put_opt_str_if_changed(
            &mut self.doc,
            &obj,
            "reviewed_by",
            review.reviewed_by.as_deref(),
        )?;
        if read_i64(&self.doc, &obj, "reviewed_at") != Some(review.reviewed_at) {
            self.doc
                .put(&obj, "reviewed_at", review.reviewed_at)
                .map_err(am_err)?;
        }
        Ok(())
    }

    /// Reads all per-entry review states stored under `reviews`.
    pub fn read_review_states(&self) -> Result<IndexMap<String, ReviewEntryState>, PolyglotError> {
        let mut out = IndexMap::new();
        let Some((Value::Object(ObjType::Map), reviews_id)) =
            self.doc.get(ROOT, "reviews").map_err(am_err)?
        else {
            return Ok(out);
        };
        for key in self.doc.keys(&reviews_id) {
            if let Some((Value::Object(ObjType::Map), obj)) =
                self.doc.get(&reviews_id, &key).map_err(am_err)?
            {
                let state = read_str(&self.doc, &obj, "state")
                    .and_then(|s| TranslationStateKind::parse(&s))
                    .unwrap_or(TranslationStateKind::Draft);
                out.insert(
                    key,
                    ReviewEntryState {
                        state,
                        source_hash_at_translation: read_i64(
                            &self.doc,
                            &obj,
                            "source_hash_at_translation",
                        ),
                        reviewed_by: read_str(&self.doc, &obj, "reviewed_by"),
                        reviewed_at: read_i64(&self.doc, &obj, "reviewed_at").unwrap_or(0),
                    },
                );
            }
        }
        Ok(out)
    }

    /// Upserts a 1:1 collaborative message note under `message_notes.<entry_key>`.
    pub fn upsert_message_note(
        &mut self,
        entry_key: &str,
        note: &MessageNoteDocValue,
    ) -> Result<(), PolyglotError> {
        let notes_id = self.ensure_root_map("message_notes")?;
        let obj = self.ensure_child_map(&notes_id, entry_key)?;
        put_or_update_crdt_text(&mut self.doc, &obj, "body", &note.body)?;
        put_opt_str_if_changed(
            &mut self.doc,
            &obj,
            "author_person_id",
            note.author_person_id.as_deref(),
        )?;
        put_str_if_changed(&mut self.doc, &obj, "author_label", &note.author_label)?;
        if read_i64(&self.doc, &obj, "updated_at") != Some(note.updated_at) {
            self.doc
                .put(&obj, "updated_at", note.updated_at)
                .map_err(am_err)?;
        }
        Ok(())
    }

    /// Upserts a document line note under `document_notes.<id>`.
    pub fn upsert_document_note(
        &mut self,
        note: &DocumentNoteDocValue,
    ) -> Result<(), PolyglotError> {
        let notes_id = self.ensure_root_map("document_notes")?;
        let obj = self.ensure_child_map(&notes_id, &note.id)?;
        put_str_if_changed(&mut self.doc, &obj, "rel_path", &note.rel_path)?;
        let line_u64 = u64::try_from(note.line).unwrap_or(0);
        if read_u64(&self.doc, &obj, "line") != Some(line_u64) {
            self.doc.put(&obj, "line", line_u64).map_err(am_err)?;
        }
        put_opt_str_if_changed(&mut self.doc, &obj, "cursor", note.cursor.as_deref())?;
        put_or_update_crdt_text(&mut self.doc, &obj, "body", &note.body)?;
        put_opt_str_if_changed(
            &mut self.doc,
            &obj,
            "author_person_id",
            note.author_person_id.as_deref(),
        )?;
        put_str_if_changed(&mut self.doc, &obj, "author_label", &note.author_label)?;
        if read_i64(&self.doc, &obj, "updated_at") != Some(note.updated_at) {
            self.doc
                .put(&obj, "updated_at", note.updated_at)
                .map_err(am_err)?;
        }
        Ok(())
    }

    /// Commits pending mutations and returns incremental change bytes if any change occurred.
    pub fn commit_incremental(
        &mut self,
        message: Option<&str>,
    ) -> Result<Option<IncrementalCommit>, PolyglotError> {
        let hash: Option<ChangeHash> = match message {
            Some(msg) => self
                .doc
                .commit_with(CommitOptions::default().with_message(msg)),
            None => self.doc.commit(),
        };
        let Some(change_hash) = hash else {
            return Ok(None);
        };
        let change_bytes = self.doc.save_incremental();
        let heads = encode_heads(&self.doc.get_heads());
        let actor_id = self.doc.get_actor().to_hex_string();
        Ok(Some(IncrementalCommit {
            change_hash: change_hash.as_ref().to_vec(),
            change_bytes,
            heads,
            actor_id,
        }))
    }

    /// Saves a compacted full snapshot and encoded heads.
    pub fn save_snapshot(&mut self) -> (Vec<u8>, Vec<u8>) {
        let bytes = self.doc.save();
        let heads = encode_heads(&self.doc.get_heads());
        (bytes, heads)
    }

    fn ensure_root_map(&mut self, key: &str) -> Result<ObjId, PolyglotError> {
        self.ensure_child_map(&ROOT, key)
    }

    fn ensure_child_map(&mut self, parent: &ObjId, key: &str) -> Result<ObjId, PolyglotError> {
        if let Some((Value::Object(ObjType::Map), id)) =
            self.doc.get(parent, key).map_err(am_err)?
        {
            return Ok(id);
        }
        self.doc
            .put_object(parent, key, ObjType::Map)
            .map_err(am_err)
    }
}

pub(crate) fn load_or_create_review_doc(
    conn: &Connection,
    project_id: i64,
    locale: &str,
) -> Result<(i64, ReviewDoc, i64), PolyglotError> {
    let existing: Option<(i64, Vec<u8>, i64, i64)> = conn
        .query_row(
            "SELECT id, doc_snapshot, change_count, compacted_up_to_change_id
             FROM review_automerge_docs WHERE project_id = ?1 AND locale = ?2",
            params![project_id, locale],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    if let Some((doc_id, snapshot, change_count, compacted_up_to)) = existing {
        let mut stmt = conn.prepare(
            "SELECT change_bytes FROM review_automerge_changes
             WHERE doc_id = ?1 AND id > ?2 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![doc_id, compacted_up_to], |r| r.get::<_, Vec<u8>>(0))?;
        let mut inc = Vec::new();
        for r in rows {
            inc.push(r?);
        }
        let doc = ReviewDoc::load_from_parts(&snapshot, &inc)?;
        return Ok((doc_id, doc, change_count));
    }

    let mut doc = ReviewDoc::new()?;
    let (snapshot, heads) = doc.save_snapshot();
    let now = now_epoch_ms();
    conn.execute(
        "INSERT INTO review_automerge_docs
         (project_id, locale, doc_snapshot, heads, change_count, compacted_up_to_change_id, updated_at)
         VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
        params![project_id, locale, snapshot, heads, now],
    )?;
    let doc_id = conn.last_insert_rowid();
    Ok((doc_id, doc, 0))
}

impl TranslationStore {
    /// Loads (or creates) the hydrated [`ReviewDoc`] for `(project_id, locale)`.
    pub fn load_review_doc(
        &self,
        project_id: i64,
        locale: &str,
    ) -> Result<ReviewDoc, PolyglotError> {
        let (_, doc, _) = load_or_create_review_doc(&self.conn, project_id, locale)?;
        Ok(doc)
    }

    /// Sets the review/approval state of `entry_key` in `(project_id, locale)`'s [`ReviewDoc`]
    /// and projects the resulting state into `translation_state` (marking it `stale` if the
    /// current source hash no longer matches `source_hash_at_translation`).
    pub fn set_entry_review_state(
        &mut self,
        project_id: i64,
        locale: &str,
        entry_key: &str,
        state: TranslationStateKind,
        source_hash_at_translation: Option<i64>,
    ) -> Result<ReviewEntryState, PolyglotError> {
        let now = now_epoch_ms();
        let author_id = self.local_person.id.clone();
        let author_label = self.local_person.display_name.clone();
        let review = ReviewEntryState {
            state,
            source_hash_at_translation,
            reviewed_by: Some(author_id.clone()),
            reviewed_at: now,
        };

        let (doc_id, mut doc, change_count) =
            load_or_create_review_doc(&self.conn, project_id, locale)?;
        doc.upsert_review_state(entry_key, &review)?;
        if let Some(commit) = doc.commit_incremental(Some("update review state"))? {
            self.conn.execute(
                "INSERT OR IGNORE INTO review_automerge_changes
                 (doc_id, change_hash, change_bytes, actor_id, author_person_id, author_label, message, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    doc_id,
                    commit.change_hash,
                    commit.change_bytes,
                    commit.actor_id,
                    author_id,
                    author_label,
                    "update review state",
                    now
                ],
            )?;
            let last_change_id: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(id), 0) FROM review_automerge_changes WHERE doc_id = ?1",
                params![doc_id],
                |r| r.get(0),
            )?;
            let next_count = change_count + 1;
            if next_count >= COMPACTION_THRESHOLD {
                let (snapshot, heads) = doc.save_snapshot();
                self.conn.execute(
                    "UPDATE review_automerge_docs
                     SET doc_snapshot = ?1, heads = ?2, change_count = 0,
                         compacted_up_to_change_id = ?3, updated_at = ?4
                     WHERE id = ?5",
                    params![snapshot, heads, last_change_id, now, doc_id],
                )?;
            } else {
                self.conn.execute(
                    "UPDATE review_automerge_docs
                     SET heads = ?1, change_count = ?2, updated_at = ?3
                     WHERE id = ?4",
                    params![commit.heads, next_count, now, doc_id],
                )?;
            }
        }

        project_review_state_to_sql(&self.conn, project_id, locale, entry_key, &review, now)?;
        Ok(review)
    }

    /// Applies remote Automerge snapshot or incremental change bytes for `(project_id, locale)`'s
    /// [`ReviewDoc`], persists the merged document, and projects all review states into
    /// `translation_state` (with deterministic stale recalculation against the current source hash).
    pub fn apply_remote_review_changes(
        &mut self,
        project_id: i64,
        locale: &str,
        change_bytes: &[u8],
    ) -> Result<usize, PolyglotError> {
        let now = now_epoch_ms();
        let (doc_id, mut doc, _) = load_or_create_review_doc(&self.conn, project_id, locale)?;
        doc.load_incremental(change_bytes)?;
        let (snapshot, heads) = doc.save_snapshot();
        let last_change_id: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM review_automerge_changes WHERE doc_id = ?1",
            params![doc_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "UPDATE review_automerge_docs
             SET doc_snapshot = ?1, heads = ?2, change_count = 0,
                 compacted_up_to_change_id = ?3, updated_at = ?4
             WHERE id = ?5",
            params![snapshot, heads, last_change_id, now, doc_id],
        )?;

        let reviews = doc.read_review_states()?;
        for (entry_key, review) in &reviews {
            project_review_state_to_sql(&self.conn, project_id, locale, entry_key, review, now)?;
        }
        Ok(reviews.len())
    }
}

fn project_review_state_to_sql(
    conn: &Connection,
    project_id: i64,
    locale: &str,
    entry_key: &str,
    review: &ReviewEntryState,
    now: i64,
) -> Result<(), PolyglotError> {
    let source_locale: Option<String> = conn
        .query_row(
            "SELECT source_locale FROM projects WHERE id = ?1",
            params![project_id],
            |r| r.get(0),
        )
        .optional()?;
    let current_source_hash: Option<i64> = if let Some(ref src_loc) = source_locale {
        conn.query_row(
            "SELECT semantic_hash FROM entries
             WHERE project_id = ?1 AND locale = ?2 AND entry_key = ?3 LIMIT 1",
            params![project_id, src_loc, entry_key],
            |r| r.get(0),
        )
        .optional()?
    } else {
        None
    };

    // Deterministic stale recalculation: if the source text changed since the review was recorded,
    // an approved/translated/needs_review entry becomes `stale` on every peer identically.
    let effective_state = match (current_source_hash, review.source_hash_at_translation) {
        (Some(cur), Some(at_rev))
            if cur != at_rev
                && matches!(
                    review.state,
                    TranslationStateKind::Approved
                        | TranslationStateKind::Translated
                        | TranslationStateKind::NeedsReview
                ) =>
        {
            TranslationStateKind::Stale
        }
        _ => review.state,
    };

    conn.execute(
        "INSERT INTO translation_state (
            project_id, locale, entry_key, state, origin,
            source_hash_at_translation, updated_at
         ) VALUES (?1, ?2, ?3, ?4, 'human', ?5, ?6)
         ON CONFLICT(project_id, locale, entry_key) DO UPDATE SET
            state = excluded.state,
            source_hash_at_translation = COALESCE(excluded.source_hash_at_translation, translation_state.source_hash_at_translation),
            updated_at = excluded.updated_at",
        params![
            project_id,
            locale,
            entry_key,
            effective_state.as_str(),
            review.source_hash_at_translation,
            now
        ],
    )?;
    Ok(())
}

fn init_review_doc_roots(doc: &mut AutoCommit) -> Result<(), PolyglotError> {
    doc.put(ROOT, "schema_version", REVIEW_DOC_SCHEMA_VERSION)
        .map_err(am_err)?;
    doc.put_object(ROOT, "reviews", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "message_notes", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "document_notes", ObjType::Map)
        .map_err(am_err)?;
    Ok(())
}

fn put_or_update_crdt_text(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    new_text: &str,
) -> Result<(), PolyglotError> {
    let text_id = match doc.get(obj, key).map_err(am_err)? {
        Some((Value::Object(ObjType::Text), id)) => id,
        _ => doc.put_object(obj, key, ObjType::Text).map_err(am_err)?,
    };
    let current = doc.text(&text_id).map_err(am_err)?;
    if current != new_text {
        doc.update_text(&text_id, new_text).map_err(am_err)?;
    }
    Ok(())
}

fn put_str_if_changed(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    val: &str,
) -> Result<(), PolyglotError> {
    if read_str(doc, obj, key).as_deref() != Some(val) {
        doc.put(obj, key, val).map_err(am_err)?;
    }
    Ok(())
}

fn put_opt_str_if_changed(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    val: Option<&str>,
) -> Result<(), PolyglotError> {
    if read_str(doc, obj, key).as_deref() != val {
        match val {
            Some(v) => doc.put(obj, key, v).map_err(am_err)?,
            None => doc.put(obj, key, ()).map_err(am_err)?,
        }
    }
    Ok(())
}

fn put_opt_i64_if_changed(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    val: Option<i64>,
) -> Result<(), PolyglotError> {
    if read_i64(doc, obj, key) != val {
        match val {
            Some(v) => doc.put(obj, key, v).map_err(am_err)?,
            None => doc.put(obj, key, ()).map_err(am_err)?,
        }
    }
    Ok(())
}

fn read_str(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<String> {
    match doc.get(obj, key).ok().flatten() {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => Some(text.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn read_i64(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<i64> {
    match doc.get(obj, key).ok().flatten() {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Int(v) => Some(*v),
            ScalarValue::Uint(v) => i64::try_from(*v).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn read_u64(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<u64> {
    match doc.get(obj, key).ok().flatten() {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Uint(v) => Some(*v),
            ScalarValue::Int(v) => u64::try_from(*v).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn am_err(err: automerge::AutomergeError) -> PolyglotError {
    PolyglotError::Storage(format!("automerge review doc error: {err}"))
}
