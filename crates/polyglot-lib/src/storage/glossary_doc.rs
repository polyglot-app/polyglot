//! Per-glossary Automerge document wrapper for CAT glossaries (Protected Terms, Terminology
//! and Forbidden Terms), enabling edit history and future P2P synchronization.

use crate::error::PolyglotError;
use crate::storage::automerge_doc::{IncrementalCommit, encode_heads};
use crate::storage::glossary::{GlossaryKind, GlossaryTermRecord, GlossaryTranslationRecord};
use automerge::sync::SyncDoc;
use automerge::transaction::{CommitOptions, Transactable};
use automerge::{
    ActorId, AutoCommit, ChangeHash, ObjId, ObjType, PatchAction, Prop, ROOT, ReadDoc, ScalarValue,
    Value,
};
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};

/// Canonical Automerge document schema version for glossaries.
pub const GLOSSARY_DOC_SCHEMA_VERSION: u64 = 1;

/// Snapshot of a glossary term read from a [`GlossaryDoc`] at a specific revision.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryTermSnapshot {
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
    /// Optional preferred replacement for forbidden terms.
    pub replacement: Option<String>,
    /// Per-locale approved translations keyed by locale tag.
    pub translations: IndexMap<String, GlossaryTranslationRecord>,
}

/// Typed wrapper around `automerge::AutoCommit` for one glossary document.
pub struct GlossaryDoc {
    doc: AutoCommit,
}

impl GlossaryDoc {
    /// Creates a new Automerge document for a glossary.
    pub fn new(
        name: &str,
        kind: GlossaryKind,
        source_locale: &str,
        description: Option<&str>,
        is_global: bool,
        workspace_root: Option<&str>,
    ) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new();
        doc.put(ROOT, "schema_version", GLOSSARY_DOC_SCHEMA_VERSION)
            .map_err(am_err)?;
        doc.put(ROOT, "name", name).map_err(am_err)?;
        doc.put(ROOT, "kind", kind.as_str()).map_err(am_err)?;
        doc.put(ROOT, "source_locale", source_locale)
            .map_err(am_err)?;
        match description {
            Some(desc) => doc.put(ROOT, "description", desc).map_err(am_err)?,
            None => doc.put(ROOT, "description", ()).map_err(am_err)?,
        }
        doc.put(ROOT, "is_global", is_global).map_err(am_err)?;
        // Machine-local `workspace_root` is kept in SQLite only (never synced in Automerge).
        let _ = workspace_root;
        doc.put(ROOT, "workspace_root", ()).map_err(am_err)?;
        doc.put_object(ROOT, "terms", ObjType::Map)
            .map_err(am_err)?;
        Ok(Self { doc })
    }

    /// Creates a new [`GlossaryDoc`] with a deterministic genesis actor and timestamp `0`.
    pub fn new_with_actor(
        name: &str,
        kind: GlossaryKind,
        source_locale: &str,
        description: Option<&str>,
        is_global: bool,
        genesis_actor: [u8; 16],
    ) -> Result<Self, PolyglotError> {
        let mut doc = AutoCommit::new().with_actor(ActorId::from(genesis_actor));
        doc.put(ROOT, "schema_version", GLOSSARY_DOC_SCHEMA_VERSION)
            .map_err(am_err)?;
        doc.put(ROOT, "name", name).map_err(am_err)?;
        doc.put(ROOT, "kind", kind.as_str()).map_err(am_err)?;
        doc.put(ROOT, "source_locale", source_locale)
            .map_err(am_err)?;
        match description {
            Some(desc) => doc.put(ROOT, "description", desc).map_err(am_err)?,
            None => doc.put(ROOT, "description", ()).map_err(am_err)?,
        }
        doc.put(ROOT, "is_global", is_global).map_err(am_err)?;
        doc.put(ROOT, "workspace_root", ()).map_err(am_err)?;
        doc.put_object(ROOT, "terms", ObjType::Map)
            .map_err(am_err)?;
        doc.commit_with(CommitOptions::default().with_time(0));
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
            PolyglotError::Storage(format!("invalid glossary automerge sync message: {err}"))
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

    /// Returns all distinct competing translations for `(term_id, locale)`.
    pub fn conflicting_translations(
        &self,
        term_id: &str,
        locale: &str,
    ) -> Result<Vec<String>, PolyglotError> {
        let Some((Value::Object(ObjType::Map), terms_id)) =
            self.doc.get(ROOT, "terms").map_err(am_err)?
        else {
            return Ok(Vec::new());
        };
        let Some((Value::Object(ObjType::Map), term_obj)) =
            self.doc.get(&terms_id, term_id).map_err(am_err)?
        else {
            return Ok(Vec::new());
        };
        let Some((Value::Object(ObjType::Map), trans_id)) =
            self.doc.get(&term_obj, "translations").map_err(am_err)?
        else {
            return Ok(Vec::new());
        };
        let mut distinct = Vec::new();
        for (val, loc_obj) in self.doc.get_all(&trans_id, locale).map_err(am_err)? {
            if matches!(val, Value::Object(ObjType::Map)) {
                collect_distinct_str_values(&self.doc, &loc_obj, "translation", &mut distinct)?;
            }
        }
        Ok(distinct)
    }

    /// Hydrates a [`GlossaryDoc`] from a compacted snapshot plus incremental change blobs.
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

    /// Updates top-level glossary metadata.
    pub fn update_metadata(
        &mut self,
        name: &str,
        description: Option<&str>,
        is_global: bool,
        _workspace_root: Option<&str>,
    ) -> Result<(), PolyglotError> {
        self.put_or_update_text(&ROOT, "name", name)?;
        self.sync_optional_text(&ROOT, "description", description)?;
        self.put_bool_if_changed(&ROOT, "is_global", is_global)?;
        self.put_opt_str_if_changed(&ROOT, "workspace_root", None)?;
        Ok(())
    }

    /// Updates only the scope fields (`is_global`; machine-local `workspace_root` stays in SQLite).
    pub fn update_scope(
        &mut self,
        is_global: bool,
        _workspace_root: Option<&str>,
    ) -> Result<(), PolyglotError> {
        self.put_bool_if_changed(&ROOT, "is_global", is_global)?;
        self.put_opt_str_if_changed(&ROOT, "workspace_root", None)?;
        Ok(())
    }

    /// Upserts a glossary term and its per-locale translations under `terms.<term_id>`.
    pub fn upsert_term(&mut self, term: &GlossaryTermRecord) -> Result<(), PolyglotError> {
        let terms_id = self.ensure_child_map(&ROOT, "terms")?;
        let obj = self.ensure_child_map(&terms_id, &term.id)?;
        self.put_or_update_text(&obj, "term", &term.term)?;
        self.put_bool_if_changed(&obj, "case_sensitive", term.case_sensitive)?;
        self.put_bool_if_changed(&obj, "exact_match", term.exact_match)?;
        self.put_opt_str_if_changed(&obj, "part_of_speech", term.part_of_speech.as_deref())?;
        self.sync_optional_text(&obj, "definition", term.definition.as_deref())?;
        self.sync_optional_text(&obj, "notes", term.notes.as_deref())?;
        self.sync_optional_text(&obj, "replacement", term.replacement.as_deref())?;

        let trans_map = self.ensure_child_map(&obj, "translations")?;
        let existing_locs: Vec<String> = self.doc.keys(&trans_map).collect();
        for old_loc in existing_locs {
            if !term.translations.contains_key(&old_loc) {
                self.doc.delete(&trans_map, old_loc).map_err(am_err)?;
            }
        }
        for (loc, tr) in &term.translations {
            let loc_obj = self.ensure_child_map(&trans_map, loc)?;
            self.put_or_update_text(&loc_obj, "translation", &tr.translation)?;
            self.sync_optional_text(&loc_obj, "notes", tr.notes.as_deref())?;
        }
        Ok(())
    }

    fn put_bool_if_changed(
        &mut self,
        parent: &ObjId,
        key: &str,
        value: bool,
    ) -> Result<(), PolyglotError> {
        let same = match self.doc.get(parent, key).map_err(am_err)? {
            Some((Value::Scalar(s), _)) => {
                matches!(s.as_ref(), ScalarValue::Boolean(b) if *b == value)
            }
            _ => false,
        };
        if !same {
            self.doc.put(parent, key, value).map_err(am_err)?;
        }
        Ok(())
    }

    fn put_opt_str_if_changed(
        &mut self,
        parent: &ObjId,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), PolyglotError> {
        let same = match (self.doc.get(parent, key).map_err(am_err)?, value) {
            (Some((Value::Scalar(s), _)), Some(expected)) => {
                matches!(s.as_ref(), ScalarValue::Str(cur) if cur.as_str() == expected)
            }
            (Some((Value::Scalar(s), _)), None) => matches!(s.as_ref(), ScalarValue::Null),
            _ => false,
        };
        if !same {
            match value {
                Some(v) => self.doc.put(parent, key, v).map_err(am_err)?,
                None => self.doc.put(parent, key, ()).map_err(am_err)?,
            }
        }
        Ok(())
    }

    /// Removes a term by its UUID from `terms`.
    pub fn delete_term(&mut self, term_id: &str) -> Result<(), PolyglotError> {
        let terms_id = self.ensure_child_map(&ROOT, "terms")?;
        self.doc.delete(&terms_id, term_id).map_err(am_err)?;
        Ok(())
    }

    /// Commits pending edits and returns incremental change bytes if anything changed.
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

    /// Forks this glossary document at the exact historical state of `change_hash`.
    pub fn fork_at_hash(&mut self, change_hash: &[u8]) -> Result<Self, PolyglotError> {
        let hash = ChangeHash::try_from(change_hash)
            .map_err(|_| PolyglotError::Storage("invalid Automerge change hash length".into()))?;
        let forked = self.doc.fork_at(&[hash]).map_err(am_err)?;
        Ok(Self { doc: forked })
    }

    /// Reads all glossary terms currently stored under `terms`.
    pub fn read_terms(&self) -> Result<IndexMap<String, GlossaryTermSnapshot>, PolyglotError> {
        let mut out = IndexMap::new();
        let Some((Value::Object(ObjType::Map), terms_id)) =
            self.doc.get(ROOT, "terms").map_err(am_err)?
        else {
            return Ok(out);
        };
        let term_ids: Vec<String> = self.doc.keys(&terms_id).collect();
        for term_id in term_ids {
            if let Some((Value::Object(ObjType::Map), obj)) =
                self.doc.get(&terms_id, term_id.as_str()).map_err(am_err)?
            {
                let term = read_opt_str(&self.doc, &obj, "term")?.unwrap_or_default();
                let case_sensitive = read_bool(&self.doc, &obj, "case_sensitive")?;
                let exact_match = read_bool(&self.doc, &obj, "exact_match")?;
                let part_of_speech = read_opt_str(&self.doc, &obj, "part_of_speech")?;
                let definition = read_opt_str(&self.doc, &obj, "definition")?;
                let notes = read_opt_str(&self.doc, &obj, "notes")?;
                let replacement = read_opt_str(&self.doc, &obj, "replacement")?;
                let translations = read_translations(&self.doc, &obj)?;
                out.insert(
                    term_id,
                    GlossaryTermSnapshot {
                        term,
                        case_sensitive,
                        exact_match,
                        part_of_speech,
                        definition,
                        notes,
                        replacement,
                        translations,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Computes only the glossary term IDs touched between `before` and `after` heads without
    /// cloning or forking the Automerge document.
    pub(crate) fn diff_touched_term_ids(
        &mut self,
        before: &[ChangeHash],
        after: &[ChangeHash],
    ) -> IndexSet<String> {
        let mut touched = IndexSet::new();
        for patch in self.doc.diff(before, after) {
            let Some((_, Prop::Map(section))) = patch.path.first() else {
                continue;
            };
            if section != "terms" {
                continue;
            }
            if let Some((_, Prop::Map(term_id))) = patch.path.get(1) {
                touched.insert(term_id.clone());
            } else if patch.path.len() == 1
                && let PatchAction::PutMap { key, .. } | PatchAction::DeleteMap { key } =
                    &patch.action
            {
                touched.insert(key.clone());
            }
        }
        touched
    }

    /// Resolves the root `"terms"` map at `heads` once per commit.
    pub(crate) fn terms_map_at(
        &self,
        heads: &[ChangeHash],
    ) -> Result<Option<ObjId>, PolyglotError> {
        if heads.is_empty() {
            return Ok(None);
        }
        match self.doc.get_at(ROOT, "terms", heads).map_err(am_err)? {
            Some((Value::Object(ObjType::Map), id)) => Ok(Some(id)),
            _ => Ok(None),
        }
    }

    /// Reads a single glossary term snapshot from a pre-resolved `terms_id` map at `heads`.
    pub(crate) fn read_term_in_section_at(
        &self,
        terms_id: Option<&ObjId>,
        term_id: &str,
        heads: &[ChangeHash],
    ) -> Result<Option<GlossaryTermSnapshot>, PolyglotError> {
        let Some(terms_id) = terms_id else {
            return Ok(None);
        };
        let Some((Value::Object(ObjType::Map), obj)) =
            self.doc.get_at(terms_id, term_id, heads).map_err(am_err)?
        else {
            return Ok(None);
        };
        let term = read_opt_str_at(&self.doc, &obj, "term", heads)?.unwrap_or_default();
        let case_sensitive = read_bool_at(&self.doc, &obj, "case_sensitive", heads)?;
        let exact_match = read_bool_at(&self.doc, &obj, "exact_match", heads)?;
        let part_of_speech = read_opt_str_at(&self.doc, &obj, "part_of_speech", heads)?;
        let definition = read_opt_str_at(&self.doc, &obj, "definition", heads)?;
        let notes = read_opt_str_at(&self.doc, &obj, "notes", heads)?;
        let replacement = read_opt_str_at(&self.doc, &obj, "replacement", heads)?;
        let translations = read_translations_at(&self.doc, &obj, heads)?;
        Ok(Some(GlossaryTermSnapshot {
            term,
            case_sensitive,
            exact_match,
            part_of_speech,
            definition,
            notes,
            replacement,
            translations,
        }))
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

    fn put_or_update_text(
        &mut self,
        obj: &ObjId,
        key: &str,
        new_text: &str,
    ) -> Result<(), PolyglotError> {
        self.put_opt_str_if_changed(obj, key, Some(new_text))
    }

    fn sync_optional_text(
        &mut self,
        obj: &ObjId,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), PolyglotError> {
        self.put_opt_str_if_changed(obj, key, value)
    }
}

fn read_opt_str(doc: &AutoCommit, obj: &ObjId, key: &str) -> Result<Option<String>, PolyglotError> {
    match doc.get(obj, key).map_err(am_err)? {
        Some((Value::Scalar(s), _)) => match s.as_ref() {
            ScalarValue::Str(text) => Ok(Some(text.to_string())),
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

fn read_bool(doc: &AutoCommit, obj: &ObjId, key: &str) -> Result<bool, PolyglotError> {
    match doc.get(obj, key).map_err(am_err)? {
        Some((Value::Scalar(s), _)) => Ok(matches!(s.as_ref(), ScalarValue::Boolean(true))),
        _ => Ok(false),
    }
}

fn read_translations(
    doc: &AutoCommit,
    term_obj: &ObjId,
) -> Result<IndexMap<String, GlossaryTranslationRecord>, PolyglotError> {
    let mut out = IndexMap::new();
    let Some((Value::Object(ObjType::Map), trans_id)) =
        doc.get(term_obj, "translations").map_err(am_err)?
    else {
        return Ok(out);
    };
    let locales: Vec<String> = doc.keys(&trans_id).collect();
    for locale in locales {
        if let Some((Value::Object(ObjType::Map), loc_obj)) =
            doc.get(&trans_id, locale.as_str()).map_err(am_err)?
        {
            let translation = read_opt_str(doc, &loc_obj, "translation")?.unwrap_or_default();
            let notes = read_opt_str(doc, &loc_obj, "notes")?;
            out.insert(
                locale.clone(),
                GlossaryTranslationRecord {
                    locale,
                    translation,
                    notes,
                },
            );
        }
    }
    Ok(out)
}

fn read_opt_str_at(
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

fn read_bool_at(
    doc: &AutoCommit,
    obj: &ObjId,
    key: &str,
    heads: &[ChangeHash],
) -> Result<bool, PolyglotError> {
    match doc.get_at(obj, key, heads).map_err(am_err)? {
        Some((Value::Scalar(s), _)) => Ok(matches!(s.as_ref(), ScalarValue::Boolean(true))),
        _ => Ok(false),
    }
}

fn read_translations_at(
    doc: &AutoCommit,
    term_obj: &ObjId,
    heads: &[ChangeHash],
) -> Result<IndexMap<String, GlossaryTranslationRecord>, PolyglotError> {
    let mut out = IndexMap::new();
    let Some((Value::Object(ObjType::Map), trans_id)) = doc
        .get_at(term_obj, "translations", heads)
        .map_err(am_err)?
    else {
        return Ok(out);
    };
    let locales: Vec<String> = doc.keys_at(&trans_id, heads).collect();
    for locale in locales {
        if let Some((Value::Object(ObjType::Map), loc_obj)) = doc
            .get_at(&trans_id, locale.as_str(), heads)
            .map_err(am_err)?
        {
            let translation =
                read_opt_str_at(doc, &loc_obj, "translation", heads)?.unwrap_or_default();
            let notes = read_opt_str_at(doc, &loc_obj, "notes", heads)?;
            out.insert(
                locale.clone(),
                GlossaryTranslationRecord {
                    locale,
                    translation,
                    notes,
                },
            );
        }
    }
    Ok(out)
}

fn collect_distinct_str_values(
    doc: &AutoCommit,
    obj_id: &ObjId,
    field: &str,
    distinct: &mut Vec<String>,
) -> Result<(), PolyglotError> {
    for (tval, _) in doc.get_all(obj_id, field).map_err(am_err)? {
        let Value::Scalar(s) = tval else { continue };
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

fn am_err(err: automerge::AutomergeError) -> PolyglotError {
    PolyglotError::Storage(format!("automerge glossary error: {err}"))
}
