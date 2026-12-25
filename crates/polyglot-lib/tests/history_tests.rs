//! Integration tests: Automerge item-level history extraction and forward-commit time-travel
//! revert APIs for per-locale documents and glossaries.

use indexmap::IndexMap;
use polyglot_lib::{
    EntryUpsert, GlossaryKind, GlossaryTermUpsert, HistoryChangeAction, HistoryItemKind,
    PolyglotConfig, ProjectConfig, SourceFormat, TranslationOrigin, TranslationStore,
};
use std::path::PathBuf;
use tempfile::TempDir;

fn make_config(format: SourceFormat, locales: &[&str]) -> PolyglotConfig {
    PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "history-test".to_string(),
            source_format: format,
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
fn locale_history_tracks_messages_comments_resource_comments_deletions_and_reverts() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en", "fr"]);

    let en_path = root.join("locales/en/ui.mf2");
    std::fs::create_dir_all(en_path.parent().unwrap()).unwrap();
    std::fs::write(
        &en_path,
        "### Initial header\n\n# Greeting note\ngreeting = Hello, {$name}!\n\nbye = Goodbye\n",
    )
    .unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync1 = store.sync_project_from_disk(root, &cfg).unwrap();

    // Limit 0 and missing locale return empty cleanly.
    assert!(
        store
            .list_locale_history_items(sync1.project_id, "en", 0)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_locale_history_items(sync1.project_id, "de", 50)
            .unwrap()
            .is_empty()
    );

    // Commit 2: edit greeting + comment via upsert_entries.
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "greeting".to_string(),
                body: "Hi there, {$name}!".to_string(),
                attributes: IndexMap::new(),
                comment: Some("Updated greeting note".to_string()),
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            Some("Alice"),
            Some("Update greeting"),
        )
        .unwrap();

    // Commit 3: modify resource comment & delete `bye` on disk, then re-sync.
    std::fs::write(
        &en_path,
        "### Revised header\n\n# Updated greeting note\ngreeting = Hi there, {$name}!\n",
    )
    .unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();

    let items = store
        .list_locale_history_items(sync1.project_id, "en", 50)
        .unwrap();
    assert!(!items.is_empty());

    // Verify metadata (file_path, created_at, author_label) and exact item kinds.
    let greeting_mod = items
        .iter()
        .find(|i| {
            i.entry_key == "greeting"
                && i.kind == HistoryItemKind::Message
                && i.action == HistoryChangeAction::Modified
        })
        .expect("modified greeting event");
    assert_eq!(greeting_mod.file_path, "ui.mf2");
    assert_eq!(greeting_mod.author_label, "Alice");
    assert_eq!(
        greeting_mod.previous_value.as_deref(),
        Some("Hello, {$name}!")
    );
    assert_eq!(greeting_mod.value.as_deref(), Some("Hi there, {$name}!"));

    let greeting_initial = items
        .iter()
        .find(|i| {
            i.entry_key == "greeting"
                && i.kind == HistoryItemKind::Message
                && i.action == HistoryChangeAction::Added
        })
        .expect("initial greeting event");
    let comment_initial = items
        .iter()
        .find(|i| {
            i.entry_key == "greeting"
                && i.kind == HistoryItemKind::Comment
                && i.action == HistoryChangeAction::Added
        })
        .expect("initial comment event");
    let bye_deleted = items
        .iter()
        .find(|i| {
            i.entry_key == "bye"
                && i.kind == HistoryItemKind::Message
                && i.action == HistoryChangeAction::Deleted
        })
        .expect("deleted bye event");
    let rc_initial = items
        .iter()
        .find(|i| {
            i.kind == HistoryItemKind::ResourceComment && i.action == HistoryChangeAction::Added
        })
        .expect("initial resource comment");

    // Windowed query (`limit_changes = 1`) only returns the latest commit's changes.
    let latest_only = store
        .list_locale_history_items(sync1.project_id, "en", 1)
        .unwrap();
    assert!(latest_only.iter().any(|i| i.entry_key == "bye"));
    assert!(
        latest_only
            .iter()
            .any(|i| i.kind == HistoryItemKind::ResourceComment)
    );

    // 1. Revert `greeting` message body back to commit 1 ("Hello, {$name}!").
    let rev_msg = store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "greeting",
            None,
            HistoryItemKind::Message,
            &greeting_initial.change_hash_hex,
            false,
        )
        .unwrap();
    assert!(rev_msg.change_hash_hex.is_some());
    let disk_after_msg = std::fs::read_to_string(&en_path).unwrap();
    assert!(disk_after_msg.contains("greeting = Hello, {$name}!"));
    assert!(disk_after_msg.contains("# Updated greeting note"));

    // 2. Revert `greeting` comment back to commit 1 ("Greeting note").
    store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "greeting",
            None,
            HistoryItemKind::Comment,
            &comment_initial.change_hash_hex,
            false,
        )
        .unwrap();
    let disk_after_comment = std::fs::read_to_string(&en_path).unwrap();
    assert!(disk_after_comment.contains("# Greeting note"));

    // 3. Restore deleted `bye` from just before its deletion commit.
    store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "bye",
            None,
            HistoryItemKind::Message,
            &bye_deleted.change_hash_hex,
            true,
        )
        .unwrap();
    let disk_after_restore = std::fs::read_to_string(&en_path).unwrap();
    assert!(disk_after_restore.contains("bye = Goodbye"));

    // 4. Revert resource comment back to "Initial header".
    store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "ui.mf2",
            None,
            HistoryItemKind::ResourceComment,
            &rc_initial.change_hash_hex,
            false,
        )
        .unwrap();
    let disk_after_rc = std::fs::read_to_string(&en_path).unwrap();
    assert!(disk_after_rc.contains("### Initial header"));
}

#[test]
fn locale_history_revert_error_paths() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en"]);

    let mf2_path = root.join("locales/en/app.mf2");
    std::fs::create_dir_all(mf2_path.parent().unwrap()).unwrap();
    std::fs::write(&mf2_path, "save = Save\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync1 = store.sync_project_from_disk(root, &cfg).unwrap();

    let items = store
        .list_locale_history_items(sync1.project_id, "en", 50)
        .unwrap();
    let msg_init = items
        .iter()
        .find(|i| i.entry_key == "save")
        .expect("initial save message");

    // Add a comment, then remove it, then revert comment back.
    std::fs::write(&mf2_path, "# Save button\nsave = Save\n").unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();
    std::fs::write(&mf2_path, "save = Save\n").unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();

    let all_items = store
        .list_locale_history_items(sync1.project_id, "en", 50)
        .unwrap();
    assert!(all_items.iter().any(|i| {
        i.entry_key == "save"
            && i.kind == HistoryItemKind::Comment
            && i.action == HistoryChangeAction::Added
    }));
    assert!(all_items.iter().any(|i| {
        i.entry_key == "save"
            && i.kind == HistoryItemKind::Comment
            && i.action == HistoryChangeAction::Deleted
    }));

    // Error paths: invalid kinds (GlossaryTerm, Term, Attribute), invalid hex, nonexistent message.
    for kind in [
        HistoryItemKind::GlossaryTerm,
        HistoryItemKind::Term,
        HistoryItemKind::Attribute,
    ] {
        assert!(
            store
                .revert_locale_history_item(
                    root,
                    &cfg,
                    "en",
                    "save",
                    None,
                    kind,
                    &msg_init.change_hash_hex,
                    false,
                )
                .is_err()
        );
    }
    assert!(
        store
            .revert_locale_history_item(
                root,
                &cfg,
                "en",
                "missing-key",
                None,
                HistoryItemKind::Message,
                &msg_init.change_hash_hex,
                false,
            )
            .is_err()
    );
    assert!(
        store
            .revert_locale_history_item(
                root,
                &cfg,
                "en",
                "save",
                None,
                HistoryItemKind::Message,
                "abc",
                false,
            )
            .is_err()
    );
    assert!(
        store
            .list_locale_history_page(sync1.project_id, "de", None, 10, false)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        store
            .list_glossary_history_page("no-such-glossary", None, 10, false)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        store
            .list_glossary_history_items("no-such-glossary", 10)
            .unwrap()
            .is_empty()
    );

    // Reverting a glossary term to a revision where it did not exist deletes the term.
    let g = store
        .create_glossary(
            "RevertDelete",
            GlossaryKind::Terminology,
            "en",
            None,
            false,
            Some(sync1.project_id),
        )
        .unwrap();
    store
        .upsert_glossary_terms(
            &g.id,
            &[GlossaryTermUpsert {
                term: "First".to_string(),
                ..Default::default()
            }],
            Some("Alice"),
        )
        .unwrap();
    let g_hist1 = store.list_glossary_history_items(&g.id, 10).unwrap();
    let rev1_hash = g_hist1[0].change_hash_hex.clone();

    store
        .upsert_glossary_terms(
            &g.id,
            &[GlossaryTermUpsert {
                term: "Second".to_string(),
                ..Default::default()
            }],
            Some("Alice"),
        )
        .unwrap();
    let g_hist2 = store.list_glossary_history_items(&g.id, 10).unwrap();
    let second_id = g_hist2
        .iter()
        .find(|i| i.term_label == "Second")
        .expect("second term")
        .term_id
        .clone();
    assert!(
        store
            .list_glossary_history_items(&g.id, 0)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_glossary_history_page(&g.id, None, 0, false)
            .unwrap()
            .items
            .is_empty()
    );

    store
        .revert_glossary_history_item(&g.id, &second_id, &rev1_hash, false)
        .unwrap();
    let remaining_terms = store.list_glossary_terms(&g.id, None).unwrap();
    assert_eq!(remaining_terms.len(), 1);
    assert_eq!(remaining_terms[0].term, "First");

    // Timestamp formatting (valid & out-of-range fallback) and reverting a comment back to added.
    assert!(polyglot_lib::format_history_timestamp(1_700_000_000_000).contains("2023-"));
    assert_eq!(
        polyglot_lib::format_history_timestamp(i64::MAX),
        i64::MAX.to_string()
    );
    assert!(
        store
            .revert_glossary_history_item(&g.id, &second_id, "not-hex", false)
            .is_err()
    );
    assert!(
        store
            .revert_glossary_history_item(&g.id, &second_id, "zzzz", false)
            .is_err()
    );
    // Cover format_glossary_term_summary (definition, replacement, notes) and translation deletion.
    let mut tr = IndexMap::new();
    tr.insert("fr".to_string(), "Deux".to_string());
    store
        .upsert_glossary_terms(
            &g.id,
            &[GlossaryTermUpsert {
                term: "First".to_string(),
                definition: Some("A definition".to_string()),
                replacement: Some("Preferred".to_string()),
                notes: Some("Usage note".to_string()),
                translations: tr,
                ..Default::default()
            }],
            Some("Alice"),
        )
        .unwrap();
    store
        .upsert_glossary_terms(
            &g.id,
            &[GlossaryTermUpsert {
                term: "First".to_string(),
                definition: Some("A definition".to_string()),
                replacement: Some("Preferred".to_string()),
                notes: Some("Usage note".to_string()),
                translations: IndexMap::new(),
                ..Default::default()
            }],
            Some("Alice"),
        )
        .unwrap();
    let g_hist_del = store.list_glossary_history_items(&g.id, 10).unwrap();
    let del_item = g_hist_del
        .iter()
        .find(|i| i.term_label == "Second" && i.action == HistoryChangeAction::Deleted)
        .expect("deleted second term");
    store
        .revert_glossary_history_item(&g.id, &second_id, &del_item.change_hash_hex, true)
        .unwrap();
    assert_eq!(store.list_glossary_terms(&g.id, None).unwrap().len(), 2);
    let comment_added = all_items
        .iter()
        .find(|i| {
            i.entry_key == "save"
                && i.kind == HistoryItemKind::Comment
                && i.action == HistoryChangeAction::Added
        })
        .expect("comment added");
    store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "save",
            None,
            HistoryItemKind::Comment,
            &comment_added.change_hash_hex,
            false,
        )
        .unwrap();
    assert!(
        std::fs::read_to_string(&mf2_path)
            .unwrap()
            .contains("# Save button")
    );
}

#[test]
fn glossary_history_tracks_terms_and_translations_and_reverts() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en", "fr"]);
    let en_path = root.join("locales/en/ui.mf2");
    std::fs::create_dir_all(en_path.parent().unwrap()).unwrap();
    std::fs::write(&en_path, "hello = Hello\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    let glossary = store
        .create_glossary(
            "Product Terms",
            GlossaryKind::Terminology,
            "en",
            Some("Core terminology"),
            false,
            Some(sync.project_id),
        )
        .unwrap();
    let _g_path = store.materialize_glossary(&glossary.id).unwrap();

    // Commit 1: add term with French translation.
    let mut fr_v1 = IndexMap::new();
    fr_v1.insert("fr".to_string(), "Espace de travail".to_string());
    let added = store
        .upsert_glossary_terms(
            &glossary.id,
            &[GlossaryTermUpsert {
                term: "Workspace".to_string(),
                definition: Some("A collection of projects".to_string()),
                translations: fr_v1,
                ..Default::default()
            }],
            Some("Add Workspace"),
        )
        .unwrap();
    let term_id = added[0].id.clone();

    // Commit 2: edit French translation and definition.
    let mut fr_v2 = IndexMap::new();
    fr_v2.insert("fr".to_string(), "Atelier".to_string());
    store
        .upsert_glossary_terms(
            &glossary.id,
            &[GlossaryTermUpsert {
                term: "Workspace".to_string(),
                definition: Some("Updated def".to_string()),
                translations: fr_v2,
                ..Default::default()
            }],
            Some("Update Workspace"),
        )
        .unwrap();

    // Commit 3: delete term by exact term text.
    store
        .delete_glossary_terms(&glossary.id, &["Workspace".to_string()], Some("Bob"))
        .unwrap();

    let items = store.list_glossary_history_items(&glossary.id, 50).unwrap();
    assert!(!items.is_empty());
    assert!(
        items
            .iter()
            .all(|i| i.file_label.contains("glossaries/") && i.file_label.ends_with(".json"))
    );

    let added_tr = items
        .iter()
        .find(|i| {
            i.kind == HistoryItemKind::GlossaryTranslation
                && i.action == HistoryChangeAction::Added
                && i.locale.as_deref() == Some("fr")
        })
        .expect("added fr translation");
    assert_eq!(added_tr.value.as_deref(), Some("Espace de travail"));

    let deleted_term = items
        .iter()
        .find(|i| {
            i.kind == HistoryItemKind::GlossaryTerm && i.action == HistoryChangeAction::Deleted
        })
        .expect("deleted term");

    // Restore deleted term from just before deletion ("Atelier").
    let res_restore = store
        .revert_glossary_history_item(&glossary.id, &term_id, &deleted_term.change_hash_hex, true)
        .unwrap();
    assert!(res_restore.change_hash_hex.is_some());
    let terms_after_restore = store.list_glossary_terms(&glossary.id, None).unwrap();
    assert_eq!(terms_after_restore.len(), 1);
    assert_eq!(
        terms_after_restore[0].translations["fr"].translation,
        "Atelier"
    );

    // Revert back to v1 ("Espace de travail").
    store
        .revert_glossary_history_item(&glossary.id, &term_id, &added_tr.change_hash_hex, false)
        .unwrap();
    let terms_after_v1 = store.list_glossary_terms(&glossary.id, None).unwrap();
    assert_eq!(
        terms_after_v1[0].translations["fr"].translation,
        "Espace de travail"
    );
    assert_eq!(
        terms_after_v1[0].definition.as_deref(),
        Some("A collection of projects")
    );

    // Edge cases: limit 0, missing glossary, global glossary ("Global glossary" label) + translation removal.
    assert!(
        store
            .list_glossary_history_items(&glossary.id, 0)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_glossary_history_items("no-such-glossary", 10)
            .unwrap()
            .is_empty()
    );
    let global = store
        .create_glossary("Global", GlossaryKind::Forbidden, "en", None, true, None)
        .unwrap();
    store
        .upsert_glossary_terms(
            &global.id,
            &[GlossaryTermUpsert {
                term: "Blacklist".to_string(),
                replacement: Some("Blocklist".to_string()),
                notes: Some("Use inclusive term".to_string()),
                ..Default::default()
            }],
            None,
        )
        .unwrap();
    let global_items = store.list_glossary_history_items(&global.id, 10).unwrap();
    assert_eq!(global_items[0].file_label, "Global glossary");
    assert!(
        global_items[0]
            .value
            .as_deref()
            .unwrap()
            .contains("Blocklist")
    );
}

#[test]
fn paginated_locale_and_glossary_history_matches_full_list_without_duplicates() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en"]);
    let en_path = root.join("locales/en/ui.mf2");
    std::fs::create_dir_all(en_path.parent().unwrap()).unwrap();

    // Commit 0: 12 messages in a single initial commit (exercises intra-commit pagination).
    let mut initial = String::new();
    for i in 0..12 {
        initial.push_str(&format!("msg_{i:02} = Value {i}\n"));
    }
    std::fs::write(&en_path, &initial).unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Commit 1 & Commit 2: modify two keys across separate commits.
    for (idx, val) in [(0, "Updated 0"), (5, "Updated 5")] {
        store
            .upsert_entries(
                root,
                &cfg,
                "en",
                &[EntryUpsert {
                    key: format!("msg_{idx:02}"),
                    body: val.to_string(),
                    attributes: IndexMap::new(),
                    comment: None,
                    file: Some("ui.mf2".to_string()),
                    approved_identical: false,
                }],
                TranslationOrigin::Human,
                Some("Alice"),
                Some("Edit"),
            )
            .unwrap();
    }

    let full = store
        .list_locale_history_items(sync.project_id, "en", 100)
        .unwrap();
    assert_eq!(full.len(), 14);

    // Zero page_size short-circuits cleanly.
    let zero_page = store
        .list_locale_history_page(sync.project_id, "en", None, 0, false)
        .unwrap();
    assert!(zero_page.items.is_empty());
    assert!(!zero_page.has_more);

    // `edited_only = true` skips all 10 untouched initial-sync keys, returning only the 2 edited keys
    // (their Modified commit + their initial Added commit = 4 items total).
    let edited_page = store
        .list_locale_history_page(sync.project_id, "en", None, 50, true)
        .unwrap();
    assert!(!edited_page.has_more);
    assert_eq!(edited_page.items.len(), 4);
    assert!(
        edited_page
            .items
            .iter()
            .all(|i| i.entry_key == "msg_00" || i.entry_key == "msg_05")
    );

    // Paginate with page_size = 4 across both multi-commit and intra-commit boundaries.
    let mut collected = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
        let page = store
            .list_locale_history_page(sync.project_id, "en", cursor, 4, false)
            .unwrap();
        pages += 1;
        collected.extend(page.items);
        if !page.has_more {
            assert!(page.next_cursor.is_none());
            break;
        }
        assert!(page.next_cursor.is_some());
        cursor = page.next_cursor;
    }
    assert!(pages >= 4);
    assert_eq!(collected, full);

    // Glossary pagination across a batch of 6 terms.
    let glossary = store
        .create_glossary(
            "Batch Glossary",
            GlossaryKind::Terminology,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .unwrap();
    let upserts: Vec<GlossaryTermUpsert> = (0..6)
        .map(|i| GlossaryTermUpsert {
            term: format!("Term {i}"),
            ..Default::default()
        })
        .collect();
    store
        .upsert_glossary_terms(&glossary.id, &upserts, Some("Alice"))
        .unwrap();

    // With only the initial glossary commit, `edited_only = true` short-circuits to empty.
    let edited_g_empty = store
        .list_glossary_history_page(&glossary.id, None, 50, true)
        .unwrap();
    assert!(edited_g_empty.items.is_empty());
    assert!(!edited_g_empty.has_more);

    let full_g = store.list_glossary_history_items(&glossary.id, 50).unwrap();
    assert_eq!(full_g.len(), 6);
    let mut collected_g = Vec::new();
    let mut g_cursor = None;
    loop {
        let page = store
            .list_glossary_history_page(&glossary.id, g_cursor, 2, false)
            .unwrap();
        collected_g.extend(page.items);
        if !page.has_more {
            break;
        }
        g_cursor = page.next_cursor;
    }
    assert_eq!(collected_g, full_g);
}

#[test]
fn list_locale_entry_history_tracks_single_key_across_edits_comments_and_deletions() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en", "fr"]);
    let en_path = root.join("locales/en/ui.mf2");
    std::fs::create_dir_all(en_path.parent().unwrap()).unwrap();
    std::fs::write(
        &en_path,
        "target = Initial value\nother_a = Alpha\nother_b = Beta\n",
    )
    .unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Unrelated commit touching only `other_a`.
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "other_a".to_string(),
                body: "Alpha v2".to_string(),
                attributes: IndexMap::new(),
                comment: None,
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            Some("Bob"),
            Some("Edit other_a"),
        )
        .unwrap();

    // Edit `target` body and add a translator comment.
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "target".to_string(),
                body: "Updated value".to_string(),
                attributes: IndexMap::new(),
                comment: Some("Shown in header".to_string()),
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            Some("Alice"),
            Some("Edit target"),
        )
        .unwrap();

    // Delete `target` by syncing disk without it.
    std::fs::write(&en_path, "other_a = Alpha v2\nother_b = Beta\n").unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();

    // Re-add `target`.
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "target".to_string(),
                body: "Restored value".to_string(),
                attributes: IndexMap::new(),
                comment: None,
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            Some("Carol"),
            Some("Re-add target"),
        )
        .unwrap();

    let single = store
        .list_locale_entry_history(sync.project_id, "en", "target")
        .unwrap();
    let expected: Vec<_> = store
        .list_locale_history_items(sync.project_id, "en", 100)
        .unwrap()
        .into_iter()
        .filter(|i| i.entry_key == "target")
        .collect();
    assert_eq!(single, expected);
    assert_eq!(single.len(), 5);
    assert_eq!(single[0].action, HistoryChangeAction::Added);
    assert_eq!(single[0].value.as_deref(), Some("Restored value"));
    assert_eq!(single[1].action, HistoryChangeAction::Deleted);
    assert_eq!(single[2].action, HistoryChangeAction::Modified);
    assert_eq!(single[2].kind, HistoryItemKind::Message);
    assert_eq!(single[3].action, HistoryChangeAction::Added);
    assert_eq!(single[3].kind, HistoryItemKind::Comment);
    assert_eq!(single[4].action, HistoryChangeAction::Added);
    assert_eq!(single[4].value.as_deref(), Some("Initial value"));

    // Nonexistent key or locale returns empty.
    assert!(
        store
            .list_locale_entry_history(sync.project_id, "en", "does_not_exist")
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_locale_entry_history(sync.project_id, "de", "target")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn document_history_tracks_edits_deletions_pagination_and_reverts() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en", "fr"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/welcome.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(&doc_path, "# Welcome v1\n\nFirst draft.\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Commit 1: edit document content via upsert_document_and_materialize.
    store
        .upsert_document_and_materialize(
            root,
            &cfg,
            "en",
            "docs/welcome.md",
            "# Welcome v2\n\nSecond draft.\n",
            TranslationOrigin::Human,
        )
        .unwrap();

    // Commit 2: delete document from disk and sync.
    std::fs::remove_file(&doc_path).unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();

    let all_items = store
        .list_locale_history_items(sync.project_id, "en", 50)
        .unwrap();
    let doc_items: Vec<_> = all_items
        .iter()
        .filter(|i| i.kind == HistoryItemKind::Document)
        .collect();
    assert_eq!(doc_items.len(), 3);
    assert_eq!(doc_items[0].entry_key, "docs/welcome.md");
    assert_eq!(doc_items[0].action, HistoryChangeAction::Deleted);
    assert_eq!(
        doc_items[0].previous_value.as_deref(),
        Some("# Welcome v2\n\nSecond draft.\n")
    );
    assert_eq!(doc_items[0].value, None);
    assert_eq!(doc_items[1].action, HistoryChangeAction::Modified);
    assert_eq!(
        doc_items[1].value.as_deref(),
        Some("# Welcome v2\n\nSecond draft.\n")
    );
    assert_eq!(doc_items[2].action, HistoryChangeAction::Added);
    assert_eq!(
        doc_items[2].value.as_deref(),
        Some("# Welcome v1\n\nFirst draft.\n")
    );

    // Paginated history with `edited_only = true` includes edited document items and skips
    // the untouched `hello` message from commit #0.
    let edited_page = store
        .list_locale_history_page(sync.project_id, "en", None, 50, true)
        .unwrap();
    assert_eq!(edited_page.items.len(), 3);
    assert!(
        edited_page
            .items
            .iter()
            .all(|i| i.kind == HistoryItemKind::Document)
    );

    // Restore deleted document from the commit immediately prior to deletion (v2).
    let restored = store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "docs/welcome.md",
            None,
            HistoryItemKind::Document,
            &doc_items[0].change_hash_hex,
            true,
        )
        .unwrap();
    assert!(restored.change_hash_hex.is_some());
    assert_eq!(restored.materialized_paths, vec![doc_path.clone()]);
    assert_eq!(
        std::fs::read_to_string(&doc_path).unwrap(),
        "# Welcome v2\n\nSecond draft.\n"
    );

    // Revert to v1.
    let reverted = store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "docs/welcome.md",
            None,
            HistoryItemKind::Document,
            &doc_items[2].change_hash_hex,
            false,
        )
        .unwrap();
    assert!(reverted.change_hash_hex.is_some());
    assert_eq!(
        std::fs::read_to_string(&doc_path).unwrap(),
        "# Welcome v1\n\nFirst draft.\n"
    );

    // Reverting a document that did not exist at the target revision returns an error.
    let err = store
        .revert_locale_history_item(
            root,
            &cfg,
            "en",
            "docs/nonexistent.md",
            None,
            HistoryItemKind::Document,
            &doc_items[2].change_hash_hex,
            false,
        )
        .unwrap_err();
    assert!(err.to_string().contains("did not exist"));
}

#[test]
fn line_diff_and_current_value_lookup_and_catalog_overrides() {
    use polyglot_lib::{
        CompileScope, DiffLineKind, compute_line_diff, load_catalog_for_scope_with_overrides,
    };

    // Identical texts -> all Context lines.
    let same = compute_line_diff("line 1\nline 2\n", "line 1\nline 2\n");
    assert_eq!(same.len(), 2);
    assert!(same.iter().all(|l| l.kind == DiffLineKind::Context));

    // Additions, deletions and context.
    let diff = compute_line_diff(
        "# Title\nOld paragraph\nFooter\n",
        "# Title\nNew paragraph\nExtra line\nFooter\n",
    );
    assert_eq!(diff[0].kind, DiffLineKind::Context);
    assert_eq!(diff[0].text, "# Title");
    assert!(
        diff.iter()
            .any(|l| l.kind == DiffLineKind::Removed && l.text == "Old paragraph")
    );
    assert!(
        diff.iter()
            .any(|l| l.kind == DiffLineKind::Added && l.text == "New paragraph")
    );
    assert!(
        diff.iter()
            .any(|l| l.kind == DiffLineKind::Added && l.text == "Extra line")
    );
    assert_eq!(diff.last().unwrap().kind, DiffLineKind::Context);
    assert_eq!(diff.last().unwrap().text, "Footer");

    // Large document (2,500 lines) with scattered edits uses Myers O((N+M)D) instead of falling
    // back to full remove+add dump.
    let old_large: String = (0..2_500).map(|i| format!("Line {i}\n")).collect();
    let new_large: String = (0..2_500)
        .map(|i| match i {
            10 => "Line 10 edited\n".to_string(),
            2_490 => "Line 2490 edited\n".to_string(),
            _ => format!("Line {i}\n"),
        })
        .collect();
    let large_diff = compute_line_diff(&old_large, &new_large);
    let added = large_diff
        .iter()
        .filter(|l| l.kind == DiffLineKind::Added)
        .count();
    let removed = large_diff
        .iter()
        .filter(|l| l.kind == DiffLineKind::Removed)
        .count();
    assert_eq!((added, removed), (2, 2));
    assert_eq!(large_diff.len(), 2_502);

    // Current value lookup + in-memory catalog overrides.
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/readme.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::write(
        &en_mf2,
        "### Header comment\n# Greeting note\nhello = Hello\n",
    )
    .unwrap();
    std::fs::write(&doc_path, "# Readme\nBody\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();
    assert_eq!(
        store
            .read_current_locale_item_value(
                sync.project_id,
                "en",
                "hello",
                HistoryItemKind::Message
            )
            .unwrap()
            .as_deref(),
        Some("Hello")
    );
    assert_eq!(
        store
            .read_current_locale_item_value(
                sync.project_id,
                "en",
                "hello",
                HistoryItemKind::Comment
            )
            .unwrap()
            .as_deref(),
        Some("Greeting note")
    );
    assert_eq!(
        store
            .read_current_locale_item_value(
                sync.project_id,
                "en",
                "docs/readme.md",
                HistoryItemKind::Document
            )
            .unwrap()
            .as_deref(),
        Some("# Readme\nBody\n")
    );
    assert_eq!(
        store
            .read_current_locale_item_value(
                sync.project_id,
                "de",
                "hello",
                HistoryItemKind::Message
            )
            .unwrap(),
        None
    );

    // Override `ui.mf2` in memory with broken MF2 syntax without modifying disk.
    let mut overrides = std::collections::HashMap::new();
    overrides.insert(en_mf2.clone(), "hello = {{ broken\n".to_string());
    let cat = load_catalog_for_scope_with_overrides(root, &cfg, CompileScope::Messages, &overrides)
        .unwrap();
    assert!(
        !cat.diagnostics.is_empty(),
        "expected syntax diagnostic from in-memory override"
    );
    // Disk file remains untouched.
    assert!(
        std::fs::read_to_string(&en_mf2)
            .unwrap()
            .contains("hello = Hello")
    );
}

#[test]
fn list_locale_document_history_tracks_single_document_across_edits_and_deletions() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let guide_path = root.join("locales/en/docs/guide.md");
    let other_path = root.join("locales/en/docs/other.md");
    std::fs::create_dir_all(guide_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(&guide_path, "# Guide v1\n").unwrap();
    std::fs::write(&other_path, "# Other v1\n").unwrap();

    let mut store = TranslationStore::open_in_memory().unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Modify both documents and then delete `docs/guide.md`.
    store
        .upsert_document_and_materialize(
            root,
            &cfg,
            "en",
            "docs/other.md",
            "# Other v2\n",
            TranslationOrigin::Human,
        )
        .unwrap();
    store
        .upsert_document_and_materialize(
            root,
            &cfg,
            "en",
            "docs/guide.md",
            "# Guide v2\n",
            TranslationOrigin::Human,
        )
        .unwrap();
    std::fs::remove_file(&guide_path).unwrap();
    store.sync_project_from_disk(root, &cfg).unwrap();

    let items = store
        .list_locale_document_history(sync.project_id, "en", "docs/guide.md")
        .unwrap();
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|i| i.kind == HistoryItemKind::Document));
    assert!(items.iter().all(|i| i.entry_key == "docs/guide.md"));
    assert_eq!(items[0].action, HistoryChangeAction::Deleted);
    assert_eq!(items[0].previous_value.as_deref(), Some("# Guide v2\n"));
    assert_eq!(items[1].action, HistoryChangeAction::Modified);
    assert_eq!(items[1].value.as_deref(), Some("# Guide v2\n"));
    assert_eq!(items[2].action, HistoryChangeAction::Added);
    assert_eq!(items[2].value.as_deref(), Some("# Guide v1\n"));

    // Non-existent locale returns empty list cleanly.
    let missing_loc = store
        .list_locale_document_history(sync.project_id, "fr", "docs/guide.md")
        .unwrap();
    assert!(missing_loc.is_empty());
}

#[test]
fn materialized_history_query_filters_paginates_backfills_and_reads_full_truncated_values() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let guide_path = root.join("locales/en/docs/guide.md");
    std::fs::create_dir_all(guide_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "alpha = Alpha v1\nbeta = Beta untouched\n").unwrap();
    std::fs::write(&guide_path, "# Guide v1\nSecond line v1\nThird line v1\n").unwrap();

    let db_path = root.join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path).unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Subsequent edits: message, document and note.
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "alpha".to_string(),
                body: "Alpha v2".to_string(),
                attributes: Default::default(),
                comment: Some("Helpful note".to_string()),
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            None,
            Some("Edit alpha"),
        )
        .unwrap();
    store
        .upsert_document_and_materialize(
            root,
            &cfg,
            "en",
            "docs/guide.md",
            "# Guide v2\nUpdated body line\nMore details\n",
            TranslationOrigin::Human,
        )
        .unwrap();
    store
        .upsert_message_note(root, &cfg, "en", "alpha", "Line 1 of note\nLine 2 of note")
        .unwrap();

    // 1. Edited-only + Messages tab returns alpha v2 and alpha v1, omitting untouched beta.
    let msg_page = store
        .query_locale_history_page(
            sync.project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Message]),
                edited_only: true,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert_eq!(msg_page.items.len(), 2);
    assert!(msg_page.items.iter().all(|i| i.entry_key == "alpha"));
    assert_eq!(msg_page.items[0].value.as_deref(), Some("Alpha v2"));
    assert_eq!(msg_page.items[1].value.as_deref(), Some("Alpha v1"));

    // 2. Notes tab returns only the note with single-line preview + is_truncated = true.
    let note_page = store
        .query_locale_history_page(
            sync.project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Note]),
                edited_only: true,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert_eq!(note_page.items.len(), 1);
    assert!(note_page.items[0].is_truncated);
    assert_eq!(note_page.items[0].value.as_deref(), Some("Line 1 of note…"));

    // 3. Lazy full historical read returns exact multi-line note and document text.
    let full_note = store
        .read_historical_locale_item_value(
            sync.project_id,
            "en",
            "alpha",
            None,
            HistoryItemKind::Note,
            &note_page.items[0].change_hash_hex,
            false,
        )
        .unwrap();
    assert_eq!(full_note.as_deref(), Some("Line 1 of note\nLine 2 of note"));

    let doc_page = store
        .query_locale_history_page(
            sync.project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Document]),
                edited_only: true,
                entry_key: Some("docs/guide.md".to_string()),
                search_query: None,
                before_row_id: None,
                page_size: 1,
            },
        )
        .unwrap();
    assert_eq!(doc_page.items.len(), 1);
    assert!(doc_page.has_more);
    assert!(doc_page.items[0].is_truncated);
    assert_eq!(doc_page.items[0].value.as_deref(), Some("# Guide v2…"));
    let full_doc = store
        .read_historical_locale_item_value(
            sync.project_id,
            "en",
            "docs/guide.md",
            None,
            HistoryItemKind::Document,
            &doc_page.items[0].change_hash_hex,
            false,
        )
        .unwrap();
    assert_eq!(
        full_doc.as_deref(),
        Some("# Guide v2\nUpdated body line\nMore details\n")
    );

    // 4. Keyset pagination fetches page 2 accurately.
    let doc_page2 = store
        .query_locale_history_page(
            sync.project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Document]),
                edited_only: true,
                entry_key: Some("docs/guide.md".to_string()),
                search_query: None,
                before_row_id: doc_page.next_before_row_id,
                page_size: 1,
            },
        )
        .unwrap();
    assert_eq!(doc_page2.items.len(), 1);
    assert!(!doc_page2.has_more);
    assert_eq!(doc_page2.items[0].value.as_deref(), Some("# Guide v1…"));

    // 5. Search query filters in SQL across all history.
    let search_page = store
        .query_locale_history_page(
            sync.project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: None,
                edited_only: false,
                entry_key: None,
                search_query: Some("untouched".to_string()),
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert_eq!(search_page.items.len(), 1);
    assert_eq!(search_page.items[0].entry_key, "beta");

    // 6. Workspace query aggregates cleanly in a single SQL query.
    let ws_page = store
        .query_workspace_history_page(
            &[sync.project_id],
            None,
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Note]),
                edited_only: true,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert_eq!(ws_page.items.len(), 1);
    assert_eq!(ws_page.items[0].project_id, sync.project_id);

    // 7. Automatic lazy backfill repopulates if locale_history_items was empty (pre-existing DB).
    drop(store);
    let raw_conn = rusqlite::Connection::open(&db_path).unwrap();
    raw_conn
        .execute("DELETE FROM locale_history_items", [])
        .unwrap();
    drop(raw_conn);

    let store = TranslationStore::open_at(&db_path).unwrap();
    let backfilled = store
        .query_locale_history_page(
            sync.project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Note]),
                edited_only: true,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert_eq!(backfilled.items.len(), 1);
    assert_eq!(
        backfilled.items[0].value.as_deref(),
        Some("Line 1 of note…")
    );
}

#[test]
fn materialized_history_covers_glossary_queries_backfill_all_kinds_and_edge_cases() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let cfg = make_config(SourceFormat::IcuV2, &["en", "fr"]);
    let en_mf2 = root.join("locales/en/ui.mf2");
    let fr_mf2 = root.join("locales/fr/ui.mf2");
    let doc_path = root.join("locales/en/docs/readme.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_mf2.parent().unwrap()).unwrap();
    std::fs::write(
        &en_mf2,
        "### Header comment\n\n# Entry comment\nhello = Hello\n",
    )
    .unwrap();
    std::fs::write(&fr_mf2, "hello = Bonjour\n").unwrap();
    std::fs::write(&doc_path, "# Title\nBody line\n").unwrap();

    let db_path = root.join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path).unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();

    // Update comment, message, document note, and delete a message to exercise all kinds/actions.
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "hello".to_string(),
                body: "Hello updated".to_string(),
                attributes: Default::default(),
                comment: Some("Updated comment".to_string()),
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            None,
            Some("Edit hello"),
        )
        .unwrap();
    let doc_note = store
        .upsert_document_note(
            root,
            &cfg,
            "en",
            "docs/readme.md",
            None,
            0,
            "Doc note line 1\nDoc note line 2",
        )
        .unwrap()
        .unwrap();

    // Edge cases: page_size == 0, empty project_ids, locale == None (all languages), locale == Some("en").
    let empty_loc = store
        .query_locale_history_page(
            sync.project_id,
            None,
            &polyglot_lib::LocaleHistoryQuery {
                page_size: 0,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(empty_loc.items.is_empty());

    let all_lang_page = store
        .query_locale_history_page(
            sync.project_id,
            None,
            &polyglot_lib::LocaleHistoryQuery {
                kinds: None,
                edited_only: false,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert!(all_lang_page.items.iter().any(|i| i.locale == "en"));
    assert!(all_lang_page.items.iter().any(|i| i.locale == "fr"));

    let empty_ws = store
        .query_workspace_history_page(
            &[],
            None,
            &polyglot_lib::LocaleHistoryQuery {
                page_size: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(empty_ws.items.is_empty());

    let ws_en = store
        .query_workspace_history_page(
            &[sync.project_id],
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Message, HistoryItemKind::Comment]),
                edited_only: true,
                entry_key: None,
                search_query: Some("hello".to_string()),
                before_row_id: None,
                page_size: 2,
            },
        )
        .unwrap();
    assert!(!ws_en.items.is_empty());

    // Exercise read_historical_locale_item_value across Message, Comment, ResourceComment,
    // Document, document Note, unsupported kind and missing locale.
    let msg_item = all_lang_page
        .items
        .iter()
        .find(|i| i.locale == "en" && i.kind == HistoryItemKind::Message && i.entry_key == "hello")
        .unwrap();
    assert_eq!(
        store
            .read_historical_locale_item_value(
                sync.project_id,
                "en",
                "hello",
                None,
                HistoryItemKind::Message,
                &msg_item.change_hash_hex,
                false,
            )
            .unwrap()
            .as_deref(),
        Some("Hello updated")
    );
    let comment_item = all_lang_page
        .items
        .iter()
        .find(|i| i.locale == "en" && i.kind == HistoryItemKind::Comment && i.entry_key == "hello")
        .unwrap();
    assert_eq!(
        store
            .read_historical_locale_item_value(
                sync.project_id,
                "en",
                "hello",
                None,
                HistoryItemKind::Comment,
                &comment_item.change_hash_hex,
                false,
            )
            .unwrap()
            .as_deref(),
        Some("Updated comment")
    );
    let res_comment_item = all_lang_page
        .items
        .iter()
        .find(|i| i.locale == "en" && i.kind == HistoryItemKind::ResourceComment)
        .unwrap();
    assert!(
        store
            .read_historical_locale_item_value(
                sync.project_id,
                "en",
                &res_comment_item.entry_key,
                None,
                HistoryItemKind::ResourceComment,
                &res_comment_item.change_hash_hex,
                false,
            )
            .unwrap()
            .is_some()
    );
    let doc_note_item = all_lang_page
        .items
        .iter()
        .find(|i| {
            i.kind == HistoryItemKind::Note
                && i.attribute_name.as_deref() == Some(doc_note.id.as_str())
        })
        .unwrap();
    assert_eq!(
        store
            .read_historical_locale_item_value(
                sync.project_id,
                "en",
                "docs/readme.md",
                Some(&doc_note.id),
                HistoryItemKind::Note,
                &doc_note_item.change_hash_hex,
                false,
            )
            .unwrap()
            .as_deref(),
        Some("Doc note line 1\nDoc note line 2")
    );
    assert!(
        store
            .read_historical_locale_item_value(
                sync.project_id,
                "en",
                "hello",
                None,
                HistoryItemKind::Attribute,
                &msg_item.change_hash_hex,
                false,
            )
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .read_historical_locale_item_value(
                sync.project_id,
                "zz",
                "hello",
                None,
                HistoryItemKind::Message,
                &msg_item.change_hash_hex,
                false,
            )
            .unwrap()
            .is_none()
    );

    // Format preview helper edge cases: >200 chars, already ending in ellipsis, short single-line.
    let long_line = "x".repeat(250);
    let (p_long, t_long) = polyglot_lib::format_history_preview(&long_line);
    assert!(t_long);
    assert!(p_long.ends_with('…'));
    let (p_short, t_short) = polyglot_lib::format_history_preview("exact");
    assert_eq!(p_short, "exact");
    assert!(!t_short);

    verify_glossary_workspace_and_note_history(
        store,
        &db_path,
        root,
        &cfg,
        sync.project_id,
        &doc_note.id,
        &doc_note_item.change_hash_hex,
    );
}

#[allow(clippy::unwrap_used)]
fn verify_glossary_workspace_and_note_history(
    mut store: TranslationStore,
    db_path: &std::path::Path,
    root: &std::path::Path,
    cfg: &PolyglotConfig,
    project_id: i64,
    doc_note_id: &str,
    doc_note_change_hash: &str,
) {
    // Glossary history projection, multi-glossary query, locale filter, search, pagination & backfill.
    let glossary = store
        .create_glossary(
            "Product Terms",
            GlossaryKind::Terminology,
            "en",
            Some("Core terminology"),
            false,
            Some(project_id),
        )
        .unwrap();
    let mut tr1 = IndexMap::new();
    tr1.insert("fr".to_string(), "Espace".to_string());
    store
        .upsert_glossary_terms(
            &glossary.id,
            &[GlossaryTermUpsert {
                term: "Workspace".to_string(),
                case_sensitive: true,
                exact_match: true,
                part_of_speech: None,
                definition: Some("A container\nwith multiple lines".to_string()),
                notes: None,
                replacement: None,
                translations: tr1,
            }],
            None,
        )
        .unwrap();
    let mut tr2 = IndexMap::new();
    tr2.insert("fr".to_string(), "Espace de travail".to_string());
    store
        .upsert_glossary_terms(
            &glossary.id,
            &[GlossaryTermUpsert {
                term: "Workspace".to_string(),
                case_sensitive: true,
                exact_match: true,
                part_of_speech: None,
                definition: Some("A container updated".to_string()),
                notes: None,
                replacement: None,
                translations: tr2,
            }],
            None,
        )
        .unwrap();

    let gids = store.list_glossary_ids_for_projects(&[project_id]).unwrap();
    assert!(gids.contains(&glossary.id));

    // Edge cases: page_size == 0, unknown glossary ID.
    assert!(
        store
            .query_glossary_history_page(&glossary.id, false, None, None, 0)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        store
            .query_glossary_history_page("missing-glossary", false, None, None, 10)
            .unwrap()
            .items
            .is_empty()
    );

    let g_page1 = store
        .query_glossaries_history_page(&gids, Some("fr"), true, Some("workspace"), None, 1)
        .unwrap();
    assert_eq!(g_page1.items.len(), 1);
    assert!(g_page1.has_more);
    let g_page2 = store
        .query_glossaries_history_page(
            &gids,
            Some("fr"),
            true,
            Some("workspace"),
            g_page1.next_before_row_id,
            10,
        )
        .unwrap();
    assert!(!g_page2.items.is_empty());

    // Delete projected glossary history rows and verify automatic lazy backfill repopulates them.
    drop(store);
    let raw_conn = rusqlite::Connection::open(db_path).unwrap();
    raw_conn
        .execute("DELETE FROM glossary_history_items", [])
        .unwrap();
    drop(raw_conn);

    let mut store = TranslationStore::open_at(db_path).unwrap();
    let g_backfilled = store
        .query_glossary_history_page(&glossary.id, true, None, None, 20)
        .unwrap();
    assert!(g_backfilled.items.len() >= 2);

    // Delete a glossary term and add a second glossary to exercise Deleted action & multi-glossary IN clause.
    store
        .delete_glossary_terms(&glossary.id, &["Workspace".to_string()], None)
        .unwrap();
    let glossary2 = store
        .create_glossary(
            "Second Glossary",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(project_id),
        )
        .unwrap();
    store
        .upsert_glossary_terms(
            &glossary2.id,
            &[GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                case_sensitive: true,
                exact_match: true,
                part_of_speech: None,
                definition: None,
                notes: None,
                replacement: None,
                translations: IndexMap::new(),
            }],
            None,
        )
        .unwrap();
    let both_gids = store.list_glossary_ids_for_projects(&[project_id]).unwrap();
    assert_eq!(both_gids.len(), 2);
    let multi_g = store
        .query_glossaries_history_page(&both_gids, None, false, None, None, 20)
        .unwrap();
    assert!(
        multi_g
            .items
            .iter()
            .any(|i| i.action == HistoryChangeAction::Deleted)
    );

    // Exercise multi-project workspace IN clause with a second project.
    let dir2 = TempDir::new().unwrap();
    let root2 = dir2.path();
    let cfg2 = make_config(SourceFormat::IcuV2, &["en"]);
    std::fs::create_dir_all(root2.join("locales/en")).unwrap();
    std::fs::write(root2.join("locales/en/ui.mf2"), "hi = Hi\n").unwrap();
    let sync2 = store.sync_project_from_disk(root2, &cfg2).unwrap();
    let ws_both = store
        .query_workspace_history_page(
            &[project_id, sync2.project_id],
            None,
            &polyglot_lib::LocaleHistoryQuery {
                kinds: None,
                edited_only: false,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 50,
            },
        )
        .unwrap();
    assert!(ws_both.items.iter().any(|r| r.project_id == project_id));
    assert!(
        ws_both
            .items
            .iter()
            .any(|r| r.project_id == sync2.project_id)
    );

    verify_note_revert_and_deleted_history(
        &mut store,
        root,
        cfg,
        project_id,
        doc_note_id,
        doc_note_change_hash,
    );
}

#[allow(clippy::unwrap_used)]
fn verify_note_revert_and_deleted_history(
    store: &mut TranslationStore,
    root: &std::path::Path,
    cfg: &PolyglotConfig,
    project_id: i64,
    doc_note_id: &str,
    doc_note_change_hash: &str,
) {
    // Cover read_current_locale_item_value and revert_locale_history_item for message & document notes.
    store
        .upsert_message_note(root, cfg, "en", "hello", "Msg note v1")
        .unwrap();
    store
        .upsert_message_note(root, cfg, "en", "hello", "Msg note v2")
        .unwrap();
    assert_eq!(
        store
            .read_current_locale_item_value(project_id, "en", "hello", HistoryItemKind::Note)
            .unwrap()
            .as_deref(),
        Some("Msg note v2")
    );
    assert_eq!(
        store
            .read_current_locale_item_value(project_id, "en", doc_note_id, HistoryItemKind::Note)
            .unwrap()
            .as_deref(),
        Some("Doc note line 1\nDoc note line 2")
    );
    let msg_notes_hist = store
        .query_locale_history_page(
            project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Note]),
                edited_only: false,
                entry_key: Some("hello".to_string()),
                search_query: None,
                before_row_id: None,
                page_size: 10,
            },
        )
        .unwrap();
    let v1_msg_note = msg_notes_hist
        .items
        .iter()
        .find(|i| i.value.as_deref() == Some("Msg note v1"))
        .unwrap();
    store
        .revert_locale_history_item(
            root,
            cfg,
            "en",
            "hello",
            None,
            HistoryItemKind::Note,
            &v1_msg_note.change_hash_hex,
            false,
        )
        .unwrap();
    assert_eq!(
        store
            .read_current_locale_item_value(project_id, "en", "hello", HistoryItemKind::Note)
            .unwrap()
            .as_deref(),
        Some("Msg note v1")
    );

    store
        .upsert_document_note(
            root,
            cfg,
            "en",
            "docs/readme.md",
            Some(doc_note_id),
            0,
            "Doc note v2",
        )
        .unwrap();
    store
        .revert_locale_history_item(
            root,
            cfg,
            "en",
            "docs/readme.md",
            Some(doc_note_id),
            HistoryItemKind::Note,
            doc_note_change_hash,
            false,
        )
        .unwrap();
    assert_eq!(
        store
            .read_current_locale_item_value(project_id, "en", doc_note_id, HistoryItemKind::Note)
            .unwrap()
            .as_deref(),
        Some("Doc note line 1\nDoc note line 2")
    );

    // Delete both notes (covers Deleted branches in diff_single_*_note + restore_deleted_previous).
    store
        .upsert_message_note(root, cfg, "en", "hello", "")
        .unwrap();
    store
        .upsert_document_note(root, cfg, "en", "docs/readme.md", Some(doc_note_id), 0, "")
        .unwrap();
    let deleted_notes = store
        .query_locale_history_page(
            project_id,
            Some("en"),
            &polyglot_lib::LocaleHistoryQuery {
                kinds: Some(vec![HistoryItemKind::Note]),
                edited_only: false,
                entry_key: None,
                search_query: None,
                before_row_id: None,
                page_size: 20,
            },
        )
        .unwrap();
    let del_msg_note = deleted_notes
        .items
        .iter()
        .find(|i| i.action == HistoryChangeAction::Deleted && i.entry_key == "hello")
        .unwrap();
    assert_eq!(
        store
            .read_historical_locale_item_value(
                project_id,
                "en",
                "hello",
                None,
                HistoryItemKind::Note,
                &del_msg_note.change_hash_hex,
                true,
            )
            .unwrap()
            .as_deref(),
        Some("Msg note v1")
    );
    let del_doc_note = deleted_notes
        .items
        .iter()
        .find(|i| {
            i.action == HistoryChangeAction::Deleted
                && i.attribute_name.as_deref() == Some(doc_note_id)
        })
        .unwrap();
    assert_eq!(
        store
            .read_historical_locale_item_value(
                project_id,
                "en",
                "docs/readme.md",
                Some(doc_note_id),
                HistoryItemKind::Note,
                &del_doc_note.change_hash_hex,
                true,
            )
            .unwrap()
            .as_deref(),
        Some("Doc note line 1\nDoc note line 2")
    );

    // Missing locale query returns empty cleanly.
    let missing = store
        .query_locale_history_page(
            project_id,
            Some("zz"),
            &polyglot_lib::LocaleHistoryQuery {
                page_size: 10,
                ..Default::default()
            },
        )
        .unwrap();
    assert!(missing.items.is_empty());

    // Cover diff_middle_lines pure-add/pure-remove and read_current_locale_item_value for ResourceComment/Comment/Message.
    let added_only = polyglot_lib::compute_line_diff("", "a\nb");
    assert_eq!(added_only.len(), 2);
    let removed_only = polyglot_lib::compute_line_diff("a\nb", "");
    assert_eq!(removed_only.len(), 2);
    assert_eq!(
        store
            .read_current_locale_item_value(project_id, "en", "hello", HistoryItemKind::Message)
            .unwrap()
            .as_deref(),
        Some("Hello updated")
    );
    assert_eq!(
        store
            .read_current_locale_item_value(project_id, "en", "hello", HistoryItemKind::Comment)
            .unwrap()
            .as_deref(),
        Some("Updated comment")
    );
    assert!(
        store
            .read_current_locale_item_value(
                project_id,
                "en",
                "ui.mf2",
                HistoryItemKind::ResourceComment
            )
            .unwrap()
            .is_some()
    );
}
