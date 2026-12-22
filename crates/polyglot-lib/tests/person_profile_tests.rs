//! Tests for `PersonDoc` Automerge CRDT profiles, multi-peer merges and SQLite identity sync.

use polyglot_lib::{PersonDoc, TranslationStore, detect_os_locale};

#[test]
fn person_doc_create_diff_update_and_two_peer_concurrent_merge() {
    let mut doc_a = match PersonDoc::new(
        "person-1",
        "Alice",
        Some("alice@example.com"),
        &["en-US".to_string()],
        1_000,
    ) {
        Ok(d) => d,
        Err(err) => panic!("failed to create PersonDoc: {err}"),
    };
    let initial_bytes = doc_a.save();

    // No-op update emits no Automerge change
    assert_eq!(
        doc_a
            .update_profile(
                "Alice",
                Some("alice@example.com"),
                &["en-US".to_string()],
                1_100
            )
            .ok(),
        Some(false)
    );
    assert!(doc_a.commit_incremental(None).ok().flatten().is_none());

    // Clone to peer B from initial snapshot
    let mut doc_b = match PersonDoc::load_from_parts(&initial_bytes, &[]) {
        Ok(d) => d,
        Err(err) => panic!("failed to load peer B doc: {err}"),
    };

    // Peer A adds French and updates display name
    assert_eq!(
        doc_a
            .update_profile(
                "Alice Smith",
                Some("alice@example.com"),
                &["en-US".to_string(), "fr".to_string()],
                2_000,
            )
            .ok(),
        Some(true)
    );
    assert!(
        doc_a
            .commit_incremental(Some("add fr"))
            .ok()
            .flatten()
            .is_some()
    );

    // Concurrently, Peer B adds Spanish (es-MX)
    assert_eq!(
        doc_b
            .update_profile(
                "Alice",
                Some("alice@example.com"),
                &["en-US".to_string(), "es-MX".to_string()],
                2_100,
            )
            .ok(),
        Some(true)
    );
    assert!(
        doc_b
            .commit_incremental(Some("add es-MX"))
            .ok()
            .flatten()
            .is_some()
    );

    // Merge Peer B into Peer A: both languages are preserved without duplicates
    assert!(doc_a.merge(&mut doc_b).is_ok());
    let snap = match doc_a.snapshot() {
        Ok(s) => s,
        Err(err) => panic!("snapshot failed: {err}"),
    };
    assert_eq!(snap.person_id, "person-1");
    assert_eq!(snap.email.as_deref(), Some("alice@example.com"));
    assert_eq!(
        snap.languages,
        vec!["en-US".to_string(), "es-MX".to_string(), "fr".to_string()]
    );
}

#[test]
fn translation_store_persists_local_profile_and_syncs_remote_peer_updates()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let db_a = dir.path().join("peer_a.db");
    let db_b = dir.path().join("peer_b.db");

    let store_a = TranslationStore::open_at(&db_a)?;
    let local_a = store_a.load_local_person()?;
    assert!(local_a.is_local);
    assert!(!local_a.display_name.is_empty());
    if let Some(os_loc) = detect_os_locale() {
        assert!(local_a.languages.iter().any(|l| l == os_loc));
    }

    // Update local profile on Peer A (including optional email and multiple languages)
    let updated = store_a.update_local_profile(
        "Ada Lovelace",
        Some("ada@polyglot.app"),
        &["fr".to_string(), "en-GB".to_string(), "fr".to_string()],
    )?;
    assert_eq!(updated.display_name, "Ada Lovelace");
    assert_eq!(updated.email.as_deref(), Some("ada@polyglot.app"));
    assert_eq!(
        updated.languages,
        vec!["en-GB".to_string(), "fr".to_string()]
    );

    // Export Automerge PersonDoc bytes from Peer A and apply on Peer B
    let mut doc_a = store_a.load_person_doc(&updated.id)?;
    let export_bytes = doc_a.save();

    let store_b = TranslationStore::open_at(&db_b)?;
    let synced_on_b = store_b.apply_remote_person_changes(&updated.id, &export_bytes)?;
    assert!(!synced_on_b.is_local);
    assert_eq!(synced_on_b.id, updated.id);
    assert_eq!(synced_on_b.display_name, "Ada Lovelace");
    assert_eq!(synced_on_b.email.as_deref(), Some("ada@polyglot.app"));
    assert_eq!(
        synced_on_b.languages,
        vec!["en-GB".to_string(), "fr".to_string()]
    );

    // Subsequent edit on Peer A syncs cleanly onto Peer B
    let updated_2 = store_a.update_local_profile(
        "Ada Byron",
        None,
        &["en-GB".to_string(), "fr".to_string(), "id".to_string()],
    )?;
    let mut doc_a2 = store_a.load_person_doc(&updated_2.id)?;
    let synced_2 = store_b.apply_remote_person_changes(&updated_2.id, &doc_a2.save())?;
    assert_eq!(synced_2.display_name, "Ada Byron");
    assert_eq!(synced_2.email, None);
    assert_eq!(
        synced_2.languages,
        vec!["en-GB".to_string(), "fr".to_string(), "id".to_string()]
    );
    Ok(())
}

#[test]
fn person_doc_incremental_reload_and_store_helpers() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let db_a = dir.path().join("peer_helpers.db");
    let store_a = TranslationStore::open_at(&db_a)?;

    // Removing languages, clearing email, incremental chunk reload and heads_bytes.
    let updated_3 = store_a.update_local_profile("Ada Byron", None, &["fr".to_string()])?;
    assert_eq!(updated_3.languages, vec!["fr".to_string()]);
    let noop = store_a.update_local_profile("Ada Byron", None, &["fr".to_string()])?;
    assert_eq!(noop.languages, vec!["fr".to_string()]);

    let mut doc_3 = store_a.load_person_doc(&updated_3.id)?;
    assert!(!doc_3.heads_bytes().is_empty());
    let base_bytes = doc_3.save();
    assert!(doc_3.update_profile(
        "Ada King",
        Some("ada@king.example"),
        &["fr".to_string(), "de".to_string()],
        9_000,
    )?);
    let commit = doc_3.commit_incremental(Some("rename and add de"))?;
    let inc = commit
        .as_ref()
        .map(|c| c.change_bytes.as_slice())
        .unwrap_or(&[]);
    let mut reloaded = PersonDoc::load_from_parts(&base_bytes, &[inc.to_vec()])?;
    let mut inc_only = PersonDoc::load_from_parts(&base_bytes, &[])?;
    inc_only.load_incremental(inc)?;
    assert_eq!(reloaded.snapshot()?.display_name, "Ada King");
    assert_eq!(
        inc_only.snapshot()?.languages,
        vec!["de".to_string(), "fr".to_string()]
    );

    // Store inspection helpers and unknown person error path.
    assert!(store_a.load_person_doc("nonexistent-person-id").is_err());
    assert_eq!(store_a.db_path(), Some(db_a.as_path()));
    assert_eq!(store_a.journal_mode()?.to_ascii_lowercase(), "wal");
    assert!(!store_a.list_people()?.is_empty());
    assert!(!polyglot_lib::storage_app_identifier().is_empty());
    assert!(polyglot_lib::default_db_path().is_ok());

    let _ = reloaded.save();
    Ok(())
}
