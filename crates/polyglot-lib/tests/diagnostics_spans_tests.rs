//! Integration tests for rich diagnostic spans, related locations and help notes.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use polyglot_lib::{CompilerDiagnostic, Severity, SpanInfo, WarningCode, compile_project};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve workspace root")
}

#[test]
fn compiler_errors_fixture_emits_byte_ranges_and_related_spans() {
    let config = repo_root().join("fixtures/compiler-errors/polyglot.toml");
    let (_, _, report) = compile_project(&config, None).expect("compile fixture");

    assert!(report.error_count() >= 7, "expected >= 7 errors");
    let all: Vec<&CompilerDiagnostic> = report.all_diagnostics().collect();

    // Intra-file duplicate key has primary span, related "first defined here" span and help text.
    let intra_dup = all
        .iter()
        .find(|d| {
            d.code == WarningCode::BundleValidation && d.message_id.as_deref() == Some("welcome")
        })
        .expect("intra-file duplicate welcome diagnostic");
    assert_eq!(intra_dup.severity, Severity::Error);
    assert!(intra_dup.byte_range.is_some());
    assert!(intra_dup.primary_label.is_some());
    assert_eq!(intra_dup.related.len(), 1);
    assert_eq!(intra_dup.related[0].label, "first defined here");
    assert_eq!(intra_dup.related[0].span.file, intra_dup.file);
    assert!(intra_dup.related[0].span.byte_range.is_some());
    assert!(intra_dup.help.is_some());

    // Cross-file duplicate key points to the other file in `related`.
    let cross_dup = all
        .iter()
        .find(|d| {
            d.code == WarningCode::BundleValidation
                && d.message_id.as_deref() == Some("checkout_title")
        })
        .expect("cross-file duplicate checkout_title diagnostic");
    assert_eq!(cross_dup.related.len(), 1);
    assert_ne!(cross_dup.related[0].span.file, cross_dup.file);

    // MF2 syntax & declaration diagnostics carry exact byte ranges.
    let mf2_placeholder = all
        .iter()
        .find(|d| d.message_id.as_deref() == Some("broken_placeholder"))
        .expect("broken_placeholder diagnostic");
    let range = mf2_placeholder
        .byte_range
        .as_ref()
        .expect("byte range for MF2 syntax error");
    assert!(range.end > range.start);
    assert!(mf2_placeholder.primary_span().is_some());
}

#[test]
fn compiler_warnings_fixture_emits_related_spans_and_help() {
    let config = repo_root().join("fixtures/compiler-warnings/polyglot.toml");
    let (_, _, report) = compile_project(&config, None).expect("compile warnings fixture");

    assert_eq!(report.error_count(), 0);
    assert!(report.warning_count() >= 5, "expected multiple warnings");

    let all: Vec<&CompilerDiagnostic> = report.all_diagnostics().collect();

    // MissingLocaleMessage carries related span pointing to the source locale definition.
    let missing = all
        .iter()
        .find(|d| {
            d.code == WarningCode::MissingLocaleMessage
                && d.message_id.as_deref() == Some("only_in_english")
        })
        .expect("missing locale message diagnostic");
    assert!(missing.primary_span().is_none());
    assert_eq!(missing.related.len(), 1);
    assert!(missing.related[0].label.contains("source locale 'en'"));
    assert!(missing.related[0].span.file.is_some());
    assert!(missing.related[0].span.byte_range.is_some());
    assert!(missing.help.is_some());

    // DuplicateRustIdentifier carries both primary span and related conflicting definition span.
    let dup_ident = all
        .iter()
        .find(|d| d.code == WarningCode::DuplicateRustIdentifier)
        .expect("duplicate rust identifier diagnostic");
    assert!(dup_ident.primary_span().is_some());
    assert_eq!(dup_ident.related.len(), 1);
    assert!(dup_ident.related[0].label.contains("conflicts with"));
    assert!(dup_ident.help.is_some());

    // SpanInfo without file is ignored by with_related.
    let d = CompilerDiagnostic::warning(WarningCode::SyntaxError, "test")
        .with_related("ignored", SpanInfo::default());
    assert!(d.related.is_empty());
}

#[test]
fn multi_target_compile_deduplicates_missing_keys_comments_and_resolver_warnings() {
    use polyglot_lib::config::{
        AndroidPluralStyle, PolyglotConfig, SourceFormat, TargetConfig, TargetFormat,
    };
    use polyglot_lib::{build_catalog_from_sources, compile_catalog};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    let mut cfg = PolyglotConfig::default_sample_with_format("Dedup", SourceFormat::IcuV2);
    cfg.project.locales = vec!["en".to_string(), "fr".to_string(), "de".to_string()];
    cfg.targets = vec![
        TargetConfig {
            id: "next_intl".to_string(),
            format: TargetFormat::NextIntl,
            output: PathBuf::from("out/next"),
            plural_style: AndroidPluralStyle::Icu,
            include_comments: true,
        },
        TargetConfig {
            id: "i18next".to_string(),
            format: TargetFormat::I18next,
            output: PathBuf::from("out/i18next"),
            plural_style: AndroidPluralStyle::Icu,
            include_comments: true,
        },
    ];

    let en_src = "\
# First comment
hello = Hello
# Second comment
bye = Goodbye
only_en = Only in English
";
    let fr_src = "\
# Single comment in French
hello = Bonjour
bye = Au revoir
";
    let de_src = "\
hello = Hallo
bye = Tschüss
";

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/ui.mf2"), en_src.to_string())],
    );
    raw.insert(
        "fr".to_string(),
        vec![(PathBuf::from("locales/fr/ui.mf2"), fr_src.to_string())],
    );
    raw.insert(
        "de".to_string(),
        vec![(PathBuf::from("locales/de/ui.mf2"), de_src.to_string())],
    );

    let mut catalog = build_catalog_from_sources(&cfg, &raw).expect("build catalog");
    // Inject an unresolved term reference into `en/hello` to exercise cross-target resolver deduplication.
    if let Some(en_res) = catalog.locales.get_mut(&catalog.source_locale)
        && let Some(hello) = en_res.messages.get_mut("hello")
        && let Some(val) = hello.value.as_mut()
    {
        val.elements.push(polyglot_lib::PatternElement::TermRef {
            id: "missing-term".to_string(),
            attribute: None,
            named_args: indexmap::IndexMap::new(),
        });
    }
    let report = compile_catalog(&cfg, &catalog, None).expect("compile catalog");
    let all: Vec<&CompilerDiagnostic> = report.all_diagnostics().collect();

    // W013 is emitted once per missing (locale, key) at catalog level — NOT once per target.
    let w013: Vec<&&CompilerDiagnostic> = all
        .iter()
        .filter(|d| d.code == WarningCode::MissingLocaleMessage)
        .collect();
    assert_eq!(
        w013.len(),
        2,
        "expected 2 W013 warnings (fr, de), got {w013:?}"
    );
    assert!(w013.iter().all(|d| d.target_id.is_none()));

    // W012 is summarized to 1 warning per (target, locale) that has comments:
    // en has 2 comments (plural summary) and fr has 1 comment (singular summary) across 2 targets = 4 total.
    let w012: Vec<&&CompilerDiagnostic> = all
        .iter()
        .filter(|d| d.code == WarningCode::UnsupportedComment)
        .collect();
    assert_eq!(w012.len(), 4, "expected 4 W012 summary warnings: {w012:?}");
    assert!(
        w012.iter()
            .any(|d| d.locale.as_deref() == Some("en")
                && d.message.contains("2 translator comments"))
    );
    assert!(w012.iter().any(|d| d.locale.as_deref() == Some("fr")
        && d.message.contains("translator comment on 'hello'")));

    // W002 (UnresolvedTermReference) on en/hello is deduplicated across the 2 targets -> 1 total.
    let w002: Vec<&&CompilerDiagnostic> = all
        .iter()
        .filter(|d| d.code == WarningCode::UnresolvedTermReference)
        .collect();
    assert_eq!(
        w002.len(),
        1,
        "expected 1 deduplicated W002 warning, got {w002:?}"
    );
}
