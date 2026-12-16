use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, default_variant, find_primary_select,
    generated_preamble, render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::ir::{PatternElement, ProjectCatalog, VariantKey};
use std::collections::HashSet;
use std::path::PathBuf;

/// Emits legacy Mozilla DTD localization files (`<locale>/messages.dtd`).
pub fn emit_mozilla_dtd(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut dtd = format!("<!-- {preamble} -->\n\n");
        let mut used_names = HashSet::new();

        for entry in &entries {
            let base_name = sanitize_dtd_name(&entry.key);
            let final_name = if used_names.insert(base_name.clone()) {
                base_name
            } else {
                let mut suffix = 2usize;
                let dedup = loop {
                    let candidate = format!("{base_name}_{suffix}");
                    if used_names.insert(candidate.clone()) {
                        break candidate;
                    }
                    suffix += 1;
                };
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::DuplicateRustIdentifier,
                        format!(
                            "key '{}' normalized to duplicate Mozilla DTD entity name '{}'; renamed to '{}'",
                            entry.key, base_name, dedup
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
                dedup
            };

            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                let safe = comment.trim().replace("--", "- -");
                if !safe.is_empty() {
                    dtd.push_str(&format!("<!-- {safe} -->\n"));
                }
            }

            let rendered = render_dtd_value(entry, target, &locale_str, &mut diagnostics);
            let escaped = escape_dtd_entity_value(&rendered);
            dtd.push_str(&format!("<!ENTITY {final_name} \"{escaped}\">\n"));
        }

        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}/messages.dtd")),
            dtd,
        ));
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    }
}

/// Sanitizes a key to a valid XML `Name` (`[A-Za-z_][A-Za-z0-9_.-]*`).
fn sanitize_dtd_name(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for (idx, ch) in key.chars().enumerate() {
        let valid = if idx == 0 {
            ch.is_ascii_alphabetic() || ch == '_'
        } else {
            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')
        };
        if valid {
            out.push(ch);
        } else if idx == 0 && ch.is_ascii_digit() {
            out.push('_');
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("_unnamed");
    }
    out
}

/// Escapes an XML DTD entity value (`&`, `<`, `"`, and `%` parameter entity delimiter).
fn escape_dtd_entity_value(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '%' => out.push_str("&#37;"),
            c => out.push(c),
        }
    }
    out
}

fn render_dtd_value(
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
