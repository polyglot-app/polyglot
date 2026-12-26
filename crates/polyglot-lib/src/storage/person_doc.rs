//! Per-person Automerge CRDT document wrapper for user profiles, enabling conflict-free
//! multi-device edits and future P2P synchronization across peers.
//!
//! Document structure (`schema_version = 1`):
//! ```json
//! {
//!   "schema_version": 1,
//!   "person_id": "<uuidv4>",
//!   "display_name": "Jane Doe",
//!   "email": null,
//!   "languages": {
//!     "en-US": { "proficiency": "fluent", "added_at": 1734836400000 },
//!     "fr":    { "proficiency": "fluent", "added_at": 1734836412000 }
//!   },
//!   "updated_at": 1734836412000
//! }
//! ```

use crate::error::PolyglotError;
use crate::storage::automerge_doc::{IncrementalCommit, encode_heads};
use automerge::sync::SyncDoc;
use automerge::transaction::Transactable;
use automerge::{
    ActorId, AutoCommit, ChangeHash, ObjId, ObjType, ROOT, ReadDoc, ScalarValue, Value,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Canonical Automerge document schema version for person profiles.
pub const PERSON_DOC_SCHEMA_VERSION: u64 = 1;

/// Default proficiency tag recorded on entries in the `languages` map.
pub const DEFAULT_LANGUAGE_PROFICIENCY: &str = "fluent";

/// Materialized snapshot of a person's profile read from a [`PersonDoc`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonProfileSnapshot {
    /// Stable UUIDv4 identifier for the person.
    pub person_id: String,
    /// Human-readable display name / username.
    pub display_name: String,
    /// Optional email address (persisted for future Pro peer identity).
    pub email: Option<String>,
    /// Sorted list of canonical BCP 47 language tags the person knows.
    pub languages: Vec<String>,
    /// Last profile update timestamp in Unix epoch milliseconds.
    pub updated_at: i64,
}

/// Typed wrapper around `automerge::AutoCommit` for one person's profile document.
pub struct PersonDoc {
    doc: AutoCommit,
}

impl PersonDoc {
    /// Creates a new Automerge document for a person's profile.
    pub fn new(
        person_id: &str,
        display_name: &str,
        email: Option<&str>,
        languages: &[String],
        now_ms: i64,
    ) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new();
        doc.put(ROOT, "schema_version", PERSON_DOC_SCHEMA_VERSION)
            .map_err(am_err)?;
        doc.put(ROOT, "person_id", person_id).map_err(am_err)?;
        doc.put(ROOT, "display_name", display_name)
            .map_err(am_err)?;
        match email.map(str::trim).filter(|e| !e.is_empty()) {
            Some(addr) => doc.put(ROOT, "email", addr).map_err(am_err)?,
            None => doc.put(ROOT, "email", ()).map_err(am_err)?,
        }
        let langs_id = doc
            .put_object(ROOT, "languages", ObjType::Map)
            .map_err(am_err)?;
        for lang in normalize_languages(languages) {
            let entry_id = doc
                .put_object(&langs_id, lang.as_str(), ObjType::Map)
                .map_err(am_err)?;
            doc.put(&entry_id, "proficiency", DEFAULT_LANGUAGE_PROFICIENCY)
                .map_err(am_err)?;
            doc.put(&entry_id, "added_at", now_ms).map_err(am_err)?;
        }
        doc.put(ROOT, "updated_at", now_ms).map_err(am_err)?;
        Ok(Self { doc })
    }

    /// Hydrates a [`PersonDoc`] from a compacted snapshot plus incremental change blobs.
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

    /// Applies incremental Automerge change bytes received from a remote peer.
    pub fn load_incremental(&mut self, bytes: &[u8]) -> Result<(), PolyglotError> {
        self.doc.load_incremental(bytes).map_err(am_err)?;
        Ok(())
    }

    /// Sets the Automerge actor ID used for subsequent local commits.
    pub fn set_actor(&mut self, actor: [u8; 16]) {
        self.doc.set_actor(ActorId::from(actor));
    }

    /// Returns the current Automerge head hashes.
    pub fn heads(&mut self) -> Vec<ChangeHash> {
        self.doc.get_heads()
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
            PolyglotError::Storage(format!("invalid person automerge sync message: {err}"))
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

    /// Merges another [`PersonDoc`] into `self` using Automerge CRDT semantics.
    pub fn merge(&mut self, other: &mut Self) -> Result<(), PolyglotError> {
        self.doc.merge(&mut other.doc).map_err(am_err)?;
        Ok(())
    }

    /// Diff-updates the person's profile fields (`display_name`, `email`, `languages`).
    ///
    /// Returns `Ok(true)` if any field actually changed, or `Ok(false)` on a no-op update.
    pub fn update_profile(
        &mut self,
        display_name: &str,
        email: Option<&str>,
        languages: &[String],
        now_ms: i64,
    ) -> Result<bool, PolyglotError> {
        let mut changed = false;

        let cur_name = read_str(&self.doc, &ROOT, "display_name");
        if cur_name.as_deref() != Some(display_name) {
            self.doc
                .put(ROOT, "display_name", display_name)
                .map_err(am_err)?;
            changed = true;
        }

        let norm_email = email.map(str::trim).filter(|e| !e.is_empty());
        let cur_email = read_str(&self.doc, &ROOT, "email");
        if cur_email.as_deref() != norm_email {
            match norm_email {
                Some(addr) => self.doc.put(ROOT, "email", addr).map_err(am_err)?,
                None => self.doc.put(ROOT, "email", ()).map_err(am_err)?,
            }
            changed = true;
        }

        let langs_id = self.ensure_languages_map()?;
        let desired: BTreeSet<String> = normalize_languages(languages).into_iter().collect();
        let existing: BTreeSet<String> = self.doc.keys(&langs_id).collect();

        for removed in existing.difference(&desired) {
            self.doc
                .delete(&langs_id, removed.as_str())
                .map_err(am_err)?;
            changed = true;
        }
        for added in desired.difference(&existing) {
            let entry_id = self
                .doc
                .put_object(&langs_id, added.as_str(), ObjType::Map)
                .map_err(am_err)?;
            self.doc
                .put(&entry_id, "proficiency", DEFAULT_LANGUAGE_PROFICIENCY)
                .map_err(am_err)?;
            self.doc
                .put(&entry_id, "added_at", now_ms)
                .map_err(am_err)?;
            changed = true;
        }

        if changed {
            self.doc.put(ROOT, "updated_at", now_ms).map_err(am_err)?;
        }
        Ok(changed)
    }

    /// Commits pending mutations and returns incremental change bytes, or `None` if nothing changed.
    pub fn commit_incremental(
        &mut self,
        message: Option<&str>,
    ) -> Result<Option<IncrementalCommit>, PolyglotError> {
        let mut opts = automerge::transaction::CommitOptions::default();
        if let Some(msg) = message {
            opts = opts.with_message(msg.to_string());
        }
        let Some(hash) = self.doc.commit_with(opts) else {
            return Ok(None);
        };
        let Some(change) = self.doc.get_change_by_hash(&hash) else {
            return Ok(None);
        };
        let change_bytes = change.raw_bytes().to_vec();
        let actor_id = self.doc.get_actor().to_hex_string();
        let heads = encode_heads(&self.doc.get_heads());
        Ok(Some(IncrementalCommit {
            change_hash: hash.0.to_vec(),
            change_bytes,
            actor_id,
            heads,
        }))
    }

    /// Serializes the full compacted Automerge document binary snapshot.
    pub fn save(&mut self) -> Vec<u8> {
        self.doc.save()
    }

    /// Returns the encoded current Automerge head hashes.
    pub fn heads_bytes(&mut self) -> Vec<u8> {
        encode_heads(&self.doc.get_heads())
    }

    /// Reads the current profile state from the Automerge document.
    pub fn snapshot(&self) -> Result<PersonProfileSnapshot, PolyglotError> {
        let person_id = read_str(&self.doc, &ROOT, "person_id").unwrap_or_default();
        let display_name = read_str(&self.doc, &ROOT, "display_name").unwrap_or_default();
        let email = read_str(&self.doc, &ROOT, "email");
        let updated_at = read_i64(&self.doc, &ROOT, "updated_at").unwrap_or(0);
        let mut languages = Vec::new();
        if let Some((Value::Object(ObjType::Map), langs_id)) =
            self.doc.get(ROOT, "languages").map_err(am_err)?
        {
            for key in self.doc.keys(&langs_id) {
                let trimmed = key.trim();
                if !trimmed.is_empty() {
                    languages.push(trimmed.to_string());
                }
            }
        }
        languages.sort();
        languages.dedup();
        Ok(PersonProfileSnapshot {
            person_id,
            display_name,
            email,
            languages,
            updated_at,
        })
    }

    fn ensure_languages_map(&mut self) -> Result<ObjId, PolyglotError> {
        if let Some((Value::Object(ObjType::Map), id)) =
            self.doc.get(ROOT, "languages").map_err(am_err)?
        {
            return Ok(id);
        }
        self.doc
            .put_object(ROOT, "languages", ObjType::Map)
            .map_err(am_err)
    }
}

/// Normalizes and deduplicates a list of BCP 47 language tags in sorted order.
pub fn normalize_languages(languages: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for raw in languages {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            set.insert(trimmed.to_string());
        }
    }
    set.into_iter().collect()
}

fn read_str(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<String> {
    match doc.get(obj, key).ok().flatten() {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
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

fn am_err(err: automerge::AutomergeError) -> PolyglotError {
    PolyglotError::Storage(format!("Automerge person profile error: {err}"))
}
