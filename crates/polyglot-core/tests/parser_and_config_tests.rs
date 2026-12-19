//! Integration tests: parser_and_config_tests.

use polyglot_core::config::{
    AndroidPluralStyle, PolyglotConfig, SourceFormat, TargetConfig, TargetFormat,
};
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
    assert_eq!(cfg.project.source_format, SourceFormat::IcuV2);
    assert_eq!(cfg.project.source_dir, PathBuf::from("locales"));
    assert_eq!(cfg.project.effective_include(), vec!["**/*.mf2"]);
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
    let mut cfg = PolyglotConfig::default_sample_with_format("SyntaxTest", SourceFormat::Fluent);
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
    let mut cfg = PolyglotConfig::default_sample_with_format("CycleAndBidi", SourceFormat::Fluent);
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
fn bundle_validation_errors_on_duplicate_ids_across_files() {
    let mut cfg = PolyglotConfig::default_sample_with_format("DupIds", SourceFormat::Fluent);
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
    let dup_diag = catalog
        .diagnostics
        .iter()
        .find(|d| d.code == WarningCode::BundleValidation)
        .expect("expected BundleValidation error for duplicate key across files");
    assert_eq!(dup_diag.severity, polyglot_core::Severity::Error);
    assert_eq!(dup_diag.message_id.as_deref(), Some("hello"));
    assert_eq!(
        dup_diag.file.as_deref(),
        Some(std::path::Path::new("b.ftl"))
    );
}

#[test]
fn mf2_parser_lowers_declarations_matchers_comments_and_recovers_errors() {
    let mut cfg = PolyglotConfig::default_sample("Mf2Test");
    cfg.project.locales = vec!["en".to_string()];
    cfg.targets.clear();

    let mf2_src = "\
### Resource header

# Welcome greeting
welcome = Welcome, {$user}!

welcome.subtitle = Hierarchical key

items =
    .input {$count :number}
    .match $count
    0   {{No items}}
    one {{{$count :number} item}}
    *   {{{$count :number} items}}

broken = Unclosed {$name

after-error = Still recovered!
";

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/main.mf2"), mf2_src.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let en = catalog.locales.get(&catalog.source_locale).unwrap();
    assert_eq!(en.source_format, SourceFormat::IcuV2);
    assert_eq!(en.resource_comments, vec!["Resource header".to_string()]);
    assert_eq!(
        en.messages.get("welcome").unwrap().comment.as_deref(),
        Some("Welcome greeting")
    );
    assert!(en.messages.contains_key("welcome.subtitle"));
    assert!(en.messages.contains_key("items"));
    assert!(en.messages.contains_key("after-error"));

    let syntax_err = catalog
        .diagnostics
        .iter()
        .find(|d| d.code == WarningCode::SyntaxError && d.message_id.as_deref() == Some("broken"))
        .expect("expected MF2 syntax error on broken message");
    assert_eq!(syntax_err.severity, Severity::Error);
    assert_eq!(syntax_err.line, Some(15));
}

#[test]
fn empty_project_draft_defaults_to_mf2_and_host_locale_with_no_targets() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = polyglot_core::scaffold_empty_project(dir.path(), Some("Fresh App")).unwrap();
    let raw = std::fs::read_to_string(&cfg_path).unwrap();
    assert!(raw.contains(r#"source_format = "icu_v2""#));
    assert!(!raw.contains("[[targets]]"));

    let expected_locale = polyglot_core::detect_host_locale();
    let draft = polyglot_core::PolyglotConfigDraft::load(&cfg_path).unwrap();
    assert_eq!(draft.project.name, "Fresh App");
    assert_eq!(draft.project.source_format, Some(SourceFormat::IcuV2));
    assert_eq!(
        draft.project.source_locale.as_deref(),
        Some(expected_locale)
    );
    assert_eq!(draft.project.locales, vec![expected_locale.to_string()]);
    assert!(draft.targets.is_empty());
    assert!(draft.is_complete());

    let cfg = draft.try_into_config().unwrap();
    assert_eq!(cfg.project.source_format, SourceFormat::IcuV2);
    assert_eq!(cfg.project.source_locale, expected_locale);
    assert_eq!(cfg.project.locales, vec![expected_locale.to_string()]);
    assert!(cfg.targets.is_empty());

    // Blank drafts still validate cleanly once format & locale are filled in.
    let mut blank = polyglot_core::PolyglotConfigDraft::new_blank("Blank App");
    assert!(!blank.is_complete());
    assert!(blank.try_into_config().is_err());
    blank.project.source_format = Some(SourceFormat::IcuV2);
    blank.project.source_locale = Some("fr".to_string());
    let upgraded = blank.try_into_config().unwrap();
    assert_eq!(upgraded.project.source_locale, "fr");
    assert_eq!(upgraded.project.locales, vec!["fr".to_string()]);
}

#[test]
fn workspace_manifest_resolves_members_and_rejects_nested_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let app_dir = dir.path().join("app");
    let web_dir = dir.path().join("web");
    polyglot_core::scaffold_empty_project(&app_dir, Some("App")).unwrap();
    polyglot_core::scaffold_empty_project(&web_dir, Some("Web")).unwrap();

    let ws_cfg = dir.path().join("polyglot.toml");
    std::fs::write(
        &ws_cfg,
        r#"
version = 1

[workspace]
name = "Mono"
members = ["app", "web"]
"#,
    )
    .unwrap();

    let manifest = polyglot_core::PolyglotManifest::load(dir.path()).unwrap();
    let polyglot_core::PolyglotManifest::Workspace(ws) = manifest else {
        panic!("expected Workspace manifest");
    };
    assert_eq!(ws.name, "Mono");
    assert_eq!(ws.member_configs.len(), 2);
    assert_eq!(ws.member_configs[0], app_dir.join("polyglot.toml"));
    assert_eq!(ws.member_configs[1], web_dir.join("polyglot.toml"));

    // Nested workspace must be rejected explicitly.
    let nested_dir = dir.path().join("nested");
    std::fs::create_dir_all(&nested_dir).unwrap();
    std::fs::write(
        nested_dir.join("polyglot.toml"),
        r#"
[workspace]
members = ["../app"]
"#,
    )
    .unwrap();
    std::fs::write(
        &ws_cfg,
        r#"
[workspace]
members = ["app", "nested"]
"#,
    )
    .unwrap();
    let err = polyglot_core::PolyglotManifest::load(&ws_cfg)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("nested workspaces are not allowed"),
        "unexpected error: {err}"
    );

    // Combining [workspace] and [project] in the same file must be rejected.
    std::fs::write(
        &ws_cfg,
        r#"
[workspace]
members = ["app"]

[project]
name = "Both"
source_locale = "en"
"#,
    )
    .unwrap();
    let both_err = polyglot_core::PolyglotManifest::load(&ws_cfg)
        .unwrap_err()
        .to_string();
    assert!(
        both_err.contains("cannot define both [workspace] and [project]"),
        "unexpected error: {both_err}"
    );
}
