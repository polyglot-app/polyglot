//! Comprehensive integration tests targeting high line coverage across core `polyglot-lib` modules.

use indexmap::IndexMap;
use polyglot_lib::compiler::{
    BuildReport, build_catalog_from_sources, compile_catalog, compile_project,
    compile_project_async, compile_project_async_with_protected, discover_source_files,
    load_catalog_async, resolve_output_file_path, scaffold_sample_project,
    seed_target_locale_from_source, write_build_outputs, write_build_outputs_async,
};
use polyglot_lib::config::{
    AndroidPluralStyle, PolyglotConfig, PolyglotConfigDraft, PolyglotManifest, SourceFormat,
    TargetConfig, TargetFormat, WorkspaceConfig, WorkspaceTable, resolve_config_path,
    scaffold_empty_project,
};
use polyglot_lib::diagnostics::{CompilerDiagnostic, WarningCode};
use polyglot_lib::emitters::common::{CompiledFile, TargetCompileResult};
use polyglot_lib::ir::{
    InlineExpr, LocaleResource, MarkupKind, MatchVariant, MessageEntry, Pattern, PatternElement,
    ProjectCatalog, SelectVariant, SpanInfo, TermEntry, VariantKey, canonical_function_name,
};
use polyglot_lib::locales::{
    SUPPORTED_LOCALES, detect_host_locale, match_supported_locale, parse_and_canonicalize_bcp47,
    search_supported_locales,
};
use polyglot_lib::lock::{ProjectBuildLock, lock_file_path_for, lock_file_path_in};
use polyglot_lib::parser::{
    delete_message_from_project_files, delete_message_from_source, format_mf2_source,
    format_project_files, format_source_str, parser_for,
};
use polyglot_lib::preview::{
    PreviewLocaleStatus, VariableKind, build_message_preview, inspect_pattern_variables,
    render_message_key,
};
use polyglot_lib::resolver::{ResolveContext, resolve_pattern_for_target};
use polyglot_lib::runtime::{FluentLocalizer, MessageArg};
use polyglot_lib::status::{
    LocaleItemState, LocaleStatusSummary, ProjectStatusSummary, ProtectedTermMatcher,
    SyncKeysStats, compute_project_status_with_protected, hash_pattern, preview_pattern,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use unic_langid::LanguageIdentifier;

fn lang(tag: &str) -> LanguageIdentifier {
    tag.parse()
        .unwrap_or_else(|err| panic!("valid langid '{tag}': {err}"))
}

fn text_pat(s: &str) -> Pattern {
    Pattern {
        elements: vec![PatternElement::Text(s.to_string())],
    }
}

fn msg_entry(id: &str, value: Option<Pattern>) -> MessageEntry {
    MessageEntry {
        id: id.to_string(),
        comment: None,
        value,
        attributes: IndexMap::new(),
        span: SpanInfo::default(),
    }
}

// ============================================================================
// runtime.rs
// ============================================================================

#[test]
fn runtime_localizer_full_lifecycle() {
    assert!(FluentLocalizer::from_ftl("!!!bad!!!", "hello = Hi").is_err());
    assert!(FluentLocalizer::from_ftl("en", "hello = { unclosed").is_err());
    assert!(FluentLocalizer::from_ftl("en", "dup = A\ndup = B\n").is_err());

    let ftl = "\
hello = Hello, { $name }!
count = { NUMBER($n) } items
num-str = { NUMBER($s) }
num-bad = { NUMBER($bad) }
num-empty = { NUMBER() }
attr-only =
    .label = Only Attr
plain = Plain text
";
    let loc = FluentLocalizer::from_ftl("en", ftl).expect("valid ftl");
    assert!(loc.has_message("plain"));
    assert!(!loc.has_message("missing-key"));

    assert_eq!(loc.try_text("plain").unwrap(), "Plain text");
    assert_eq!(loc.text("plain"), "Plain text");
    assert_eq!(loc.text("missing-key"), "missing-key");
    assert!(loc.try_text("missing-key").is_err());
    assert!(loc.try_text("attr-only").is_err());

    let args_str = [("name", MessageArg::from("Alice"))];
    assert_eq!(loc.try_format("hello", &args_str).unwrap(), "Hello, Alice!");

    let args_owned = [("name", MessageArg::from(String::from("Bob")))];
    assert_eq!(loc.format("hello", &args_owned), "Hello, Bob!");

    let args_usize = [("n", MessageArg::from(5usize))];
    assert_eq!(loc.try_format("count", &args_usize).unwrap(), "5 items");

    let args_i64 = [("n", MessageArg::from(-3i64))];
    assert_eq!(loc.try_format("count", &args_i64).unwrap(), "-3 items");

    let args_num_str = [("s", MessageArg::from("42.5"))];
    assert_eq!(loc.try_format("num-str", &args_num_str).unwrap(), "42.5");

    let args_non_num_str = [("bad", MessageArg::from("not-a-number"))];
    assert_eq!(
        loc.try_format("num-bad", &args_non_num_str).unwrap(),
        "not-a-number"
    );

    // Missing required variable produces formatting error; format() falls back to id.
    assert!(loc.try_format("hello", &[]).is_err());
    assert_eq!(loc.format("hello", &[]), "hello");

    // NUMBER() with no positional argument produces FluentValue::Error rendered as `NUMBER()`.
    assert_eq!(loc.try_text("num-empty").unwrap(), "NUMBER()");
}

// ============================================================================
// diagnostics.rs
// ============================================================================

#[test]
fn diagnostics_codes_and_display_formatting() {
    let expected = [
        (WarningCode::SyntaxError, "E001"),
        (WarningCode::BundleValidation, "E002"),
        (WarningCode::UnsupportedTermDefinition, "W001"),
        (WarningCode::UnresolvedTermReference, "W002"),
        (WarningCode::ParameterizedTermReference, "W003"),
        (WarningCode::UnresolvedMessageReference, "W004"),
        (WarningCode::CyclicReference, "W005"),
        (WarningCode::FlattenedAttribute, "W006"),
        (WarningCode::UnsupportedSelector, "W007"),
        (WarningCode::UnsupportedExactNumericSelector, "W008"),
        (WarningCode::NestedSelector, "W009"),
        (WarningCode::LossyFunctionCall, "W010"),
        (WarningCode::UnsupportedBidiIsolation, "W011"),
        (WarningCode::UnsupportedComment, "W012"),
        (WarningCode::MissingLocaleMessage, "W013"),
        (WarningCode::DuplicateRustIdentifier, "W014"),
        (WarningCode::UnsupportedMultiSelector, "W015"),
        (WarningCode::UnsupportedMarkup, "W016"),
        (WarningCode::InvalidDeclaration, "W017"),
    ];
    for (code, s) in expected {
        assert_eq!(code.as_str(), s);
    }

    let full = CompilerDiagnostic::warning(WarningCode::UnsupportedSelector, "lossy")
        .with_target("android", TargetFormat::AndroidXml)
        .with_locale("en")
        .with_message_id("greet")
        .with_location(Some(PathBuf::from("locales/en.ftl")), Some(10), Some(4));
    assert_eq!(
        full.to_string(),
        "warning[W007][target:android][en] (greet): lossy at locales/en.ftl:10:4"
    );

    let err_line_only = CompilerDiagnostic::error(WarningCode::SyntaxError, "bad").with_location(
        Some(PathBuf::from("a.mf2")),
        Some(2),
        None,
    );
    assert_eq!(err_line_only.to_string(), "error[E001]: bad at a.mf2:2");

    let minimal = CompilerDiagnostic::error(WarningCode::BundleValidation, "dup");
    assert_eq!(minimal.to_string(), "error[E002]: dup");
}

// ============================================================================
// ir.rs
// ============================================================================

#[test]
fn ir_helpers_and_methods() {
    let empty = Pattern {
        elements: vec![PatternElement::Text(String::new())],
    };
    assert!(empty.is_empty());

    let var_pat = Pattern {
        elements: vec![PatternElement::Variable("x".to_string())],
    };
    assert!(!var_pat.is_empty());
    assert!(!var_pat.has_explicit_bidi_chars());

    let bidi_text = text_pat("hi \u{2068}x\u{2069}");
    assert!(bidi_text.has_explicit_bidi_chars());

    let bidi_select = Pattern {
        elements: vec![PatternElement::Select {
            selector: InlineExpr::Variable("n".to_string()),
            variants: vec![SelectVariant {
                key: VariantKey::Identifier("other".to_string()),
                is_default: true,
                pattern: bidi_text.clone(),
            }],
        }],
    };
    assert!(bidi_select.has_select());
    assert!(bidi_select.has_explicit_bidi_chars());

    let bidi_multi = Pattern {
        elements: vec![PatternElement::MultiSelect {
            selectors: vec![InlineExpr::Variable("a".to_string())],
            variants: vec![MatchVariant {
                keys: vec![VariantKey::Identifier("*".to_string())],
                is_default: true,
                pattern: bidi_text,
            }],
        }],
    };
    assert!(bidi_multi.has_select());
    assert!(bidi_multi.has_explicit_bidi_chars());

    assert_eq!(canonical_function_name(":number"), "NUMBER");
    assert_eq!(canonical_function_name("integer"), "NUMBER");
    assert_eq!(canonical_function_name(":datetime"), "DATETIME");
    assert_eq!(canonical_function_name("date"), "DATETIME");
    assert_eq!(canonical_function_name("time"), "DATETIME");
    assert_eq!(canonical_function_name("CUSTOM"), "CUSTOM");

    assert_eq!(
        InlineExpr::StringLiteral("x".to_string()).primary_var_name(),
        None
    );
    assert_eq!(
        InlineExpr::FunctionCall {
            name: "NUMBER".to_string(),
            positional: vec![InlineExpr::Variable("n".to_string())],
            named: IndexMap::new(),
        }
        .primary_var_name(),
        Some("n")
    );
}

// ============================================================================
// locales.rs
// ============================================================================

#[test]
fn locales_validation_and_matching() {
    assert!(parse_and_canonicalize_bcp47("").is_err());
    assert!(parse_and_canonicalize_bcp47("x-custom").is_err());
    assert!(parse_and_canonicalize_bcp47("qaa").is_err());
    assert!(parse_and_canonicalize_bcp47("i-default").is_err());
    assert!(parse_and_canonicalize_bcp47("en_US").is_err());
    assert_eq!(parse_and_canonicalize_bcp47("en-us").unwrap(), "en-US");

    assert_eq!(match_supported_locale("C"), None);
    assert_eq!(match_supported_locale("POSIX"), None);
    assert_eq!(match_supported_locale(""), None);
    // Language-region fallback: zh-Hans-CN -> zh-CN
    assert_eq!(match_supported_locale("zh-Hans-CN"), Some("zh-CN"));
    // Language-script fallback: zh-Hans-US -> zh-Hans
    assert_eq!(match_supported_locale("zh-Hans-US"), Some("zh-Hans"));
    assert_eq!(match_supported_locale("sr-Latn-RS"), Some("sr-Latn"));
    // Base language fallback: es-PE -> es
    assert_eq!(match_supported_locale("es-PE"), Some("es"));

    let host = detect_host_locale();
    assert!(SUPPORTED_LOCALES.iter().any(|l| l.tag == host));
    assert_eq!(
        search_supported_locales(None).len(),
        SUPPORTED_LOCALES.len()
    );
    assert!(!search_supported_locales(Some("fr")).is_empty());
}

// ============================================================================
// resolver.rs
// ============================================================================

#[test]
fn resolver_handles_attrs_cycles_and_unresolved_refs() {
    let mut resource = LocaleResource::new(lang("en"), SourceFormat::IcuV2);

    let mut target_msg = msg_entry("greet", Some(text_pat("Hello")));
    target_msg
        .attributes
        .insert("title".to_string(), text_pat("Welcome"));
    resource.messages.insert("greet".to_string(), target_msg);

    let mut term = TermEntry {
        id: "brand".to_string(),
        comment: None,
        value: text_pat("Polyglot"),
        attributes: IndexMap::new(),
        span: SpanInfo::default(),
    };
    term.attributes.insert("short".to_string(), text_pat("PG"));
    resource.terms.insert("brand".to_string(), term);

    // Cyclic term referencing itself
    let cyclic_term = TermEntry {
        id: "loop".to_string(),
        comment: None,
        value: Pattern {
            elements: vec![PatternElement::TermRef {
                id: "loop".to_string(),
                attribute: None,
                named_args: IndexMap::new(),
            }],
        },
        attributes: IndexMap::new(),
        span: SpanInfo::default(),
    };
    resource.terms.insert("loop".to_string(), cyclic_term);

    let mut named_args = IndexMap::new();
    named_args.insert(
        "case".to_string(),
        InlineExpr::StringLiteral("gen".to_string()),
    );

    let pattern = Pattern {
        elements: vec![
            PatternElement::MessageRef {
                id: "greet".to_string(),
                attribute: Some("title".to_string()),
            },
            PatternElement::MessageRef {
                id: "missing_msg".to_string(),
                attribute: None,
            },
            PatternElement::MessageRef {
                id: "greet".to_string(),
                attribute: Some("missing_attr".to_string()),
            },
            PatternElement::TermRef {
                id: "brand".to_string(),
                attribute: Some("short".to_string()),
                named_args,
            },
            PatternElement::TermRef {
                id: "missing_term".to_string(),
                attribute: None,
                named_args: IndexMap::new(),
            },
            PatternElement::TermRef {
                id: "loop".to_string(),
                attribute: None,
                named_args: IndexMap::new(),
            },
            PatternElement::Markup {
                name: "b".to_string(),
                kind: MarkupKind::Open,
                options: IndexMap::new(),
            },
        ],
    };

    let mut diagnostics = Vec::new();
    let span = SpanInfo::default();
    let mut ctx = ResolveContext {
        resource: &resource,
        target_id: "android",
        target_format: TargetFormat::AndroidXml,
        locale: "en",
        message_id: "root",
        span: &span,
        diagnostics: &mut diagnostics,
    };
    let resolved = resolve_pattern_for_target(&pattern, &mut ctx);
    assert!(!resolved.elements.is_empty());

    let codes: Vec<WarningCode> = diagnostics.iter().map(|d| d.code).collect();
    assert!(codes.contains(&WarningCode::UnresolvedMessageReference));
    assert!(codes.contains(&WarningCode::UnresolvedTermReference));
    assert!(codes.contains(&WarningCode::ParameterizedTermReference));
    assert!(codes.contains(&WarningCode::CyclicReference));
    assert!(codes.contains(&WarningCode::UnsupportedMarkup));
}

// ============================================================================
// lock.rs
// ============================================================================

#[tokio::test]
async fn lock_acquire_contention_async_and_errors() {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("my-project");
    std::fs::create_dir_all(&project).unwrap();
    let lock_dir = dir.path().join("locks");

    // Default lock dir helpers
    let default_path = lock_file_path_for(&project);
    assert!(default_path.to_string_lossy().ends_with(".lock"));

    let lock = ProjectBuildLock::acquire(&project, |_| {}).unwrap();
    assert!(lock.lock_path().exists());
    assert!(ProjectBuildLock::try_acquire(&project).unwrap().is_none());
    drop(lock);

    let async_lock = ProjectBuildLock::acquire_async(project.clone(), |_| {})
        .await
        .unwrap();
    drop(async_lock);

    // Contention in explicit lock_dir triggers `on_waiting` callback.
    let first = ProjectBuildLock::try_acquire_in(&lock_dir, &project)
        .unwrap()
        .expect("acquired first");
    let lock_dir_bg = lock_dir.clone();
    let project_bg = project.clone();
    let waited = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waited_bg = waited.clone();

    let handle = std::thread::spawn(move || {
        let _second = ProjectBuildLock::acquire_in(&lock_dir_bg, &project_bg, |_| {
            waited_bg.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .unwrap();
    });

    while !waited.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    drop(first);
    handle.join().unwrap();
    assert!(waited.load(std::sync::atomic::Ordering::SeqCst));

    // Error: lock_dir is an existing regular file.
    let file_as_dir = dir.path().join("not-a-dir");
    std::fs::write(&file_as_dir, "x").unwrap();
    assert!(ProjectBuildLock::try_acquire_in(&file_as_dir, &project).is_err());

    // Error: target lock file path is a directory.
    let canon = project.canonicalize().unwrap();
    let expected_lock = lock_file_path_in(&lock_dir, &canon);
    let _ = std::fs::remove_file(&expected_lock);
    std::fs::create_dir_all(&expected_lock).unwrap();
    assert!(ProjectBuildLock::try_acquire_in(&lock_dir, &project).is_err());

    // Non-existent project root hits `std::path::absolute` fallback in `canonical_project_root`.
    let nonexist = dir.path().join("does-not-exist-yet");
    let nonexist_lock = lock_file_path_for(&nonexist);
    assert!(nonexist_lock.to_string_lossy().ends_with(".lock"));

    // Long slug truncation (> 32 chars) and root fallback.
    let long_name = lock_file_path_in(
        &lock_dir,
        Path::new("/tmp/a_very_long_project_name_that_exceeds_thirty_two_characters_easily"),
    );
    assert!(long_name.file_name().unwrap().to_str().unwrap().len() < 80);

    let root_slug = lock_file_path_in(&lock_dir, Path::new("/"));
    assert!(
        root_slug
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("project-")
    );
}

// ============================================================================
// parser/fluent.rs
// ============================================================================

#[test]
fn parser_fluent_edge_cases() {
    let src = "\
### Resource comment

## Group comment

# Standalone comment
num-lit = Count is { 42 }
nested-placeable = { { $x } }
nested-select = { { $n ->
    [one] a
   *[other] b
} }
dup = First
dup = Second
-brand = Polyglot
    .short = PG
";
    let parsed = polyglot_lib::parser::parse_ftl(src, Path::new("en.ftl"), "en");
    assert!(parsed.messages.contains_key("num-lit"));
    assert!(parsed.messages.contains_key("nested-placeable"));
    assert!(parsed.messages.contains_key("nested-select"));
    assert_eq!(parsed.duplicate_messages.len(), 1);
    assert!(parsed.terms["brand"].attributes.contains_key("short"));

    // Syntax error recovery and junk entries
    let broken = "valid = Hello\ninvalid key = oops\nbroken = { $unclosed\nstill-valid = World\n";
    let parsed_broken = polyglot_lib::parser::parse_ftl(broken, Path::new("broken.ftl"), "en");
    assert!(parsed_broken.messages.contains_key("valid"));
    assert!(
        parsed_broken
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::SyntaxError)
    );

    // Rich FTL expressions: term attr, message attr, function with named & positional args, string literal
    let rich = "\
-brand = Polyglot
    .short = PG
base = Base
    .label = Label
ref-term-attr = { -brand.short ->
    [PG] { -brand(case: \"nominative\", count: 2) }
   *[other] { -brand }
}
ref-msg-attr = { base.label }
fn-args = { NUMBER($n, \"lit\", minimumFractionDigits: 2) }
str-lit = { \"hello\" }
sel-num = { 1 ->
    [1] One
   *[other] Other
}
";
    let parsed_rich = polyglot_lib::parser::parse_ftl(rich, Path::new("rich.ftl"), "en");
    assert!(parsed_rich.messages.contains_key("ref-term-attr"));
    assert!(parsed_rich.messages.contains_key("ref-msg-attr"));
    assert!(parsed_rich.messages.contains_key("fn-args"));
    assert!(parsed_rich.messages.contains_key("str-lit"));
    assert!(parsed_rich.messages.contains_key("sel-num"));
}

// ============================================================================
// parser/delete.rs
// ============================================================================

#[test]
fn parser_delete_mf2_fluent_and_project_files() {
    // MF2 edge cases: multiline comments, group comments, invalid lines, blank line inside block
    let mf2 = "\
## Section
# line 1
# line 2
target =
    line a

    line b

-not-a-key = ignored
= empty-key
123 = bad-start
bad!key = bad-char
keep = Hello
";
    let (updated, count) = delete_message_from_source(mf2, "target", SourceFormat::IcuV2);
    assert_eq!(count, 1);
    assert!(!updated.contains("line a"));
    assert!(updated.contains("keep = Hello"));

    let (unchanged, zero) = delete_message_from_source(mf2, "nonexistent", SourceFormat::IcuV2);
    assert_eq!(zero, 0);
    assert_eq!(unchanged, mf2);

    // delete_message_from_project_files
    let dir = TempDir::new().unwrap();
    let f1 = dir.path().join("a.mf2");
    let f2 = dir.path().join("b.mf2");
    let missing = dir.path().join("does-not-exist.mf2");
    std::fs::write(&f1, "a = 1\nb = 2\n").unwrap();
    std::fs::write(&f2, "c = 3\n").unwrap();

    let removed =
        delete_message_from_project_files(&[missing, f1.clone(), f2], "a", SourceFormat::IcuV2)
            .unwrap();
    assert_eq!(removed, 1);
    assert!(!std::fs::read_to_string(&f1).unwrap().contains("a = 1"));

    // Invalid UTF-8 file triggers IO read error in `delete_message_from_project_files`.
    let bad_utf8 = dir.path().join("bad_utf8.mf2");
    std::fs::write(&bad_utf8, [0xff, 0xfe]).unwrap();
    assert!(delete_message_from_project_files(&[bad_utf8], "a", SourceFormat::IcuV2).is_err());
}

// ============================================================================
// parser/format.rs
// ============================================================================

#[test]
fn parser_format_edge_cases_and_project_files() {
    assert_eq!(
        format_source_str("   \n\n", SourceFormat::IcuV2).unwrap(),
        ""
    );

    // Exercise all comment transition flush paths and empty comment lines.
    let complex_mf2 = "\
# standalone before resource
###
### Resource header

## Group A
### Resource after group
# msg comment before group
## Group B
#
# standalone before blank

### Resource before msg
# attached comment
## Group after resource
# attached to entry
entry = first line
    second line

    third line

";
    let formatted = format_mf2_source(complex_mf2).unwrap();
    assert!(formatted.contains("### Resource header"));
    assert!(formatted.contains("## Group B"));
    assert!(formatted.contains("entry =\n    first line\n    second line\n\n    third line\n"));

    // Invalid MF2 key lines
    assert!(format_mf2_source("   indented = bad\n").is_err());
    assert!(format_mf2_source("123 = bad\n").is_err());
    assert!(format_mf2_source("= bad\n").is_err());

    // format_project_files: 1 already formatted, 1 needs formatting, 1 syntax error (skipped)
    let dir = TempDir::new().unwrap();
    let en_dir = dir.path().join("locales/en");
    std::fs::create_dir_all(&en_dir).unwrap();
    std::fs::write(en_dir.join("ok.mf2"), "a = Hello\n").unwrap();
    std::fs::write(en_dir.join("messy.mf2"), "b   =   World   \n\n\n").unwrap();
    std::fs::write(en_dir.join("broken.mf2"), "123 = invalid\n").unwrap();

    let cfg = PolyglotConfig::default_sample_with_format("Fmt", SourceFormat::IcuV2);
    let report = format_project_files(dir.path(), &cfg).unwrap();
    assert_eq!(report.checked_files, 3);
    assert_eq!(report.formatted_files.len(), 1);
    assert_eq!(report.skipped_files.len(), 1);

    // Non-UTF-8 file triggers IO read error in `format_project_files`.
    std::fs::write(en_dir.join("bad_utf8.mf2"), [0xff, 0xfe]).unwrap();
    assert!(format_project_files(dir.path(), &cfg).is_err());
}

// ============================================================================
// parser/icu_mf2.rs
// ============================================================================

#[test]
fn parser_icu_mf2_features_and_all_diagnostic_codes() {
    let parser = parser_for(SourceFormat::IcuV2);
    assert_eq!(parser.format(), SourceFormat::IcuV2);

    let rich = "\n   indented_orphan = bad
### Top resource comment
# comment immediately after resource comment
a = Hello {#br/} {:now} {42 :number min=1 label=|ok| ref=$x}
## Group comment ignored
### Resource before entry
b =
    .local $n = {42}
    .local $s = {|hi|}
    .local $f = {$x :number}
    {{{$n} {$s} {$f}}}

c =
    line1


    line2

123 = bad_key
= empty_key
### Trailing resource comment
";
    let parsed = parser.parse_file(rich, Path::new("rich.mf2"), "en");
    assert!(parsed.messages.contains_key("a"));
    assert!(parsed.messages.contains_key("b"));
    assert!(parsed.messages.contains_key("c"));
    assert!(parsed.resource_comments.len() >= 2);
    assert!(parsed.diagnostics.len() >= 3);

    // Trigger as many MF2 syntax/data-model diagnostic codes as possible.
    let bad_bodies: &[(&str, &str)] = &[
        ("c1", "hi \0 there"),
        ("c2", "unescaped } brace"),
        ("c3", "bad \\x escape"),
        ("c4", "unclosed {$x"),
        ("c5", "empty {}"),
        ("c6", "unexpected {@}"),
        ("c7", "{1:number}"),
        ("c8", "{:}"),
        ("c9", "{$x :number opt 1}"),
        ("c10", "{$x :number opt=}"),
        ("c11", "{$x @attr=$v}"),
        ("c12", "{|unclosed}"),
        ("c13", ".unknown {$x} {{hi}}"),
        ("c14", ".input $x {{hi}}"),
        ("c15", ".input {1} {{hi}}"),
        ("c16", ".local x = {1} {{hi}}"),
        ("c17", ".input {$x :number} hi"),
        ("c18", ".input {$x :number} {{hi}} extra"),
        ("c19", ".input {$x :number} {{unclosed"),
        ("c20", ".input {$x :number} .match\n* {{hi}}"),
        ("c21", ".input {$x :number} .match $x"),
        ("c22", ".input {$x :number} .match $x\n{{hi}}"),
        ("c23", ".input {$x :number} .match $x\n* hi"),
        ("c24", ".local $x = {#b} {{hi}}"),
        ("c25", "{@attr}"),
        (
            "c101",
            ".input {$x :number} .match $x\na b {{hi}}\n* {{ok}}",
        ),
        ("c102", ".input {$x :number} .match $x\none {{hi}}"),
        ("c103", ".match $x\n* {{hi}}"),
        ("c104", ".input {$x :number}\n.input {$x :number}\n{{hi}}"),
        ("c105", ".local $x = {$x}\n{{hi}}"),
        ("c106", "{$x :number a=1 a=2}"),
        (
            "c107",
            ".input {$x :number} .match $x\none {{a}}\none {{b}}\n* {{c}}",
        ),
    ];

    let mut combined = String::new();
    for (id, body) in bad_bodies {
        combined.push_str(id);
        combined.push_str(" =\n");
        for line in body.lines() {
            combined.push_str("    ");
            combined.push_str(line);
            combined.push('\n');
        }
        combined.push('\n');
    }
    let diag_res = parser.parse_file(&combined, Path::new("errors.mf2"), "en");
    assert!(diag_res.diagnostics.len() >= 20);
}

// ============================================================================
// config.rs
// ============================================================================

#[tokio::test]
async fn config_formats_drafts_and_workspaces() {
    assert!(!SourceFormat::IcuV2.display_name().is_empty());

    for &fmt in TargetFormat::ALL {
        assert!(!fmt.display_name().is_empty());
        assert!(!fmt.default_id().is_empty());
        assert!(!fmt.default_output().as_os_str().is_empty());
        assert_eq!(fmt.is_native_fluent(), fmt == TargetFormat::Fluent);
        assert_eq!(fmt.is_native_mf2(), fmt == TargetFormat::IcuV2);
        assert_eq!(
            fmt.is_importable(),
            !matches!(fmt, TargetFormat::RustKeys | TargetFormat::Documents)
        );
        assert_eq!(
            fmt.supports_inline_markup(),
            matches!(fmt, TargetFormat::IcuV2 | TargetFormat::NextIntl)
        );
    }
    assert!(TargetFormat::NextIntl.supports_inline_markup());
    assert!(TargetFormat::IcuV2.supports_inline_markup());
    assert!(!TargetFormat::Csv.supports_inline_markup());

    assert!(PolyglotConfig::from_toml_str("not valid toml [", Path::new("p.toml")).is_err());

    // normalize_and_validate error branches
    let mut bad_ver = PolyglotConfig::default_sample("App");
    bad_ver.version = 2;
    assert!(bad_ver.normalize_and_validate().is_err());

    let mut bad_name = PolyglotConfig::default_sample("   ");
    assert!(bad_name.normalize_and_validate().is_err());

    let mut bad_tid = PolyglotConfig::default_sample("App");
    bad_tid.targets[0].id = "   ".to_string();
    assert!(bad_tid.normalize_and_validate().is_err());

    // Draft conversions & errors
    let sample = PolyglotConfig::default_sample("App");
    let draft = PolyglotConfigDraft::from(&sample);
    assert!(draft.is_complete());
    assert!(PolyglotConfigDraft::from_toml_str("bad [", Path::new("d.toml")).is_err());
    assert!(PolyglotConfigDraft::load(Path::new("/nonexistent/polyglot.toml")).is_err());

    let mut no_locale = PolyglotConfigDraft::new_blank("App");
    no_locale.project.source_format = Some(SourceFormat::IcuV2);
    no_locale.project.source_locale = Some("   ".to_string());
    assert!(no_locale.try_into_config().is_err());

    // load_async (ok + err)
    let dir = TempDir::new().unwrap();
    let cfg_path = scaffold_empty_project(dir.path().join("my_app").as_path(), None).unwrap();
    assert!(cfg_path.exists());
    let loaded = PolyglotConfig::load_async(&cfg_path).await.unwrap();
    assert_eq!(loaded.project.name, "my_app");
    assert!(
        PolyglotConfig::load_async(&dir.path().join("nope.toml"))
            .await
            .is_err()
    );

    // scaffold_empty_project IO errors (path is a file; polyglot.toml is a directory)
    let blocking_file = dir.path().join("blocker");
    std::fs::write(&blocking_file, "x").unwrap();
    assert!(scaffold_empty_project(&blocking_file, Some("X")).is_err());

    let toml_is_dir = dir.path().join("toml_is_dir");
    std::fs::create_dir_all(toml_is_dir.join("polyglot.toml")).unwrap();
    assert!(scaffold_empty_project(&toml_is_dir, Some("   ")).is_err());

    // resolve_config_path bare filename
    let (root, cfg_p) = resolve_config_path(Path::new("polyglot.toml"));
    assert_eq!(root, PathBuf::from("."));
    assert_eq!(cfg_p, PathBuf::from("polyglot.toml"));
}

#[test]
fn config_workspace_validation_and_manifest_loading() {
    let dir = TempDir::new().unwrap();
    let member_a = dir.path().join("app-a");
    scaffold_empty_project(&member_a, Some("AppA")).unwrap();

    // WorkspaceConfig::from_toml_str & validate error branches
    assert!(WorkspaceConfig::from_toml_str("bad [", Path::new("w.toml")).is_err());
    assert!(
        WorkspaceConfig::from_toml_str(
            "[workspace]\nmembers = [\"a\"]\n[project]\nname = \"x\"\n",
            Path::new("w.toml")
        )
        .is_err()
    );
    assert!(WorkspaceConfig::from_toml_str("[workspace]\n", Path::new("w.toml")).is_err());

    let bad_ws_ver = WorkspaceConfig {
        version: 9,
        workspace: WorkspaceTable {
            name: None,
            glossaries_dir: None,
            members: vec![PathBuf::from("app-a")],
        },
    };
    assert!(bad_ws_ver.validate().is_err());

    let empty_member_ws = WorkspaceConfig {
        version: 1,
        workspace: WorkspaceTable {
            name: None,
            glossaries_dir: None,
            members: vec![PathBuf::from("   ")],
        },
    };
    assert!(empty_member_ws.validate().is_err());

    // Valid unnamed workspace with absolute member path
    let ws = WorkspaceConfig {
        version: 1,
        workspace: WorkspaceTable {
            name: None,
            glossaries_dir: None,
            members: vec![member_a.clone()],
        },
    };
    let ws_toml = ws.to_toml_string().unwrap();
    let ws_path = dir.path().join("polyglot.toml");
    std::fs::write(&ws_path, &ws_toml).unwrap();

    let resolved = WorkspaceConfig::load_and_resolve(dir.path()).unwrap();
    assert_eq!(resolved.member_configs.len(), 1);
    assert!(!resolved.name.is_empty());

    assert!(WorkspaceConfig::load_and_resolve(&dir.path().join("missing.toml")).is_err());

    // PolyglotManifest::load for single project & invalid TOML
    assert!(matches!(
        PolyglotManifest::load(&member_a).unwrap(),
        PolyglotManifest::Project(_)
    ));
    let bad_manifest = dir.path().join("bad.toml");
    std::fs::write(&bad_manifest, "broken [").unwrap();
    assert!(PolyglotManifest::load(&bad_manifest).is_err());

    // Missing member, self-reference, duplicate member, bad member TOML
    let check_ws_err = |members: &str| {
        let p = dir.path().join("ws_err.toml");
        std::fs::write(&p, format!("[workspace]\nmembers = [{members}]\n")).unwrap();
        assert!(WorkspaceConfig::load_and_resolve(&p).is_err());
    };
    check_ws_err("\"missing-dir\"");
    check_ws_err("\".\"");
    check_ws_err("\"app-a\", \"app-a\"");

    let bad_member = dir.path().join("bad-member");
    std::fs::create_dir_all(&bad_member).unwrap();
    std::fs::write(bad_member.join("polyglot.toml"), "invalid [").unwrap();
    check_ws_err("\"bad-member\"");

    let bad_utf8_member = dir.path().join("bad-utf8-member");
    std::fs::create_dir_all(&bad_utf8_member).unwrap();
    std::fs::write(bad_utf8_member.join("polyglot.toml"), [0xff, 0xfe]).unwrap();
    check_ws_err("\"bad-utf8-member\"");
}

// ============================================================================
// status.rs
// ============================================================================

#[test]
fn status_edge_cases_hashing_and_previews() {
    let mut matcher = ProtectedTermMatcher::new();
    matcher.insert("   ", true);
    assert!(matcher.is_empty());
    matcher.insert("Polyglot", true);
    assert!(!matcher.is_exact_match("   "));
    assert!(matcher.is_exact_match("Polyglot"));

    let span = SpanInfo::default();
    assert!(
        LocaleItemState::Translated {
            hash: 1,
            span: span.clone(),
            identical: false,
        }
        .span()
        .is_some()
    );
    assert!(
        LocaleItemState::Protected {
            hash: 1,
            span: span.clone()
        }
        .span()
        .is_some()
    );
    assert!(
        LocaleItemState::Untranslated {
            hash: 1,
            span: span.clone()
        }
        .span()
        .is_some()
    );
    assert!(LocaleItemState::Missing.span().is_none());

    let empty_loc = LocaleStatusSummary {
        locale: "es".to_string(),
        is_source: false,
        total_source_keys: 0,
        translated_count: 0,
        protected_count: 0,
        untranslated_count: 0,
        stale_count: 0,
        missing_count: 0,
        duplicate_count: 0,
        extra_count: 0,
        missing_keys: Vec::new(),
        untranslated_keys: Vec::new(),
        stale_keys: Vec::new(),
        duplicate_keys: Vec::new(),
        extra_keys: Vec::new(),
    };
    assert_eq!(empty_loc.completion_percent(), 100);

    let empty_summary = ProjectStatusSummary::default();
    assert_eq!(empty_summary.overall_completion_percent(), None);

    let sync_stats = SyncKeysStats {
        missing_keys: 2,
        extra_keys: 3,
        locales: 1,
    };
    assert_eq!(sync_stats.total_changes(), 5);

    // Rich catalog with empty target value, protected term, and target duplicate keys.
    let cfg = PolyglotConfig::default_sample_with_format("StatusTest", SourceFormat::IcuV2);
    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("en.mf2"),
            "brand = Polyglot\nempty_src = {{}}\nblank_src = {{   }}\nmissing_in_es = Hi\n"
                .to_string(),
        )],
    );
    raw.insert(
        "es".to_string(),
        vec![(
            PathBuf::from("es.mf2"),
            "brand = Polyglot\nbrand = Polyglot\nempty_src = {{}}\nblank_src = {{   }}\n"
                .to_string(),
        )],
    );
    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let summary = compute_project_status_with_protected(&catalog, &matcher);
    let brand_item = summary.items.iter().find(|i| i.key == "brand").unwrap();
    assert_eq!(brand_item.protected_count(), 1);
    assert_eq!(brand_item.duplicate_count(), 1);
    assert!(brand_item.has_issues());

    let missing_item = summary
        .items
        .iter()
        .find(|i| i.key == "missing_in_es")
        .unwrap();
    assert_eq!(missing_item.missing_count(), 1);
    assert_eq!(missing_item.untranslated_count(), 0);

    // Exercise hash_pattern and preview_pattern across all IR variants.
    let mut named_args = IndexMap::new();
    named_args.insert("a".to_string(), InlineExpr::NumberLiteral("7".to_string()));
    named_args.insert(
        "b".to_string(),
        InlineExpr::MessageRef {
            id: "m".to_string(),
            attribute: Some("attr".to_string()),
        },
    );
    named_args.insert(
        "c".to_string(),
        InlineExpr::MessageRef {
            id: "m2".to_string(),
            attribute: None,
        },
    );
    named_args.insert(
        "d".to_string(),
        InlineExpr::TermRef {
            id: "t".to_string(),
            attribute: Some("a".to_string()),
            named_args: IndexMap::new(),
        },
    );
    named_args.insert(
        "e".to_string(),
        InlineExpr::TermRef {
            id: "t2".to_string(),
            attribute: None,
            named_args: IndexMap::new(),
        },
    );
    let complex_pat = Pattern {
        elements: vec![
            PatternElement::Text("   ".to_string()),
            PatternElement::NumberLiteral("42".to_string()),
            PatternElement::FunctionCall {
                name: "NOW".to_string(),
                positional: Vec::new(),
                named: named_args,
            },
            PatternElement::MessageRef {
                id: "m".to_string(),
                attribute: Some("sub".to_string()),
            },
            PatternElement::TermRef {
                id: "t".to_string(),
                attribute: Some("short".to_string()),
                named_args: IndexMap::new(),
            },
            PatternElement::Markup {
                name: "br".to_string(),
                kind: MarkupKind::Standalone,
                options: IndexMap::new(),
            },
        ],
    };
    let h = hash_pattern(&complex_pat);
    assert_ne!(h, 0);
    let short_prev = preview_pattern(&complex_pat, 10);
    assert!(short_prev.ends_with('…'));
    let full_prev = preview_pattern(&complex_pat, 200);
    assert!(full_prev.contains("<br/>"));
    assert!(full_prev.contains("{NOW()}"));
    assert!(full_prev.contains("{m.sub}"));
    assert!(full_prev.contains("{-t.short}"));

    // Select with >3 variants and MultiSelect with >2 variants exercise truncation ellipsis in preview_pattern.
    let many_sel = Pattern {
        elements: vec![
            PatternElement::Select {
                selector: InlineExpr::Variable("n".to_string()),
                variants: ["zero", "one", "two", "other"]
                    .iter()
                    .map(|k| SelectVariant {
                        key: VariantKey::Identifier((*k).to_string()),
                        is_default: *k == "other",
                        pattern: text_pat(k),
                    })
                    .collect(),
            },
            PatternElement::MultiSelect {
                selectors: vec![InlineExpr::Variable("a".to_string())],
                variants: ["x", "y", "*"]
                    .iter()
                    .map(|k| MatchVariant {
                        keys: vec![VariantKey::Identifier((*k).to_string())],
                        is_default: *k == "*",
                        pattern: text_pat(k),
                    })
                    .collect(),
            },
        ],
    };
    let many_prev = preview_pattern(&many_sel, 200);
    assert!(many_prev.contains('…'));
}

// ============================================================================
// preview.rs
// ============================================================================

#[test]
fn preview_variable_inference_and_rendering() {
    // Build a resource with rich patterns covering all AST nodes and variable name heuristics.
    let mut en = LocaleResource::new(lang("en"), SourceFormat::IcuV2);
    let mut sub = msg_entry(
        "sub",
        Some(Pattern {
            elements: vec![
                PatternElement::Variable("year".to_string()),
                PatternElement::Text(" ".to_string()),
                PatternElement::MessageRef {
                    id: "sub".to_string(),
                    attribute: None,
                },
            ],
        }),
    );
    sub.attributes.insert(
        "attr".to_string(),
        Pattern {
            elements: vec![PatternElement::Variable("percent".to_string())],
        },
    );
    en.messages.insert("sub".to_string(), sub);

    let mut term = TermEntry {
        id: "t".to_string(),
        comment: None,
        value: Pattern {
            elements: vec![
                PatternElement::Variable("case".to_string()),
                PatternElement::TermRef {
                    id: "t".to_string(),
                    attribute: None,
                    named_args: IndexMap::new(),
                },
            ],
        },
        attributes: IndexMap::new(),
        span: SpanInfo::default(),
    };
    term.attributes.insert("short".to_string(), text_pat("T"));
    en.terms.insert("t".to_string(), term);

    let mut fn_named = IndexMap::new();
    fn_named.insert(
        "opt".to_string(),
        InlineExpr::Variable("opt_var".to_string()),
    );
    let mut markup_opts = IndexMap::new();
    markup_opts.insert("href".to_string(), InlineExpr::Variable("url".to_string()));
    let mut term_args = IndexMap::new();
    term_args.insert(
        "case".to_string(),
        InlineExpr::Variable("provider".to_string()),
    );

    let complex = Pattern {
        elements: vec![
            PatternElement::StringLiteral("lit".to_string()),
            PatternElement::FunctionCall {
                name: ":number".to_string(),
                positional: vec![
                    InlineExpr::StringLiteral("5".to_string()),
                    InlineExpr::Variable("pct".to_string()),
                    InlineExpr::Variable("year".to_string()),
                ],
                named: fn_named,
            },
            PatternElement::FunctionCall {
                name: ":time".to_string(),
                positional: vec![InlineExpr::Variable("t_only".to_string())],
                named: IndexMap::new(),
            },
            PatternElement::FunctionCall {
                name: ":datetime".to_string(),
                positional: vec![InlineExpr::Variable("dt".to_string())],
                named: IndexMap::new(),
            },
            PatternElement::FunctionCall {
                name: "EMPTY".to_string(),
                positional: Vec::new(),
                named: IndexMap::new(),
            },
            PatternElement::MessageRef {
                id: "sub".to_string(),
                attribute: Some("attr".to_string()),
            },
            PatternElement::MessageRef {
                id: "missing".to_string(),
                attribute: None,
            },
            PatternElement::TermRef {
                id: "t".to_string(),
                attribute: None,
                named_args: term_args.clone(),
            },
            PatternElement::TermRef {
                id: "t".to_string(),
                attribute: Some("short".to_string()),
                named_args: IndexMap::new(),
            },
            PatternElement::TermRef {
                id: "missing_term".to_string(),
                attribute: None,
                named_args: IndexMap::new(),
            },
            PatternElement::Markup {
                name: "a".to_string(),
                kind: MarkupKind::Open,
                options: markup_opts,
            },
            PatternElement::Markup {
                name: "br".to_string(),
                kind: MarkupKind::Standalone,
                options: IndexMap::new(),
            },
            PatternElement::Markup {
                name: "a".to_string(),
                kind: MarkupKind::Close,
                options: IndexMap::new(),
            },
            PatternElement::Select {
                selector: InlineExpr::MessageRef {
                    id: "sub".to_string(),
                    attribute: None,
                },
                variants: vec![
                    SelectVariant {
                        key: VariantKey::Number("2026".to_string()),
                        is_default: false,
                        pattern: text_pat("exact"),
                    },
                    SelectVariant {
                        key: VariantKey::Identifier("other".to_string()),
                        is_default: true,
                        pattern: text_pat("fallback"),
                    },
                ],
            },
            PatternElement::Select {
                selector: InlineExpr::TermRef {
                    id: "t".to_string(),
                    attribute: None,
                    named_args: term_args,
                },
                variants: vec![SelectVariant {
                    key: VariantKey::Number("1".to_string()),
                    is_default: false,
                    pattern: text_pat("one"),
                }],
            },
            PatternElement::MultiSelect {
                selectors: vec![
                    InlineExpr::Variable("gender".to_string()),
                    InlineExpr::Variable("n".to_string()),
                ],
                variants: vec![
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("female".to_string()),
                            VariantKey::Number("1".to_string()),
                        ],
                        is_default: false,
                        pattern: text_pat("she 1"),
                    },
                    MatchVariant {
                        keys: vec![
                            VariantKey::Identifier("*".to_string()),
                            VariantKey::Identifier("*".to_string()),
                        ],
                        is_default: true,
                        pattern: text_pat("default"),
                    },
                ],
            },
        ],
    };
    en.messages.insert(
        "complex".to_string(),
        msg_entry("complex", Some(complex.clone())),
    );

    let specs = inspect_pattern_variables(&complex, &en);
    assert!(
        specs
            .iter()
            .any(|s| s.name == "pct" && s.default_value == "75")
    );
    assert!(
        specs
            .iter()
            .any(|s| s.name == "year" && s.default_value == "2026")
    );
    assert!(
        specs
            .iter()
            .any(|s| s.name == "t_only" && s.default_value == "14:30")
    );
    assert!(
        specs
            .iter()
            .any(|s| s.name == "dt" && s.default_value == "2026-01-15")
    );
    assert!(
        specs
            .iter()
            .any(|s| s.name == "gender" && s.variant_hints == vec!["female"])
    );

    // Render with partial values to exercise missing-var fallback, exact numeric, float match, etc.
    let mut vals = BTreeMap::new();
    vals.insert("gender".to_string(), "female".to_string());
    vals.insert("n".to_string(), "1.0".to_string());
    let rendered = render_message_key(&en, "complex", &vals).unwrap();
    assert!(rendered.contains("{EMPTY()}"));
    assert!(rendered.contains("{missing}"));
    assert!(rendered.contains("{-missing_term}"));
    assert!(rendered.contains("<a><br/></a>"));
    assert!(rendered.contains("she 1"));

    // Exercise all name-based default heuristics in `infer_default_from_name`.
    let names = [
        "percent",
        "year",
        "item_count",
        "locale",
        "user",
        "project",
        "target",
        "file",
        "path",
        "dir",
        "ext",
        "key",
        "email",
        "url",
        "host",
        "version",
        "date",
        "time",
        "duration",
        "error",
        "location",
        "query",
        "default",
        "provider",
        "model",
        "custom_xyz",
    ];
    let pat_names = Pattern {
        elements: names
            .iter()
            .map(|n| PatternElement::Variable((*n).to_string()))
            .collect(),
    };
    let inferred = inspect_pattern_variables(&pat_names, &en);
    assert_eq!(inferred.len(), names.len());
    assert_eq!(inferred[0].kind, VariableKind::Number);
    assert_eq!(inferred[0].default_value, "75");
    assert_eq!(inferred[1].default_value, "2026");
    assert_eq!(inferred[2].default_value, "3");

    // build_message_preview with empty target pattern -> Untranslated
    let mut es = LocaleResource::new(lang("es"), SourceFormat::IcuV2);
    es.messages.insert(
        "complex".to_string(),
        msg_entry("complex", Some(text_pat("   "))),
    );
    let mut locales = IndexMap::new();
    locales.insert(lang("en"), en);
    locales.insert(lang("es"), es);
    let catalog = ProjectCatalog {
        source_format: SourceFormat::IcuV2,
        source_locale: lang("en"),
        locales,
        diagnostics: Vec::new(),
    };
    let snap = build_message_preview(&catalog, "complex").unwrap();
    assert_eq!(snap.locales[1].status, PreviewLocaleStatus::Untranslated);
    assert_eq!(snap.render_all(&snap.default_values()).len(), 2);

    // Exercise fallback to `first()` in Select & MultiSelect and 0-arg inline FunctionCall.
    let mut fallbacks = LocaleResource::new(lang("en"), SourceFormat::IcuV2);
    fallbacks.messages.insert(
        "fb".to_string(),
        msg_entry(
            "fb",
            Some(Pattern {
                elements: vec![
                    PatternElement::Select {
                        selector: InlineExpr::FunctionCall {
                            name: "NOARG".to_string(),
                            positional: Vec::new(),
                            named: IndexMap::new(),
                        },
                        variants: vec![SelectVariant {
                            key: VariantKey::Number("99".to_string()),
                            is_default: false,
                            pattern: text_pat("first-sel"),
                        }],
                    },
                    PatternElement::MultiSelect {
                        selectors: vec![InlineExpr::Variable("missing_v".to_string())],
                        variants: vec![MatchVariant {
                            keys: vec![VariantKey::Number("99".to_string())],
                            is_default: false,
                            pattern: text_pat("first-multi"),
                        }],
                    },
                ],
            }),
        ),
    );
    let fb_out = render_message_key(&fallbacks, "fb", &BTreeMap::new()).unwrap();
    assert_eq!(fb_out, "first-selfirst-multi");
}

// ============================================================================
// compiler.rs
// ============================================================================

#[tokio::test]
async fn compiler_scaffold_discover_compile_write_and_seed() {
    let dir = TempDir::new().unwrap();

    // 1. Scaffold MF2 project, including project_name = None and overwrite = true.
    let mf2_dir = dir.path().join("mf2_proj");
    let cfg_path = scaffold_sample_project(&mf2_dir, None, SourceFormat::IcuV2, false).unwrap();
    assert!(cfg_path.exists());
    scaffold_sample_project(&mf2_dir, Some("Demo"), SourceFormat::IcuV2, true).unwrap();

    // 2. Async load + compile (sync, async, protected, target filter ok & err).
    let cfg = PolyglotConfig::load(&cfg_path).unwrap();
    let async_cat = load_catalog_async(&mf2_dir, &cfg).await.unwrap();
    assert!(async_cat.locales.contains_key(&lang("en")));

    let filtered = compile_catalog(&cfg, &async_cat, Some("apple")).unwrap();
    assert_eq!(filtered.targets.len(), 1);
    assert!(compile_catalog(&cfg, &async_cat, Some("no-such-target")).is_err());

    let (_, _, sync_report) = compile_project(&mf2_dir, None).unwrap();
    assert!(!sync_report.is_failure(false));
    let expected_warnings = sync_report
        .catalog_diagnostics
        .iter()
        .chain(
            sync_report
                .targets
                .iter()
                .flat_map(|t| t.diagnostics.iter()),
        )
        .filter(|d| d.severity == polyglot_lib::Severity::Warning)
        .count();
    assert_eq!(sync_report.warning_count(), expected_warnings);

    let (_, _, async_report) = compile_project_async(&mf2_dir, Some("apple"))
        .await
        .unwrap();
    let (_, _, prot_report) = compile_project_async_with_protected(
        &mf2_dir,
        Some("apple"),
        &ProtectedTermMatcher::default(),
    )
    .await
    .unwrap();
    assert_eq!(async_report.targets.len(), 1);
    assert_eq!(prot_report.targets.len(), 1);

    // 3. write_build_outputs (sync & async) + resolve_output_file_path + unknown target skipped.
    let mut report_with_unknown = sync_report.clone();
    report_with_unknown.targets.push(TargetCompileResult {
        target_id: "ghost".to_string(),
        format: TargetFormat::Csv,
        files: Vec::new(),
        diagnostics: Vec::new(),
    });
    let written_sync = write_build_outputs(&mf2_dir, &cfg, &report_with_unknown).unwrap();
    assert!(!written_sync.is_empty());

    let written_async = write_build_outputs_async(&mf2_dir, &cfg, &report_with_unknown)
        .await
        .unwrap();
    assert_eq!(written_sync.len(), written_async.len());

    let dir_target = TargetConfig {
        id: "csv_dir".to_string(),
        format: TargetFormat::Csv,
        output: PathBuf::from("out/csv_dir"),
        plural_style: AndroidPluralStyle::default(),
        include_comments: true,
    };
    let cf = CompiledFile {
        relative_path: PathBuf::from("strings.csv"),
        content: String::new(),
    };
    assert!(resolve_output_file_path(&mf2_dir, &dir_target, &cf).ends_with("strings.csv"));

    // 4. discover_source_files: missing source_dir, single-file locale, invalid glob.
    let mut missing_src_cfg = cfg.clone();
    missing_src_cfg.project.source_dir = PathBuf::from("does-not-exist");
    let empty_disc = discover_source_files(&mf2_dir, &missing_src_cfg).unwrap();
    assert!(empty_disc.values().all(Vec::is_empty));

    let mut bad_glob_cfg = cfg.clone();
    bad_glob_cfg.project.include = vec!["[unclosed".to_string()];
    assert!(discover_source_files(&mf2_dir, &bad_glob_cfg).is_err());

    // 5. build_catalog_from_sources with an extra locale not in config (duplicate keys).
    let extra_cfg = PolyglotConfig::default_sample_with_format("ExtraLoc", SourceFormat::IcuV2);
    let mut raw = BTreeMap::new();
    raw.insert(
        "fr".to_string(),
        vec![
            (PathBuf::from("fr1.mf2"), "a = Un\na = UnBis\n".to_string()),
            (PathBuf::from("fr2.mf2"), "a = Deux\n".to_string()),
        ],
    );
    let extra_cat = build_catalog_from_sources(&extra_cfg, &raw).unwrap();
    assert!(extra_cat.locales.contains_key(&lang("fr")));
    assert!(!extra_cat.locales[&lang("fr")].duplicate_keys.is_empty());

    // 6. seed_target_locale_from_source: empty/same locale, empty source, single-file source, dir source.
    assert!(
        seed_target_locale_from_source(&mf2_dir, &cfg, "")
            .unwrap()
            .is_empty()
    );
    assert!(
        seed_target_locale_from_source(&mf2_dir, &cfg, "en")
            .unwrap()
            .is_empty()
    );

    let seeded_fr = seed_target_locale_from_source(&mf2_dir, &cfg, "fr").unwrap();
    assert_eq!(seeded_fr.len(), 1);
    // Second call skips existing files.
    assert!(
        seed_target_locale_from_source(&mf2_dir, &cfg, "fr")
            .unwrap()
            .is_empty()
    );

    // Single-file source (`locales/en.mf2`)
    let single_dir = dir.path().join("single_file_proj");
    std::fs::create_dir_all(single_dir.join("locales")).unwrap();
    std::fs::write(single_dir.join("locales/en.mf2"), "hi = Hello\n").unwrap();
    let seeded_de = seed_target_locale_from_source(&single_dir, &cfg, "de").unwrap();
    assert_eq!(seeded_de.len(), 1);
    assert!(single_dir.join("locales/de.mf2").exists());

    // Empty source locale creates empty target directory.
    let empty_proj = dir.path().join("empty_proj");
    std::fs::create_dir_all(empty_proj.join("locales")).unwrap();
    let seeded_it = seed_target_locale_from_source(&empty_proj, &cfg, "it").unwrap();
    assert!(seeded_it.is_empty());
    assert!(empty_proj.join("locales/it").is_dir());

    // 7. IO error paths in load_catalog_async, atomic_write_sync/async, scaffold, and seed.
    let bad_utf8_proj = dir.path().join("bad_utf8_proj");
    std::fs::create_dir_all(bad_utf8_proj.join("locales/en")).unwrap();
    std::fs::write(bad_utf8_proj.join("locales/en/main.mf2"), [0xff, 0xfe]).unwrap();
    assert!(load_catalog_async(&bad_utf8_proj, &cfg).await.is_err());
    assert!(seed_target_locale_from_source(&bad_utf8_proj, &cfg, "fr").is_err());

    // Make rename fail in write_build_outputs (sync & async) by placing a non-empty dir at dest.
    let fail_out_dir = dir.path().join("fail_write");
    let dest_dir = fail_out_dir.join("build/export/strings.csv");
    std::fs::create_dir_all(dest_dir.join("nonempty")).unwrap();
    let csv_only_report = compile_catalog(&cfg, &async_cat, Some("csv")).unwrap();
    assert!(write_build_outputs(&fail_out_dir, &cfg, &csv_only_report).is_err());
    assert!(
        write_build_outputs_async(&fail_out_dir, &cfg, &csv_only_report)
            .await
            .is_err()
    );

    // scaffold_sample_project IO error when target path is a regular file.
    let blocker = dir.path().join("scaffold_blocker");
    std::fs::write(&blocker, "x").unwrap();
    assert!(scaffold_sample_project(&blocker, None, SourceFormat::IcuV2, true).is_err());
}

#[test]
fn build_report_warning_and_failure_flags() {
    let report = BuildReport {
        project_name: "Test".to_string(),
        source_locale: "en".to_string(),
        locales: vec!["en".to_string()],
        catalog_diagnostics: vec![CompilerDiagnostic::warning(
            WarningCode::UnsupportedComment,
            "warn",
        )],
        targets: Vec::new(),
        status: ProjectStatusSummary::default(),
    };
    assert_eq!(report.warning_count(), 1);
    assert!(!report.is_failure(false));
    assert!(report.is_failure(true));
}

#[test]
fn preview_raw_value_and_inline_parse() {
    use polyglot_lib::{
        SourceFormat, build_message_preview, load_catalog, parse_single_message_for_preview,
        render_message_key,
    };

    // Valid MF2 single-line and multiline value-only parsing.
    let res_mf2 =
        parse_single_message_for_preview(SourceFormat::IcuV2, "fr", "greet", "Bonjour, {$name}!")
            .expect("valid mf2 value");
    let mut vals = std::collections::BTreeMap::new();
    vals.insert("name".to_string(), "Alex".to_string());
    assert_eq!(
        render_message_key(&res_mf2, "greet", &vals).as_deref(),
        Some("Bonjour, Alex!")
    );

    // Invalid MF2 syntax returns Err.
    assert!(
        parse_single_message_for_preview(SourceFormat::IcuV2, "fr", "greet", "{{{ broken").is_err()
    );

    // Valid MF2 multiline value parsing.
    let res_mf2_multi =
        parse_single_message_for_preview(SourceFormat::IcuV2, "en", "multi", "Line one\nLine two")
            .expect("valid mf2 multiline");
    assert!(render_message_key(&res_mf2_multi, "multi", &vals).is_some());

    // build_message_preview extracts value-only raw_value from disk files (without `key =`).
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("locales/en")).expect("mkdir en");
    std::fs::create_dir_all(root.join("locales/fr")).expect("mkdir fr");
    std::fs::write(
        root.join("polyglot.toml"),
        r#"[project]
name = "preview-raw"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )
    .expect("write toml");
    std::fs::write(
        root.join("locales/en/app.mf2"),
        "# Greeting comment\ngreet = Hello, {$name}!\n",
    )
    .expect("write en");
    std::fs::write(
        root.join("locales/fr/app.mf2"),
        "greet = Bonjour, {$name}!\n",
    )
    .expect("write fr");

    let cfg = PolyglotConfig::load(&root.join("polyglot.toml")).expect("load cfg");
    let cat = load_catalog(root, &cfg).expect("load cat");
    let mut snap = build_message_preview(&cat, "greet").expect("preview snap");
    assert_eq!(snap.source_format, SourceFormat::IcuV2);
    assert_eq!(
        snap.locales[0].raw_value.as_deref(),
        Some("Hello, {$name}!")
    );
    assert_eq!(
        snap.locales[1].raw_value.as_deref(),
        Some("Bonjour, {$name}!")
    );

    // Updating a locale resource and calling refresh_variables discovers newly added variables.
    let updated = parse_single_message_for_preview(
        SourceFormat::IcuV2,
        "en",
        "greet",
        "Hello, {$name} ({$role})!",
    )
    .expect("valid updated mf2");
    for (mid, msg) in updated.messages {
        snap.locales[0].resource.messages.insert(mid, msg);
    }
    snap.refresh_variables();
    let var_names: Vec<&str> = snap.variables.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(var_names, vec!["name", "role"]);

    // Single-message compiler check surfaces errors and target warnings without full compile.
    let err_check = polyglot_lib::check_single_message_for_preview(
        SourceFormat::IcuV2,
        "en",
        "en",
        "greet",
        "{{{ broken",
        None,
        None,
        &[],
    );
    assert!(err_check.has_error());
    assert!(err_check.resource.is_none());
    assert_eq!(
        err_check.diagnostic.as_ref().map(|d| d.severity),
        Some(polyglot_lib::Severity::Error)
    );

    let android_target = polyglot_lib::TargetConfig {
        id: "android".to_string(),
        format: polyglot_lib::TargetFormat::AndroidXml,
        output: std::path::PathBuf::from("build/android"),
        plural_style: polyglot_lib::AndroidPluralStyle::PluralsXml,
        include_comments: true,
    };
    let warn_check = polyglot_lib::check_single_message_for_preview(
        SourceFormat::IcuV2,
        "en",
        "en",
        "greet",
        ".input {$gender :string}\n.match $gender\nfemale {{Her}}\n* {{Their}}",
        None,
        None,
        &[android_target],
    );
    assert!(!warn_check.has_error());
    assert!(warn_check.resource.is_some());
    assert_eq!(
        warn_check.diagnostic.as_ref().map(|d| d.severity),
        Some(polyglot_lib::Severity::Warning)
    );

    // Ordered message keys, previous_message_key and next_message_key follow source-file definition order.
    assert_eq!(polyglot_lib::ordered_message_keys(&cat), vec!["greet"]);
    assert_eq!(polyglot_lib::previous_message_key(&cat, "greet"), None);
    assert_eq!(polyglot_lib::next_message_key(&cat, "greet"), None);

    // UTC timestamp and UUID helpers produce valid formatted strings.
    let ts = polyglot_lib::utc_now_rfc3339();
    assert!(ts.ends_with('Z') && ts.contains('T'), "unexpected ts: {ts}");
    let today = polyglot_lib::utc_today_date_string();
    assert_eq!(today.len(), 10);
    let cutoff = polyglot_lib::utc_date_days_ago(30);
    assert_eq!(cutoff.len(), 10);
    assert!(cutoff <= today);
    let u1 = polyglot_lib::new_uuid_v4();
    let u2 = polyglot_lib::new_uuid_v4();
    assert_eq!(u1.len(), 36);
    assert_ne!(u1, u2);
}

#[test]
fn terminology_and_protected_matchers_cover_sensitive_insensitive_and_extend() {
    let mut protected = polyglot_lib::ProtectedTermMatcher::new();
    assert!(protected.is_empty());
    protected.insert("Polyglot", true);
    protected.insert("api", false);
    assert!(!protected.is_empty());
    assert_eq!(protected.all_terms().len(), 2);
    assert!(protected.is_exact_match("Polyglot"));
    assert!(protected.is_exact_match("API"));
    assert!(!protected.is_exact_match("   "));

    let mut term_matcher = polyglot_lib::TerminologyIdenticalMatcher::new();
    assert!(term_matcher.is_empty());
    assert!(!term_matcher.is_exact_match("fr", "Services"));
    term_matcher.insert("", "Services", true);
    term_matcher.insert("fr", "   ", true);
    assert!(term_matcher.is_empty());
    term_matcher.insert("FR", "Services", true);
    term_matcher.insert("fr", "email", false);
    assert!(!term_matcher.is_empty());
    assert!(term_matcher.is_exact_match("fr", "Services"));
    assert!(!term_matcher.is_exact_match("fr", "services"));
    assert!(term_matcher.is_exact_match("fr", "EMAIL"));
    assert!(!term_matcher.is_exact_match("fr", "   "));
    assert!(!term_matcher.is_exact_match("de", "Services"));

    let mut other = polyglot_lib::TerminologyIdenticalMatcher::new();
    other.insert("de", "Dashboard", true);
    term_matcher.extend(other);
    assert!(term_matcher.is_exact_match("de", "Dashboard"));
}

#[test]
fn approved_identical_and_stale_matchers_cover_attribute_fallbacks() {
    let mut approved = polyglot_lib::ApprovedIdenticalMatcher::new();
    assert!(approved.is_empty());
    assert!(!approved.matches("fr", "nav-services", 42));
    approved.insert("FR", "nav-services", 42);
    assert!(!approved.is_empty());
    assert!(approved.matches("fr", "nav-services", 42));
    assert!(approved.matches("fr", "nav-services.label", 42));
    assert!(!approved.matches("fr", "nav-services", 99));
    assert!(!approved.matches("de", "nav-services", 42));

    let mut stale = polyglot_lib::StaleEntriesMatcher::new();
    assert!(stale.is_empty());
    assert!(!stale.contains("fr", "greeting"));
    stale.insert("FR", "greeting");
    assert!(!stale.is_empty());
    assert!(stale.contains("fr", "greeting"));
    assert!(stale.contains("fr", "greeting.title"));
    assert!(!stale.contains("fr", "other"));
    assert!(!stale.contains("de", "greeting"));
}
