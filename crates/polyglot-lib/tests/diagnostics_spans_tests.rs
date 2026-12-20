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
    assert!(report.warning_count() >= 20, "expected many warnings");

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

    // UnresolvedTermReference and UnresolvedMessageReference include help notes.
    let unresolved_term = all
        .iter()
        .find(|d| d.code == WarningCode::UnresolvedTermReference)
        .expect("unresolved term reference");
    assert!(unresolved_term.help.is_some());

    let unresolved_msg = all
        .iter()
        .find(|d| d.code == WarningCode::UnresolvedMessageReference)
        .expect("unresolved message reference");
    assert!(unresolved_msg.help.is_some());

    // SpanInfo without file is ignored by with_related.
    let d = CompilerDiagnostic::warning(WarningCode::SyntaxError, "test")
        .with_related("ignored", SpanInfo::default());
    assert!(d.related.is_empty());
}
