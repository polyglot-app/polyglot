//! Unit and integration tests for 1:1 locale-specific notes on messages and documents.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use polyglot_lib::{
    DocumentDocValue, DocumentNoteDocValue, HistoryChangeAction, HistoryItemKind, LocaleDoc,
    MessageNoteDocValue, NoteTargetKind, PolyglotConfig, ProjectConfig, SearchDocType,
    SourceFormat, TranslationOrigin, TranslationStore,
};
use std::path::PathBuf;
use tempfile::TempDir;

fn make_config(locales: &[&str]) -> PolyglotConfig {
    PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "NotesTest".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: locales[0].to_string(),
            locales: locales.iter().map(|s| (*s).to_string()).collect(),
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    }
}

#[test]
fn message_notes_upsert_search_history_revert_and_cascade_delete() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cfg = make_config(&["en", "fr"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let fr_mf2 = root.join("locales/fr/ui.mf2");
    std::fs::create_dir_all(en_mf2.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_mf2.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\nbye = Goodbye\n").unwrap();
    std::fs::write(&fr_mf2, "hello = Bonjour\nbye = Au revoir\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Upsert locale-specific notes on `hello` for `en` and `fr`.
    let en_note = store
        .upsert_message_note(root, &cfg, "en", "hello", "Keep greeting friendly")
        .unwrap()
        .expect("en note created");
    assert_eq!(en_note.target_kind, NoteTargetKind::Message);
    assert_eq!(en_note.body, "Keep greeting friendly");

    store
        .upsert_message_note(root, &cfg, "fr", "hello", "Utiliser le vouvoiement")
        .unwrap()
        .expect("fr note created");

    // Update the `en` note so History has Added + Modified commits.
    store
        .upsert_message_note(
            root,
            &cfg,
            "en",
            "hello",
            "Keep greeting short and friendly",
        )
        .unwrap()
        .expect("en note updated");

    // Per-key listing returns both locales isolated.
    let by_key = store
        .list_message_notes_for_key(sync.project_id, "hello")
        .unwrap();
    assert_eq!(by_key.len(), 2);
    assert_eq!(by_key["en"].body, "Keep greeting short and friendly");
    assert_eq!(by_key["fr"].body, "Utiliser le vouvoiement");

    // Per-locale listing returns only that locale's message notes.
    let en_locale_notes = store
        .list_notes_for_locale_messages(sync.project_id, "en")
        .unwrap();
    assert_eq!(en_locale_notes.len(), 1);
    assert_eq!(
        en_locale_notes["hello"].body,
        "Keep greeting short and friendly"
    );

    // FTS5 search indexes notes with SearchDocType::Note and resolves file + line location.
    let hits = store
        .search_project(
            sync.project_id,
            "vouvoiement",
            None,
            Some(SearchDocType::Note),
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_type, SearchDocType::Note);
    assert_eq!(hits[0].locale, "fr");
    assert_eq!(hits[0].entry_key, "hello");
    assert_eq!(
        hits[0].file_path.as_deref(),
        Some(fr_mf2.canonicalize().unwrap().as_path())
    );

    // History records HistoryItemKind::Note and supports reverting without touching disk.
    let page = store
        .list_locale_history_page(sync.project_id, "en", None, 50, true)
        .unwrap();
    let note_items: Vec<_> = page
        .items
        .iter()
        .filter(|i| i.kind == HistoryItemKind::Note)
        .collect();
    assert_eq!(note_items.len(), 2);
    assert_eq!(note_items[0].action, HistoryChangeAction::Modified);
    assert_eq!(note_items[1].action, HistoryChangeAction::Added);

    let current = store
        .read_current_locale_item_value(sync.project_id, "en", "hello", HistoryItemKind::Note)
        .unwrap();
    assert_eq!(current.as_deref(), Some("Keep greeting short and friendly"));

    let rev = store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "hello",
            None,
            HistoryItemKind::Note,
            &note_items[1].change_hash_hex,
            false,
        )
        .unwrap();
    assert!(rev.materialized_paths.is_empty());
    let after_rev = store
        .list_message_notes_for_key(sync.project_id, "hello")
        .unwrap();
    assert_eq!(after_rev["en"].body, "Keep greeting friendly");

    // Empty body deletes the note cleanly.
    assert!(
        store
            .upsert_message_note(root, &cfg, "fr", "hello", "   ")
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .list_notes_for_locale_messages(sync.project_id, "fr")
            .unwrap()
            .is_empty()
    );

    // Deleting `hello` from `locales/en/ui.mf2` cascades to delete its note & FTS entry.
    std::fs::write(&en_mf2, "bye = Goodbye\n").unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();
    assert!(
        store
            .list_notes_for_locale_messages(sync.project_id, "en")
            .unwrap()
            .is_empty()
    );
    let hits_after = store
        .search_project(
            sync.project_id,
            "friendly",
            None,
            Some(SearchDocType::Note),
            10,
        )
        .unwrap();
    assert!(hits_after.is_empty());
}

#[test]
fn document_notes_reanchor_on_edits_cascade_on_delete_and_merge_p2p() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cfg = make_config(&["en"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/guide.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(
        &doc_path,
        "# Title\nIntro paragraph\nImportant warning\nFooter\n",
    )
    .unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Attach a note to line 2 (0-based: "Important warning").
    let note = store
        .upsert_document_note(
            root,
            &cfg,
            "en",
            "docs/guide.md",
            None,
            2,
            "Verify legal disclaimer wording",
        )
        .unwrap()
        .expect("document note created");
    assert_eq!(note.target_kind, NoteTargetKind::Document);
    assert_eq!(note.line_number, Some(2));
    assert!(note.cursor_str.is_some());

    // FTS5 search finds the document note and resolves 1-based line 3.
    let hits = store
        .search_project(
            sync.project_id,
            "disclaimer",
            None,
            Some(SearchDocType::Note),
            10,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].file_path.as_deref(),
        Some(doc_path.canonicalize().unwrap().as_path())
    );
    assert_eq!(hits[0].line, Some(3));

    // Insert 2 new lines above "Important warning" and persist -> Automerge Cursor shifts note to line 4!
    store
        .upsert_document_and_materialize(
            root,
            &cfg,
            "en",
            "docs/guide.md",
            "# Title\nLine A\nLine B\nIntro paragraph\nImportant warning\nFooter\n",
            TranslationOrigin::Human,
        )
        .unwrap();
    let shifted = store
        .list_document_notes(sync.project_id, "en", "docs/guide.md")
        .unwrap();
    assert_eq!(shifted.len(), 1);
    assert_eq!(shifted[0].line_number, Some(4));

    // Deleting the document on disk cascades to delete its notes and FTS entries.
    std::fs::remove_file(&doc_path).unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();
    assert!(
        store
            .list_document_notes(sync.project_id, "en", "docs/guide.md")
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .search_project(
                sync.project_id,
                "disclaimer",
                None,
                Some(SearchDocType::Note),
                10,
            )
            .unwrap()
            .is_empty()
    );

    // P2P CRDT merge test: Peer A adds a document note on line 1 while Peer B inserts 2 lines at the top.
    let mut base = LocaleDoc::new(SourceFormat::IcuV2).unwrap();
    base.upsert_document(
        "docs/p2p.md",
        &DocumentDocValue {
            kind: "markdown".to_string(),
            is_flat_file: false,
            content: "Header\nTarget line\nEnd\n".to_string(),
            ..Default::default()
        },
    )
    .unwrap();
    base.upsert_message_note(
        "hello",
        &MessageNoteDocValue {
            body: "Base note".to_string(),
            author_person_id: None,
            author_label: "Alice".to_string(),
            updated_at: 1,
        },
    )
    .unwrap();
    let (snap, _) = base.save_snapshot();

    let mut peer_a = LocaleDoc::load_from_parts(&snap, &[]).unwrap();
    let mut peer_b = LocaleDoc::load_from_parts(&snap, &[]).unwrap();

    // Peer A anchors a note on line 1 ("Target line") and edits the message note.
    let cursor = peer_a
        .anchor_document_line_cursor("docs/p2p.md", 1)
        .unwrap();
    peer_a
        .upsert_document_note(&DocumentNoteDocValue {
            id: "note-1".to_string(),
            rel_path: "docs/p2p.md".to_string(),
            line: 1,
            cursor,
            body: "Peer A note".to_string(),
            author_person_id: None,
            author_label: "Alice".to_string(),
            updated_at: 2,
        })
        .unwrap();
    peer_a
        .upsert_message_note(
            "hello",
            &MessageNoteDocValue {
                body: "Base note - Alice".to_string(),
                author_person_id: None,
                author_label: "Alice".to_string(),
                updated_at: 2,
            },
        )
        .unwrap();

    // Peer B concurrently inserts 2 lines above "Target line".
    peer_b
        .upsert_document(
            "docs/p2p.md",
            &DocumentDocValue {
                kind: "markdown".to_string(),
                is_flat_file: false,
                content: "Header\nInserted 1\nInserted 2\nTarget line\nEnd\n".to_string(),
                ..Default::default()
            },
        )
        .unwrap();

    peer_a.merge(&mut peer_b).unwrap();
    let merged_doc_notes = peer_a.read_document_notes().unwrap();
    assert_eq!(merged_doc_notes.len(), 1);
    assert_eq!(merged_doc_notes[0].line, 3);
    assert_eq!(merged_doc_notes[0].body, "Peer A note");

    let merged_msg_notes = peer_a.read_message_notes().unwrap();
    assert_eq!(merged_msg_notes["hello"].body, "Base note - Alice");
}

#[test]
fn notes_edge_cases_document_note_history_revert_and_cursor_fallbacks() {
    assert_eq!(NoteTargetKind::Message.as_str(), "message");
    assert_eq!(NoteTargetKind::Document.as_str(), "document");
    assert_eq!(
        NoteTargetKind::parse("message"),
        Some(NoteTargetKind::Message)
    );
    assert_eq!(
        NoteTargetKind::parse("document"),
        Some(NoteTargetKind::Document)
    );
    assert_eq!(NoteTargetKind::parse("other"), None);

    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cfg = make_config(&["en"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/edge.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "a = Alpha\n").unwrap();
    std::fs::write(&doc_path, "Line 0\nLine 1\nLine 2\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Create, update by same line (1:1 reuse), update by explicit ID, then delete via empty text.
    let n1 = store
        .upsert_document_note(root, &cfg, "en", "docs/edge.md", None, 0, "First draft")
        .unwrap()
        .unwrap();
    let n2 = store
        .upsert_document_note(root, &cfg, "en", "docs/edge.md", None, 0, "Second draft")
        .unwrap()
        .unwrap();
    assert_eq!(n1.id, n2.id);

    let n3 = store
        .upsert_document_note(
            root,
            &cfg,
            "en",
            "docs/edge.md",
            Some(&n1.id),
            0,
            "Third draft",
        )
        .unwrap()
        .unwrap();
    assert_eq!(n3.body, "Third draft");

    // Read current live document note value.
    let curr = store
        .read_current_locale_item_value(
            sync.project_id,
            "en",
            "docs/edge.md",
            HistoryItemKind::Note,
        )
        .unwrap();
    assert_eq!(curr.as_deref(), Some("Third draft"));

    // Delete via empty body and verify deleting again on empty line is a no-op.
    assert!(
        store
            .upsert_document_note(root, &cfg, "en", "docs/edge.md", Some(&n1.id), 0, "   ")
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .upsert_document_note(root, &cfg, "en", "docs/edge.md", None, 1, "   ")
            .unwrap()
            .is_none()
    );

    // History records Added, Modified, Modified, Deleted for the document note.
    let page = store
        .list_locale_history_page(sync.project_id, "en", None, 50, false)
        .unwrap();
    let doc_note_items: Vec<_> = page
        .items
        .iter()
        .filter(|i| i.kind == HistoryItemKind::Note && i.attribute_name.as_deref() == Some(&n1.id))
        .collect();
    assert_eq!(doc_note_items.len(), 4);
    assert_eq!(doc_note_items[0].action, HistoryChangeAction::Deleted);

    // Revert the deleted document note back to "Third draft" (restore_deleted_previous = true).
    let rev = store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "docs/edge.md",
            Some(&n1.id),
            HistoryItemKind::Note,
            &doc_note_items[0].change_hash_hex,
            true,
        )
        .unwrap();
    assert!(rev.materialized_paths.is_empty());
    let restored = store
        .list_document_notes(sync.project_id, "en", "docs/edge.md")
        .unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].body, "Third draft");

    // Revert error paths when note did not exist at the target revision.
    let err_doc = store.revert_locale_history_item(
        root,
        &cfg,
        "en",
        "docs/edge.md",
        Some("nonexistent-note-id"),
        HistoryItemKind::Note,
        &doc_note_items[0].change_hash_hex,
        false,
    );
    assert!(err_doc.is_err());
    let err_msg = store.revert_locale_history_item(
        root,
        &cfg,
        "en",
        "nonexistent-key",
        None,
        HistoryItemKind::Note,
        &doc_note_items[0].change_hash_hex,
        false,
    );
    assert!(err_msg.is_err());

    // Direct LocaleDoc cursor fallbacks and missing-key deletes.
    let mut doc = LocaleDoc::new(SourceFormat::IcuV2).unwrap();
    assert!(
        doc.anchor_document_line_cursor("missing.md", 0)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        doc.resolve_document_cursor_line("missing.md", None, 7)
            .unwrap(),
        7
    );
    assert_eq!(
        doc.resolve_document_cursor_line("missing.md", Some("not-a-cursor"), 5)
            .unwrap(),
        5
    );
    doc.delete_message_note("absent").unwrap();
    doc.delete_document_note("absent").unwrap();
    doc.delete_document_notes_for_path("missing.md").unwrap();
    doc.upsert_document(
        "docs/short.md",
        &DocumentDocValue {
            kind: "markdown".to_string(),
            is_flat_file: false,
            content: "Only one line".to_string(),
            ..Default::default()
        },
    )
    .unwrap();
    // Anchoring past EOF clamps cleanly to end of text.
    let eof_cursor = doc
        .anchor_document_line_cursor("docs/short.md", 99)
        .unwrap();
    assert!(eof_cursor.is_some());
    assert_eq!(
        doc.resolve_document_cursor_line("docs/short.md", eof_cursor.as_deref(), 0)
            .unwrap(),
        0
    );
}
