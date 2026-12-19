//! Integration tests: glossary_tests.

use indexmap::IndexMap;
use polyglot_lib::{
    GlossaryExchangeFormat, GlossaryKind, GlossaryScope, GlossaryTermUpsert, PolyglotConfig,
    ProjectConfig, SearchDocType, SourceFormat, TranslationStore, parse_glossary_str,
};
use std::path::PathBuf;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn setup_mf2_project(root: &std::path::Path) -> Result<PolyglotConfig, Box<dyn std::error::Error>> {
    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "Glossary Demo".to_string(),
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
    std::fs::write(root.join("polyglot.toml"), config.to_toml_string()?)?;
    std::fs::create_dir_all(root.join("locales/en"))?;
    std::fs::write(
        root.join("locales/en/app.mf2"),
        "welcome = Welcome to Polyglot on macOS using CLI and JSON!\n\
         config-hint = Edit `polyglot.toml` or pass --strict to validate MessageFormat.\n\
         brand-footer = Powered by Polyglot for {$user}.\n",
    )?;
    Ok(config)
}

#[test]
fn glossary_crud_automerge_fts5_search_and_prompt_summary() -> TestResult {
    let dir = TempDir::new()?;
    let config = setup_mf2_project(dir.path())?;
    let mut store = TranslationStore::open_in_memory()?;
    let sync = store.init_project_from_disk(dir.path(), &config)?;

    // Create a project-scoped Protected Terms glossary
    let prot = store.create_glossary(
        "Brand Names",
        GlossaryKind::Protected,
        "en",
        Some("Never translate these product terms"),
        false,
        Some(sync.project_id),
    )?;
    store.upsert_glossary_terms(
        &prot.id,
        &[
            GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                definition: Some("App brand name".to_string()),
                ..GlossaryTermUpsert::default()
            },
            GlossaryTermUpsert {
                term: "MessageFormat".to_string(),
                definition: Some("ICU specification".to_string()),
                ..GlossaryTermUpsert::default()
            },
        ],
        None,
    )?;

    // Global Forbidden glossary should also appear for this project
    let forb = store.create_glossary(
        "Legacy Terms",
        GlossaryKind::Forbidden,
        "en",
        None,
        true,
        None,
    )?;
    store.upsert_glossary_terms(
        &forb.id,
        &[GlossaryTermUpsert {
            term: "OldBrand".to_string(),
            replacement: Some("Polyglot".to_string()),
            ..GlossaryTermUpsert::default()
        }],
        None,
    )?;

    let active = store.list_glossaries_for_project(sync.project_id)?;
    assert_eq!(active.len(), 2);

    // Unified FTS5 search returns glossary_term hits with glossary_id populated
    let hits = store.search_project(
        sync.project_id,
        "MessageFormat",
        None,
        Some(SearchDocType::GlossaryTerm),
        10,
    )?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entry_key, "MessageFormat");
    assert_eq!(hits[0].glossary_id.as_deref(), Some(prot.id.as_str()));

    // Prompt summary collects protected & forbidden terms
    let summary = store.build_glossary_prompt_summary(sync.project_id, 50)?;
    assert!(summary.protected_terms.contains(&"Polyglot".to_string()));
    assert_eq!(summary.forbidden_terms.len(), 1);
    assert_eq!(summary.forbidden_terms[0].0, "OldBrand");

    // Deleting a term removes it from SQLite and FTS5
    let removed = store.delete_glossary_terms(&prot.id, &["MessageFormat".to_string()], None)?;
    assert_eq!(removed, 1);
    let after = store.search_project(
        sync.project_id,
        "MessageFormat",
        None,
        Some(SearchDocType::GlossaryTerm),
        10,
    )?;
    assert!(after.is_empty());
    Ok(())
}

#[test]
fn tbx_csv_tsv_and_json_round_trip() -> TestResult {
    let mut store = TranslationStore::open_in_memory()?;
    let g = store.create_glossary(
        "Core Termbase",
        GlossaryKind::Terminology,
        "en",
        Some("Approved UI terminology"),
        true,
        None,
    )?;
    let mut tr = IndexMap::new();
    tr.insert("fr".to_string(), "Espace de travail".to_string());
    tr.insert("id".to_string(), "Ruang kerja".to_string());
    store.upsert_glossary_terms(
        &g.id,
        &[GlossaryTermUpsert {
            term: "Workspace".to_string(),
            part_of_speech: Some("noun".to_string()),
            definition: Some("Group of localization projects".to_string()),
            translations: tr,
            ..GlossaryTermUpsert::default()
        }],
        None,
    )?;

    for fmt in [
        GlossaryExchangeFormat::Tbx,
        GlossaryExchangeFormat::Csv,
        GlossaryExchangeFormat::Tsv,
        GlossaryExchangeFormat::Json,
    ] {
        let exported = store.export_glossary(&g.id, fmt)?;
        let parsed = parse_glossary_str(fmt, &exported, "en", GlossaryKind::Terminology)?;
        assert_eq!(parsed.terms.len(), 1);
        assert_eq!(parsed.terms[0].term, "Workspace");
        assert_eq!(
            parsed.terms[0].translations.get("fr").map(String::as_str),
            Some("Espace de travail")
        );
        assert_eq!(
            parsed.terms[0].translations.get("id").map(String::as_str),
            Some("Ruang kerja")
        );
    }

    // Also verify Protected Terms TBX preserves non-translatable kind
    let prot = store.create_glossary("Brands", GlossaryKind::Protected, "en", None, true, None)?;
    store.upsert_glossary_terms(
        &prot.id,
        &[GlossaryTermUpsert {
            term: "Polyglot".to_string(),
            ..GlossaryTermUpsert::default()
        }],
        None,
    )?;
    let tbx = store.export_glossary(&prot.id, GlossaryExchangeFormat::Tbx)?;
    let parsed_prot = parse_glossary_str(
        GlossaryExchangeFormat::Tbx,
        &tbx,
        "en",
        GlossaryKind::Terminology,
    )?;
    assert_eq!(parsed_prot.suggested_kind, GlossaryKind::Protected);
    assert_eq!(parsed_prot.terms[0].term, "Polyglot");
    Ok(())
}

#[test]
fn workspace_scope_inherits_across_members_and_switches_cleanly()
-> Result<(), Box<dyn std::error::Error>> {
    use polyglot_lib::GlossaryScope;

    let tmp = TempDir::new()?;
    let ws_root = tmp.path().join("monorepo");
    let app_a = ws_root.join("apps").join("web");
    let app_b = ws_root.join("apps").join("cli");
    let outside = tmp.path().join("other-project");
    std::fs::create_dir_all(&app_a)?;
    std::fs::create_dir_all(&app_b)?;
    std::fs::create_dir_all(&outside)?;

    let cfg = PolyglotConfig::default_sample("Demo");
    let mut store = TranslationStore::open_in_memory()?;
    let proj_a = store.sync_project_config(&app_a, &cfg)?;
    let proj_b = store.sync_project_config(&app_b, &cfg)?;
    let proj_out = store.sync_project_config(&outside, &cfg)?;

    let g = store.create_glossary_with_workspace(
        "Workspace Brands",
        GlossaryKind::Protected,
        "en",
        None,
        false,
        Some(&ws_root),
        None,
    )?;
    assert_eq!(g.scope(), GlossaryScope::Workspace);
    store.upsert_glossary_terms(
        &g.id,
        &[GlossaryTermUpsert {
            term: "AcmeCloud".to_string(),
            ..GlossaryTermUpsert::default()
        }],
        None,
    )?;

    // Both member projects inherit the workspace glossary + FTS5 search hits; outside project does not.
    assert_eq!(store.list_glossaries_for_workspace(&ws_root)?.len(), 1);
    assert_eq!(store.list_glossaries_for_project(proj_a.id)?.len(), 1);
    assert_eq!(store.list_glossaries_for_project(proj_b.id)?.len(), 1);
    assert_eq!(store.list_glossaries_for_project(proj_out.id)?.len(), 0);
    assert_eq!(
        store
            .search_project(proj_b.id, "AcmeCloud", None, None, 10)?
            .len(),
        1
    );
    assert_eq!(
        store
            .search_project(proj_out.id, "AcmeCloud", None, None, 10)?
            .len(),
        0
    );

    // Move Workspace -> Global: now outside project sees it too.
    let g = store.set_glossary_scope(&g.id, GlossaryScope::Global, None, None)?;
    assert_eq!(g.scope(), GlossaryScope::Global);
    assert_eq!(store.list_glossaries_for_workspace(&ws_root)?.len(), 0);
    assert_eq!(store.list_glossaries_for_project(proj_out.id)?.len(), 1);

    // Move Global -> Project (proj_a only): only proj_a sees it.
    let g = store.set_glossary_scope(&g.id, GlossaryScope::Project, Some(proj_a.id), None)?;
    assert_eq!(g.scope(), GlossaryScope::Project);
    assert_eq!(store.list_glossaries_for_project(proj_a.id)?.len(), 1);
    assert_eq!(store.list_glossaries_for_project(proj_b.id)?.len(), 0);
    assert_eq!(store.list_glossaries_for_project(proj_out.id)?.len(), 0);

    // Move Project -> Workspace: both member projects see it again.
    let g = store.set_glossary_scope(&g.id, GlossaryScope::Workspace, None, Some(&ws_root))?;
    assert_eq!(g.scope(), GlossaryScope::Workspace);
    assert_eq!(store.list_glossaries_for_project(proj_a.id)?.len(), 1);
    assert_eq!(store.list_glossaries_for_project(proj_b.id)?.len(), 1);
    Ok(())
}

#[test]
fn protected_term_matcher_classifies_exact_matches_as_protected_not_untranslated() -> TestResult {
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("protected-status");
    std::fs::create_dir_all(project_dir.join("locales/en"))?;
    std::fs::create_dir_all(project_dir.join("locales/fr"))?;

    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "ProtectedStatus".to_string(),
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
        "brand = Polyglot\nformat = json\nhello = Hello\nmissing-brand = Polyglot\n",
    )?;
    std::fs::write(
        project_dir.join("locales/fr/ui.mf2"),
        "brand = Polyglot\nformat = json\nhello = Hello\n",
    )?;

    let mut store = TranslationStore::open_in_memory()?;
    let sync = store.init_project_from_disk(&project_dir, &config)?;
    let g = store.create_glossary(
        "Brand & Tech",
        GlossaryKind::Protected,
        "en",
        None,
        false,
        Some(sync.project_id),
    )?;
    store.upsert_glossary_terms(
        &g.id,
        &[
            GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                case_sensitive: true,
                ..GlossaryTermUpsert::default()
            },
            GlossaryTermUpsert {
                term: "JSON".to_string(),
                case_sensitive: false,
                ..GlossaryTermUpsert::default()
            },
        ],
        None,
    )?;

    let matcher = store.protected_term_matcher_for_project(&project_dir)?;
    let catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let status = polyglot_lib::compute_project_status_with_protected(&catalog, &matcher);

    assert_eq!(status.total_protected, 2);
    assert_eq!(status.total_untranslated, 1); // only `hello`
    assert_eq!(status.total_missing_keys, 1); // `missing-brand` still missing
    assert_eq!(status.overall_completion_percent(), Some(50)); // 2 protected of 4 slots

    let brand = status
        .items
        .iter()
        .find(|i| i.key == "brand")
        .ok_or("brand")?;
    assert!(brand.is_protected);
    assert!(brand.locales["fr"].state.is_protected());

    let format = status
        .items
        .iter()
        .find(|i| i.key == "format")
        .ok_or("format")?;
    assert!(format.is_protected);
    assert!(format.locales["fr"].state.is_protected());

    let hello = status
        .items
        .iter()
        .find(|i| i.key == "hello")
        .ok_or("hello")?;
    assert!(!hello.is_protected);
    assert!(hello.locales["fr"].state.is_untranslated());

    let missing_brand = status
        .items
        .iter()
        .find(|i| i.key == "missing-brand")
        .ok_or("missing-brand")?;
    assert!(missing_brand.is_protected);
    assert!(missing_brand.locales["fr"].state.is_missing());
    Ok(())
}

#[test]
fn enforce_protected_terms_reverts_translated_exact_matches_without_filling_missing() -> TestResult
{
    let dir = TempDir::new()?;
    let project_dir = dir.path().join("enforce-protected");
    std::fs::create_dir_all(project_dir.join("locales/en"))?;
    std::fs::create_dir_all(project_dir.join("locales/fr"))?;
    std::fs::create_dir_all(project_dir.join("locales/de"))?;

    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "EnforceProtected".to_string(),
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
        "# Brand name\nbrand = Polyglot\nformat = json\nsentence = Welcome to Polyglot\nmissing-brand = Polyglot\n",
    )?;
    // fr: `brand` was mistakenly translated (with a comment to preserve), `format` is already verbatim,
    // `sentence` contains Polyglot as a substring (must NOT be reverted), `missing-brand` is missing (must NOT be filled).
    std::fs::write(
        project_dir.join("locales/fr/ui.mf2"),
        "# Nom de marque\nbrand = Polyglotte\nformat = json\nsentence = Bienvenue dans Polyglot\n",
    )?;
    // de: `brand` and `format` both mistakenly translated; `missing-brand` is missing.
    std::fs::write(
        project_dir.join("locales/de/ui.mf2"),
        "brand = Vielsprachig\nformat = JSON-Format\nsentence = Willkommen bei Polyglot\n",
    )?;

    let mut store = TranslationStore::open_in_memory()?;
    let sync = store.init_project_from_disk(&project_dir, &config)?;
    let g = store.create_glossary(
        "Protected",
        GlossaryKind::Protected,
        "en",
        None,
        false,
        Some(sync.project_id),
    )?;
    store.upsert_glossary_terms(
        &g.id,
        &[
            GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                case_sensitive: true,
                ..GlossaryTermUpsert::default()
            },
            GlossaryTermUpsert {
                term: "JSON".to_string(),
                case_sensitive: false,
                ..GlossaryTermUpsert::default()
            },
        ],
        None,
    )?;

    let matcher = store.protected_term_matcher_for_project(&project_dir)?;
    let before_catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let before_status =
        polyglot_lib::compute_project_status_with_protected(&before_catalog, &matcher);
    let stats = before_status.enforceable_protected_stats();
    assert_eq!(stats.translations, 3); // fr.brand, de.brand, de.format
    assert_eq!(stats.messages, 2); // brand, format
    assert_eq!(stats.locales, 2); // fr, de

    let report = store.enforce_protected_terms(&project_dir, &config)?;
    assert_eq!(report.reverted_translations, 3);
    assert_eq!(report.affected_messages, 2);
    assert_eq!(
        report.affected_locales,
        vec!["de".to_string(), "fr".to_string()]
    );

    // Check materialized disk files: comment preserved, missing-brand NOT added, sentence untouched.
    let fr_disk = std::fs::read_to_string(project_dir.join("locales/fr/ui.mf2"))?;
    assert!(fr_disk.contains("# Nom de marque"));
    assert!(fr_disk.contains("brand = Polyglot"));
    assert!(fr_disk.contains("sentence = Bienvenue dans Polyglot"));
    assert!(!fr_disk.contains("missing-brand"));

    let de_disk = std::fs::read_to_string(project_dir.join("locales/de/ui.mf2"))?;
    assert!(de_disk.contains("brand = Polyglot"));
    assert!(de_disk.contains("format = json"));
    assert!(de_disk.contains("sentence = Willkommen bei Polyglot"));
    assert!(!de_disk.contains("missing-brand"));

    // After enforcement, enforceable stats should drop to 0 and all existing protected slots are Protected.
    let after_catalog = polyglot_lib::load_catalog(&project_dir, &config)?;
    let after_status =
        polyglot_lib::compute_project_status_with_protected(&after_catalog, &matcher);
    assert!(after_status.enforceable_protected_stats().is_empty());
    assert_eq!(after_status.total_protected, 4); // fr/de x brand/format
    assert_eq!(after_status.total_missing_keys, 2); // fr/de x missing-brand

    // Second run is a no-op.
    let second = store.enforce_protected_terms(&project_dir, &config)?;
    assert_eq!(second.reverted_translations, 0);
    assert!(second.affected_locales.is_empty());
    Ok(())
}

#[test]
fn materialized_glossaries_sync_edge_cases_and_fts5_integrity() -> TestResult {
    let dir = TempDir::new()?;
    let ws_root = dir.path().join("suite");
    let proj_a = ws_root.join("app-a");
    std::fs::create_dir_all(&proj_a)?;
    std::fs::write(
        ws_root.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = [\"app-a\"]\n",
    )?;
    let cfg_a = setup_mf2_project(&proj_a)?;

    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    store.sync_project_from_disk(&proj_a, &cfg_a)?;
    let rec_a = store
        .get_project_by_root(&proj_a)?
        .ok_or("missing project A")?;

    // 1. Creating a workspace glossary materializes deterministically sorted JSON on disk.
    let ws_g = store.create_glossary_with_workspace(
        "Brand Names",
        GlossaryKind::Protected,
        "en",
        Some("Protected brands"),
        false,
        Some(&ws_root),
        None,
    )?;
    store.upsert_glossary_terms(
        &ws_g.id,
        &[
            GlossaryTermUpsert {
                term: "ZetaApp".to_string(),
                case_sensitive: true,
                exact_match: true,
                ..GlossaryTermUpsert::default()
            },
            GlossaryTermUpsert {
                term: "AlphaApp".to_string(),
                case_sensitive: true,
                exact_match: true,
                ..GlossaryTermUpsert::default()
            },
        ],
        None,
    )?;

    let json_path = ws_root.join("glossaries/brand-names.json");
    assert!(
        json_path.is_file(),
        "workspace glossary should materialize to glossaries/brand-names.json"
    );
    let json_text = std::fs::read_to_string(&json_path)?;
    let alpha_pos = json_text.find("AlphaApp").ok_or("AlphaApp missing")?;
    let zeta_pos = json_text.find("ZetaApp").ok_or("ZetaApp missing")?;
    assert!(
        alpha_pos < zeta_pos,
        "terms must be sorted deterministically"
    );
    assert!(json_text.ends_with('\n'));

    // 2. Unchanged file skips with zero updates.
    let ws_dir = PathBuf::from(polyglot_lib::DEFAULT_GLOSSARIES_DIR);
    let unchanged = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(unchanged.files_scanned, 1);
    assert_eq!(unchanged.files_unchanged, 1);
    assert_eq!(unchanged.glossaries_updated, 0);

    // 3. External disk edit (add term, remove term, rename title) reconciles into DB & FTS5.
    let edited = json_text
        .replace("Brand Names", "Core Brands")
        .replace("ZetaApp", "BetaApp");
    std::fs::write(&json_path, &edited)?;
    let synced = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(synced.glossaries_updated, 1);
    let updated_g = store.get_glossary(&ws_g.id)?.ok_or("glossary missing")?;
    assert_eq!(updated_g.name, "Core Brands");
    let terms: Vec<String> = store
        .list_glossary_terms(&ws_g.id, None)?
        .into_iter()
        .map(|t| t.term)
        .collect();
    assert_eq!(terms, vec!["AlphaApp", "BetaApp"]);
    assert!(
        store
            .search_project(rec_a.id, "ZetaApp", None, None, 10)?
            .is_empty()
    );
    assert!(
        !store
            .search_project(rec_a.id, "BetaApp", None, None, 10)?
            .is_empty()
    );

    // 4. External `git mv` rename preserves glossary ID without creating duplicates.
    let moved_path = ws_root.join("glossaries/core-brands.json");
    std::fs::rename(&json_path, &moved_path)?;
    let moved = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(moved.glossaries_created, 0);
    assert_eq!(moved.glossaries_deleted, 0);
    assert_eq!(moved.glossaries_updated, 1);
    assert_eq!(store.list_glossaries_for_workspace(&ws_root)?.len(), 1);
    assert_eq!(
        store.list_glossaries_for_workspace(&ws_root)?[0].id,
        ws_g.id
    );

    // 5. Corrupt JSON (e.g. Git merge conflict markers) records an error without deleting DB row.
    let backup = std::fs::read_to_string(&moved_path)?;
    std::fs::write(&moved_path, "<<<<<<< HEAD\n{ broken json\n")?;
    let corrupt = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(corrupt.errors.len(), 1);
    assert_eq!(corrupt.glossaries_deleted, 0);
    assert!(store.get_glossary(&ws_g.id)?.is_some());
    std::fs::write(&moved_path, &backup)?;

    // 6. Stateless on-disk protected term loader works without SQLite.
    let disk_matcher =
        polyglot_lib::load_protected_terms_from_disk(&proj_a, &cfg_a, Some(&ws_root))?;
    assert!(disk_matcher.is_exact_match("AlphaApp"));
    assert!(disk_matcher.is_exact_match("BetaApp"));
    assert!(!disk_matcher.is_exact_match("ZetaApp"));
    Ok(())
}

#[test]
fn materialized_glossaries_scope_moves_purge_and_deletions() -> TestResult {
    let dir = TempDir::new()?;
    let ws_root = dir.path().join("suite");
    let proj_a = ws_root.join("app-a");
    std::fs::create_dir_all(&proj_a)?;
    std::fs::write(
        ws_root.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = [\"app-a\"]\n",
    )?;
    let cfg_a = setup_mf2_project(&proj_a)?;
    let ws_dir = PathBuf::from(polyglot_lib::DEFAULT_GLOSSARIES_DIR);

    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    store.sync_project_from_disk(&proj_a, &cfg_a)?;
    let rec_a = store
        .get_project_by_root(&proj_a)?
        .ok_or("missing project A")?;

    let ws_g = store.create_glossary_with_workspace(
        "Core Brands",
        GlossaryKind::Protected,
        "en",
        None,
        false,
        Some(&ws_root),
        None,
    )?;
    store.upsert_glossary_terms(
        &ws_g.id,
        &[GlossaryTermUpsert {
            term: "AlphaApp".to_string(),
            ..GlossaryTermUpsert::default()
        }],
        None,
    )?;
    let moved_path = ws_root.join("glossaries/core-brands.json");
    assert!(moved_path.is_file());

    // 7. Scope move Workspace -> Project -> Global -> Workspace moves/removes files cleanly.
    store.set_glossary_scope(&ws_g.id, GlossaryScope::Project, Some(rec_a.id), None)?;
    assert!(!moved_path.exists(), "old workspace file should be removed");
    let proj_file = proj_a.join("glossaries/core-brands.json");
    assert!(proj_file.is_file(), "project file should be materialized");

    store.set_glossary_scope(&ws_g.id, GlossaryScope::Global, None, None)?;
    assert!(
        !proj_file.exists(),
        "global glossary must not remain on disk"
    );
    assert!(
        store
            .get_glossary(&ws_g.id)?
            .ok_or("missing")?
            .disk_path
            .is_none()
    );

    store.set_glossary_scope(&ws_g.id, GlossaryScope::Workspace, None, Some(&ws_root))?;
    assert!(
        moved_path.is_file(),
        "moving back to workspace materializes file"
    );

    // 8. `delete_workspace_data` purges SQLite + FTS5 while keeping glossaries/*.json on disk;
    //    re-syncing restores everything cleanly.
    store.delete_workspace_data(&ws_root)?;
    assert!(
        moved_path.is_file(),
        "Manage database must NOT delete glossaries/*.json on disk"
    );
    assert!(store.get_glossary(&ws_g.id)?.is_none());

    store.sync_project_from_disk(&proj_a, &cfg_a)?;
    let restored = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(restored.glossaries_created, 1);
    assert_eq!(store.list_glossaries_for_workspace(&ws_root)?.len(), 1);
    assert_eq!(
        store.list_glossaries_for_workspace(&ws_root)?[0].id,
        ws_g.id
    );

    // 9. External file deletion removes DB row & purges FTS5 (verified via integrity-check).
    std::fs::remove_file(&moved_path)?;
    let pruned = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(pruned.glossaries_deleted, 1);
    assert!(store.get_glossary(&ws_g.id)?.is_none());

    // 10. Explicit `delete_glossary` removes both DB row and materialized file on disk.
    let rec_a_after = store
        .get_project_by_root(&proj_a)?
        .ok_or("missing re-synced project A")?;
    let proj_g = store.create_glossary(
        "Project Terms",
        GlossaryKind::Terminology,
        "en",
        None,
        false,
        Some(rec_a_after.id),
    )?;
    let proj_g_path = proj_a.join("glossaries/project-terms.json");
    assert!(proj_g_path.is_file());
    store.delete_glossary(&proj_g.id)?;
    assert!(!proj_g_path.exists());
    assert!(store.get_glossary(&proj_g.id)?.is_none());

    // Verify FTS5 index integrity directly.
    drop(store);
    let conn = rusqlite::Connection::open(&db_path)?;
    conn.execute(
        "INSERT INTO search_index_fts(search_index_fts) VALUES('integrity-check')",
        [],
    )?;
    Ok(())
}

#[test]
fn deferred_glossary_edits_batch_materialization_and_record_disk_size() -> TestResult {
    let dir = TempDir::new()?;
    let ws_root = dir.path().join("suite");
    std::fs::create_dir_all(&ws_root)?;
    std::fs::write(
        ws_root.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = []\n",
    )?;
    let ws_dir = PathBuf::from(polyglot_lib::DEFAULT_GLOSSARIES_DIR);

    let db_path = dir.path().join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path)?;
    let g = store.create_glossary_with_workspace(
        "Large Glossary",
        GlossaryKind::Protected,
        "en",
        None,
        false,
        Some(&ws_root),
        None,
    )?;
    let json_path = ws_root.join("glossaries/large-glossary.json");
    let initial_disk = std::fs::read_to_string(&json_path)?;

    // Deferred edits commit to SQLite immediately without rewriting the disk file yet.
    store.upsert_glossary_terms_deferred(
        &g.id,
        &[
            GlossaryTermUpsert {
                term: "TermOne".to_string(),
                ..GlossaryTermUpsert::default()
            },
            GlossaryTermUpsert {
                term: "TermTwo".to_string(),
                ..GlossaryTermUpsert::default()
            },
        ],
        None,
    )?;
    store.delete_glossary_terms_deferred(&g.id, &["TermOne".to_string()], None)?;
    assert_eq!(store.list_glossary_terms(&g.id, None)?.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&json_path)?,
        initial_disk,
        "deferred mutations must not rewrite the JSON file before materialize_glossary()"
    );

    // Flushing materialization writes once, updates disk_size and makes sync O(1) unchanged.
    store.materialize_glossary(&g.id)?;
    let flushed_disk = std::fs::read_to_string(&json_path)?;
    assert!(flushed_disk.contains("TermTwo"));
    assert!(!flushed_disk.contains("TermOne"));

    let sync_report = store.sync_workspace_glossaries_from_disk(&ws_root, &ws_dir)?;
    assert_eq!(sync_report.files_scanned, 1);
    assert_eq!(sync_report.files_unchanged, 1);
    assert_eq!(sync_report.glossaries_updated, 0);

    drop(store);
    let conn = rusqlite::Connection::open(&db_path)?;
    let stored_size: Option<i64> = conn.query_row(
        "SELECT disk_size FROM glossaries WHERE id = ?1",
        rusqlite::params![g.id],
        |row| row.get(0),
    )?;
    assert_eq!(stored_size, Some(flushed_disk.len() as i64));
    Ok(())
}
