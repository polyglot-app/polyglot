//! Integration tests: status_summary_tests.

#![allow(clippy::cognitive_complexity)]

use polyglot_lib::config::{PolyglotConfig, SourceFormat};
use polyglot_lib::diagnostics::{Severity, WarningCode};
use polyglot_lib::{
    LocaleItemState, Pattern, PatternElement, build_catalog_from_sources, compile_catalog,
    hash_pattern,
};
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[test]
fn hash_pattern_is_deterministic_and_normalizes_boundary_whitespace() {
    let a = Pattern {
        elements: vec![
            PatternElement::Text("  Welcome, ".to_string()),
            PatternElement::Variable("user".to_string()),
            PatternElement::Text("!  ".to_string()),
        ],
    };
    let b = Pattern {
        elements: vec![
            PatternElement::Text("Welcome, ".to_string()),
            PatternElement::Variable("user".to_string()),
            PatternElement::Text("!".to_string()),
        ],
    };
    let c = Pattern {
        elements: vec![
            PatternElement::Text("Bienvenido, ".to_string()),
            PatternElement::Variable("user".to_string()),
            PatternElement::Text("!".to_string()),
        ],
    };

    assert_eq!(hash_pattern(&a), hash_pattern(&b));
    assert_ne!(hash_pattern(&a), hash_pattern(&c));
}

#[test]
fn status_summary_tracks_translated_untranslated_missing_extra_duplicates_and_spans_in_mf2() {
    let mut cfg = PolyglotConfig::default_sample_with_format("StatusMf2", SourceFormat::IcuV2);
    cfg.project.locales = vec!["en".to_string(), "es".to_string(), "fr".to_string()];
    cfg.targets.clear(); // Status summary must still compute with 0 configured targets.

    let en_src = "\
greeting = Hello, {$user}!
untranslated_copy = Save changes
missing_in_es = Delete account
dup_key = First English
dup_key = Second English
";

    let es_src = "\
greeting = ¡Hola, {$user}!
untranslated_copy = Save changes
dup_key = Primera clave
extra_only_es = Solo en español
";

    let fr_src = "\
greeting = Bonjour, {$user}!
untranslated_copy = Enregistrer
missing_in_es = Supprimer le compte
dup_key = Clé
";

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/main.mf2"), en_src.to_string())],
    );
    raw.insert(
        "es".to_string(),
        vec![(PathBuf::from("locales/es/main.mf2"), es_src.to_string())],
    );
    raw.insert(
        "fr".to_string(),
        vec![(PathBuf::from("locales/fr/main.mf2"), fr_src.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    // Duplicate key is upgraded to a hard compile error (fails even when strict = false).
    assert!(report.is_failure(false));
    let dup_err = report
        .all_diagnostics()
        .find(|d| d.code == WarningCode::BundleValidation)
        .expect("expected duplicate key error diagnostic");
    assert_eq!(dup_err.severity, Severity::Error);
    assert_eq!(dup_err.message_id.as_deref(), Some("dup_key"));
    assert_eq!(dup_err.line, Some(5));

    let status = &report.status;
    assert_eq!(status.source_locale, "en");
    assert_eq!(status.target_locales, vec!["es", "fr"]);
    assert_eq!(status.total_messages, 4);
    assert_eq!(status.total_missing_keys, 1);
    assert_eq!(status.total_untranslated, 1);
    assert_eq!(status.total_duplicate_keys, 1);
    assert_eq!(status.total_extra_keys, 1);

    // Per-locale target previews are populated for present keys and None for missing keys.
    let greeting = status
        .items
        .iter()
        .find(|i| i.key == "greeting")
        .expect("greeting item");
    assert_eq!(
        greeting
            .locales
            .get("fr")
            .and_then(|s| s.preview.as_deref()),
        Some("Bonjour, {$user}!")
    );
    let missing = status
        .items
        .iter()
        .find(|i| i.key == "missing_in_es")
        .expect("missing_in_es item");
    assert_eq!(
        missing.locales.get("es").and_then(|s| s.preview.as_deref()),
        None
    );
    assert_eq!(
        missing.locales.get("fr").and_then(|s| s.preview.as_deref()),
        Some("Supprimer le compte")
    );

    // Duplicate spans point to exact first and second definitions.
    assert_eq!(status.duplicates.len(), 1);
    let dup = &status.duplicates[0];
    assert_eq!(dup.locale, "en");
    assert_eq!(dup.key, "dup_key");
    assert_eq!(
        dup.first_span.file.as_deref(),
        Some(Path::new("locales/en/main.mf2"))
    );
    assert_eq!(dup.first_span.line, Some(4));
    assert_eq!(
        dup.duplicate_span.file.as_deref(),
        Some(Path::new("locales/en/main.mf2"))
    );
    assert_eq!(dup.duplicate_span.line, Some(5));

    // Per-key source & target spans + hash comparisons.
    let greeting = status.items.iter().find(|i| i.key == "greeting").unwrap();
    assert_eq!(greeting.source_span.line, Some(1));
    match &greeting.locales["es"].state {
        LocaleItemState::Translated { hash, span, .. } => {
            assert_ne!(*hash, greeting.source_hash);
            assert_eq!(span.file.as_deref(), Some(Path::new("locales/es/main.mf2")));
            assert_eq!(span.line, Some(1));
        }
        other => panic!("expected Translated for es greeting, got {other:?}"),
    }

    let untrans = status
        .items
        .iter()
        .find(|i| i.key == "untranslated_copy")
        .unwrap();
    match &untrans.locales["es"].state {
        LocaleItemState::Untranslated { hash, span } => {
            assert_eq!(*hash, untrans.source_hash);
            assert_eq!(span.file.as_deref(), Some(Path::new("locales/es/main.mf2")));
            assert_eq!(span.line, Some(2));
        }
        other => panic!("expected Untranslated for es untranslated_copy, got {other:?}"),
    }

    let missing = status
        .items
        .iter()
        .find(|i| i.key == "missing_in_es")
        .unwrap();
    assert!(missing.locales["es"].state.is_missing());
    assert!(missing.locales["fr"].state.is_translated());

    // Extraneous target-only key carries its locale and exact span.
    assert_eq!(status.extra_items.len(), 1);
    let extra = &status.extra_items[0];
    assert_eq!(extra.locale, "es");
    assert_eq!(extra.key, "extra_only_es");
    assert_eq!(
        extra.span.file.as_deref(),
        Some(Path::new("locales/es/main.mf2"))
    );
    assert_eq!(extra.span.line, Some(4));

    // Per-locale summaries.
    let es_summary = status.locales.iter().find(|l| l.locale == "es").unwrap();
    assert_eq!(es_summary.translated_count, 2);
    assert_eq!(es_summary.untranslated_count, 1);
    assert_eq!(es_summary.missing_count, 1);
    assert_eq!(es_summary.extra_count, 1);
    assert_eq!(es_summary.completion_percent(), 50);

    let fr_summary = status.locales.iter().find(|l| l.locale == "fr").unwrap();
    assert_eq!(fr_summary.translated_count, 4);
    assert_eq!(fr_summary.completion_percent(), 100);
}

#[test]
fn status_summary_detects_mf2_intra_file_duplicates_and_dotted_keys() {
    let mut cfg = PolyglotConfig::default_sample_with_format("StatusMf2", SourceFormat::IcuV2);
    cfg.project.locales = vec!["en".to_string(), "de".to_string()];
    cfg.targets.clear();

    let en_mf2 = "\
settings = Settings
settings.tooltip = Open settings
title = First Title
title = Duplicate Title
";
    let de_mf2 = "\
settings = Einstellungen
settings.tooltip = Open settings
title = Titel
orphan = Nur auf Deutsch
";

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/ui.mf2"), en_mf2.to_string())],
    );
    raw.insert(
        "de".to_string(),
        vec![(PathBuf::from("locales/de/ui.mf2"), de_mf2.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    assert!(report.is_failure(false));
    let status = &report.status;
    assert_eq!(status.total_messages, 3); // settings, settings.tooltip, title
    assert_eq!(status.total_duplicate_keys, 1);
    assert_eq!(status.duplicates[0].key, "title");
    assert_eq!(status.duplicates[0].first_span.line, Some(3));
    assert_eq!(status.duplicates[0].duplicate_span.line, Some(4));

    // Dotted key `settings.tooltip` has identical English text in `de` -> Untranslated!
    assert_eq!(status.total_untranslated, 1);
    let tooltip = status
        .items
        .iter()
        .find(|i| i.key == "settings.tooltip")
        .unwrap();
    assert!(tooltip.locales["de"].state.is_untranslated());

    assert_eq!(status.total_extra_keys, 1);
    assert_eq!(status.extra_items[0].key, "orphan");
    assert_eq!(status.extra_items[0].span.line, Some(4));
}

#[test]
fn seed_target_locale_from_source_copies_files_and_marks_all_keys_untranslated() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    let mut cfg = PolyglotConfig::default_sample_with_format("SeedDemo", SourceFormat::IcuV2);
    cfg.project.source_locale = "en".to_string();
    cfg.project.locales = vec!["en".to_string(), "fr".to_string()];
    cfg.targets.clear();

    let en_dir = root.join("locales/en/nested");
    std::fs::create_dir_all(&en_dir).unwrap();
    std::fs::write(
        root.join("locales/en/main.mf2"),
        "welcome = Welcome, {$user}!\nbye = Goodbye!\n",
    )
    .unwrap();
    std::fs::write(en_dir.join("checkout.mf2"), "pay = Pay now\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    // Pre-existing file in `fr` must NOT be overwritten when seeding.
    std::fs::create_dir_all(root.join("locales/fr")).unwrap();
    std::fs::write(
        root.join("locales/fr/main.mf2"),
        "welcome = Bienvenue, {$user}!\nbye = Goodbye!\n",
    )
    .unwrap();

    let created = polyglot_lib::seed_target_locale_from_source(root, &cfg, "fr").unwrap();
    assert_eq!(created, vec![root.join("locales/fr/nested/checkout.mf2")]);
    assert!(root.join("locales/fr/nested/checkout.mf2").is_file());

    // Now seed a completely fresh locale `ja` — all source files are copied.
    cfg.project.locales.push("ja".to_string());
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();
    let created_ja = polyglot_lib::seed_target_locale_from_source(root, &cfg, "ja").unwrap();
    assert_eq!(created_ja.len(), 2);

    let (_, _, report) = polyglot_lib::compile_project(&root.join("polyglot.toml"), None).unwrap();
    assert_eq!(report.error_count(), 0);
    let status = &report.status;
    assert_eq!(status.total_messages, 3);

    let ja = status.locales.iter().find(|l| l.locale == "ja").unwrap();
    assert_eq!(ja.translated_count, 0);
    assert_eq!(ja.missing_count, 0);
    assert_eq!(ja.untranslated_count, 3);

    let fr = status.locales.iter().find(|l| l.locale == "fr").unwrap();
    assert_eq!(fr.translated_count, 1); // welcome preserved
    assert_eq!(fr.untranslated_count, 2); // bye + newly seeded pay
    assert_eq!(fr.missing_count, 0);
}
