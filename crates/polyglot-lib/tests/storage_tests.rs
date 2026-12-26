//! Integration tests: storage_tests.

use indexmap::IndexMap;
use polyglot_lib::{
    EntryUpsert, GlossaryKind, GlossaryTermUpsert, PolyglotConfig, ProjectConfig, SearchDocType,
    SourceFormat, TargetConfig, TargetFormat, TeamRole, TranslationOrigin, TranslationStateKind,
    TranslationStore, compile_project, compile_project_with_store, storage_app_identifier,
};
use std::path::PathBuf;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_sample_mf2_project(
    root: &std::path::Path,
) -> Result<PolyglotConfig, Box<dyn std::error::Error>> {
    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "Demo App".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: vec![TargetConfig {
            id: "i18next".to_string(),
            format: TargetFormat::I18next,
            output: PathBuf::from("out/i18next"),
            plural_style: Default::default(),
            include_comments: true,
        }],
    };
    std::fs::write(root.join("polyglot.toml"), config.to_toml_string()?)?;
    std::fs::create_dir_all(root.join("locales/en"))?;
    std::fs::create_dir_all(root.join("locales/fr"))?;
    std::fs::write(
        root.join("locales/en/app.mf2"),
        "### Main application strings\n\n# Save button label\nsave = Save\n\ngreeting = Hello, {$name}!\n",
    )?;
    std::fs::write(
        root.join("locales/fr/app.mf2"),
        "### Chaines principales\n\n# Bouton enregistrer\nsave = Enregistrer\n\ngreeting = Hello, {$name}!\n",
    )?;
    Ok(config)
}

#[test]
fn wal_mode_and_default_local_person_and_teams() -> TestResult {
    let dir = TempDir::new()?;
    let db_path = dir.path().join("polyglot.db");
    let store = TranslationStore::open_at(&db_path)?;

    assert_eq!(store.journal_mode()?.to_lowercase(), "wal");
    if cfg!(debug_assertions) {
        assert_eq!(storage_app_identifier(), "app.polyglot.debug");
    } else {
        assert_eq!(storage_app_identifier(), "app.polyglot");
    }

    let local = store.local_person();
    assert!(local.is_local);
    assert!(!local.display_name.is_empty());
    assert_eq!(local.id.len(), 36); // UUIDv4

    let alice = store.create_person("Alice", Some("alice@example.com"))?;
    let team = store.create_team("Core Localization", Some("Primary translators"))?;
    store.upsert_team_member(&team.id, &local.id, TeamRole::Owner)?;
    store.upsert_team_member(&team.id, &alice.id, TeamRole::Translator)?;

    assert_eq!(store.list_people()?.len(), 2);
    assert_eq!(store.list_teams()?.len(), 1);
    assert_eq!(store.list_team_members(&team.id)?.len(), 2);
    Ok(())
}

#[test]
fn init_materialize_compile_parity_and_stale_semantic_diff() -> TestResult {
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("proj");
    std::fs::create_dir_all(&project_dir)?;
    let config = write_sample_mf2_project(&project_dir)?;

    let mut store = TranslationStore::open_in_memory()?;
    let first_sync = store.init_project_from_disk(&project_dir, &config)?;
    assert_eq!(first_sync.files_ingested, 2);
    assert_eq!(first_sync.entries_upserted, 4);

    // Warm sync skips unchanged files
    let warm_sync = store.sync_project_from_disk(&project_dir, &config)?;
    assert_eq!(warm_sync.files_ingested, 0);

    // Compiler parity between direct disk load and SQLite postcard IR cache
    let (_, _, direct_report) = compile_project(&project_dir.join("polyglot.toml"), None)?;
    let (_, _, db_report) =
        compile_project_with_store(&mut store, &project_dir.join("polyglot.toml"), None)?;
    assert_eq!(direct_report.targets.len(), db_report.targets.len());
    assert_eq!(
        direct_report.targets[0].files[0].content,
        db_report.targets[0].files[0].content
    );

    // Update English `save` on disk -> `fr.save` becomes stale!
    std::fs::write(
        project_dir.join("locales/en/app.mf2"),
        "### Main application strings\n\n# Save button label\nsave = Save changes\n\ngreeting = Hello, {$name}!\n",
    )?;
    let resync = store.sync_project_from_disk(&project_dir, &config)?;
    assert_eq!(resync.files_ingested, 1);
    assert_eq!(resync.entries_marked_stale, 1);

    let diff = store.compute_semantic_diff(resync.project_id, "fr", None, 20, 0)?;
    assert_eq!(diff.stale_count, 1);
    assert_eq!(diff.untranslated_count, 1); // greeting is identical to en
    let stale_item = diff
        .items
        .iter()
        .find(|i| i.key == "save")
        .ok_or("missing stale item")?;
    assert_eq!(stale_item.state, TranslationStateKind::Stale);
    assert_eq!(stale_item.previous_source_body.as_deref(), Some("Save"));
    assert_eq!(stale_item.source_body, "Save changes");
    assert_eq!(
        stale_item.current_target_body.as_deref(),
        Some("Enregistrer")
    );

    // Upsert French translation via AI origin -> write-through materializes disk
    let written = store.upsert_entries(
        &project_dir,
        &config,
        "fr",
        &[EntryUpsert {
            key: "save".to_string(),
            body: "Enregistrer les modifications".to_string(),
            attributes: IndexMap::new(),
            comment: Some("Bouton enregistrer".to_string()),
            file: None,
            approved_identical: false,
        }],
        TranslationOrigin::Ai,
        Some("ai:test"),
        Some("Translate stale save key"),
    )?;
    assert_eq!(written.len(), 1);
    let fr_disk = std::fs::read_to_string(project_dir.join("locales/fr/app.mf2"))?;
    assert!(fr_disk.contains("save = Enregistrer les modifications"));

    // Verify Automerge history recorded commits
    let history = store.list_history(resync.project_id, Some("fr"), 10)?;
    assert!(history.len() >= 2);
    Ok(())
}

#[test]
fn unified_fts5_fuzzy_search_across_messages_comments_and_annotations() -> TestResult {
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("proj");
    std::fs::create_dir_all(&project_dir)?;
    let config = write_sample_mf2_project(&project_dir)?;

    let mut store = TranslationStore::open_in_memory()?;
    let sync = store.init_project_from_disk(&project_dir, &config)?;

    store.add_annotation(
        sync.project_id,
        SourceFormat::IcuV2,
        "en",
        Some("fr"),
        "save",
        None,
        None,
        "Prefer imperative form for button actions",
    )?;

    // Substring trigram match in French message
    let fr_hits = store.search_project(sync.project_id, "enreg", Some("fr"), None, 10)?;
    assert!(!fr_hits.is_empty());
    assert!(
        fr_hits
            .iter()
            .any(|h| h.doc_type == SearchDocType::Message && h.entry_key == "save")
    );

    // Filter by Comment doc_type (resolves to exact `# Save button label` line 3, not message line 4)
    let comment_hits = store.search_project(
        sync.project_id,
        "button",
        Some("en"),
        Some(SearchDocType::Comment),
        10,
    )?;
    assert_eq!(comment_hits.len(), 1);
    assert_eq!(comment_hits[0].entry_key, "save");
    assert_eq!(comment_hits[0].line, Some(3));

    // Filter by Annotation doc_type
    let ann_hits = store.search_project(
        sync.project_id,
        "imperative",
        Some("fr"),
        Some(SearchDocType::Annotation),
        10,
    )?;
    assert_eq!(ann_hits.len(), 1);
    assert_eq!(ann_hits[0].entry_key, "save");

    Ok(())
}

#[test]
fn fluent_round_trip_preserves_terms_and_attributes() -> TestResult {
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("mf2_proj");
    std::fs::create_dir_all(project_dir.join("locales/en"))?;
    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "MF2 App".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    std::fs::write(project_dir.join("polyglot.toml"), config.to_toml_string()?)?;
    std::fs::write(
        project_dir.join("locales/en/main.mf2"),
        "# Login heading\nlogin-button = Sign in\nlogin-button.aria-label = Sign in to Polyglot\n",
    )?;

    let mut store = TranslationStore::open_in_memory()?;
    store.init_project_from_disk(&project_dir, &config)?;

    // Delete on-disk file and materialize it back from SQLite
    std::fs::remove_file(project_dir.join("locales/en/main.mf2"))?;
    let mat = store.materialize_project_to_disk(&project_dir, &config, None)?;
    assert_eq!(mat.files_written.len(), 1);

    let regenerated = std::fs::read_to_string(project_dir.join("locales/en/main.mf2"))?;
    assert!(regenerated.contains("login-button = Sign in"));
    assert!(regenerated.contains("login-button.aria-label = Sign in to Polyglot"));
    Ok(())
}

#[test]
fn upsert_entries_preserves_existing_comments_and_compact_materialization()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let project_dir = dir.path().join("compact-mf2");
    std::fs::create_dir_all(project_dir.join("locales/en"))?;
    std::fs::create_dir_all(project_dir.join("locales/fr"))?;

    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "CompactMF2".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    std::fs::write(project_dir.join("polyglot.toml"), config.to_toml_string()?)?;

    let en_src = "# General\ngreeting = Hello\nfarewell = Goodbye\n\n# Suggestions\nsuggest-title = Suggestions\nsuggest-empty = None\n";
    let fr_src = "# General\ngreeting = Bonjour\nfarewell = Au revoir\n\n# Suggestions\nsuggest-title = Suggestions\nsuggest-empty = Aucun\n";
    std::fs::write(project_dir.join("locales/en/ui.mf2"), en_src)?;
    std::fs::write(project_dir.join("locales/fr/ui.mf2"), fr_src)?;

    let mut store = TranslationStore::open_in_memory()?;
    store.init_project_from_disk(&project_dir, &config)?;

    // Upsert without passing a comment: existing `# Suggestions` comment must be preserved,
    // and compact spacing between adjacent single-line entries must stay intact.
    store.upsert_entries(
        &project_dir,
        &config,
        "fr",
        &[EntryUpsert {
            key: "suggest-title".to_string(),
            body: "Propositions".to_string(),
            file: None,
            attributes: Default::default(),
            comment: None,
            approved_identical: false,
        }],
        TranslationOrigin::Ai,
        Some("ai-assistant"),
        Some("Update suggest-title"),
    )?;

    let updated_fr = std::fs::read_to_string(project_dir.join("locales/fr/ui.mf2"))?;
    let expected_fr = "# General\ngreeting = Bonjour\nfarewell = Au revoir\n\n# Suggestions\nsuggest-title = Propositions\nsuggest-empty = Aucun\n";
    assert_eq!(updated_fr, expected_fr);
    Ok(())
}

#[test]
fn sync_target_keys_adds_missing_and_removes_extra_keys() -> TestResult {
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("sync-keys");
    std::fs::create_dir_all(project_dir.join("locales/en"))?;
    std::fs::create_dir_all(project_dir.join("locales/fr"))?;

    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "SyncKeys".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string(), "de".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    std::fs::write(project_dir.join("polyglot.toml"), config.to_toml_string()?)?;
    std::fs::write(
        project_dir.join("locales/en/ui.mf2"),
        "greeting = Hello\nfarewell = Goodbye\n",
    )?;
    // fr has `greeting` translated, is missing `farewell`, and has an extraneous `obsolete` key.
    // de has no file on disk yet (missing both `greeting` and `farewell`).
    std::fs::write(
        project_dir.join("locales/fr/ui.mf2"),
        "greeting = Bonjour\nobsolete = Ancien\n",
    )?;

    let before_catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let before_status = polyglot_lib::compute_project_status(&before_catalog);
    let stats = before_status.sync_keys_stats();
    assert_eq!(stats.missing_keys, 3); // fr.farewell + de.greeting + de.farewell
    assert_eq!(stats.extra_keys, 1); // fr.obsolete
    assert_eq!(stats.locales, 2); // fr, de

    let mut store = TranslationStore::open_in_memory()?;
    store.init_project_from_disk(&project_dir, &config)?;

    let report = store.sync_target_keys(&project_dir, &config)?;
    assert_eq!(report.added_keys, 3);
    assert_eq!(report.deleted_keys, 1);
    assert_eq!(
        report.affected_locales,
        vec!["de".to_string(), "fr".to_string()]
    );

    let fr_disk = std::fs::read_to_string(project_dir.join("locales/fr/ui.mf2"))?;
    assert!(fr_disk.contains("greeting = Bonjour"));
    assert!(fr_disk.contains("farewell = Goodbye"));
    assert!(!fr_disk.contains("obsolete"));

    let de_disk = std::fs::read_to_string(project_dir.join("locales/de/ui.mf2"))?;
    assert!(de_disk.contains("greeting = Hello"));
    assert!(de_disk.contains("farewell = Goodbye"));

    let after_catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let after_status = polyglot_lib::compute_project_status(&after_catalog);
    assert!(after_status.sync_keys_stats().is_empty());

    // Second run is a no-op.
    let second = store.sync_target_keys(&project_dir, &config)?;
    assert_eq!(second.added_keys, 0);
    assert_eq!(second.deleted_keys, 0);
    assert!(second.affected_locales.is_empty());
    Ok(())
}

#[test]
fn remove_stale_keys_deletes_only_target_only_keys_and_leaves_missing_untouched() -> TestResult {
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("remove-stale");
    std::fs::create_dir_all(project_dir.join("locales/en"))?;
    std::fs::create_dir_all(project_dir.join("locales/fr"))?;

    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "RemoveStale".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    std::fs::write(project_dir.join("polyglot.toml"), config.to_toml_string()?)?;
    std::fs::write(
        project_dir.join("locales/en/ui.mf2"),
        "greeting = Hello\nfarewell = Goodbye\n",
    )?;
    std::fs::write(
        project_dir.join("locales/fr/ui.mf2"),
        "greeting = Bonjour\nobsolete = Ancien\nlegacy = Vieux\n",
    )?;

    let before_catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let before_status = polyglot_lib::compute_project_status(&before_catalog);
    let stats = before_status.stale_keys_stats();
    assert_eq!(stats.stale_keys, 2);
    assert_eq!(stats.locales, 1);

    let mut store = TranslationStore::open_in_memory()?;
    store.init_project_from_disk(&project_dir, &config)?;

    let report = store.remove_stale_keys(&project_dir, &config)?;
    assert_eq!(report.deleted_keys, 2);
    assert_eq!(report.affected_locales, vec!["fr".to_string()]);

    let fr_disk = std::fs::read_to_string(project_dir.join("locales/fr/ui.mf2"))?;
    assert!(fr_disk.contains("greeting = Bonjour"));
    assert!(!fr_disk.contains("obsolete"));
    assert!(!fr_disk.contains("legacy"));
    // Missing key `farewell` must NOT have been added.
    assert!(!fr_disk.contains("farewell"));

    let after_catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let after_status = polyglot_lib::compute_project_status(&after_catalog);
    assert!(after_status.stale_keys_stats().is_empty());
    assert_eq!(after_status.total_missing_keys, 1);
    Ok(())
}

#[test]
fn delete_workspace_data_purges_projects_tm_glossaries_and_fts_indexes() -> TestResult {
    let tmp = TempDir::new()?;
    let ws_root = tmp.path().join("my-workspace");
    let proj_a = ws_root.join("app-a");
    let proj_b = ws_root.join("app-b");
    let other_proj = tmp.path().join("unrelated-app");
    std::fs::create_dir_all(&proj_a)?;
    std::fs::create_dir_all(&proj_b)?;
    std::fs::create_dir_all(&other_proj)?;

    let cfg_a = write_sample_mf2_project(&proj_a)?;
    let cfg_b = write_sample_mf2_project(&proj_b)?;
    let cfg_other = write_sample_mf2_project(&other_proj)?;

    let db_path = tmp.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;

    store.sync_project_from_disk(&proj_a, &cfg_a)?;
    store.sync_project_from_disk(&proj_b, &cfg_b)?;
    store.sync_project_from_disk(&other_proj, &cfg_other)?;

    let rec_a = store
        .get_project_by_root(&proj_a)?
        .ok_or("missing project A")?;
    let rec_other = store
        .get_project_by_root(&other_proj)?
        .ok_or("missing unrelated project")?;

    // Add annotation and TM-producing edit in project A.
    store.add_annotation(
        rec_a.id,
        SourceFormat::IcuV2,
        "en",
        Some("fr"),
        "greeting",
        None,
        None,
        "Check tone",
    )?;
    store.upsert_entries(
        &proj_a,
        &cfg_a,
        "fr",
        &[EntryUpsert {
            key: "greeting".to_string(),
            body: "Salut le monde".to_string(),
            attributes: IndexMap::new(),
            comment: None,
            file: Some("app.mf2".to_string()),
            approved_identical: false,
        }],
        TranslationOrigin::Human,
        None,
        Some("test edit"),
    )?;

    // Create workspace-scoped glossary, project-only glossary and global glossary.
    let ws_glossary = store.create_glossary_with_workspace(
        "Workspace Terms",
        GlossaryKind::Terminology,
        "en",
        None,
        false,
        Some(&ws_root),
        None,
    )?;
    store.upsert_glossary_terms(
        &ws_glossary.id,
        &[GlossaryTermUpsert {
            term: "SandboxWidget".to_string(),
            case_sensitive: true,
            exact_match: true,
            part_of_speech: None,
            definition: Some("Workspace-only term".to_string()),
            notes: None,
            replacement: None,
            translations: IndexMap::new(),
        }],
        Some("test"),
    )?;

    let proj_glossary = store.create_glossary(
        "Project A Only",
        GlossaryKind::Protected,
        "en",
        None,
        false,
        None,
    )?;
    store.attach_glossary_to_project(rec_a.id, &proj_glossary.id)?;
    store.upsert_glossary_terms(
        &proj_glossary.id,
        &[GlossaryTermUpsert {
            term: "ProjectAToken".to_string(),
            case_sensitive: true,
            exact_match: true,
            part_of_speech: None,
            definition: None,
            notes: None,
            replacement: None,
            translations: IndexMap::new(),
        }],
        Some("test"),
    )?;

    let global_glossary = store.create_glossary(
        "Global Terms",
        GlossaryKind::Protected,
        "en",
        None,
        true,
        None,
    )?;
    store.upsert_glossary_terms(
        &global_glossary.id,
        &[GlossaryTermUpsert {
            term: "PolyglotGlobal".to_string(),
            case_sensitive: true,
            exact_match: true,
            part_of_speech: None,
            definition: None,
            notes: None,
            replacement: None,
            translations: IndexMap::new(),
        }],
        Some("test"),
    )?;

    // Purge the entire workspace from SQLite.
    let report = store.delete_workspace_data(&ws_root)?;
    assert_eq!(report.projects_deleted, 2);
    assert_eq!(report.glossaries_deleted, 2);
    assert!(report.search_documents_deleted > 0);
    assert!(report.tm_segments_deleted > 0);

    // Workspace projects & glossaries are gone; unrelated project & global glossary remain.
    assert!(store.get_project_by_root(&proj_a)?.is_none());
    assert!(store.get_project_by_root(&proj_b)?.is_none());
    assert!(store.get_project_by_root(&other_proj)?.is_some());
    assert!(store.get_glossary(&ws_glossary.id)?.is_none());
    assert!(store.get_glossary(&proj_glossary.id)?.is_none());
    assert!(store.get_glossary(&global_glossary.id)?.is_some());

    // Source files on disk must be untouched.
    assert!(proj_a.join("locales/en/app.mf2").is_file());
    assert!(proj_b.join("locales/en/app.mf2").is_file());

    // Search hits for purged workspace terms must be empty; global & unrelated hits remain.
    assert!(
        store
            .search_project(rec_other.id, "SandboxWidget", None, None, 10)?
            .is_empty()
    );
    assert!(
        store
            .search_project(rec_other.id, "ProjectAToken", None, None, 10)?
            .is_empty()
    );
    assert!(
        !store
            .search_project(rec_other.id, "PolyglotGlobal", None, None, 10)?
            .is_empty()
    );

    // Drop store and inspect raw SQLite FTS5 tables + run FTS5 integrity-check directly.
    drop(store);
    let conn = rusqlite::Connection::open(&db_path)?;
    conn.execute(
        "INSERT INTO search_index_fts(search_index_fts) VALUES('integrity-check')",
        [],
    )?;
    conn.execute(
        "INSERT INTO tm_segments_fts(tm_segments_fts) VALUES('integrity-check')",
        [],
    )?;
    let stale_fts: i64 = conn.query_row(
        "SELECT COUNT(*) FROM search_index_fts WHERE search_index_fts MATCH '\"Salut le monde\"'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(stale_fts, 0);
    let stale_tm_fts: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tm_segments WHERE project_id = ?1",
        rusqlite::params![rec_a.id],
        |row| row.get(0),
    )?;
    assert_eq!(stale_tm_fts, 0);
    Ok(())
}

#[test]
fn materialize_project_skips_unchanged_files_and_tracks_disk_size() -> TestResult {
    let tmp = TempDir::new()?;
    let proj_dir = tmp.path().join("multi-file-app");
    std::fs::create_dir_all(&proj_dir)?;
    let cfg = write_sample_mf2_project(&proj_dir)?;
    // Add a second file to `fr` so we can verify only the modified file is rewritten.
    std::fs::write(
        proj_dir.join("locales/en/errors.mf2"),
        "not-found = Not found\n",
    )?;
    std::fs::write(
        proj_dir.join("locales/fr/errors.mf2"),
        "not-found = Introuvable\n",
    )?;

    let db_path = tmp.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    store.sync_project_from_disk(&proj_dir, &cfg)?;

    // First materialization of `fr` writes normalized files and updates disk_size.
    let first = store.materialize_project_to_disk(&proj_dir, &cfg, Some("fr"))?;
    assert!(!first.files_written.is_empty());

    // Immediate second materialization with no changes must skip every file.
    let second = store.materialize_project_to_disk(&proj_dir, &cfg, Some("fr"))?;
    assert!(
        second.files_written.is_empty(),
        "unchanged source files should be skipped during materialization"
    );

    // Updating only `app.mf2` must rewrite ONLY `app.mf2` and skip `errors.mf2`.
    let written = store.upsert_entries(
        &proj_dir,
        &cfg,
        "fr",
        &[EntryUpsert {
            key: "greeting".to_string(),
            body: "Bonjour le monde".to_string(),
            attributes: IndexMap::new(),
            comment: None,
            file: Some("app.mf2".to_string()),
            approved_identical: false,
        }],
        TranslationOrigin::Human,
        None,
        Some("update greeting"),
    )?;
    assert_eq!(written.len(), 1);
    assert!(written[0].ends_with("locales/fr/app.mf2"));

    // Verify `disk_size` was recorded in `source_files`.
    drop(store);
    let conn = rusqlite::Connection::open(&db_path)?;
    let recorded_size: Option<i64> = conn.query_row(
        "SELECT disk_size FROM source_files WHERE locale = 'fr' AND rel_path = 'app.mf2'",
        [],
        |row| row.get(0),
    )?;
    let actual_size = std::fs::metadata(proj_dir.join("locales/fr/app.mf2"))?.len() as i64;
    assert_eq!(recorded_size, Some(actual_size));
    Ok(())
}

#[test]
fn plain_text_format_and_automerge_text_crdt_concurrent_merge() {
    use polyglot_lib::{DocumentDocValue, LocaleDoc, PlainTextFormat, SourceFormat};
    use std::path::Path;

    for fmt in PlainTextFormat::ALL {
        let ext = fmt.extension();
        assert_eq!(PlainTextFormat::from_extension(ext), Some(*fmt));
        assert_eq!(PlainTextFormat::from_tag(fmt.tag()), Some(*fmt));
        assert!(!fmt.display_name().is_empty());
        assert!(PlainTextFormat::is_plain_text_path(Path::new(&format!(
            "prompts/sample.{ext}"
        ))));
    }
    assert_eq!(PlainTextFormat::from_extension("mf2"), None);
    assert_eq!(PlainTextFormat::from_tag("unknown"), None);

    // Initialize a base LocaleDoc with a multi-paragraph Markdown document.
    let mut doc_a = LocaleDoc::new(SourceFormat::IcuV2).expect("new doc");
    let base_text = "# System Prompt\n\nParagraph one original.\n\nParagraph two original.\n";
    doc_a
        .upsert_document(
            "prompts/system.md",
            &DocumentDocValue {
                kind: "markdown".to_string(),
                is_flat_file: false,
                content: base_text.to_string(),
                source_hash_at_translation: Some(12345),
                updated_at: Some(1_700_000_000_000),
                origin: Some("human".to_string()),
            },
        )
        .expect("upsert base");
    let _ = doc_a.commit_incremental(Some("initial")).expect("commit");
    let heads_v1 = doc_a.heads();

    // Fork into a second actor (`doc_b`) by loading from snapshot.
    let (snap, _) = doc_a.save_snapshot();
    let mut doc_b = LocaleDoc::load_from_parts(&snap, &[]).expect("load doc_b");

    // Actor A edits paragraph 1; Actor B concurrently edits paragraph 2.
    doc_a
        .upsert_document(
            "prompts/system.md",
            &DocumentDocValue {
                kind: "markdown".to_string(),
                is_flat_file: false,
                content:
                    "# System Prompt\n\nParagraph one edited by A.\n\nParagraph two original.\n"
                        .to_string(),
                ..DocumentDocValue::default()
            },
        )
        .expect("edit A");
    let _ = doc_a.commit_incremental(Some("edit A")).expect("commit A");

    doc_b
        .upsert_document(
            "prompts/system.md",
            &DocumentDocValue {
                kind: "markdown".to_string(),
                is_flat_file: false,
                content:
                    "# System Prompt\n\nParagraph one original.\n\nParagraph two edited by B.\n"
                        .to_string(),
                ..DocumentDocValue::default()
            },
        )
        .expect("edit B");
    let _ = doc_b.commit_incremental(Some("edit B")).expect("commit B");

    // Merge both ways and verify character-by-character CRDT preserves BOTH edits!
    doc_a.merge(&mut doc_b).expect("merge b into a");
    let merged = doc_a.read_documents().expect("read merged");
    let merged_text = &merged["prompts/system.md"].content;
    assert!(
        merged_text.contains("Paragraph one edited by A."),
        "merged text missing A's edit: {merged_text}"
    );
    assert!(
        merged_text.contains("Paragraph two edited by B."),
        "merged text missing B's edit: {merged_text}"
    );

    // Time-travel read at v1 heads returns the original text and provenance metadata.
    let historical = doc_a.read_documents_at(&heads_v1).expect("read_at v1");
    assert_eq!(historical["prompts/system.md"].content, base_text);
    assert_eq!(
        historical["prompts/system.md"].source_hash_at_translation,
        Some(12345)
    );
    assert_eq!(
        historical["prompts/system.md"].updated_at,
        Some(1_700_000_000_000)
    );
    assert_eq!(
        historical["prompts/system.md"].origin.as_deref(),
        Some("human")
    );

    // Delete removes the document cleanly.
    doc_a.delete_document("prompts/system.md").expect("delete");
    assert!(
        doc_a
            .read_documents()
            .expect("read after delete")
            .is_empty()
    );
}

#[tokio::test]
async fn plain_text_documents_sync_search_materialize_seed_and_emit() {
    use polyglot_lib::{
        PolyglotConfig, SearchDocType, TargetFormat, TranslationStore, compile_project,
        compile_project_async, load_catalog_async, seed_target_locale_from_source,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("locales/en/prompts")).expect("mkdir en/prompts");
    std::fs::create_dir_all(root.join("locales/fr")).expect("mkdir fr");
    std::fs::write(root.join("locales/en/ui.mf2"), "hello = Hello\n").expect("write en ui.mf2");
    std::fs::write(root.join("locales/fr/ui.mf2"), "hello = Bonjour\n").expect("write fr ui.mf2");
    std::fs::write(
        root.join("locales/en/prompts/system.md"),
        "## Instructions\nUse clear technical phrasing.\n",
    )
    .expect("write en system.md");
    std::fs::write(root.join("locales/en/notes.txt"), "Release notes body\n")
        .expect("write en notes.txt");

    let config_toml = r#"
version = 1

[project]
name = "docs-demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "docs"
format = "documents"
output = "build/documents"
"#;
    std::fs::write(root.join("polyglot.toml"), config_toml).expect("write toml");
    let config = PolyglotConfig::load(&root.join("polyglot.toml")).expect("load config");
    assert_eq!(TargetFormat::Documents.default_id(), "documents");
    assert!(!TargetFormat::Documents.is_importable());
    assert!(!TargetFormat::Documents.display_name().is_empty());
    let _ = TargetFormat::Documents.default_output();

    // Sync to SQLite + Automerge, verify FTS5 search finds Document hits, and compile via store.
    let db_path = root.join("store.db");
    let mut store = TranslationStore::open_at(&db_path).expect("open store");
    let sync = store.sync_project_from_disk(root, &config).expect("sync");
    assert!(sync.files_ingested >= 2);

    let hits = store
        .search_project(sync.project_id, "technical phrasing", None, None, 10)
        .expect("search");
    let doc_hit = hits
        .iter()
        .find(|h| h.doc_type == SearchDocType::Document)
        .expect("expected SearchDocType::Document hit");
    assert_eq!(doc_hit.entry_key, "prompts/system.md");
    assert!(
        doc_hit
            .file_path
            .as_ref()
            .is_some_and(|p| p.ends_with("prompts/system.md"))
    );

    // Load catalog from store and verify documents are hydrated.
    let store_cat = store
        .load_catalog_from_store(root, &config)
        .expect("load_catalog_from_store");
    let en_id: unic_langid::LanguageIdentifier = "en".parse().expect("en");
    assert_eq!(store_cat.locales[&en_id].documents.len(), 2);

    // Delete on-disk file and verify materialize_project_to_disk restores it from Automerge!
    let sys_md = root.join("locales/en/prompts/system.md");
    std::fs::remove_file(&sys_md).expect("remove system.md");
    let mat = store
        .materialize_project_to_disk(root, &config, Some("en"))
        .expect("materialize");
    assert!(mat.files_written.iter().any(|p| p.ends_with("system.md")));
    assert!(sys_md.is_file());

    // Compile sync & async: fr is missing prompts/system.md so DocumentsEmitter falls back with warning.
    let (_, _, report) = compile_project(root, None).expect("compile sync");
    let docs_target = report
        .targets
        .iter()
        .find(|t| t.format == TargetFormat::Documents)
        .expect("documents target");
    assert!(
        docs_target
            .files
            .iter()
            .any(|f| f.relative_path.ends_with("en/prompts/system.md"))
    );
    assert!(
        docs_target
            .files
            .iter()
            .any(|f| f.relative_path.ends_with("fr/prompts/system.md"))
    );
    assert!(!docs_target.diagnostics.is_empty());

    let async_cat = load_catalog_async(root, &config).await.expect("load async");
    assert_eq!(async_cat.locales[&en_id].documents.len(), 2);
    let _ = compile_project_async(root, None)
        .await
        .expect("compile async");

    // Seed a brand new target locale (`de`) and verify nested plain-text files are seeded too.
    let seeded = seed_target_locale_from_source(root, &config, "de").expect("seed de");
    assert!(seeded.iter().any(|p| p.ends_with("de/prompts/system.md")));
    assert!(seeded.iter().any(|p| p.ends_with("de/notes.txt")));

    // Removing a plain-text file from disk removes it from Automerge & FTS5 on next sync.
    std::fs::remove_file(root.join("locales/en/notes.txt")).expect("remove notes.txt");
    let _ = store.sync_project_from_disk(root, &config).expect("resync");
    let after = store
        .search_project(sync.project_id, "Release notes body", None, None, 10)
        .expect("search after delete");
    assert!(after.iter().all(|h| h.entry_key != "notes.txt"));
}

#[tokio::test]
async fn compile_scope_isolation_and_document_status() {
    use polyglot_lib::{
        CompileScope, DocumentItemState, PolyglotConfig, ProtectedTermMatcher, TargetFormat,
        compile_project_for_scope, compile_project_for_scope_async, compute_project_status,
        load_catalog_for_scope,
    };

    // Exercise CompileScope helpers.
    assert_eq!(CompileScope::parse("all"), Some(CompileScope::All));
    assert_eq!(
        CompileScope::parse("MESSAGES"),
        Some(CompileScope::Messages)
    );
    assert_eq!(
        CompileScope::parse("documents"),
        Some(CompileScope::Documents)
    );
    assert_eq!(CompileScope::parse("invalid"), None);
    assert_eq!(CompileScope::All.as_str(), "all");
    assert_eq!(CompileScope::Messages.as_str(), "messages");
    assert_eq!(CompileScope::Documents.as_str(), "documents");
    assert!(CompileScope::All.includes_messages() && CompileScope::All.includes_documents());
    assert!(
        CompileScope::Messages.includes_messages() && !CompileScope::Messages.includes_documents()
    );
    assert!(
        !CompileScope::Documents.includes_messages()
            && CompileScope::Documents.includes_documents()
    );
    assert!(CompileScope::Messages.matches_target(TargetFormat::I18next));
    assert!(!CompileScope::Messages.matches_target(TargetFormat::Documents));
    assert!(CompileScope::Documents.matches_target(TargetFormat::Documents));
    assert!(!CompileScope::Documents.matches_target(TargetFormat::I18next));
    assert!(CompileScope::All.matches_target(TargetFormat::I18next));
    assert!(CompileScope::All.matches_target(TargetFormat::Documents));

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("locales/en/prompts")).expect("mkdir en");
    std::fs::create_dir_all(root.join("locales/fr/prompts")).expect("mkdir fr");

    std::fs::write(
        root.join("polyglot.toml"),
        r#"[project]
name = "scoped-demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "web"
format = "i18next"
output = "build/json"

[[targets]]
id = "docs"
format = "documents"
output = "build/docs"
"#,
    )
    .expect("write polyglot.toml");

    // Deliberately break the .mf2 file to prove CompileScope::Documents never parses messages.
    std::fs::write(root.join("locales/en/app.mf2"), "hello = {{{ broken syntax")
        .expect("write broken en mf2");
    std::fs::write(root.join("locales/fr/app.mf2"), "hello = Bonjour\n").expect("write fr mf2");

    std::fs::write(
        root.join("locales/en/prompts/system.md"),
        "# System\nBe helpful.\n",
    )
    .expect("write en system.md");
    std::fs::write(
        root.join("locales/fr/prompts/system.md"),
        "# Système\nSoyez utile.\n",
    )
    .expect("write fr system.md");
    std::fs::write(root.join("locales/en/same.txt"), "Untranslated body\n")
        .expect("write en same.txt");
    std::fs::write(root.join("locales/fr/same.txt"), "Untranslated body\n")
        .expect("write fr same.txt");
    std::fs::write(
        root.join("locales/en/missing_in_fr.md"),
        "# Missing\nOnly in source.\n",
    )
    .expect("write en missing_in_fr.md");
    std::fs::write(
        root.join("locales/fr/orphan.txt"),
        "Extra document in fr.\n",
    )
    .expect("write fr orphan.txt");

    let matcher = ProtectedTermMatcher::default();

    // Documents-only compile succeeds even though en/app.mf2 has a syntax error!
    let (_root, cfg, doc_report) =
        compile_project_for_scope(root, None, CompileScope::Documents, &matcher)
            .expect("documents-only sync compile should skip broken .mf2");
    assert_eq!(doc_report.targets.len(), 1);
    assert_eq!(doc_report.targets[0].format, TargetFormat::Documents);
    let doc_cat =
        load_catalog_for_scope(root, &cfg, CompileScope::Documents).expect("load doc catalog");
    let en_id: unic_langid::LanguageIdentifier = "en".parse().expect("en");
    assert!(doc_cat.locales[&en_id].messages.is_empty());
    assert_eq!(doc_cat.locales[&en_id].documents.len(), 3);

    let (_root, _cfg, async_doc_report) =
        compile_project_for_scope_async(root, None, CompileScope::Documents, &matcher)
            .await
            .expect("documents-only async compile should skip broken .mf2");
    assert_eq!(async_doc_report.targets.len(), 1);
    assert_eq!(async_doc_report.targets[0].format, TargetFormat::Documents);

    // Fix en/app.mf2 and test Messages-only compile.
    std::fs::write(root.join("locales/en/app.mf2"), "hello = Hello\n").expect("fix en mf2");
    let (_root, cfg, msg_report) =
        compile_project_for_scope(root, None, CompileScope::Messages, &matcher)
            .expect("messages-only compile");
    assert_eq!(msg_report.targets.len(), 1);
    assert_eq!(msg_report.targets[0].format, TargetFormat::I18next);
    let msg_cat =
        load_catalog_for_scope(root, &cfg, CompileScope::Messages).expect("load msg catalog");
    assert!(!msg_cat.locales[&en_id].messages.is_empty());
    assert!(msg_cat.locales[&en_id].documents.is_empty());

    // Full compile computes both message and document status summaries.
    let (_root, cfg, full_report) =
        compile_project_for_scope(root, None, CompileScope::All, &matcher).expect("full compile");
    assert_eq!(full_report.targets.len(), 2);
    let full_cat =
        load_catalog_for_scope(root, &cfg, CompileScope::All).expect("load full catalog");
    let status = compute_project_status(&full_cat);
    assert_eq!(status.documents.total_source_documents, 3);
    let fr_doc_summary = status
        .documents
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr doc summary");
    assert_eq!(fr_doc_summary.translated_count, 1);
    assert_eq!(fr_doc_summary.untranslated_count, 1);
    assert_eq!(fr_doc_summary.missing_count, 1);
    assert_eq!(fr_doc_summary.extra_count, 1);
    assert_eq!(fr_doc_summary.completion_percent(), 33);

    let sys_item = fr_doc_summary
        .items
        .iter()
        .find(|i| i.rel_path == "prompts/system.md")
        .expect("system.md item");
    assert_eq!(sys_item.state, DocumentItemState::Translated);
    let same_item = fr_doc_summary
        .items
        .iter()
        .find(|i| i.rel_path == "same.txt")
        .expect("same.txt item");
    assert_eq!(same_item.state, DocumentItemState::Untranslated);
    let missing_item = fr_doc_summary
        .items
        .iter()
        .find(|i| i.rel_path == "missing_in_fr.md")
        .expect("missing_in_fr.md item");
    assert_eq!(missing_item.state, DocumentItemState::Missing);
    let extra_item = fr_doc_summary
        .items
        .iter()
        .find(|i| i.rel_path == "orphan.txt")
        .expect("orphan.txt item");
    assert_eq!(extra_item.state, DocumentItemState::Extra);

    let reloaded = PolyglotConfig::load(&root.join("polyglot.toml")).expect("reload config");
    assert_eq!(reloaded.targets.len(), 2);
}

#[test]
fn upsert_document_and_materialize_updates_automerge_fts_and_disk() {
    use polyglot_lib::{PolyglotConfig, SearchDocType, TranslationStore};

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("locales/en")).expect("mkdir en");
    std::fs::create_dir_all(root.join("locales/fr")).expect("mkdir fr");
    std::fs::write(
        root.join("polyglot.toml"),
        r#"[project]
name = "doc-upsert"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "docs"
format = "documents"
output = "build/docs"
"#,
    )
    .expect("write polyglot.toml");
    std::fs::write(root.join("locales/en/app.mf2"), "hello = Hello\n").expect("write mf2");

    let config = PolyglotConfig::load(&root.join("polyglot.toml")).expect("load config");
    let db_path = tmp.path().join("store.sqlite");
    let mut store = TranslationStore::open_at(&db_path).expect("open store");
    let sync = store.sync_project_from_disk(root, &config).expect("sync");

    // Reject path traversal, absolute paths, and non-document extensions.
    use polyglot_lib::TranslationOrigin;
    assert!(
        store
            .upsert_document_and_materialize(
                root,
                &config,
                "fr",
                "../escape.md",
                "nope",
                TranslationOrigin::Ai
            )
            .is_err()
    );
    assert!(
        store
            .upsert_document_and_materialize(
                root,
                &config,
                "fr",
                "/abs/path.md",
                "nope",
                TranslationOrigin::Ai
            )
            .is_err()
    );
    assert!(
        store
            .upsert_document_and_materialize(
                root,
                &config,
                "fr",
                "app.mf2",
                "hello = Bonjour",
                TranslationOrigin::Ai
            )
            .is_err()
    );

    // Valid nested markdown document upsert materializes to disk, Automerge, and FTS5.
    let written = store
        .upsert_document_and_materialize(
            root,
            &config,
            "fr",
            "guides/welcome.md",
            "# Bienvenue\nGuide de démarrage rapide.\n",
            TranslationOrigin::Ai,
        )
        .expect("upsert document");
    assert_eq!(written, root.join("locales/fr/guides/welcome.md"));
    assert_eq!(
        std::fs::read_to_string(&written).expect("read written"),
        "# Bienvenue\nGuide de démarrage rapide.\n"
    );

    let hydrated = store
        .load_catalog_from_store(root, &config)
        .expect("load from store");
    let fr_id: unic_langid::LanguageIdentifier = "fr".parse().expect("fr");
    assert!(
        hydrated.locales[&fr_id]
            .documents
            .contains_key("guides/welcome.md")
    );

    let hits = store
        .search_project(sync.project_id, "démarrage", Some("fr"), None, 10)
        .expect("fts search");
    assert!(
        hits.iter()
            .any(|h| h.doc_type == SearchDocType::Document && h.entry_key == "guides/welcome.md")
    );
}

#[test]
fn document_staleness_timestamps_and_origin_tracking() {
    use polyglot_lib::{
        CompileScope, DocumentItemState, PolyglotConfig, TranslationOrigin, TranslationStore,
        compute_documents_status_with_states, load_catalog_for_scope,
    };

    assert_eq!(
        TranslationOrigin::parse("human"),
        Some(TranslationOrigin::Human)
    );
    assert_eq!(TranslationOrigin::parse("AI"), Some(TranslationOrigin::Ai));
    assert_eq!(
        TranslationOrigin::parse("import"),
        Some(TranslationOrigin::Import)
    );
    assert_eq!(
        TranslationOrigin::parse("seed"),
        Some(TranslationOrigin::Seed)
    );
    assert_eq!(TranslationOrigin::parse("unknown"), None);

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("locales/en/prompts")).expect("mkdir en");
    std::fs::create_dir_all(root.join("locales/fr/prompts")).expect("mkdir fr");
    std::fs::write(
        root.join("polyglot.toml"),
        r#"[project]
name = "doc-stale"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "docs"
format = "documents"
output = "build/docs"
"#,
    )
    .expect("write config");
    std::fs::write(root.join("locales/en/app.mf2"), "hello = Hello\n").expect("en mf2");
    std::fs::write(
        root.join("locales/en/prompts/system.md"),
        "# System\nVersion one.\n",
    )
    .expect("en md v1");

    let config = PolyglotConfig::load(&root.join("polyglot.toml")).expect("load config");
    let db_path = tmp.path().join("store.sqlite");
    let mut store = TranslationStore::open_at(&db_path).expect("open store");
    let sync = store.sync_project_from_disk(root, &config).expect("sync");

    // 1. AI translates fr/prompts/system.md -> state = Translated, origin = Ai, updated_at set.
    store
        .upsert_document_and_materialize(
            root,
            &config,
            "fr",
            "prompts/system.md",
            "# Système\nVersion un.\n",
            TranslationOrigin::Ai,
        )
        .expect("ai write fr");

    let states = store.load_document_states(sync.project_id).expect("states");
    let fr_key = ("fr".to_string(), "prompts/system.md".to_string());
    let fr_state = &states[&fr_key];
    assert_eq!(fr_state.state, "translated");
    assert_eq!(fr_state.origin, TranslationOrigin::Ai);
    let ai_updated_at = fr_state.updated_at;
    assert!(ai_updated_at > 0);

    let cat = load_catalog_for_scope(root, &config, CompileScope::Documents).expect("cat");
    let status = compute_documents_status_with_states(&cat, &states);
    let fr_summary = status
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr summary");
    assert_eq!(fr_summary.translated_count, 1);
    assert_eq!(fr_summary.stale_count, 0);
    assert_eq!(fr_summary.items[0].state, DocumentItemState::Translated);
    assert_eq!(fr_summary.items[0].origin, Some(TranslationOrigin::Ai));
    assert_eq!(fr_summary.items[0].updated_at, Some(ai_updated_at));

    // 2. Edit source document on disk and resync -> fr becomes Stale while preserving AI timestamp & origin!
    std::fs::write(
        root.join("locales/en/prompts/system.md"),
        "# System\nVersion two with new instructions.\n",
    )
    .expect("en md v2");
    let _ = store
        .sync_project_from_disk(root, &config)
        .expect("resync after source edit");

    let states_after_src = store.load_document_states(sync.project_id).expect("states");
    let fr_stale = &states_after_src[&fr_key];
    assert_eq!(fr_stale.state, "stale");
    assert_eq!(fr_stale.origin, TranslationOrigin::Ai);
    assert_eq!(fr_stale.updated_at, ai_updated_at);

    let cat2 = load_catalog_for_scope(root, &config, CompileScope::Documents).expect("cat2");
    let status2 = compute_documents_status_with_states(&cat2, &states_after_src);
    let fr_summary2 = status2
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr summary2");
    assert_eq!(fr_summary2.stale_count, 1);
    assert_eq!(fr_summary2.translated_count, 0);
    assert_eq!(fr_summary2.items[0].state, DocumentItemState::Stale);

    // 3. Human updates fr/prompts/system.md -> clears Stale, switches origin to Human.
    store
        .upsert_document_and_materialize(
            root,
            &config,
            "fr",
            "prompts/system.md",
            "# Système\nVersion deux avec nouvelles instructions.\n",
            TranslationOrigin::Human,
        )
        .expect("human update fr");

    let states_after_human = store.load_document_states(sync.project_id).expect("states");
    let fr_fresh = &states_after_human[&fr_key];
    assert_eq!(fr_fresh.state, "translated");
    assert_eq!(fr_fresh.origin, TranslationOrigin::Human);
    assert!(fr_fresh.updated_at >= ai_updated_at);

    // 4. Editing source via upsert_document_and_materialize immediately marks fr Stale again.
    store
        .upsert_document_and_materialize(
            root,
            &config,
            "en",
            "prompts/system.md",
            "# System\nVersion three.\n",
            TranslationOrigin::Human,
        )
        .expect("human update en");
    let states_v3 = store.load_document_states(sync.project_id).expect("states");
    assert_eq!(states_v3[&fr_key].state, "stale");
}

#[test]
fn semantic_diff_handles_fluent_attrs_canonical_locales_flat_files_and_limit_zero()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let root = dir.path();
    let db_path = root.join("polyglot.db");

    // 1. Fluent project with attribute-only message, mixed value+attr message and pt-BR locale.
    let mf2_root = root.join("mf2_proj");
    std::fs::create_dir_all(mf2_root.join("locales/en"))?;
    std::fs::create_dir_all(mf2_root.join("locales/pt-BR"))?;
    let mf2_toml = r#"version = 1

[project]
name = "MF2 Diff Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "pt-br"]
source_dir = "locales"
"#;
    std::fs::write(mf2_root.join("polyglot.toml"), mf2_toml)?;
    std::fs::write(
        mf2_root.join("locales/en/ui.mf2"),
        "login.placeholder = Email\nlogin.aria-label = Sign in\nbtn = Submit\nbtn.title = Send form\n",
    )?;
    // `login.placeholder` is translated, `login.aria-label` is missing;
    // `btn` is translated, `btn.title` is untranslated (same as English).
    std::fs::write(
        mf2_root.join("locales/pt-BR/ui.mf2"),
        "login.placeholder = E-mail\nbtn = Enviar\nbtn.title = Send form\n",
    )?;

    let mf2_cfg = PolyglotConfig::load(&mf2_root.join("polyglot.toml"))?;
    let mut store = TranslationStore::open_at(&db_path)?;
    let sync = store.sync_project_from_disk_fresh(&mf2_root, &mf2_cfg)?;

    // Passing lowercase "pt-br" canonicalizes to "pt-BR" and finds dotted keys.
    let diff = store.compute_semantic_diff(sync.project_id, "pt-br", None, 20, 0)?;
    assert_eq!(diff.target_locale, "pt-BR");
    assert_eq!(diff.total_source_keys, 4); // login.placeholder, login.aria-label, btn, btn.title
    assert_eq!(diff.missing_count, 1);
    assert_eq!(diff.untranslated_count, 1);
    assert_eq!(diff.stale_count, 0);
    let keys: Vec<(&str, TranslationStateKind)> = diff
        .items
        .iter()
        .map(|i| (i.key.as_str(), i.state))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("login.aria-label", TranslationStateKind::Missing),
            ("btn.title", TranslationStateKind::Untranslated),
        ]
    );

    // limit: 0 returns accurate counts with zero items.
    let counts_only = store.compute_semantic_diff(sync.project_id, "pt-br", None, 0, 0)?;
    assert_eq!(counts_only.total_matching_items, 2);
    assert!(counts_only.items.is_empty());

    // Upserting dotted `btn.title` preserves `btn` and updates `btn.title`.
    store.upsert_entries(
        &mf2_root,
        &mf2_cfg,
        "pt-br",
        &[EntryUpsert {
            key: "btn.title".to_string(),
            body: "Enviar formulário".to_string(),
            attributes: IndexMap::new(),
            comment: None,
            file: None,
            approved_identical: false,
        }],
        TranslationOrigin::Ai,
        Some("test"),
        Some("Translate btn.title"),
    )?;
    let pt_disk = std::fs::read_to_string(mf2_root.join("locales/pt-BR/ui.mf2"))?;
    assert!(pt_disk.contains("btn = Enviar"), "got: {pt_disk}");
    assert!(
        pt_disk.contains("btn.title = Enviar formulário"),
        "got: {pt_disk}"
    );
    let diff_after = store.compute_semantic_diff(sync.project_id, "pt-BR", None, 20, 0)?;
    assert_eq!(diff_after.untranslated_count, 0);
    assert_eq!(diff_after.missing_count, 1);

    // 2. Flat-file project resolves target_file to `fr.mf2` (never `en.mf2`), and preserves `draft`/`needs_review`.
    let flat_root = root.join("flat_proj");
    std::fs::create_dir_all(flat_root.join("locales"))?;
    std::fs::write(
        flat_root.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Flat Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )?;
    std::fs::write(
        flat_root.join("locales/en.mf2"),
        "hello = Hello\nbye = Goodbye\n",
    )?;
    std::fs::write(flat_root.join("locales/fr.mf2"), "hello = Bonjour\n")?;
    let flat_cfg = PolyglotConfig::load(&flat_root.join("polyglot.toml"))?;
    let flat_sync = store.sync_project_from_disk_fresh(&flat_root, &flat_cfg)?;
    let flat_diff = store.compute_semantic_diff(flat_sync.project_id, "fr", None, 20, 0)?;
    assert_eq!(flat_diff.items.len(), 1);
    assert_eq!(flat_diff.items[0].key, "bye");
    assert_eq!(
        flat_diff.items[0].target_file.as_deref(),
        Some("fr.mf2"),
        "flat-file target_file must be fr.mf2, not en.mf2"
    );

    // Mark `hello` as `needs_review` in SQLite and verify a resync preserves it.
    let conn = rusqlite::Connection::open(&db_path)?;
    conn.execute(
        "UPDATE translation_state SET state = 'needs_review'
         WHERE project_id = ?1 AND locale = 'fr' AND entry_key = 'hello'",
        rusqlite::params![flat_sync.project_id],
    )?;
    drop(conn);
    // Touch fr.mf2 with an extra key so refresh_translation_states runs on `fr`.
    std::fs::write(
        flat_root.join("locales/fr.mf2"),
        "hello = Bonjour\nbye = Au revoir\n",
    )?;
    store.sync_project_from_disk_fresh(&flat_root, &flat_cfg)?;
    let review_diff = store.compute_semantic_diff(
        flat_sync.project_id,
        "fr",
        Some(&[TranslationStateKind::NeedsReview]),
        20,
        0,
    )?;
    assert_eq!(review_diff.items.len(), 1);
    assert_eq!(review_diff.items[0].key, "hello");
    assert_eq!(
        review_diff.items[0].state,
        TranslationStateKind::NeedsReview
    );

    Ok(())
}

#[test]
fn approved_identical_hybrid_terminology_materialization_and_invalidation()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("loanword_proj");
    std::fs::create_dir_all(root.join("locales/en"))?;
    std::fs::create_dir_all(root.join("locales/fr"))?;
    std::fs::create_dir_all(root.join("locales/es"))?;
    std::fs::write(
        root.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Loanword Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "es"]
source_dir = "locales"
"#,
    )?;
    std::fs::write(root.join("locales/en/ui.mf2"), "nav-services = Services\n")?;
    std::fs::write(root.join("locales/fr/ui.mf2"), "nav-services = Services\n")?;
    std::fs::write(root.join("locales/es/ui.mf2"), "nav-services = Services\n")?;

    let cfg = PolyglotConfig::load(&root.join("polyglot.toml"))?;
    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    let sync = store.sync_project_from_disk_fresh(&root, &cfg)?;

    // Initially both `fr` and `es` are untranslated.
    let diff_fr = store.compute_semantic_diff(sync.project_id, "fr", None, 20, 0)?;
    assert_eq!(diff_fr.untranslated_count, 1);

    // Reject marking source locale as approved-identical.
    assert!(
        store
            .set_entry_approved_identical(&root, &cfg, "en", "nav-services", true, Some("tester"))
            .is_err()
    );

    // Accept `fr` as intentionally identical.
    store.set_entry_approved_identical(&root, &cfg, "fr", "nav-services", true, Some("tester"))?;
    let diff_fr_after = store.compute_semantic_diff(sync.project_id, "fr", None, 20, 0)?;
    assert_eq!(diff_fr_after.untranslated_count, 0);

    let approved_map = store.list_approved_identical(&root)?;
    assert_eq!(approved_map.len(), 1);
    let approved_matcher = polyglot_lib::ApprovedIdenticalMatcher::from_map(approved_map);
    let catalog = polyglot_lib::load_catalog(&root, &cfg)?;
    let status = polyglot_lib::compute_project_status_with_matchers(
        &catalog,
        &polyglot_lib::ProtectedTermMatcher::default(),
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &approved_matcher,
        &polyglot_lib::StaleEntriesMatcher::default(),
    );
    let item = status
        .items
        .iter()
        .find(|i| i.key == "nav-services")
        .expect("nav-services item");
    assert!(item.locales["fr"].state.is_translated());
    assert!(item.locales["fr"].state.is_identical());
    assert!(item.locales["es"].state.is_untranslated());

    let preview = polyglot_lib::build_message_preview_with_matchers(
        &catalog,
        "nav-services",
        &polyglot_lib::ProtectedTermMatcher::default(),
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &approved_matcher,
        &polyglot_lib::StaleEntriesMatcher::default(),
    )
    .expect("preview snapshot");
    let fr_prev = preview
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr preview");
    assert_eq!(
        fr_prev.status,
        polyglot_lib::PreviewLocaleStatus::Translated
    );
    assert!(fr_prev.is_identical);

    // Materialize loan word into Terminology glossary on disk (`glossaries/terminology.json`).
    let gid = store.record_identical_loanword_in_terminology(
        &root,
        None,
        "en",
        "fr",
        "Services",
        Some("tester"),
    )?;
    assert!(!gid.is_empty());
    assert!(root.join("glossaries/terminology.json").is_file());

    // Both SQLite and disk-only terminology matchers recognize `fr: Services` (not `es`).
    let term_db = store.terminology_identical_matcher_for_project(&root)?;
    assert!(term_db.is_exact_match("fr", "Services"));
    assert!(!term_db.is_exact_match("es", "Services"));
    let term_disk = polyglot_lib::load_terminology_identical_from_disk(&root, &cfg, None)?;
    assert!(term_disk.is_exact_match("fr", "Services"));
    assert!(!term_disk.is_exact_match("es", "Services"));

    // Revoking removes both the DB flag and the terminology glossary mapping.
    store.set_entry_approved_identical(&root, &cfg, "fr", "nav-services", false, Some("tester"))?;
    store.remove_identical_loanword_from_terminology(
        &root,
        None,
        "fr",
        "Services",
        Some("tester"),
    )?;
    assert!(store.list_approved_identical(&root)?.is_empty());
    assert!(
        !polyglot_lib::load_terminology_identical_from_disk(&root, &cfg, None)?
            .is_exact_match("fr", "Services")
    );

    // Upserting with `approved_identical: true` marks it translated, and changing English source
    // automatically invalidates the approval.
    store.upsert_entries(
        &root,
        &cfg,
        "fr",
        &[EntryUpsert {
            key: "nav-services".to_string(),
            body: "Services".to_string(),
            attributes: IndexMap::new(),
            comment: None,
            file: None,
            approved_identical: true,
        }],
        TranslationOrigin::Ai,
        Some("ai-assistant"),
        Some("AI approved identical"),
    )?;
    assert_eq!(store.list_approved_identical(&root)?.len(), 1);
    std::fs::write(
        root.join("locales/en/ui.mf2"),
        "nav-services = Cloud Services\n",
    )?;
    store.sync_project_from_disk_fresh(&root, &cfg)?;
    let approved_after_src_edit =
        polyglot_lib::ApprovedIdenticalMatcher::from_map(store.list_approved_identical(&root)?);
    let catalog_after = polyglot_lib::load_catalog(&root, &cfg)?;
    let item_after = &polyglot_lib::compute_project_status_with_matchers(
        &catalog_after,
        &polyglot_lib::ProtectedTermMatcher::default(),
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &approved_after_src_edit,
        &polyglot_lib::StaleEntriesMatcher::default(),
    )
    .items[0];
    assert!(
        !item_after.locales["fr"].state.is_identical(),
        "changing source text must invalidate approved_identical"
    );

    Ok(())
}

#[test]
fn stale_entries_detected_on_source_change_and_cleared_by_mark_up_to_date()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("stale_proj");
    std::fs::create_dir_all(root.join("locales/en"))?;
    std::fs::create_dir_all(root.join("locales/fr"))?;
    std::fs::write(
        root.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Stale Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )?;
    std::fs::write(root.join("locales/en/ui.mf2"), "greeting = Hello\n")?;
    std::fs::write(root.join("locales/fr/ui.mf2"), "greeting = Bonjour\n")?;

    let cfg = PolyglotConfig::load(&root.join("polyglot.toml"))?;
    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    store.sync_project_from_disk_fresh(&root, &cfg)?;
    assert!(store.list_stale_entries(&root)?.is_empty());

    // Edit source message without updating `fr` -> `fr` becomes stale ("Needs update").
    store.upsert_entries(
        &root,
        &cfg,
        "en",
        &[EntryUpsert {
            key: "greeting".to_string(),
            body: "Hello there!".to_string(),
            attributes: IndexMap::new(),
            comment: None,
            file: None,
            approved_identical: false,
        }],
        TranslationOrigin::Human,
        Some("tester"),
        Some("Edit source greeting"),
    )?;

    let stale_set = store.list_stale_entries(&root)?;
    assert!(stale_set.contains(&("fr".to_string(), "greeting".to_string())));

    let stale_matcher = polyglot_lib::StaleEntriesMatcher::from_set(stale_set);
    let catalog = polyglot_lib::load_catalog(&root, &cfg)?;
    let status = polyglot_lib::compute_project_status_with_matchers(
        &catalog,
        &polyglot_lib::ProtectedTermMatcher::default(),
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &polyglot_lib::ApprovedIdenticalMatcher::default(),
        &stale_matcher,
    );
    assert_eq!(status.total_stale, 1);
    assert!(status.items[0].locales["fr"].state.is_stale());
    assert!(status.items[0].has_issues());
    let fr_summary = status
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr summary");
    assert_eq!(fr_summary.stale_count, 1);
    assert_eq!(fr_summary.completion_percent(), 0);

    let preview = polyglot_lib::build_message_preview_with_matchers(
        &catalog,
        "greeting",
        &polyglot_lib::ProtectedTermMatcher::default(),
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &polyglot_lib::ApprovedIdenticalMatcher::default(),
        &stale_matcher,
    )
    .expect("preview snapshot");
    let fr_prev = preview
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr preview");
    assert_eq!(fr_prev.status, polyglot_lib::PreviewLocaleStatus::Stale);

    // Mark `fr` as up to date -> clears stale flag immediately.
    store.mark_entry_up_to_date(&root, &cfg, "fr", "greeting")?;
    assert!(store.list_stale_entries(&root)?.is_empty());

    let stale_after = polyglot_lib::StaleEntriesMatcher::from_set(store.list_stale_entries(&root)?);
    let status_after = polyglot_lib::compute_project_status_with_matchers(
        &catalog,
        &polyglot_lib::ProtectedTermMatcher::default(),
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &polyglot_lib::ApprovedIdenticalMatcher::default(),
        &stale_after,
    );
    assert_eq!(status_after.total_stale, 0);
    assert!(status_after.items[0].locales["fr"].state.is_translated());

    Ok(())
}

#[test]
fn document_stale_detection_and_mark_up_to_date() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("proj");
    std::fs::create_dir_all(root.join("locales/en"))?;
    std::fs::create_dir_all(root.join("locales/fr"))?;
    std::fs::write(
        root.join("polyglot.toml"),
        r#"schema_version = 1

[project]
name = "Stale Doc Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )?;
    std::fs::write(
        root.join("locales/en/guide.md"),
        "# Welcome\nHello world.\n",
    )?;
    std::fs::write(
        root.join("locales/fr/guide.md"),
        "# Bienvenue\nBonjour le monde.\n",
    )?;

    let cfg = PolyglotConfig::load(&root.join("polyglot.toml"))?;
    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    store.sync_project_from_disk_fresh(&root, &cfg)?;
    let project = store
        .get_project_by_root(&root)?
        .expect("project registered");

    // Edit source document -> `fr` becomes stale ("Needs update").
    store.upsert_document_and_materialize(
        &root,
        &cfg,
        "en",
        "guide.md",
        "# Welcome\nHello everyone!\n",
        TranslationOrigin::Human,
    )?;

    let states = store.load_document_states(project.id)?;
    let cat =
        polyglot_lib::load_catalog_for_scope(&root, &cfg, polyglot_lib::CompileScope::Documents)?;
    let doc_status = polyglot_lib::compute_documents_status_with_states(&cat, &states);
    let fr_docs = doc_status
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr document summary");
    assert_eq!(fr_docs.stale_count, 1);
    assert_eq!(
        fr_docs.items[0].state,
        polyglot_lib::DocumentItemState::Stale
    );

    // Mark `fr` document as up to date -> clears stale state immediately.
    store.mark_document_up_to_date(&root, &cfg, "fr", "guide.md")?;

    let states_after = store.load_document_states(project.id)?;
    let doc_status_after = polyglot_lib::compute_documents_status_with_states(&cat, &states_after);
    let fr_docs_after = doc_status_after
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr document summary after");
    assert_eq!(fr_docs_after.stale_count, 0);
    assert_eq!(
        fr_docs_after.items[0].state,
        polyglot_lib::DocumentItemState::Translated
    );

    // Error paths for mark_document_up_to_date & mark_entry_up_to_date.
    assert!(
        store
            .mark_document_up_to_date(&root, &cfg, "fr", "")
            .is_err()
    );
    assert!(
        store
            .mark_document_up_to_date(&root, &cfg, "fr", "../escape.md")
            .is_err()
    );
    assert!(
        store
            .mark_document_up_to_date(&root, &cfg, "en", "guide.md")
            .is_err()
    );
    assert!(
        store
            .mark_document_up_to_date(&root, &cfg, "fr", "missing.md")
            .is_err()
    );
    assert!(
        store
            .mark_entry_up_to_date(&root, &cfg, "en", "greeting")
            .is_err()
    );
    assert!(
        store
            .mark_entry_up_to_date(&root, &cfg, "fr", "nonexistent")
            .is_err()
    );

    Ok(())
}

#[test]
fn terminology_loanword_workspace_multi_locale_and_edge_cases()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let ws_root = dir.path().join("ws");
    let proj_root = ws_root.join("app");
    std::fs::create_dir_all(proj_root.join("locales/en"))?;
    std::fs::create_dir_all(proj_root.join("locales/fr"))?;
    std::fs::create_dir_all(proj_root.join("locales/de"))?;
    std::fs::write(
        ws_root.join("polyglot.toml"),
        "schema_version = 1\n\n[workspace]\nname = \"Demo WS\"\nmembers = [\"app\"]\n",
    )?;
    std::fs::write(
        proj_root.join("polyglot.toml"),
        r#"schema_version = 1

[project]
name = "App"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "de"]
source_dir = "locales"
"#,
    )?;
    std::fs::write(proj_root.join("locales/en/ui.mf2"), "nav = Services\n")?;
    std::fs::write(proj_root.join("locales/fr/ui.mf2"), "nav = Services\n")?;
    std::fs::write(proj_root.join("locales/de/ui.mf2"), "nav = Services\n")?;

    let cfg = PolyglotConfig::load(&proj_root.join("polyglot.toml"))?;
    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    store.sync_project_from_disk_fresh(&proj_root, &cfg)?;

    // Empty term is rejected on record and is a no-op on remove.
    assert!(
        store
            .record_identical_loanword_in_terminology(
                &proj_root,
                Some(&ws_root),
                "en",
                "fr",
                "   ",
                Some("tester"),
            )
            .is_err()
    );
    store.remove_identical_loanword_from_terminology(
        &proj_root,
        Some(&ws_root),
        "fr",
        "   ",
        Some("tester"),
    )?;

    // Create workspace Terminology glossary and record two locales for the same term.
    let gid1 = store.record_identical_loanword_in_terminology(
        &proj_root,
        Some(&ws_root),
        "en",
        "fr",
        "Services",
        Some("tester"),
    )?;
    let gid2 = store.record_identical_loanword_in_terminology(
        &proj_root,
        Some(&ws_root),
        "en",
        "de",
        "Services",
        Some("tester"),
    )?;
    assert_eq!(gid1, gid2);

    let matcher = store.terminology_identical_matcher_for_project(&proj_root)?;
    assert!(matcher.is_exact_match("fr", "Services"));
    assert!(matcher.is_exact_match("de", "Services"));

    // Removing a non-existent locale mapping is a no-op; removing `fr` keeps `de`.
    store.remove_identical_loanword_from_terminology(
        &proj_root,
        Some(&ws_root),
        "es",
        "Services",
        Some("tester"),
    )?;
    store.remove_identical_loanword_from_terminology(
        &proj_root,
        Some(&ws_root),
        "fr",
        "Services",
        Some("tester"),
    )?;
    let matcher_after_fr = store.terminology_identical_matcher_for_project(&proj_root)?;
    assert!(!matcher_after_fr.is_exact_match("fr", "Services"));
    assert!(matcher_after_fr.is_exact_match("de", "Services"));

    // Removing the last locale (`de`) deletes the term cleanly.
    store.remove_identical_loanword_from_terminology(
        &proj_root,
        Some(&ws_root),
        "de",
        "Services",
        Some("tester"),
    )?;
    let matcher_after_de = store.terminology_identical_matcher_for_project(&proj_root)?;
    assert!(!matcher_after_de.is_exact_match("de", "Services"));

    Ok(())
}

#[test]
fn preview_status_matches_project_status_for_protected_terms()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    std::fs::create_dir_all(root.join("locales/en"))?;
    std::fs::create_dir_all(root.join("locales/fr"))?;
    std::fs::write(
        root.join("locales/en/ui.mf2"),
        "brand = Polyglot\nwelcome = Welcome\n",
    )?;
    std::fs::write(
        root.join("locales/fr/ui.mf2"),
        "brand = Polyglot\nwelcome = Welcome\n",
    )?;

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "ProtectedTest".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: std::path::PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let catalog = polyglot_lib::load_catalog(root, &cfg)?;
    let mut protected = polyglot_lib::ProtectedTermMatcher::new();
    protected.insert("Polyglot", true);

    let summary = polyglot_lib::compute_project_status_with_matchers(
        &catalog,
        &protected,
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &polyglot_lib::ApprovedIdenticalMatcher::default(),
        &polyglot_lib::StaleEntriesMatcher::default(),
    );
    let brand_item = summary
        .items
        .iter()
        .find(|i| i.key == "brand")
        .expect("brand item");
    assert!(brand_item.is_protected);
    assert!(brand_item.locales["fr"].state.is_protected());

    let brand_preview = polyglot_lib::build_message_preview_with_matchers(
        &catalog,
        "brand",
        &protected,
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &polyglot_lib::ApprovedIdenticalMatcher::default(),
        &polyglot_lib::StaleEntriesMatcher::default(),
    )
    .expect("brand preview");
    assert!(brand_preview.is_protected);
    let fr_brand = brand_preview
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr brand");
    assert_eq!(
        fr_brand.status,
        polyglot_lib::PreviewLocaleStatus::Protected
    );

    // Non-protected identical message stays Untranslated in both summary and preview.
    let welcome_preview = polyglot_lib::build_message_preview_with_matchers(
        &catalog,
        "welcome",
        &protected,
        &polyglot_lib::TerminologyIdenticalMatcher::default(),
        &polyglot_lib::ApprovedIdenticalMatcher::default(),
        &polyglot_lib::StaleEntriesMatcher::default(),
    )
    .expect("welcome preview");
    assert!(!welcome_preview.is_protected);
    let fr_welcome = welcome_preview
        .locales
        .iter()
        .find(|l| l.locale == "fr")
        .expect("fr welcome");
    assert_eq!(
        fr_welcome.status,
        polyglot_lib::PreviewLocaleStatus::Untranslated
    );
    Ok(())
}

#[test]
fn list_project_notes_and_resolve_entry_location_work() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    std::fs::create_dir_all(root.join("locales/en")).expect("mkdir en");
    std::fs::create_dir_all(root.join("locales/fr")).expect("mkdir fr");
    std::fs::write(
        root.join("polyglot.toml"),
        r#"[project]
name = "notes-browse"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )
    .expect("write polyglot.toml");
    std::fs::write(
        root.join("locales/en/ui.mf2"),
        "welcome = Welcome\ncheckout = Pay now\n",
    )
    .expect("write en ui.mf2");
    std::fs::write(
        root.join("locales/fr/ui.mf2"),
        "welcome = Bienvenue\ncheckout = Payer\n",
    )
    .expect("write fr ui.mf2");
    std::fs::write(
        root.join("locales/en/guide.md"),
        "# Guide\nFirst paragraph\nSecond paragraph\n",
    )
    .expect("write guide.md");

    let config = PolyglotConfig::load(&root.join("polyglot.toml")).expect("load config");
    let db_path = tmp.path().join("notes.sqlite");
    let mut store = TranslationStore::open_at(&db_path).expect("open store");
    let sync = store.sync_project_from_disk(root, &config).expect("sync");

    store
        .upsert_message_note(root, &config, "en", "checkout", "Keep button label short")
        .expect("en msg note");
    store
        .upsert_message_note(root, &config, "fr", "welcome", "Use formal register")
        .expect("fr msg note");
    store
        .upsert_document_note(
            root,
            &config,
            "en",
            "guide.md",
            None,
            2,
            "Verify screenshot link",
        )
        .expect("en doc note");

    let all = store
        .list_project_notes(sync.project_id, None, None, None)
        .expect("list all");
    assert_eq!(all.len(), 3);

    let fr_only = store
        .list_project_notes(sync.project_id, Some("fr"), None, None)
        .expect("list fr");
    assert_eq!(fr_only.len(), 1);
    assert_eq!(fr_only[0].target_key, "welcome");

    let msg_only = store
        .list_project_notes(
            sync.project_id,
            None,
            Some(polyglot_lib::NoteTargetKind::Message),
            None,
        )
        .expect("list messages");
    assert_eq!(msg_only.len(), 2);

    let doc_only = store
        .list_project_notes(
            sync.project_id,
            None,
            Some(polyglot_lib::NoteTargetKind::Document),
            None,
        )
        .expect("list documents");
    assert_eq!(doc_only.len(), 1);
    assert_eq!(doc_only[0].target_key, "guide.md");
    assert_eq!(doc_only[0].line_number, Some(2));

    let queried = store
        .list_project_notes(sync.project_id, None, None, Some("SCREENSHOT"))
        .expect("query screenshot");
    assert_eq!(queried.len(), 1);
    assert_eq!(queried[0].target_key, "guide.md");

    let source_root = root.join("locales");
    let loc = store
        .resolve_entry_location(sync.project_id, &source_root, "en", "checkout")
        .expect("resolve checkout");
    assert_eq!(loc, Some((root.join("locales/en/ui.mf2"), Some(2))));

    let missing = store
        .resolve_entry_location(sync.project_id, &source_root, "en", "does-not-exist")
        .expect("resolve missing");
    assert_eq!(missing, None);
}
