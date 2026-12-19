//! Per-glossary Automerge document wrapper for CAT glossaries (Protected Terms, Terminology
//! and Forbidden Terms), enabling edit history and future P2P synchronization.

use crate::error::PolyglotError;
use crate::storage::automerge_doc::{IncrementalCommit, encode_heads};
use crate::storage::glossary::{GlossaryKind, GlossaryTermRecord};
use automerge::transaction::Transactable;
use automerge::{AutoCommit, ChangeHash, ObjId, ObjType, ROOT, ReadDoc, ScalarValue, Value};

/// Canonical Automerge document schema version for glossaries.
pub const GLOSSARY_DOC_SCHEMA_VERSION: u64 = 1;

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
        let name_id = doc
            .put_object(ROOT, "name", ObjType::Text)
            .map_err(am_err)?;
        doc.update_text(&name_id, name).map_err(am_err)?;
        doc.put(ROOT, "kind", kind.as_str()).map_err(am_err)?;
        doc.put(ROOT, "source_locale", source_locale)
            .map_err(am_err)?;
        match description {
            Some(desc) => {
                let d_id = doc
                    .put_object(ROOT, "description", ObjType::Text)
                    .map_err(am_err)?;
                doc.update_text(&d_id, desc).map_err(am_err)?;
            }
            None => {
                doc.put(ROOT, "description", ()).map_err(am_err)?;
            }
        }
        doc.put(ROOT, "is_global", is_global).map_err(am_err)?;
        match workspace_root {
            Some(ws) => doc.put(ROOT, "workspace_root", ws).map_err(am_err)?,
            None => doc.put(ROOT, "workspace_root", ()).map_err(am_err)?,
        }
        doc.put_object(ROOT, "terms", ObjType::Map)
            .map_err(am_err)?;
        Ok(Self { doc })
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
        workspace_root: Option<&str>,
    ) -> Result<(), PolyglotError> {
        self.put_or_update_text(&ROOT, "name", name)?;
        self.sync_optional_text(&ROOT, "description", description)?;
        self.put_bool_if_changed(&ROOT, "is_global", is_global)?;
        self.put_opt_str_if_changed(&ROOT, "workspace_root", workspace_root)?;
        Ok(())
    }

    /// Updates only the scope fields (`is_global` and `workspace_root`).
    pub fn update_scope(
        &mut self,
        is_global: bool,
        workspace_root: Option<&str>,
    ) -> Result<(), PolyglotError> {
        self.put_bool_if_changed(&ROOT, "is_global", is_global)?;
        self.put_opt_str_if_changed(&ROOT, "workspace_root", workspace_root)?;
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
        let existing = self.doc.get(obj, key).map_err(am_err)?;
        let text_id = match existing {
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

    fn sync_optional_text(
        &mut self,
        obj: &ObjId,
        key: &str,
        value: Option<&str>,
    ) -> Result<(), PolyglotError> {
        match value {
            Some(text) => self.put_or_update_text(obj, key, text),
            None => {
                let is_null = matches!(
                    self.doc.get(obj, key).map_err(am_err)?,
                    Some((Value::Scalar(s), _)) if matches!(s.as_ref(), ScalarValue::Null)
                );
                if !is_null {
                    self.doc.put(obj, key, ()).map_err(am_err)?;
                }
                Ok(())
            }
        }
    }
}

fn am_err(err: automerge::AutomergeError) -> PolyglotError {
    PolyglotError::Storage(format!("automerge glossary error: {err}"))
}
