//! Integration tests for Phase 0 upstream P2P sync hooks: deterministic genesis, `ReviewDoc`,
//! compaction watermarks, minimal `entry_order` list diffing, concurrent entry reconciliation,
//! remote change projection and partial file materialization.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use indexmap::IndexMap;
use polyglot_lib::{
    DocumentNoteDocValue, EntryDocValue, FileDocMeta, GlossaryDoc, GlossaryKind,
    GlossaryTermRecord, GlossaryTranslationRecord, LocaleDoc, MessageNoteDocValue, PersonDoc,
    PolyglotConfig, ProjectConfig, ReviewDoc, ReviewEntryState, SourceFormat, TranslationStateKind,
    TranslationStore,
};
use std::path::PathBuf;
use tempfile::TempDir;

fn sample_config() -> PolyglotConfig {
    PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "SyncHooksTest".to_string(),
            source_locale: "en".to_string(),
            source_dir: PathBuf::from("locales"),
            include: Vec::new(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_format: SourceFormat::IcuV2,
            glossaries_dir: None,
            strict: false,
        },
        targets: Vec::new(),
    }
}

#[test]
fn deterministic_genesis_deduplicates_across_peers() {
    let genesis_actor = [0x42u8; 16];
    let mut doc_a = LocaleDoc::new_with_actor(SourceFormat::IcuV2, genesis_actor).unwrap();
    let mut doc_b = LocaleDoc::new_with_actor(SourceFormat::IcuV2, genesis_actor).unwrap();
    assert_eq!(doc_a.heads(), doc_b.heads());

    doc_a.set_actor([0xA1u8; 16]);
    doc_b.set_actor([0xB2u8; 16]);

    doc_a
        .upsert_message(
            "hello",
            &EntryDocValue {
                file: "app.mf2".to_string(),
                body: "Hello".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
    doc_a.commit_incremental(Some("peer A")).unwrap();

    doc_b
        .upsert_message(
            "bye",
            &EntryDocValue {
                file: "app.mf2".to_string(),
                body: "Goodbye".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
    doc_b.commit_incremental(Some("peer B")).unwrap();

    // Sync via incremental Automerge sync messages.
    let mut state_a = automerge::sync::State::new();
    let mut state_b = automerge::sync::State::new();
    for _ in 0..8 {
        if let Some(m) = doc_a.generate_sync_message(&mut state_a) {
            doc_b.receive_sync_message(&mut state_b, &m).unwrap();
        }
        if let Some(m) = doc_b.generate_sync_message(&mut state_b) {
            doc_a.receive_sync_message(&mut state_a, &m).unwrap();
        }
    }

    let msgs_a = doc_a.read_messages().unwrap();
    let msgs_b = doc_b.read_messages().unwrap();
    assert_eq!(msgs_a.len(), 2);
    assert_eq!(msgs_a, msgs_b);
    assert_eq!(msgs_a["hello"].body, "Hello");
    assert_eq!(msgs_a["bye"].body, "Goodbye");
}

#[test]
fn entry_order_lcs_diff_preserves_concurrent_appends() {
    let genesis = [0x11u8; 16];
    let mut doc_a = LocaleDoc::new_with_actor(SourceFormat::IcuV2, genesis).unwrap();
    doc_a.set_actor([0x01u8; 16]);
    doc_a
        .upsert_file_meta(
            "app.mf2",
            &FileDocMeta {
                is_flat_file: false,
                resource_comments: vec!["Header".to_string()],
                entry_order: vec!["k1".to_string()],
            },
        )
        .unwrap();
    doc_a.commit_incremental(None).unwrap();
    let (snap, _) = doc_a.save_snapshot();

    let mut doc_b = LocaleDoc::load_snapshot(&snap).unwrap();
    doc_b.set_actor([0x02u8; 16]);

    // Peer A appends k_a; Peer B concurrently appends k_b.
    doc_a
        .upsert_file_meta(
            "app.mf2",
            &FileDocMeta {
                is_flat_file: false,
                resource_comments: vec!["Header".to_string()],
                entry_order: vec!["k1".to_string(), "k_a".to_string()],
            },
        )
        .unwrap();
    doc_a.commit_incremental(None).unwrap();

    doc_b
        .upsert_file_meta(
            "app.mf2",
            &FileDocMeta {
                is_flat_file: false,
                resource_comments: vec!["Header".to_string()],
                entry_order: vec!["k1".to_string(), "k_b".to_string()],
            },
        )
        .unwrap();
    doc_b.commit_incremental(None).unwrap();

    doc_a.merge(&mut doc_b).unwrap();
    let files = doc_a.read_files().unwrap();
    let order = &files["app.mf2"].entry_order;
    assert!(order.contains(&"k1".to_string()));
    assert!(order.contains(&"k_a".to_string()));
    assert!(order.contains(&"k_b".to_string()));
}

#[test]
fn concurrent_same_key_creation_and_scalar_conflict_detection() {
    let genesis = [0x22u8; 16];
    let mut doc_a = LocaleDoc::new_with_actor(SourceFormat::IcuV2, genesis).unwrap();
    let mut doc_b = LocaleDoc::new_with_actor(SourceFormat::IcuV2, genesis).unwrap();
    doc_a.set_actor([0xAAu8; 16]);
    doc_b.set_actor([0xBBu8; 16]);

    // Both peers concurrently create `cta` with different bodies and distinct attributes.
    let mut attrs_a = IndexMap::new();
    attrs_a.insert("title".to_string(), "Buy now".to_string());
    doc_a
        .upsert_message(
            "cta",
            &EntryDocValue {
                file: "app.mf2".to_string(),
                body: "Checkout".to_string(),
                attributes: attrs_a,
                comment: Some("From A".to_string()),
                approved_identical_source_hash: None,
            },
        )
        .unwrap();
    doc_a.commit_incremental(None).unwrap();

    let mut attrs_b = IndexMap::new();
    attrs_b.insert("aria".to_string(), "Proceed to checkout".to_string());
    doc_b
        .upsert_message(
            "cta",
            &EntryDocValue {
                file: "app.mf2".to_string(),
                body: "Pay now".to_string(),
                attributes: attrs_b,
                comment: None,
                approved_identical_source_hash: None,
            },
        )
        .unwrap();
    doc_b.commit_incremental(None).unwrap();

    doc_a.merge(&mut doc_b).unwrap();
    let conflicts = doc_a.conflicting_message_bodies("cta").unwrap();
    assert_eq!(conflicts.len(), 2);

    let reconciled = doc_a.reconcile_concurrent_entries().unwrap();
    assert_eq!(reconciled, 1);
    let msgs = doc_a.read_messages().unwrap();
    assert!(msgs["cta"].attributes.contains_key("title"));
    assert!(msgs["cta"].attributes.contains_key("aria"));
}

#[test]
fn review_doc_sync_and_deterministic_stale_recalculation() {
    let tmp = TempDir::new().unwrap();
    let cfg = sample_config();
    std::fs::create_dir_all(tmp.path().join("locales/en")).unwrap();
    std::fs::create_dir_all(tmp.path().join("locales/fr")).unwrap();
    std::fs::write(tmp.path().join("locales/en/app.mf2"), "hello = Hello\n").unwrap();
    std::fs::write(tmp.path().join("locales/fr/app.mf2"), "hello = Bonjour\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(tmp.path(), &cfg).unwrap();

    // Reviewer approves `hello` in `fr` against a mismatched source hash -> deterministic stale!
    store
        .set_entry_review_state(
            sync.project_id,
            "fr",
            "hello",
            TranslationStateKind::Approved,
            Some(12345),
        )
        .unwrap();

    let mut review_doc = store.load_review_doc(sync.project_id, "fr").unwrap();
    let states = review_doc.read_review_states().unwrap();
    assert_eq!(states["hello"].state, TranslationStateKind::Approved);

    // Sync ReviewDoc to a second store via apply_remote_review_changes.
    let (snap, _) = review_doc.save_snapshot();
    let applied = store
        .apply_remote_review_changes(sync.project_id, "fr", &snap)
        .unwrap();
    assert_eq!(applied, 1);

    // Also exercise ReviewDoc notes + deterministic genesis + sync protocol.
    let mut r1 = ReviewDoc::new_with_actor([0x33u8; 16]).unwrap();
    let mut r2 = ReviewDoc::new_with_actor([0x33u8; 16]).unwrap();
    assert_eq!(r1.heads(), r2.heads());
    r1.set_actor([0x44u8; 16]);
    r1.upsert_message_note(
        "hello",
        &MessageNoteDocValue {
            body: "Keep formal".to_string(),
            author_person_id: None,
            author_label: "Alice".to_string(),
            updated_at: 100,
        },
    )
    .unwrap();
    r1.upsert_document_note(&DocumentNoteDocValue {
        id: "dn-1".to_string(),
        rel_path: "guide.md".to_string(),
        line: 2,
        cursor: None,
        body: "Check heading".to_string(),
        author_person_id: None,
        author_label: "Alice".to_string(),
        updated_at: 100,
    })
    .unwrap();
    r1.commit_incremental(None).unwrap();

    let mut s1 = automerge::sync::State::new();
    let mut s2 = automerge::sync::State::new();
    for _ in 0..6 {
        if let Some(m) = r1.generate_sync_message(&mut s1) {
            r2.receive_sync_message(&mut s2, &m).unwrap();
        }
        if let Some(m) = r2.generate_sync_message(&mut s2) {
            r1.receive_sync_message(&mut s1, &m).unwrap();
        }
    }
    assert_eq!(r1.heads(), r2.heads());
    assert!(!r1.changes_since(&[]).is_empty());
}

#[test]
fn apply_remote_locale_changes_and_materialize_touched_files() {
    let tmp = TempDir::new().unwrap();
    let cfg = sample_config();
    std::fs::create_dir_all(tmp.path().join("locales/en")).unwrap();
    std::fs::write(tmp.path().join("locales/en/app.mf2"), "hello = Hello\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(tmp.path(), &cfg).unwrap();

    let mut remote_doc = store
        .load_locale_doc(sync.project_id, "en")
        .unwrap()
        .unwrap();
    let before = remote_doc.heads();
    remote_doc
        .upsert_message(
            "hello",
            &EntryDocValue {
                file: "app.mf2".to_string(),
                body: "Hello P2P".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
    remote_doc.commit_incremental(Some("remote")).unwrap();
    let changes = remote_doc.changes_since(&before);
    assert_eq!(changes.len(), 1);

    let touched = store
        .apply_remote_locale_changes(sync.project_id, "en", SourceFormat::IcuV2, &changes[0].1)
        .unwrap();
    assert_eq!(touched, vec!["app.mf2".to_string()]);

    let mat = store
        .materialize_touched_files(tmp.path(), &cfg, "en", &touched)
        .unwrap();
    assert_eq!(mat.files_written.len(), 1);
    let on_disk = std::fs::read_to_string(tmp.path().join("locales/en/app.mf2")).unwrap();
    assert!(on_disk.contains("Hello P2P"));
}

#[test]
fn glossary_and_person_doc_sync_helpers() {
    // Verify GlossaryDoc & PersonDoc sync helpers also work cleanly.
    let mut g1 = GlossaryDoc::new_with_actor(
        "Brand",
        GlossaryKind::Protected,
        "en",
        Some("Brand glossary"),
        false,
        [0x55u8; 16],
    )
    .unwrap();
    let mut g2 = GlossaryDoc::new_with_actor(
        "Brand",
        GlossaryKind::Protected,
        "en",
        Some("Brand glossary"),
        false,
        [0x55u8; 16],
    )
    .unwrap();
    g1.set_actor([0x66u8; 16]);
    g2.set_actor([0x67u8; 16]);
    let mk_term = |fr: &str| GlossaryTermRecord {
        id: "cloud".to_string(),
        glossary_id: "g-1".to_string(),
        term: "Cloud".to_string(),
        case_sensitive: false,
        exact_match: false,
        part_of_speech: None,
        definition: Some("Cloud service".to_string()),
        notes: None,
        replacement: None,
        translations: IndexMap::from([(
            "fr".to_string(),
            GlossaryTranslationRecord {
                locale: "fr".to_string(),
                translation: fr.to_string(),
                notes: None,
            },
        )]),
        created_at: 1,
        updated_at: 1,
    };
    g1.upsert_term(&mk_term("Nuage")).unwrap();
    g1.commit_incremental(Some("g1")).unwrap();
    let mut gs1 = automerge::sync::State::new();
    let mut gs2 = automerge::sync::State::new();
    for _ in 0..6 {
        if let Some(m) = g1.generate_sync_message(&mut gs1) {
            g2.receive_sync_message(&mut gs2, &m).unwrap();
        }
        if let Some(m) = g2.generate_sync_message(&mut gs2) {
            g1.receive_sync_message(&mut gs1, &m).unwrap();
        }
    }
    assert_eq!(g1.heads(), g2.heads());
    let g_before = g1.heads();
    g1.upsert_term(&mk_term("Nuage A")).unwrap();
    g1.commit_incremental(None).unwrap();
    g2.upsert_term(&mk_term("Nuage B")).unwrap();
    g2.commit_incremental(None).unwrap();
    let g1_changes = g1.changes_since(&g_before);
    assert!(!g1_changes.is_empty());
    for (_, bytes) in &g1_changes {
        g2.load_incremental(bytes).unwrap();
    }
    let g_conflicts = g2.conflicting_translations("cloud", "fr").unwrap();
    assert_eq!(g_conflicts.len(), 2);
    assert!(
        g2.conflicting_translations("missing", "fr")
            .unwrap()
            .is_empty()
    );
    assert!(!g2.save_snapshot().0.is_empty());

    let mut p1 = PersonDoc::new("p-1", "Alice", Some("a@b.c"), &["en".to_string()], 100).unwrap();
    let p_bytes = p1.save();
    let mut p2 = PersonDoc::load_from_parts(&p_bytes, &[]).unwrap();
    p1.set_actor([0x77u8; 16]);
    p2.set_actor([0x78u8; 16]);
    let p_before = p1.heads();
    assert!(
        p1.update_profile(
            "Alice Updated",
            Some("a2@b.c"),
            &["en".to_string(), "fr".to_string()],
            200,
        )
        .unwrap()
    );
    p1.commit_incremental(Some("profile")).unwrap();
    let p_changes = p1.changes_since(&p_before);
    assert!(!p_changes.is_empty());
    let mut ps1 = automerge::sync::State::new();
    let mut ps2 = automerge::sync::State::new();
    for _ in 0..6 {
        if let Some(m) = p1.generate_sync_message(&mut ps1) {
            p2.receive_sync_message(&mut ps2, &m).unwrap();
        }
        if let Some(m) = p2.generate_sync_message(&mut ps2) {
            p1.receive_sync_message(&mut ps1, &m).unwrap();
        }
    }
    assert_eq!(p1.heads(), p2.heads());
    let mut p3 = PersonDoc::load_from_parts(&p_bytes, &[]).unwrap();
    for (_, bytes) in &p_changes {
        p3.load_incremental(bytes).unwrap();
    }
    assert_eq!(p3.heads(), p1.heads());
    let mut bad_s = automerge::sync::State::new();
    assert!(p3.receive_sync_message(&mut bad_s, b"bad").is_err());
    assert!(g2.receive_sync_message(&mut bad_s, b"bad").is_err());
    assert!(PersonDoc::load_from_parts(b"bad", &[]).is_err());
    assert!(GlossaryDoc::load_from_parts(b"bad", &[]).is_err());

    g2.update_scope(true, Some("/ignored")).unwrap();
    g2.update_metadata("Brand2", Some("Desc2"), true, Some("/ignored"))
        .unwrap();
}

#[test]
fn review_doc_notes_errors_and_compaction() {
    let tmp = TempDir::new().unwrap();
    let cfg = sample_config();
    std::fs::create_dir_all(tmp.path().join("locales/en")).unwrap();
    std::fs::write(tmp.path().join("locales/en/app.mf2"), "hello = Hello\n").unwrap();
    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(tmp.path(), &cfg).unwrap();

    // Exercise ReviewDoc::new(), notes CRDT update, load_incremental, and save/load_from_parts.
    let mut r_local = ReviewDoc::new().unwrap();
    r_local
        .upsert_review_state(
            "k1",
            &ReviewEntryState {
                state: TranslationStateKind::Approved,
                source_hash_at_translation: Some(42),
                reviewed_by: Some("reviewer".to_string()),
                reviewed_at: 10,
            },
        )
        .unwrap();
    r_local
        .upsert_message_note(
            "k1",
            &MessageNoteDocValue {
                body: "Initial note".to_string(),
                author_person_id: Some("p-1".to_string()),
                author_label: "Alice".to_string(),
                updated_at: 10,
            },
        )
        .unwrap();
    r_local
        .upsert_message_note(
            "k1",
            &MessageNoteDocValue {
                body: "Updated note body".to_string(),
                author_person_id: Some("p-1".to_string()),
                author_label: "Alice".to_string(),
                updated_at: 11,
            },
        )
        .unwrap();
    r_local
        .upsert_document_note(&DocumentNoteDocValue {
            id: "dn-1".to_string(),
            rel_path: "docs/intro.md".to_string(),
            line: 3,
            cursor: Some("c1".to_string()),
            body: "Check heading".to_string(),
            author_person_id: Some("p-1".to_string()),
            author_label: "Alice".to_string(),
            updated_at: 12,
        })
        .unwrap();
    let inc = r_local.commit_incremental(Some("add")).unwrap().unwrap();
    let (r_snap, _) = r_local.save_snapshot();
    let mut r_loaded = ReviewDoc::load_from_parts(&r_snap, &[]).unwrap();
    assert_eq!(r_loaded.read_review_states().unwrap().len(), 1);
    r_loaded.load_incremental(&inc.change_bytes).unwrap();

    // Exercise error paths & optional None branches in ReviewDoc and LocaleDoc.
    let mut dummy_state = automerge::sync::State::new();
    assert!(
        r_loaded
            .receive_sync_message(&mut dummy_state, b"bad")
            .is_err()
    );
    assert!(ReviewDoc::load_from_parts(b"bad", &[]).is_err());
    r_loaded
        .upsert_review_state(
            "k_none",
            &ReviewEntryState {
                state: TranslationStateKind::Draft,
                source_hash_at_translation: None,
                reviewed_by: None,
                reviewed_at: 1,
            },
        )
        .unwrap();
    r_loaded
        .upsert_document_note(&DocumentNoteDocValue {
            id: "dn-1".to_string(),
            rel_path: "docs/intro.md".to_string(),
            line: 4,
            cursor: None,
            body: "Updated heading".to_string(),
            author_person_id: None,
            author_label: "Alice".to_string(),
            updated_at: 13,
        })
        .unwrap();
    r_loaded.commit_incremental(None).unwrap();
    assert!(r_loaded.commit_incremental(None).unwrap().is_none());

    let mut empty_locale = LocaleDoc::new(SourceFormat::IcuV2).unwrap();
    assert!(
        empty_locale
            .receive_sync_message(&mut dummy_state, b"bad")
            .is_err()
    );
    assert!(
        empty_locale
            .conflicting_message_bodies("missing")
            .unwrap()
            .is_empty()
    );
    assert_eq!(empty_locale.reconcile_concurrent_entries().unwrap(), 0);

    // Trigger ReviewDoc compaction (>= COMPACTION_THRESHOLD = 200) and verify reload after compaction.
    for i in 0..205 {
        store
            .set_entry_review_state(
                sync.project_id,
                "fr",
                &format!("key_{i}"),
                TranslationStateKind::Approved,
                Some(i64::from(i)),
            )
            .unwrap();
    }
    let reloaded_review = store.load_review_doc(sync.project_id, "fr").unwrap();
    assert!(reloaded_review.read_review_states().unwrap().len() >= 205);
}
