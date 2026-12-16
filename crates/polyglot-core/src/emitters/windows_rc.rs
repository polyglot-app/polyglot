use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, default_variant, find_primary_select,
    generated_preamble, render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::ir::{PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use std::collections::HashSet;
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

/// Maximum string literal length supported by Microsoft's `rc.exe` in a `STRINGTABLE`.
const RC_MAX_STRING_LEN: usize = 4097;

/// Emits native Win32 resource scripts (`<locale>.rc`) plus a shared `resource.h`
/// defining numeric `IDS_*` constants for every key across all locales.
pub fn emit_windows_rc(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    // Resolve all locales first so `resource.h` contains the union of all keys
    // with stable, collision-free `IDS_*` identifiers.
    let mut resolved_by_locale: Vec<(LanguageIdentifier, Vec<FlattenedEntry>)> = Vec::new();
    let mut key_to_id: IndexMap<String, String> = IndexMap::new();
    let mut used_ids: HashSet<String> = HashSet::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, "_", &mut diagnostics);
        for entry in &entries {
            if !key_to_id.contains_key(&entry.key) {
                let base_id = to_rc_identifier(&entry.key);
                let final_id = if used_ids.insert(base_id.clone()) {
                    base_id
                } else {
                    let mut suffix = 2usize;
                    let dedup = loop {
                        let candidate = format!("{base_id}_{suffix}");
                        if used_ids.insert(candidate.clone()) {
                            break candidate;
                        }
                        suffix += 1;
                    };
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::DuplicateRustIdentifier,
                            format!(
                                "key '{}' normalized to duplicate Windows RC identifier '{}'; renamed to '{}'",
                                entry.key, base_id, dedup
                            ),
                        )
                        .with_target(&target.id, target.format)
                        .with_locale(&locale_str)
                        .with_message_id(&entry.key)
                        .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                    );
                    dedup
                };
                key_to_id.insert(entry.key.clone(), final_id);
            }
        }
        resolved_by_locale.push((locale.clone(), entries));
    }

    let preamble = generated_preamble();
    let mut files = Vec::new();

    // 1. Emit shared `resource.h`
    let mut header = format!("// {preamble}\n#pragma once\n\n");
    for (idx, (orig_key, rc_id)) in key_to_id.iter().enumerate() {
        let numeric_id = 101 + idx;
        header.push_str(&format!("#define {rc_id} {numeric_id} // {orig_key}\n"));
    }
    files.push(CompiledFile {
        relative_path: PathBuf::from("resource.h"),
        content: header,
        binary_content: None,
    });

    // 2. Emit per-locale `<locale>.rc`
    for (locale, entries) in &resolved_by_locale {
        let locale_str = locale.to_string();
        let (lang_const, sublang_const) = map_win32_language(locale);

        let mut rc = format!(
            "// {preamble}\n#pragma code_page(65001)\n#include \"resource.h\"\n\nLANGUAGE {lang_const}, {sublang_const}\n\nSTRINGTABLE\nBEGIN\n"
        );

        for entry in entries {
            let rc_id = &key_to_id[&entry.key];
            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                for line in comment.lines() {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        rc.push_str(&format!("    // {trimmed}\n"));
                    }
                }
            }

            let rendered = render_rc_value(entry, target, &locale_str, &mut diagnostics);
            if rendered.chars().count() > RC_MAX_STRING_LEN {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "string '{}' ({} chars) exceeds Win32 rc.exe STRINGTABLE limit of {} characters",
                            entry.key,
                            rendered.chars().count(),
                            RC_MAX_STRING_LEN
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
            }

            let escaped = escape_rc_string(&rendered);
            rc.push_str(&format!("    {rc_id} \"{escaped}\"\n"));
        }

        rc.push_str("END\n");

        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.rc")),
            content: rc,
            binary_content: None,
        });
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    }
}

fn to_rc_identifier(key: &str) -> String {
    let mut out = String::from("IDS_");
    let mut prev_underscore = true;
    for ch in key.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
            prev_underscore = false;
        } else if !prev_underscore {
            out.push('_');
            prev_underscore = true;
        }
    }
    while out.ends_with('_') && out.len() > 4 {
        out.pop();
    }
    if out == "IDS_" {
        out.push_str("UNNAMED");
    }
    out
}

fn escape_rc_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\"\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn map_win32_language(locale: &LanguageIdentifier) -> (&'static str, &'static str) {
    let lang = locale.language.as_str();
    let region = locale.region.as_ref().map(|r| r.as_str());
    match (lang, region) {
        ("en", Some("GB")) => ("LANG_ENGLISH", "SUBLANG_ENGLISH_UK"),
        ("en", Some("CA")) => ("LANG_ENGLISH", "SUBLANG_ENGLISH_CAN"),
        ("en", Some("AU")) => ("LANG_ENGLISH", "SUBLANG_ENGLISH_AUS"),
        ("en", _) => ("LANG_ENGLISH", "SUBLANG_ENGLISH_US"),
        ("es", Some("MX")) => ("LANG_SPANISH", "SUBLANG_SPANISH_MEXICAN"),
        ("es", _) => ("LANG_SPANISH", "SUBLANG_SPANISH_MODERN"),
        ("fr", Some("CA")) => ("LANG_FRENCH", "SUBLANG_FRENCH_CANADIAN"),
        ("fr", Some("CH")) => ("LANG_FRENCH", "SUBLANG_FRENCH_SWISS"),
        ("fr", _) => ("LANG_FRENCH", "SUBLANG_FRENCH"),
        ("de", Some("AT")) => ("LANG_GERMAN", "SUBLANG_GERMAN_AUSTRIAN"),
        ("de", Some("CH")) => ("LANG_GERMAN", "SUBLANG_GERMAN_SWISS"),
        ("de", _) => ("LANG_GERMAN", "SUBLANG_GERMAN"),
        ("it", _) => ("LANG_ITALIAN", "SUBLANG_ITALIAN"),
        ("pt", Some("BR")) => ("LANG_PORTUGUESE", "SUBLANG_PORTUGUESE_BRAZILIAN"),
        ("pt", _) => ("LANG_PORTUGUESE", "SUBLANG_PORTUGUESE"),
        ("ja", _) => ("LANG_JAPANESE", "SUBLANG_DEFAULT"),
        ("ko", _) => ("LANG_KOREAN", "SUBLANG_KOREAN"),
        ("zh", Some("TW") | Some("HK")) => ("LANG_CHINESE", "SUBLANG_CHINESE_TRADITIONAL"),
        ("zh", _) => ("LANG_CHINESE", "SUBLANG_CHINESE_SIMPLIFIED"),
        ("ru", _) => ("LANG_RUSSIAN", "SUBLANG_DEFAULT"),
        ("nl", _) => ("LANG_DUTCH", "SUBLANG_DUTCH"),
        ("pl", _) => ("LANG_POLISH", "SUBLANG_DEFAULT"),
        ("sv", _) => ("LANG_SWEDISH", "SUBLANG_SWEDISH"),
        ("ar", _) => ("LANG_ARABIC", "SUBLANG_DEFAULT"),
        ("he", _) => ("LANG_HEBREW", "SUBLANG_DEFAULT"),
        ("hi", _) => ("LANG_HINDI", "SUBLANG_DEFAULT"),
        ("tr", _) => ("LANG_TURKISH", "SUBLANG_DEFAULT"),
        ("uk", _) => ("LANG_UKRAINIAN", "SUBLANG_DEFAULT"),
        ("vi", _) => ("LANG_VIETNAMESE", "SUBLANG_DEFAULT"),
        _ => ("LANG_NEUTRAL", "SUBLANG_DEFAULT"),
    }
}

fn render_rc_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let format_inline = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{name}}}"),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            diags.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "function '{name}(...)' in '{}' is not natively supported by {}; emitting plain placeholder",
                        entry.key,
                        target.format.display_name()
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key)
                .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
            );
            let var = positional
                .first()
                .and_then(|a| a.primary_var_name())
                .unwrap_or("value");
            format!("{{{var}}}")
        }
        _ => String::new(),
    };

    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let has_numeric = variants
            .iter()
            .any(|v| matches!(v.key, VariantKey::Number(_)));
        diagnostics.push(
            CompilerDiagnostic::warning(
                if has_numeric {
                    WarningCode::UnsupportedExactNumericSelector
                } else {
                    WarningCode::UnsupportedSelector
                },
                format!(
                    "select/plural expression in '{}' is not natively supported by {}; emitting default variant",
                    entry.key,
                    target.format.display_name()
                ),
            )
            .with_target(&target.id, target.format)
            .with_locale(locale)
            .with_message_id(&entry.key)
            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
        );

        let mut out = render_slice(prefix, target, locale, entry, diagnostics, &format_inline);
        if let Some(def) = default_variant(variants) {
            out.push_str(&render_flat_pattern(
                &def.pattern,
                target,
                locale,
                entry,
                diagnostics,
                &format_inline,
            ));
        }
        out.push_str(&render_slice(
            suffix,
            target,
            locale,
            entry,
            diagnostics,
            &format_inline,
        ));
        return out;
    }

    render_flat_pattern(
        &entry.pattern,
        target,
        locale,
        entry,
        diagnostics,
        &format_inline,
    )
}

fn render_slice<F>(
    slice: &[PatternElement],
    target: &TargetConfig,
    locale: &str,
    entry: &FlattenedEntry,
    diagnostics: &mut Vec<CompilerDiagnostic>,
    format_inline: &F,
) -> String
where
    F: Fn(&PatternElement, &mut Vec<CompilerDiagnostic>) -> String,
{
    let pat = crate::ir::Pattern {
        elements: slice.to_vec(),
    };
    render_flat_pattern(&pat, target, locale, entry, diagnostics, format_inline)
}
