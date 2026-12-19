//! Serializes [`LocaleResource`] and [`ProjectCatalog`] IR into Polyglot's native
//! ICU MessageFormat 2 (`.mf2`) or Project Fluent (`.ftl`) source files, preserving
//! resource comments and per-message translator comments.

use crate::config::{AndroidPluralStyle, SourceFormat, TargetConfig, TargetFormat};
use crate::diagnostics::CompilerDiagnostic;
use crate::emitters::common::{CompiledFile, FlattenedEntry, resolve_locale_entries};
use crate::emitters::fluent::serialize_locale_ftl;
use crate::emitters::icu::format_icu_v2_pattern;
use crate::ir::{LocaleResource, ProjectCatalog};
use indexmap::IndexMap;
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

/// Serializes a single [`LocaleResource`] into a Polyglot `.mf2` source file.
pub fn serialize_locale_mf2(
    resource: &LocaleResource,
    include_comments: bool,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let target = TargetConfig {
        id: "mf2_source".to_string(),
        format: TargetFormat::IcuV2,
        output: PathBuf::from("locales"),
        plural_style: AndroidPluralStyle::default(),
        include_comments,
    };
    let locale_str = resource.locale.to_string();
    let entries = resolve_locale_entries(resource, &target, ".", diagnostics);
    let mut out = String::new();

    if include_comments {
        for rc in &resource.resource_comments {
            for line in rc.lines() {
                if line.trim().is_empty() {
                    out.push_str("###\n");
                } else {
                    out.push_str(&format!("### {line}\n"));
                }
            }
            out.push('\n');
        }
    }

    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if include_comments
            && let Some(comment) = &entry.comment
            && !comment.trim().is_empty()
        {
            for line in comment.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    out.push_str("#\n");
                } else {
                    out.push_str(&format!("# {trimmed}\n"));
                }
            }
        }

        let formatted = format_mf2_entry(entry, &locale_str, &target, diagnostics);
        let safe_key = sanitize_mf2_key(&entry.key);
        write_mf2_message(&mut out, &safe_key, &formatted);
    }

    out
}

fn format_mf2_entry(
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let raw = format_icu_v2_pattern(&entry.pattern, entry, locale, target, diagnostics);
    // In MF2, a complex message starts with `.input`, `.local`, or `.match`, so a simple
    // literal starting with `.` must be wrapped in `{{...}}` so it is not parsed as a keyword.
    let is_complex = raw.starts_with(".input")
        || raw.starts_with(".local")
        || raw.starts_with(".match")
        || raw.starts_with("{{");
    if !is_complex && raw.trim_start().starts_with('.') {
        format!("{{{{{raw}}}}}")
    } else {
        raw
    }
}

fn write_mf2_message(out: &mut String, key: &str, body: &str) {
    if body.contains('\n') {
        out.push_str(key);
        out.push_str(" =\n");
        for line in body.lines() {
            out.push_str("    ");
            out.push_str(line);
            out.push('\n');
        }
    } else if body.is_empty() {
        out.push_str(key);
        out.push_str(" = {{}}\n");
    } else {
        out.push_str(key);
        out.push_str(" = ");
        out.push_str(body);
        out.push('\n');
    }
}

/// Ensures a message key is valid for Polyglot's `.mf2` container syntax (`[A-Za-z0-9_.-]+`).
pub fn sanitize_mf2_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (ix, ch) in raw.chars().enumerate() {
        let valid = ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.');
        if ix == 0 && !ch.is_ascii_alphabetic() {
            out.push('k');
            out.push('_');
            if valid {
                out.push(ch);
            } else {
                out.push('_');
            }
        } else if valid {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "key".to_string()
    } else {
        out
    }
}

/// Serializes a single [`LocaleResource`] into either `.mf2` or `.ftl` source text.
pub fn serialize_locale_source(
    resource: &LocaleResource,
    format: SourceFormat,
    include_comments: bool,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    match format {
        SourceFormat::IcuV2 => serialize_locale_mf2(resource, include_comments, diagnostics),
        SourceFormat::Fluent => {
            let target = TargetConfig {
                id: "fluent_source".to_string(),
                format: TargetFormat::Fluent,
                output: PathBuf::from("locales"),
                plural_style: AndroidPluralStyle::default(),
                include_comments,
            };
            serialize_locale_ftl(resource, &target, true, diagnostics)
        }
    }
}

/// Emits a [`ProjectCatalog`] into Polyglot source files (`<locale>/<stem>.{mf2,ftl}`).
pub fn emit_source_catalog(
    catalog: &ProjectCatalog,
    format: SourceFormat,
    stem: &str,
    include_comments: bool,
) -> (
    IndexMap<LanguageIdentifier, Vec<CompiledFile>>,
    Vec<CompilerDiagnostic>,
) {
    let ext = format.extensions().first().copied().unwrap_or("mf2");
    let mut by_locale = IndexMap::new();
    let mut diagnostics = Vec::new();

    for (locale, resource) in &catalog.locales {
        let content = serialize_locale_source(resource, format, include_comments, &mut diagnostics);
        let rel = PathBuf::from(format!("{locale}/{stem}.{ext}"));
        by_locale.insert(locale.clone(), vec![CompiledFile::text(rel, content)]);
    }

    (by_locale, diagnostics)
}
