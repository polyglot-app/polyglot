//! Per-locale Automerge document wrapper implementing Polyglot's canonical hybrid document
//! structure (structured maps keyed by entry ID with native `.mf2` source text bodies).

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use automerge::sync::SyncDoc;
use automerge::transaction::{CommitOptions, Transactable};
use automerge::{
    ActorId, AutoCommit, ChangeHash, Cursor, ObjId, ObjType, PatchAction, Prop, ROOT, ReadDoc,
    ScalarValue, Value,
};
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};

/// Canonical Automerge document schema version.
pub const DOC_SCHEMA_VERSION: u64 = 1;

/// Number of incremental changes before compacting into `automerge_docs.doc_snapshot`.
pub const COMPACTION_THRESHOLD: i64 = 64;

/// File-level metadata stored under `files.<rel_path>` in a locale Automerge document.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileDocMeta {
    /// Whether this file uses a flat `<locale>.<ext>` layout rather than a locale subdirectory.
    pub is_flat_file: bool,
    /// File-level resource comments (`### ...`) preserved in order.
    pub resource_comments: Vec<String>,
    /// Ordered list of message and term keys as they appear in the file.
    pub entry_order: Vec<String>,
}

/// Plain-text document payload stored under `documents.<rel_path>` in a locale Automerge document.
///
/// Unlike structured messages (stored as atomic `ScalarValue::Str`), plain-text document contents
/// use Automerge's [`ObjType::Text`] CRDT so concurrent edits merge character-by-character.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentDocValue {
    /// Plain-text format tag (`"markdown"`, `"mdx"`, `"text"`, `"rst"`, `"asciidoc"`).
    pub kind: String,
    /// Whether this file uses a flat `<locale>.<ext>` layout rather than a locale subdirectory.
    pub is_flat_file: bool,
    /// Full UTF-8 document text stored as an Automerge `ObjType::Text` CRDT.
    pub content: String,
    /// LF-normalized FNV-1a hash of the source-locale document when last translated.
    #[serde(default)]
    pub source_hash_at_translation: Option<i64>,
    /// Unix epoch milliseconds when this document was last updated or translated.
    #[serde(default)]
    pub updated_at: Option<i64>,
    /// Origin of the last translation update (`"human"`, `"ai"`, `"import"`, `"seed"`).
    #[serde(default)]
    pub origin: Option<String>,
}

/// Entry payload stored under `messages.<id>` or `terms.<id>` in a locale Automerge document.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EntryDocValue {
    /// Relative path of the source file containing this entry.
    pub file: String,
    /// Raw `.mf2` body text of the entry.
    pub body: String,
    /// Ordered map of attribute names to raw attribute values.
    pub attributes: IndexMap<String, String>,
    /// Optional translator comment attached to the entry.
    pub comment: Option<String>,
    /// Source semantic hash for which this target entry was explicitly accepted as
    /// intentionally identical to the source text (e.g. loan words/cognates).
    #[serde(default)]
    pub approved_identical_source_hash: Option<i64>,
}

/// Locale-specific collaborative note attached 1:1 to a message under `message_notes.<key>`.
///
/// The `body` is stored as an Automerge [`ObjType::Text`] CRDT so concurrent edits from multiple
/// peers merge character-by-character.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageNoteDocValue {
    /// UTF-8 note text stored as an Automerge `ObjType::Text` CRDT.
    pub body: String,
    /// Person UUID of the last editor, when recorded.
    #[serde(default)]
    pub author_person_id: Option<String>,
    /// Display name of the last editor.
    #[serde(default)]
    pub author_label: String,
    /// Last modification timestamp in Unix epoch milliseconds.
    #[serde(default)]
    pub updated_at: i64,
}

/// Locale-specific collaborative note attached to a line in a plain-text document under
/// `document_notes.<id>`.
///
/// Stores both an Automerge [`Cursor`] anchored into `documents.<rel_path>.content` (so concurrent
/// P2P edits above the line shift the note cleanly) and a fallback 0-based `line` number.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentNoteDocValue {
    /// Stable UUIDv4 identifier for the note.
    pub id: String,
    /// Relative path of the owning document (e.g. `"docs/guide.md"`).
    pub rel_path: String,
    /// 0-based line number in the document (resolved from `cursor` when available).
    pub line: usize,
    /// Serialized Automerge `Cursor` anchored to the line start in `documents.<rel_path>.content`.
    #[serde(default)]
    pub cursor: Option<String>,
    /// UTF-8 note text stored as an Automerge `ObjType::Text` CRDT.
    pub body: String,
    /// Person UUID of the last editor, when recorded.
    #[serde(default)]
    pub author_person_id: Option<String>,
    /// Display name of the last editor.
    #[serde(default)]
    pub author_label: String,
    /// Last modification timestamp in Unix epoch milliseconds.
    #[serde(default)]
    pub updated_at: i64,
}

/// Summary of an Automerge change stored in `automerge_changes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChangeSummary {
    /// Locale tag of the document that changed.
    pub locale: String,
    /// Lowercase hexadecimal representation of the Automerge change hash.
    pub change_hash_hex: String,
    /// Hex-encoded Automerge actor ID that produced the change.
    pub actor_id: String,
    /// Person UUID of the author, if recorded.
    pub author_person_id: Option<String>,
    /// Display label of the author, if recorded.
    pub author_label: Option<String>,
    /// Optional commit message describing the change.
    pub message: Option<String>,
    /// Timestamp when the change was recorded in Unix epoch milliseconds.
    pub created_at: i64,
}

/// Result of committing pending edits in a [`LocaleDoc`].
#[derive(Debug, Clone)]
pub struct IncrementalCommit {
    /// Raw 32-byte Automerge change hash.
    pub change_hash: Vec<u8>,
    /// Serialized incremental Automerge change bytes.
    pub change_bytes: Vec<u8>,
    /// Encoded document head hashes after the commit.
    pub heads: Vec<u8>,
    /// Hex-encoded Automerge actor ID that authored the commit.
    pub actor_id: String,
}

/// Keys touched in a single Automerge diff between two head states.
#[derive(Debug, Default)]
pub(crate) struct LocaleTouchedKeys {
    pub files: IndexSet<String>,
    pub messages: IndexSet<String>,
    pub terms: IndexSet<String>,
    pub documents: IndexSet<String>,
    pub message_notes: IndexSet<String>,
    pub document_notes: IndexSet<String>,
}

/// Typed wrapper around `automerge::AutoCommit` for one `(project, locale)` document.
pub struct LocaleDoc {
    doc: AutoCommit,
}

impl LocaleDoc {
    /// Creates a new empty per-locale Automerge document initialized with the canonical root maps.
    pub fn new(source_format: SourceFormat) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new();
        init_locale_doc_roots(&mut doc, source_format)?;
        Ok(Self { doc })
    }

    /// Creates a new per-locale Automerge document with a deterministic genesis actor and
    /// timestamp `0` so peers concurrently initializing the same locale produce a byte-identical
    /// genesis change that Automerge deduplicates cleanly.
    pub fn new_with_actor(
        source_format: SourceFormat,
        genesis_actor: [u8; 16],
    ) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new().with_actor(ActorId::from(genesis_actor));
        init_locale_doc_roots(&mut doc, source_format)?;
        doc.commit_with(CommitOptions::default().with_time(0));
        Ok(Self { doc })
    }

    /// Sets the Automerge actor ID used for subsequent local commits.
    pub fn set_actor(&mut self, actor: [u8; 16]) {
        self.doc.set_actor(ActorId::from(actor));
    }

    /// Hydrates a [`LocaleDoc`] from a single compacted snapshot.
    pub fn load_snapshot(snapshot: &[u8]) -> Result<Self, PolyglotError> {
        let doc = AutoCommit::load(snapshot).map_err(am_err)?;
        Ok(Self { doc })
    }

    /// Applies incremental Automerge change bytes received from a remote peer.
    pub fn load_incremental(&mut self, bytes: &[u8]) -> Result<(), PolyglotError> {
        self.doc.load_incremental(bytes).map_err(am_err)?;
        Ok(())
    }

    /// Generates the next incremental Automerge sync message for a peer's `state`, if any.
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
            PolyglotError::Storage(format!("invalid automerge sync message: {err}"))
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

    /// Returns all distinct competing `body` values for `messages.<key>` (length > 1 indicates a
    /// concurrent edit conflict; identical concurrent values are deduplicated).
    pub fn conflicting_message_bodies(&self, key: &str) -> Result<Vec<String>, PolyglotError> {
        self.conflicting_entry_field("messages", key, "body")
    }

    /// Returns all distinct competing scalar values for `field` on `<section>.<key>`.
    pub fn conflicting_entry_field(
        &self,
        section: &str,
        key: &str,
        field: &str,
    ) -> Result<Vec<String>, PolyglotError> {
        let Some((Value::Object(ObjType::Map), section_id)) =
            self.doc.get(ROOT, section).map_err(am_err)?
        else {
            return Ok(Vec::new());
        };
        let mut distinct = Vec::new();
        for (val, obj_id) in self.doc.get_all(&section_id, key).map_err(am_err)? {
            if matches!(val, Value::Object(ObjType::Map)) {
                collect_distinct_scalar_strs(&self.doc, &obj_id, field, &mut distinct)?;
            }
        }
        Ok(distinct)
    }

    /// Reconciles any keys in `messages` or `terms` where two peers concurrently created competing
    /// child map objects (`get_all(section, key).len() > 1`), merging non-empty fields into a
    /// single winning map so neither peer's attributes or comments are hidden.
    ///
    /// Returns the number of keys reconciled.
    pub fn reconcile_concurrent_entries(&mut self) -> Result<usize, PolyglotError> {
        let mut reconciled = 0;
        for section in ["messages", "terms"] {
            let Some((Value::Object(ObjType::Map), section_id)) =
                self.doc.get(ROOT, section).map_err(am_err)?
            else {
                continue;
            };
            let keys: Vec<String> = self.doc.keys(&section_id).collect();
            for key in keys {
                let objs: Vec<ObjId> = self
                    .doc
                    .get_all(&section_id, key.as_str())
                    .map_err(am_err)?
                    .into_iter()
                    .filter_map(|(v, id)| matches!(v, Value::Object(ObjType::Map)).then_some(id))
                    .collect();
                if objs.len() <= 1 {
                    continue;
                }
                let mut merged = EntryDocValue::default();
                for obj in &objs {
                    merge_entry_obj_into(&self.doc, obj, &mut merged)?;
                }
                // Replace the competing maps with one canonical reconciled map.
                self.doc.delete(&section_id, key.as_str()).map_err(am_err)?;
                self.upsert_entry(section, &key, &merged)?;
                reconciled += 1;
            }
        }
        Ok(reconciled)
    }

    /// Hydrates a [`LocaleDoc`] from a compacted snapshot plus any incremental change blobs.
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

    /// Upserts metadata for an on-disk source file (`files.<rel_path>`).
    pub fn upsert_file_meta(
        &mut self,
        rel_path: &str,
        meta: &FileDocMeta,
    ) -> Result<(), PolyglotError> {
        let files_id = self.ensure_root_map("files")?;
        let file_obj = self.ensure_child_map(&files_id, rel_path)?;
        let existing_flat = match self.doc.get(&file_obj, "is_flat_file").map_err(am_err)? {
            Some((Value::Scalar(s), _)) => {
                matches!(s.as_ref(), ScalarValue::Boolean(b) if *b == meta.is_flat_file)
            }
            _ => false,
        };
        if !existing_flat {
            self.doc
                .put(&file_obj, "is_flat_file", meta.is_flat_file)
                .map_err(am_err)?;
        }
        self.replace_string_list(&file_obj, "resource_comments", &meta.resource_comments)?;
        self.replace_string_list(&file_obj, "entry_order", &meta.entry_order)?;
        Ok(())
    }

    /// Upserts a message entry under `messages.<id>`.
    pub fn upsert_message(&mut self, id: &str, entry: &EntryDocValue) -> Result<(), PolyglotError> {
        self.upsert_entry("messages", id, entry)
    }

    /// Removes a message entry from `messages` (and cascades to `message_notes.<id>`).
    pub fn delete_message(&mut self, id: &str) -> Result<(), PolyglotError> {
        let map_id = self.ensure_root_map("messages")?;
        self.doc.delete(&map_id, id).map_err(am_err)?;
        if let Some((Value::Object(ObjType::Map), notes_id)) =
            self.doc.get(ROOT, "message_notes").map_err(am_err)?
            && self.doc.get(&notes_id, id).map_err(am_err)?.is_some()
        {
            self.doc.delete(&notes_id, id).map_err(am_err)?;
        }
        Ok(())
    }

    /// Upserts a Fluent term entry under `terms.<id>`.
    pub fn upsert_term(&mut self, id: &str, entry: &EntryDocValue) -> Result<(), PolyglotError> {
        self.upsert_entry("terms", id, entry)
    }

    /// Removes a Fluent term entry from `terms`.
    pub fn delete_term(&mut self, id: &str) -> Result<(), PolyglotError> {
        let map_id = self.ensure_root_map("terms")?;
        self.doc.delete(&map_id, id).map_err(am_err)?;
        Ok(())
    }

    /// Upserts a plain-text document under `documents.<rel_path>`, updating `content` via
    /// Automerge's [`ObjType::Text`] character-by-character CRDT (`update_text`).
    pub fn upsert_document(
        &mut self,
        rel_path: &str,
        doc_val: &DocumentDocValue,
    ) -> Result<(), PolyglotError> {
        let docs_id = self.ensure_root_map("documents")?;
        let obj = self.ensure_child_map(&docs_id, rel_path)?;
        self.put_or_update_text(&obj, "kind", &doc_val.kind)?;
        let existing_flat = match self.doc.get(&obj, "is_flat_file").map_err(am_err)? {
            Some((Value::Scalar(s), _)) => {
                matches!(s.as_ref(), ScalarValue::Boolean(b) if *b == doc_val.is_flat_file)
            }
            _ => false,
        };
        if !existing_flat {
            self.doc
                .put(&obj, "is_flat_file", doc_val.is_flat_file)
                .map_err(am_err)?;
        }
        let text_id = match self.doc.get(&obj, "content").map_err(am_err)? {
            Some((Value::Object(ObjType::Text), id)) => id,
            _ => self
                .doc
                .put_object(&obj, "content", ObjType::Text)
                .map_err(am_err)?,
        };
        let current = self.doc.text(&text_id).map_err(am_err)?;
        if current != doc_val.content {
            self.doc
                .update_text(&text_id, &doc_val.content)
                .map_err(am_err)?;
        }
        if let Some(hash) = doc_val.source_hash_at_translation {
            let existing = read_i64(&self.doc, &obj, "source_hash_at_translation");
            if existing != Some(hash) {
                self.doc
                    .put(&obj, "source_hash_at_translation", hash)
                    .map_err(am_err)?;
            }
        }
        if let Some(ts) = doc_val.updated_at {
            let existing = read_i64(&self.doc, &obj, "updated_at");
            if existing != Some(ts) {
                self.doc.put(&obj, "updated_at", ts).map_err(am_err)?;
            }
        }
        if let Some(ref origin) = doc_val.origin {
            self.put_or_update_text(&obj, "origin", origin)?;
        }
        Ok(())
    }

    /// Removes a plain-text document entry from `documents` (and cascades to its `document_notes`).
    pub fn delete_document(&mut self, rel_path: &str) -> Result<(), PolyglotError> {
        let docs_id = self.ensure_root_map("documents")?;
        self.doc.delete(&docs_id, rel_path).map_err(am_err)?;
        self.delete_document_notes_for_path(rel_path)?;
        Ok(())
    }

    /// Upserts a 1:1 collaborative note under `message_notes.<entry_key>`.
    pub fn upsert_message_note(
        &mut self,
        entry_key: &str,
        note: &MessageNoteDocValue,
    ) -> Result<(), PolyglotError> {
        let notes_id = self.ensure_root_map("message_notes")?;
        let obj = self.ensure_child_map(&notes_id, entry_key)?;
        self.put_or_update_crdt_text(&obj, "body", &note.body)?;
        self.sync_optional_text(&obj, "author_person_id", note.author_person_id.as_deref())?;
        self.put_or_update_text(&obj, "author_label", &note.author_label)?;
        if read_i64(&self.doc, &obj, "updated_at") != Some(note.updated_at) {
            self.doc
                .put(&obj, "updated_at", note.updated_at)
                .map_err(am_err)?;
        }
        Ok(())
    }

    /// Deletes a message note under `message_notes.<entry_key>`.
    pub fn delete_message_note(&mut self, entry_key: &str) -> Result<(), PolyglotError> {
        if let Some((Value::Object(ObjType::Map), notes_id)) =
            self.doc.get(ROOT, "message_notes").map_err(am_err)?
            && self
                .doc
                .get(&notes_id, entry_key)
                .map_err(am_err)?
                .is_some()
        {
            self.doc.delete(&notes_id, entry_key).map_err(am_err)?;
        }
        Ok(())
    }

    /// Anchors an Automerge [`Cursor`] to the start of 0-based `line` in
    /// `documents.<rel_path>.content`, returning its serialized string representation.
    pub fn anchor_document_line_cursor(
        &self,
        rel_path: &str,
        line: usize,
    ) -> Result<Option<String>, PolyglotError> {
        let Some(text_id) = self.document_content_text_id(rel_path)? else {
            return Ok(None);
        };
        let content = self.doc.text(&text_id).map_err(am_err)?;
        let char_len = content.chars().count();
        if char_len == 0 {
            return Ok(None);
        }
        let char_idx = char_offset_for_line(&content, line).min(char_len - 1);
        let cursor = self
            .doc
            .get_cursor(&text_id, char_idx, None)
            .map_err(am_err)?;
        Ok(Some(cursor.to_string()))
    }

    /// Resolves a serialized Automerge [`Cursor`] inside `documents.<rel_path>.content` back to
    /// its current 0-based line number, falling back to `fallback_line` if unavailable.
    pub fn resolve_document_cursor_line(
        &self,
        rel_path: &str,
        cursor_str: Option<&str>,
        fallback_line: usize,
    ) -> Result<usize, PolyglotError> {
        let Some(raw) = cursor_str else {
            return Ok(fallback_line);
        };
        let Ok(cursor) = Cursor::try_from(raw) else {
            return Ok(fallback_line);
        };
        let Some(text_id) = self.document_content_text_id(rel_path)? else {
            return Ok(fallback_line);
        };
        let Ok(pos) = self.doc.get_cursor_position(&text_id, &cursor, None) else {
            return Ok(fallback_line);
        };
        let content = self.doc.text(&text_id).map_err(am_err)?;
        Ok(line_for_char_offset(&content, pos))
    }

    /// Upserts a document line note under `document_notes.<id>`.
    pub fn upsert_document_note(
        &mut self,
        note: &DocumentNoteDocValue,
    ) -> Result<(), PolyglotError> {
        let notes_id = self.ensure_root_map("document_notes")?;
        let obj = self.ensure_child_map(&notes_id, &note.id)?;
        self.put_or_update_text(&obj, "rel_path", &note.rel_path)?;
        let line_u64 = u64::try_from(note.line).unwrap_or(0);
        if read_u64(&self.doc, &obj, "line") != Some(line_u64) {
            self.doc.put(&obj, "line", line_u64).map_err(am_err)?;
        }
        self.sync_optional_text(&obj, "cursor", note.cursor.as_deref())?;
        self.put_or_update_crdt_text(&obj, "body", &note.body)?;
        self.sync_optional_text(&obj, "author_person_id", note.author_person_id.as_deref())?;
        self.put_or_update_text(&obj, "author_label", &note.author_label)?;
        if read_i64(&self.doc, &obj, "updated_at") != Some(note.updated_at) {
            self.doc
                .put(&obj, "updated_at", note.updated_at)
                .map_err(am_err)?;
        }
        Ok(())
    }

    /// Deletes a single document note under `document_notes.<id>`.
    pub fn delete_document_note(&mut self, note_id: &str) -> Result<(), PolyglotError> {
        if let Some((Value::Object(ObjType::Map), notes_id)) =
            self.doc.get(ROOT, "document_notes").map_err(am_err)?
            && self.doc.get(&notes_id, note_id).map_err(am_err)?.is_some()
        {
            self.doc.delete(&notes_id, note_id).map_err(am_err)?;
        }
        Ok(())
    }

    /// Deletes all document notes belonging to `rel_path`.
    pub fn delete_document_notes_for_path(&mut self, rel_path: &str) -> Result<(), PolyglotError> {
        let Some((Value::Object(ObjType::Map), notes_id)) =
            self.doc.get(ROOT, "document_notes").map_err(am_err)?
        else {
            return Ok(());
        };
        let to_remove: Vec<String> = self
            .doc
            .keys(&notes_id)
            .filter_map(|key| {
                let Ok(Some((Value::Object(ObjType::Map), obj))) = self.doc.get(&notes_id, &key)
                else {
                    return None;
                };
                if read_string(&self.doc, &obj, "rel_path").as_deref() == Some(rel_path) {
                    Some(key)
                } else {
                    None
                }
            })
            .collect();
        for key in to_remove {
            self.doc.delete(&notes_id, key).map_err(am_err)?;
        }
        Ok(())
    }

    /// Reads all message notes from the latest state of `message_notes`.
    pub fn read_message_notes(
        &self,
    ) -> Result<IndexMap<String, MessageNoteDocValue>, PolyglotError> {
        let mut out = IndexMap::new();
        let Some((Value::Object(ObjType::Map), notes_id)) =
            self.doc.get(ROOT, "message_notes").map_err(am_err)?
        else {
            return Ok(out);
        };
        for key in self.doc.keys(&notes_id) {
            if let Some((Value::Object(ObjType::Map), obj)) =
                self.doc.get(&notes_id, &key).map_err(am_err)?
            {
                let body = read_crdt_text(&self.doc, &obj, "body")?;
                out.insert(
                    key,
                    MessageNoteDocValue {
                        body,
                        author_person_id: read_string(&self.doc, &obj, "author_person_id"),
                        author_label: read_string(&self.doc, &obj, "author_label")
                            .unwrap_or_default(),
                        updated_at: read_i64(&self.doc, &obj, "updated_at").unwrap_or(0),
                    },
                );
            }
        }
        Ok(out)
    }

    /// Reads all document notes from the latest state of `document_notes`, resolving each note's
    /// Automerge `Cursor` against `documents.<rel_path>.content` to return live 0-based lines.
    pub fn read_document_notes(&self) -> Result<Vec<DocumentNoteDocValue>, PolyglotError> {
        let mut out = Vec::new();
        let Some((Value::Object(ObjType::Map), notes_id)) =
            self.doc.get(ROOT, "document_notes").map_err(am_err)?
        else {
            return Ok(out);
        };
        for key in self.doc.keys(&notes_id) {
            if let Some((Value::Object(ObjType::Map), obj)) =
                self.doc.get(&notes_id, &key).map_err(am_err)?
            {
                let rel_path = read_string(&self.doc, &obj, "rel_path").unwrap_or_default();
                let fallback_line = read_u64(&self.doc, &obj, "line")
                    .and_then(|v| usize::try_from(v).ok())
                    .unwrap_or(0);
                let cursor = read_string(&self.doc, &obj, "cursor");
                let resolved_line =
                    self.resolve_document_cursor_line(&rel_path, cursor.as_deref(), fallback_line)?;
                let body = read_crdt_text(&self.doc, &obj, "body")?;
                out.push(DocumentNoteDocValue {
                    id: key,
                    rel_path,
                    line: resolved_line,
                    cursor,
                    body,
                    author_person_id: read_string(&self.doc, &obj, "author_person_id"),
                    author_label: read_string(&self.doc, &obj, "author_label").unwrap_or_default(),
                    updated_at: read_i64(&self.doc, &obj, "updated_at").unwrap_or(0),
                });
            }
        }
        Ok(out)
    }

    /// Reads a single message note from a pre-resolved `"message_notes"` map at `heads`.
    pub(crate) fn read_message_note_in_section_at(
        &self,
        section_id: Option<&ObjId>,
        entry_key: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<MessageNoteDocValue>, PolyglotError> {
        let Some(section_id) = section_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), obj)) = self
            .doc
            .get_at(section_id, entry_key, heads)
            .map_err(am_err)?
        else {
            return Ok(None);
        };
        let body = read_crdt_text_at(&self.doc, &obj, "body", heads)?;
        Ok(Some(MessageNoteDocValue {
            body,
            author_person_id: read_string_at(&self.doc, &obj, "author_person_id", heads),
            author_label: read_string_at(&self.doc, &obj, "author_label", heads)
                .unwrap_or_default(),
            updated_at: read_i64_at(&self.doc, &obj, "updated_at", heads).unwrap_or(0),
        }))
    }

    /// Reads a single document note from a pre-resolved `"document_notes"` map at `heads`.
    pub(crate) fn read_document_note_in_section_at(
        &self,
        section_id: Option<&ObjId>,
        note_id: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<DocumentNoteDocValue>, PolyglotError> {
        let Some(section_id) = section_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), obj)) = self
            .doc
            .get_at(section_id, note_id, heads)
            .map_err(am_err)?
        else {
            return Ok(None);
        };
        let rel_path = read_string_at(&self.doc, &obj, "rel_path", heads).unwrap_or_default();
        let line = read_u64_at(&self.doc, &obj, "line", heads)
            .and_then(|v| usize::try_from(v).ok())
            .unwrap_or(0);
        let cursor = read_string_at(&self.doc, &obj, "cursor", heads);
        let body = read_crdt_text_at(&self.doc, &obj, "body", heads)?;
        Ok(Some(DocumentNoteDocValue {
            id: note_id.to_string(),
            rel_path,
            line,
            cursor,
            body,
            author_person_id: read_string_at(&self.doc, &obj, "author_person_id", heads),
            author_label: read_string_at(&self.doc, &obj, "author_label", heads)
                .unwrap_or_default(),
            updated_at: read_i64_at(&self.doc, &obj, "updated_at", heads).unwrap_or(0),
        }))
    }

    fn document_content_text_id(&self, rel_path: &str) -> Result<Option<ObjId>, PolyglotError> {
        let Some((Value::Object(ObjType::Map), docs_id)) =
            self.doc.get(ROOT, "documents").map_err(am_err)?
        else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), doc_obj)) =
            self.doc.get(&docs_id, rel_path).map_err(am_err)?
        else {
            return Ok(None);
        };
        match self.doc.get(&doc_obj, "content").map_err(am_err)? {
            Some((Value::Object(ObjType::Text), text_id)) => Ok(Some(text_id)),
            _ => Ok(None),
        }
    }

    fn put_or_update_crdt_text(
        &mut self,
        obj: &ObjId,
        key: &str,
        new_text: &str,
    ) -> Result<(), PolyglotError> {
        let text_id = match self.doc.get(obj, key).map_err(am_err)? {
            Some((Value::Object(ObjType::Text), id)) => id,
            _ => self
                .doc
                .put_object(obj, key, ObjType::Text)
                .map_err(am_err)?,
        };
        let current = self.doc.text(&text_id).map_err(am_err)?;
        if current != new_text {
            self.doc.update_text(&text_id, new_text).map_err(am_err)?;
        }
        Ok(())
    }

    /// Merges all changes from `other` into `self` (commutatively merging `ObjType::Text` CRDTs).
    pub fn merge(&mut self, other: &mut Self) -> Result<Vec<ChangeHash>, PolyglotError> {
        self.doc.merge(&mut other.doc).map_err(am_err)
    }

    /// Returns the current Automerge head hashes of this document.
    pub fn heads(&mut self) -> Vec<ChangeHash> {
        self.doc.get_heads()
    }

    /// Commits pending mutations and returns incremental change bytes if any change occurred.
    pub fn commit_incremental(
        &mut self,
        message: Option<&str>,
    ) -> Result<Option<IncrementalCommit>, PolyglotError> {
        let hash: Option<ChangeHash> = match message {
            Some(msg) => self
                .doc
                .commit_with(automerge::transaction::CommitOptions::default().with_message(msg)),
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

    /// Forks this document at the exact historical state of `change_hash` (32-byte Automerge hash).
    pub fn fork_at_hash(&mut self, change_hash: &[u8]) -> Result<Self, PolyglotError> {
        let hash = ChangeHash::try_from(change_hash)
            .map_err(|_| PolyglotError::Storage("invalid Automerge change hash length".into()))?;
        let forked = self.doc.fork_at(&[hash]).map_err(am_err)?;
        Ok(Self { doc: forked })
    }

    /// Reads all file metadata entries currently stored under `files`.
    pub fn read_files(&self) -> Result<IndexMap<String, FileDocMeta>, PolyglotError> {
        let mut out = IndexMap::new();
        let Some((Value::Object(ObjType::Map), files_id)) =
            self.doc.get(ROOT, "files").map_err(am_err)?
        else {
            return Ok(out);
        };
        let keys: Vec<String> = self.doc.keys(&files_id).collect();
        for rel_path in keys {
            if let Some((Value::Object(ObjType::Map), file_id)) =
                self.doc.get(&files_id, rel_path.as_str()).map_err(am_err)?
            {
                let is_flat_file = match self.doc.get(&file_id, "is_flat_file").map_err(am_err)? {
                    Some((Value::Scalar(s), _)) => {
                        matches!(s.as_ref(), ScalarValue::Boolean(true))
                    }
                    _ => false,
                };
                let resource_comments = self.read_string_list(&file_id, "resource_comments")?;
                let entry_order = self.read_string_list(&file_id, "entry_order")?;
                out.insert(
                    rel_path,
                    FileDocMeta {
                        is_flat_file,
                        resource_comments,
                        entry_order,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Reads all message entries currently stored in the Automerge document.
    pub fn read_messages(&self) -> Result<IndexMap<String, EntryDocValue>, PolyglotError> {
        self.read_entry_map("messages")
    }

    /// Reads all term entries currently stored in the Automerge document.
    pub fn read_terms(&self) -> Result<IndexMap<String, EntryDocValue>, PolyglotError> {
        self.read_entry_map("terms")
    }

    /// Reads the text content of a single plain-text document under `documents.<rel_path>`.
    pub fn read_document_content(&self, rel_path: &str) -> Result<Option<String>, PolyglotError> {
        let Some((Value::Object(ObjType::Map), docs_id)) =
            self.doc.get(ROOT, "documents").map_err(am_err)?
        else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), obj)) =
            self.doc.get(&docs_id, rel_path).map_err(am_err)?
        else {
            return Ok(None);
        };
        let content = match self.doc.get(&obj, "content").map_err(am_err)? {
            Some((Value::Object(ObjType::Text), text_id)) => {
                self.doc.text(&text_id).map_err(am_err)?
            }
            _ => read_string(&self.doc, &obj, "content").unwrap_or_default(),
        };
        Ok(Some(content))
    }

    /// Reads all plain-text documents currently stored under `documents`.
    pub fn read_documents(&self) -> Result<IndexMap<String, DocumentDocValue>, PolyglotError> {
        let mut out = IndexMap::new();
        let Some((Value::Object(ObjType::Map), docs_id)) =
            self.doc.get(ROOT, "documents").map_err(am_err)?
        else {
            return Ok(out);
        };
        let keys: Vec<String> = self.doc.keys(&docs_id).collect();
        for rel_path in keys {
            if let Some((Value::Object(ObjType::Map), obj)) =
                self.doc.get(&docs_id, rel_path.as_str()).map_err(am_err)?
            {
                let kind = read_string(&self.doc, &obj, "kind").unwrap_or_default();
                let is_flat_file = match self.doc.get(&obj, "is_flat_file").map_err(am_err)? {
                    Some((Value::Scalar(s), _)) => {
                        matches!(s.as_ref(), ScalarValue::Boolean(true))
                    }
                    _ => false,
                };
                let content = match self.doc.get(&obj, "content").map_err(am_err)? {
                    Some((Value::Object(ObjType::Text), text_id)) => {
                        self.doc.text(&text_id).map_err(am_err)?
                    }
                    _ => read_string(&self.doc, &obj, "content").unwrap_or_default(),
                };
                let source_hash_at_translation =
                    read_i64(&self.doc, &obj, "source_hash_at_translation");
                let updated_at = read_i64(&self.doc, &obj, "updated_at");
                let origin = read_string(&self.doc, &obj, "origin");
                out.insert(
                    rel_path,
                    DocumentDocValue {
                        kind,
                        is_flat_file,
                        content,
                        source_hash_at_translation,
                        updated_at,
                        origin,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Reads all plain-text documents stored under `documents` at historical `heads`.
    pub fn read_documents_at(
        &self,
        heads: &[ChangeHash],
    ) -> Result<IndexMap<String, DocumentDocValue>, PolyglotError> {
        let mut out = IndexMap::new();
        if heads.is_empty() {
            return Ok(out);
        }
        let Some((Value::Object(ObjType::Map), docs_id)) =
            self.doc.get_at(ROOT, "documents", heads).map_err(am_err)?
        else {
            return Ok(out);
        };
        let keys: Vec<String> = self.doc.keys_at(&docs_id, heads).collect();
        for rel_path in keys {
            if let Some((Value::Object(ObjType::Map), obj)) = self
                .doc
                .get_at(&docs_id, rel_path.as_str(), heads)
                .map_err(am_err)?
            {
                let kind = read_string_at(&self.doc, &obj, "kind", heads).unwrap_or_default();
                let is_flat_file = match self
                    .doc
                    .get_at(&obj, "is_flat_file", heads)
                    .map_err(am_err)?
                {
                    Some((Value::Scalar(s), _)) => {
                        matches!(s.as_ref(), ScalarValue::Boolean(true))
                    }
                    _ => false,
                };
                let content = match self.doc.get_at(&obj, "content", heads).map_err(am_err)? {
                    Some((Value::Object(ObjType::Text), text_id)) => {
                        self.doc.text_at(&text_id, heads).map_err(am_err)?
                    }
                    _ => read_string_at(&self.doc, &obj, "content", heads).unwrap_or_default(),
                };
                let source_hash_at_translation =
                    read_i64_at(&self.doc, &obj, "source_hash_at_translation", heads);
                let updated_at = read_i64_at(&self.doc, &obj, "updated_at", heads);
                let origin = read_string_at(&self.doc, &obj, "origin", heads);
                out.insert(
                    rel_path,
                    DocumentDocValue {
                        kind,
                        is_flat_file,
                        content,
                        source_hash_at_translation,
                        updated_at,
                        origin,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Computes only the file, message and term keys touched between `before` and `after` heads
    /// without cloning or forking the Automerge document.
    pub(crate) fn diff_touched_keys(
        &mut self,
        before: &[ChangeHash],
        after: &[ChangeHash],
    ) -> LocaleTouchedKeys {
        let mut touched = LocaleTouchedKeys::default();
        for patch in self.doc.diff(before, after) {
            let Some((_, Prop::Map(section))) = patch.path.first() else {
                continue;
            };
            let key = if let Some((_, Prop::Map(k))) = patch.path.get(1) {
                Some(k.as_str())
            } else if patch.path.len() == 1 {
                match &patch.action {
                    PatchAction::PutMap { key, .. } | PatchAction::DeleteMap { key } => {
                        Some(key.as_str())
                    }
                    _ => None,
                }
            } else {
                None
            };
            let Some(key) = key else {
                continue;
            };
            match section.as_str() {
                "files" => {
                    touched.files.insert(key.to_string());
                }
                "messages" => {
                    touched.messages.insert(key.to_string());
                }
                "terms" => {
                    touched.terms.insert(key.to_string());
                }
                "documents" => {
                    touched.documents.insert(key.to_string());
                }
                "message_notes" => {
                    touched.message_notes.insert(key.to_string());
                }
                "document_notes" => {
                    touched.document_notes.insert(key.to_string());
                }
                _ => {}
            }
        }
        touched
    }

    /// Resolves a root section map (`"messages"`, `"terms"` or `"files"`) at `heads` once per commit.
    pub(crate) fn section_map_at(
        &self,
        section: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<ObjId>, PolyglotError> {
        if heads.is_empty() {
            return Ok(None);
        }
        match self.doc.get_at(ROOT, section, heads).map_err(am_err)? {
            Some((Value::Object(ObjType::Map), id)) => Ok(Some(id)),
            _ => Ok(None),
        }
    }

    /// Reads a single entry from a pre-resolved `section_id` map at `heads` without forking.
    pub(crate) fn read_entry_in_section_at(
        &self,
        section_id: Option<&ObjId>,
        key: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<EntryDocValue>, PolyglotError> {
        let Some(section_id) = section_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), entry_id)) =
            self.doc.get_at(section_id, key, heads).map_err(am_err)?
        else {
            return Ok(None);
        };
        let file = read_string_at(&self.doc, &entry_id, "file", heads).unwrap_or_default();
        let body = read_text_at(&self.doc, &entry_id, "body", heads)?.unwrap_or_default();
        let comment = read_text_at(&self.doc, &entry_id, "comment", heads)?;
        let attributes = read_attributes_at(&self.doc, &entry_id, heads)?;
        let approved_identical_source_hash = read_i64_at(
            &self.doc,
            &entry_id,
            "approved_identical_source_hash",
            heads,
        );
        Ok(Some(EntryDocValue {
            file,
            body,
            attributes,
            comment,
            approved_identical_source_hash,
        }))
    }

    /// Reads only the fields needed for history diffing (`file`, `body` and `comment`)
    /// for a single entry from a pre-resolved `section_id` map at `heads`.
    pub(crate) fn read_entry_history_fields_in_section_at(
        &self,
        section_id: Option<&ObjId>,
        key: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<EntryDocValue>, PolyglotError> {
        let Some(section_id) = section_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), entry_id)) =
            self.doc.get_at(section_id, key, heads).map_err(am_err)?
        else {
            return Ok(None);
        };
        let file = read_string_at(&self.doc, &entry_id, "file", heads).unwrap_or_default();
        let body = read_text_at(&self.doc, &entry_id, "body", heads)?.unwrap_or_default();
        let comment = read_text_at(&self.doc, &entry_id, "comment", heads)?;
        Ok(Some(EntryDocValue {
            file,
            body,
            attributes: IndexMap::new(),
            comment,
            approved_identical_source_hash: None,
        }))
    }

    /// Reads a single file metadata record from a pre-resolved `files_id` map at `heads` without forking.
    pub(crate) fn read_file_in_section_at(
        &self,
        files_id: Option<&ObjId>,
        rel_path: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<FileDocMeta>, PolyglotError> {
        let Some(files_id) = files_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), file_id)) =
            self.doc.get_at(files_id, rel_path, heads).map_err(am_err)?
        else {
            return Ok(None);
        };
        let is_flat_file = match self
            .doc
            .get_at(&file_id, "is_flat_file", heads)
            .map_err(am_err)?
        {
            Some((Value::Scalar(s), _)) => matches!(s.as_ref(), ScalarValue::Boolean(true)),
            _ => false,
        };
        let resource_comments =
            read_string_list_at(&self.doc, &file_id, "resource_comments", heads)?;
        let entry_order = read_string_list_at(&self.doc, &file_id, "entry_order", heads)?;
        Ok(Some(FileDocMeta {
            is_flat_file,
            resource_comments,
            entry_order,
        }))
    }

    /// Reads a single plain-text document record from a pre-resolved `docs_id` map at `heads`
    /// without scanning other documents or forking the Automerge document.
    pub(crate) fn read_document_in_section_at(
        &self,
        docs_id: Option<&ObjId>,
        rel_path: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<DocumentDocValue>, PolyglotError> {
        let Some(docs_id) = docs_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), obj)) =
            self.doc.get_at(docs_id, rel_path, heads).map_err(am_err)?
        else {
            return Ok(None);
        };
        let kind = read_string_at(&self.doc, &obj, "kind", heads).unwrap_or_default();
        let is_flat_file = match self
            .doc
            .get_at(&obj, "is_flat_file", heads)
            .map_err(am_err)?
        {
            Some((Value::Scalar(s), _)) => matches!(s.as_ref(), ScalarValue::Boolean(true)),
            _ => false,
        };
        let content = match self.doc.get_at(&obj, "content", heads).map_err(am_err)? {
            Some((Value::Object(ObjType::Text), text_id)) => {
                self.doc.text_at(&text_id, heads).map_err(am_err)?
            }
            _ => read_string_at(&self.doc, &obj, "content", heads).unwrap_or_default(),
        };
        let source_hash_at_translation =
            read_i64_at(&self.doc, &obj, "source_hash_at_translation", heads);
        let updated_at = read_i64_at(&self.doc, &obj, "updated_at", heads);
        let origin = read_string_at(&self.doc, &obj, "origin", heads);
        Ok(Some(DocumentDocValue {
            kind,
            is_flat_file,
            content,
            source_hash_at_translation,
            updated_at,
            origin,
        }))
    }

    fn upsert_entry(
        &mut self,
        section: &str,
        id: &str,
        entry: &EntryDocValue,
    ) -> Result<(), PolyglotError> {
        let section_id = self.ensure_root_map(section)?;
        let entry_obj = self.ensure_child_map(&section_id, id)?;

        if read_string(&self.doc, &entry_obj, "file").as_deref() != Some(entry.file.as_str()) {
            self.doc
                .put(&entry_obj, "file", entry.file.as_str())
                .map_err(am_err)?;
        }
        self.put_or_update_text(&entry_obj, "body", &entry.body)?;
        self.sync_attributes(&entry_obj, &entry.attributes)?;
        self.sync_optional_text(&entry_obj, "comment", entry.comment.as_deref())?;
        let existing_approved = read_i64(&self.doc, &entry_obj, "approved_identical_source_hash");
        if existing_approved != entry.approved_identical_source_hash {
            match entry.approved_identical_source_hash {
                Some(h) => {
                    self.doc
                        .put(&entry_obj, "approved_identical_source_hash", h)
                        .map_err(am_err)?;
                }
                None => {
                    self.doc
                        .put(&entry_obj, "approved_identical_source_hash", ())
                        .map_err(am_err)?;
                }
            }
        }
        Ok(())
    }

    fn sync_attributes(
        &mut self,
        entry_obj: &ObjId,
        attrs: &IndexMap<String, String>,
    ) -> Result<(), PolyglotError> {
        let attrs_obj = self.ensure_child_map(entry_obj, "attributes")?;
        let existing_keys: Vec<String> = self.doc.keys(&attrs_obj).collect();
        for old_key in existing_keys {
            if !attrs.contains_key(&old_key) {
                self.doc.delete(&attrs_obj, old_key).map_err(am_err)?;
            }
        }
        for (k, v) in attrs {
            self.put_or_update_text(&attrs_obj, k, v)?;
        }
        Ok(())
    }

    fn sync_optional_text(
        &mut self,
        obj: &ObjId,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), PolyglotError> {
        match value {
            Some(text) => self.put_or_update_text(obj, key, text),
            None => {
                let is_already_null = matches!(
                    self.doc.get(obj, key).map_err(am_err)?,
                    Some((Value::Scalar(s), _)) if matches!(s.as_ref(), ScalarValue::Null)
                );
                if !is_already_null {
                    self.doc.put(obj, key, ()).map_err(am_err)?;
                }
                Ok(())
            }
        }
    }

    fn put_or_update_text(
        &mut self,
        obj: &ObjId,
        key: &str,
        new_text: &str,
    ) -> Result<(), PolyglotError> {
        if read_string(&self.doc, obj, key).as_deref() != Some(new_text) {
            self.doc.put(obj, key, new_text).map_err(am_err)?;
        }
        Ok(())
    }

    fn replace_string_list(
        &mut self,
        obj: &ObjId,
        key: &str,
        items: &[String],
    ) -> Result<(), PolyglotError> {
        let existing = self.read_string_list(obj, key)?;
        if existing == items {
            return Ok(());
        }
        let list_id = match self.doc.get(obj, key).map_err(am_err)? {
            Some((Value::Object(ObjType::List), id)) => id,
            _ => self
                .doc
                .put_object(obj, key, ObjType::List)
                .map_err(am_err)?,
        };
        // Minimal LCS-based splice so concurrent appends from different peers preserve both items
        // instead of replacing the entire ObjType::List object.
        let lcs = compute_lcs_indices(&existing, items);
        // Delete items not in LCS from right to left so indices stay valid.
        let keep_old: std::collections::HashSet<usize> = lcs.iter().map(|&(o, _)| o).collect();
        for old_ix in (0..existing.len()).rev() {
            if !keep_old.contains(&old_ix) {
                self.doc.delete(&list_id, old_ix).map_err(am_err)?;
            }
        }
        // Insert new items not in LCS at their target positions from left to right.
        let keep_new: std::collections::HashSet<usize> = lcs.iter().map(|&(_, n)| n).collect();
        for (new_ix, item) in items.iter().enumerate() {
            if !keep_new.contains(&new_ix) {
                self.doc
                    .insert(&list_id, new_ix, item.as_str())
                    .map_err(am_err)?;
            }
        }
        Ok(())
    }

    fn read_string_list(&self, obj: &ObjId, key: &str) -> Result<Vec<String>, PolyglotError> {
        let Some((Value::Object(ObjType::List), list_id)) =
            self.doc.get(obj, key).map_err(am_err)?
        else {
            return Ok(Vec::new());
        };
        let len = self.doc.length(&list_id);
        let mut out = Vec::with_capacity(len);
        for ix in 0..len {
            if let Some((Value::Scalar(s), _)) = self.doc.get(&list_id, ix).map_err(am_err)?
                && let ScalarValue::Str(text) = s.as_ref()
            {
                out.push(text.to_string());
            }
        }
        Ok(out)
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

    fn read_entry_map(
        &self,
        section: &str,
    ) -> Result<IndexMap<String, EntryDocValue>, PolyglotError> {
        let mut out = IndexMap::new();
        let Some((Value::Object(ObjType::Map), section_id)) =
            self.doc.get(ROOT, section).map_err(am_err)?
        else {
            return Ok(out);
        };
        let keys: Vec<String> = self.doc.keys(&section_id).collect();
        for key in keys {
            if let Some((Value::Object(ObjType::Map), entry_id)) =
                self.doc.get(&section_id, key.as_str()).map_err(am_err)?
            {
                let file = read_string(&self.doc, &entry_id, "file").unwrap_or_default();
                let body = read_text(&self.doc, &entry_id, "body")?.unwrap_or_default();
                let comment = read_text(&self.doc, &entry_id, "comment")?;
                let attributes = read_attributes(&self.doc, &entry_id)?;
                let approved_identical_source_hash =
                    read_i64(&self.doc, &entry_id, "approved_identical_source_hash");
                out.insert(
                    key,
                    EntryDocValue {
                        file,
                        body,
                        attributes,
                        comment,
                        approved_identical_source_hash,
                    },
                );
            }
        }
        Ok(out)
    }
}

fn read_string(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<String> {
    match doc.get(obj, key).ok()? {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => Some(text.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn read_text(doc: &AutoCommit, obj: &ObjId, key: &str) -> Result<Option<String>, PolyglotError> {
    match doc.get(obj, key).map_err(am_err)? {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => Ok(Some(text.to_string())),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn read_attributes(
    doc: &AutoCommit,
    entry_id: &ObjId,
) -> Result<IndexMap<String, String>, PolyglotError> {
    let mut attrs = IndexMap::new();
    let Some((Value::Object(ObjType::Map), attrs_id)) =
        doc.get(entry_id, "attributes").map_err(am_err)?
    else {
        return Ok(attrs);
    };
    let keys: Vec<String> = doc.keys(&attrs_id).collect();
    for k in keys {
        if let Some(val) = read_text(doc, &attrs_id, &k)? {
            attrs.insert(k, val);
        }
    }
    Ok(attrs)
}

fn read_string_at(
    doc: &AutoCommit,
    obj: &ObjId,
    key: &str,
    heads: &[ChangeHash],
) -> Option<String> {
    match doc.get_at(obj, key, heads).ok()? {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => Some(text.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn read_text_at(
    doc: &AutoCommit,
    obj: &ObjId,
    key: &str,
    heads: &[ChangeHash],
) -> Result<Option<String>, PolyglotError> {
    match doc.get_at(obj, key, heads).map_err(am_err)? {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => Ok(Some(text.to_string())),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn read_attributes_at(
    doc: &AutoCommit,
    entry_id: &ObjId,
    heads: &[ChangeHash],
) -> Result<IndexMap<String, String>, PolyglotError> {
    let mut attrs = IndexMap::new();
    let Some((Value::Object(ObjType::Map), attrs_id)) =
        doc.get_at(entry_id, "attributes", heads).map_err(am_err)?
    else {
        return Ok(attrs);
    };
    let keys: Vec<String> = doc.keys_at(&attrs_id, heads).collect();
    for k in keys {
        if let Some(val) = read_text_at(doc, &attrs_id, &k, heads)? {
            attrs.insert(k, val);
        }
    }
    Ok(attrs)
}

fn read_string_list_at(
    doc: &AutoCommit,
    obj: &ObjId,
    key: &str,
    heads: &[ChangeHash],
) -> Result<Vec<String>, PolyglotError> {
    let Some((Value::Object(ObjType::List), list_id)) =
        doc.get_at(obj, key, heads).map_err(am_err)?
    else {
        return Ok(Vec::new());
    };
    let len = doc.length_at(&list_id, heads);
    let mut out = Vec::with_capacity(len);
    for ix in 0..len {
        if let Some((Value::Scalar(s), _)) = doc.get_at(&list_id, ix, heads).map_err(am_err)?
            && let ScalarValue::Str(text) = s.as_ref()
        {
            out.push(text.to_string());
        }
    }
    Ok(out)
}

pub(crate) fn source_format_tag(format: SourceFormat) -> &'static str {
    match format {
        SourceFormat::IcuV2 => "icu_v2",
    }
}

pub(crate) fn parse_source_format_tag(_tag: &str) -> SourceFormat {
    SourceFormat::IcuV2
}

pub(crate) fn encode_heads(heads: &[ChangeHash]) -> Vec<u8> {
    let mut out = Vec::with_capacity(heads.len() * 32);
    for h in heads {
        out.extend_from_slice(h.as_ref());
    }
    out
}

pub(crate) fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn read_i64(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<i64> {
    match doc.get(obj, key).ok()?? {
        (Value::Scalar(s), _) => match s.as_ref() {
            ScalarValue::Int(v) => Some(*v),
            ScalarValue::Uint(v) => i64::try_from(*v).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn read_i64_at(doc: &AutoCommit, obj: &ObjId, key: &str, heads: &[ChangeHash]) -> Option<i64> {
    match doc.get_at(obj, key, heads).ok()?? {
        (Value::Scalar(s), _) => match s.as_ref() {
            ScalarValue::Int(v) => Some(*v),
            ScalarValue::Uint(v) => i64::try_from(*v).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn read_u64(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<u64> {
    match doc.get(obj, key).ok()?? {
        (Value::Scalar(s), _) => match s.as_ref() {
            ScalarValue::Uint(v) => Some(*v),
            ScalarValue::Int(v) => u64::try_from(*v).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn read_u64_at(doc: &AutoCommit, obj: &ObjId, key: &str, heads: &[ChangeHash]) -> Option<u64> {
    match doc.get_at(obj, key, heads).ok()?? {
        (Value::Scalar(s), _) => match s.as_ref() {
            ScalarValue::Uint(v) => Some(*v),
            ScalarValue::Int(v) => u64::try_from(*v).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn read_crdt_text(doc: &AutoCommit, obj: &ObjId, key: &str) -> Result<String, PolyglotError> {
    match doc.get(obj, key).map_err(am_err)? {
        Some((Value::Object(ObjType::Text), text_id)) => doc.text(&text_id).map_err(am_err),
        _ => Ok(read_string(doc, obj, key).unwrap_or_default()),
    }
}

fn read_crdt_text_at(
    doc: &AutoCommit,
    obj: &ObjId,
    key: &str,
    heads: &[ChangeHash],
) -> Result<String, PolyglotError> {
    match doc.get_at(obj, key, heads).map_err(am_err)? {
        Some((Value::Object(ObjType::Text), text_id)) => {
            doc.text_at(&text_id, heads).map_err(am_err)
        }
        _ => Ok(read_string_at(doc, obj, key, heads).unwrap_or_default()),
    }
}

fn char_offset_for_line(content: &str, target_line: usize) -> usize {
    if target_line == 0 {
        return 0;
    }
    let mut current_line = 0usize;
    let mut char_idx = 0usize;
    for ch in content.chars() {
        char_idx += 1;
        if ch == '\n' {
            current_line += 1;
            if current_line == target_line {
                return char_idx;
            }
        }
    }
    char_idx
}

fn line_for_char_offset(content: &str, target_char_offset: usize) -> usize {
    let mut line = 0usize;
    for (idx, ch) in content.chars().enumerate() {
        if idx >= target_char_offset {
            break;
        }
        if ch == '\n' {
            line += 1;
        }
    }
    line
}

fn init_locale_doc_roots(
    doc: &mut AutoCommit,
    source_format: SourceFormat,
) -> Result<(), PolyglotError> {
    doc.put(ROOT, "schema_version", DOC_SCHEMA_VERSION)
        .map_err(am_err)?;
    doc.put(ROOT, "source_format", source_format_tag(source_format))
        .map_err(am_err)?;
    doc.put_object(ROOT, "files", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "messages", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "terms", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "documents", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "message_notes", ObjType::Map)
        .map_err(am_err)?;
    doc.put_object(ROOT, "document_notes", ObjType::Map)
        .map_err(am_err)?;
    Ok(())
}

/// Computes index pairs `(old_ix, new_ix)` of a longest common subsequence between `old` and `new`.
fn compute_lcs_indices(old: &[String], new: &[String]) -> Vec<(usize, usize)> {
    let m = old.len();
    let n = new.len();
    if m == 0 || n == 0 {
        return Vec::new();
    }
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if old[i] == new[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }
    let mut pairs = Vec::with_capacity(dp[0][0] as usize);
    let (mut i, mut j) = (0, 0);
    while i < m && j < n {
        if old[i] == new[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

fn collect_distinct_scalar_strs(
    doc: &AutoCommit,
    obj_id: &ObjId,
    field: &str,
    distinct: &mut Vec<String>,
) -> Result<(), PolyglotError> {
    for (fval, _) in doc.get_all(obj_id, field).map_err(am_err)? {
        let Value::Scalar(s) = fval else { continue };
        let ScalarValue::Str(text) = s.as_ref() else {
            continue;
        };
        let owned = text.to_string();
        if !distinct.contains(&owned) {
            distinct.push(owned);
        }
    }
    Ok(())
}

fn merge_entry_obj_into(
    doc: &AutoCommit,
    obj: &ObjId,
    merged: &mut EntryDocValue,
) -> Result<(), PolyglotError> {
    if merged.file.is_empty()
        && let Some(f) = read_string(doc, obj, "file")
    {
        merged.file = f;
    }
    if merged.body.is_empty()
        && let Some(b) = read_text(doc, obj, "body")?
    {
        merged.body = b;
    }
    if merged.comment.is_none() {
        merged.comment = read_text(doc, obj, "comment")?;
    }
    if merged.approved_identical_source_hash.is_none() {
        merged.approved_identical_source_hash =
            read_i64(doc, obj, "approved_identical_source_hash");
    }
    for (ak, av) in read_attributes(doc, obj)? {
        merged.attributes.entry(ak).or_insert(av);
    }
    Ok(())
}

fn am_err(err: automerge::AutomergeError) -> PolyglotError {
    PolyglotError::Storage(format!("automerge error: {err}"))
}
