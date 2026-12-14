use polyglot_core::config::{AndroidPluralStyle, PolyglotConfig, TargetConfig, TargetFormat};
use polyglot_core::diagnostics::{Severity, WarningCode};
use polyglot_core::{build_catalog_from_sources, compile_catalog};
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[test]
fn config_parses_and_normalizes_source_locale() {
    let toml_str = r#"
version = 1

[project]
name = "Demo"
source_locale = "en"
locales = ["es"]

[[targets]]
id = "android"
format = "android_xml"
output = "build/android/res"
plural_style = "plurals_xml"
"#;
    let cfg = PolyglotConfig::from_toml_str(toml_str, &PathBuf::from("polyglot.toml")).unwrap();
    assert_eq!(cfg.project.locales, vec!["en", "es"]);
    assert_eq!(cfg.targets[0].plural_style, AndroidPluralStyle::PluralsXml);
    assert!(cfg.targets[0].include_comments);
}

#[test]
fn config_rejects_invalid_locale_and_duplicate_targets() {
    let bad_locale = r#"
version = 1
[project]
name = "Demo"
source_locale = "not_a_valid_bcp47_locale_!!!"
"#;
    assert!(PolyglotConfig::from_toml_str(bad_locale, &PathBuf::from("polyglot.toml")).is_err());

    let dup_target = r#"
version = 1
[project]
name = "Demo"
source_locale = "en"

[[targets]]
id = "dup"
format = "csv"
output = "a.csv"

[[targets]]
id = "dup"
format = "tsv"
output = "b.tsv"
"#;
    assert!(PolyglotConfig::from_toml_str(dup_target, &PathBuf::from("polyglot.toml")).is_err());
}

#[test]
fn parser_recovers_from_syntax_errors_with_line_and_column() {
    let mut cfg = PolyglotConfig::default_sample("SyntaxTest");
    cfg.project.locales = vec!["en".to_string()];
    cfg.targets.clear();

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("locales/en/main.ftl"),
            "valid = Hello\ninvalid key = oops\nstill-valid = World\n".to_string(),
        )],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let en = catalog.locales.get(&catalog.source_locale).unwrap();
    assert!(en.messages.contains_key("valid"));
    assert!(en.messages.contains_key("still-valid"));

    let err = catalog
        .diagnostics
        .iter()
        .find(|d| d.code == WarningCode::SyntaxError)
        .expect("expected syntax error diagnostic");
    assert_eq!(err.severity, Severity::Error);
    assert_eq!(err.line, Some(2));
}

#[test]
fn resolver_detects_cycles_and_strips_bidi_isolation_with_warnings() {
    let mut cfg = PolyglotConfig::default_sample("CycleAndBidi");
    cfg.project.locales = vec!["en".to_string()];
    cfg.targets = vec![TargetConfig {
        id: "icu1".to_string(),
        format: TargetFormat::IcuV1,
        output: PathBuf::from("out"),
        plural_style: AndroidPluralStyle::default(),
        include_comments: false,
    }];

    let ftl = "loop-a = { loop-b }\nloop-b = { loop-a }\nbidi = Hello \u{2068}{ $name }\u{2069}!\n";
    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/main.ftl"), ftl.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let diags = &report.targets[0].diagnostics;

    assert!(
        diags.iter().any(|d| d.code == WarningCode::CyclicReference),
        "expected CyclicReference warning, got: {diags:#?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedBidiIsolation),
        "expected UnsupportedBidiIsolation warning, got: {diags:#?}"
    );

    let json: serde_json::Value =
        serde_json::from_str(&report.targets[0].files[0].content).unwrap();
    assert_eq!(json["bidi"], "Hello {name}!");
}

#[test]
fn bundle_validation_warns_on_duplicate_ids_across_files() {
    let mut cfg = PolyglotConfig::default_sample("DupIds");
    cfg.project.locales = vec!["en".to_string()];
    cfg.targets.clear();

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![
            (PathBuf::from("a.ftl"), "hello = First\n".to_string()),
            (PathBuf::from("b.ftl"), "hello = Second\n".to_string()),
        ],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::BundleValidation),
        "expected BundleValidation warning for duplicate key across files"
    );
}
