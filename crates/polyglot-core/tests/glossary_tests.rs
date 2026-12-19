//! Integration tests: glossary_tests.

use indexmap::IndexMap;
use polyglot_core::{
    GlossaryExchangeFormat, GlossaryKind, GlossaryTermUpsert, PolyglotConfig, ProjectConfig,
    SearchDocType, SourceFormat, TranslationStore, parse_glossary_str,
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
    use polyglot_core::GlossaryScope;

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
    let catalog = polyglot_core::load_catalog(&project_dir, &config)?;
    let status = polyglot_core::compute_project_status_with_protected(&catalog, &matcher);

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
    let before_catalog = polyglot_core::load_catalog(&project_dir, &config)?;
    let before_status =
        polyglot_core::compute_project_status_with_protected(&before_catalog, &matcher);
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
    let after_catalog = polyglot_core::load_catalog(&project_dir, &config)?;
    let after_status =
        polyglot_core::compute_project_status_with_protected(&after_catalog, &matcher);
    assert!(after_status.enforceable_protected_stats().is_empty());
    assert_eq!(after_status.total_protected, 4); // fr/de x brand/format
    assert_eq!(after_status.total_missing_keys, 2); // fr/de x missing-brand

    // Second run is a no-op.
    let second = store.enforce_protected_terms(&project_dir, &config)?;
    assert_eq!(second.reverted_translations, 0);
    assert!(second.affected_locales.is_empty());
    Ok(())
}
