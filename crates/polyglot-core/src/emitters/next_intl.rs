use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_match_variant, generated_preamble, resolve_locale_entries,
    warn_missing_locale_messages, warn_multi_selector, warn_standalone_terms,
};
use crate::emitters::icu::escape_icu_v1_literal;
use crate::error::PolyglotError;
use crate::ir::{InlineExpr, MarkupKind, Pattern, PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Emits `next-intl` compatible nested JSON message files (`<locale>.json`).
///
/// - Dotted message keys (e.g. `HomePage.title`) are expanded into nested JSON objects because
///   `next-intl` reserves `.` as its namespace/path separator and forbids literal dots in keys.
/// - When a key collides with both a leaf string and nested children (for example, a Fluent message
///   with both a value and `.attribute`), the colliding child is placed at a dot-free `<key>_<child>`
///   fallback key with an explicit warning.
/// - Inline MF2 markup (`{#bold}...{/bold}`) is preserved as `next-intl` `t.rich()` tags
///   (`<bold>...</bold>`).
/// - Uses ICU MessageFormat v1 syntax for variables, plurals, selects, numbers, and dates,
///   sanitizing any non-`[A-Za-z0-9_]` variable characters with an explicit warning.
pub fn emit_next_intl(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut root = Map::new();
        root.insert("$comment".to_string(), Value::String(generated_preamble()));

        for entry in entries {
            if target.include_comments && entry.comment.is_some() {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::UnsupportedComment,
                        format!(
                            "translator comment on '{}' is omitted in {} JSON",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
            }

            let formatted = format_next_intl_pattern(
                &entry.pattern,
                &entry,
                &locale_str,
                target,
                &mut diagnostics,
            );
            insert_nested_key(
                &mut root,
                &entry.key,
                formatted,
                &entry,
                &locale_str,
                target,
                &mut diagnostics,
            );
        }

        let json = serde_json::to_string_pretty(&Value::Object(root))?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.json")),
            content: format!("{json}\n"),
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::NextIntl,
        files,
        diagnostics,
    })
}

/// Inserts a dotted key path into nested JSON objects, ensuring no emitted JSON key contains `.`.
fn insert_nested_key(
    root: &mut Map<String, Value>,
    key: &str,
    value: String,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    let segments: Vec<&str> = key.split('.').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return;
    }

    let mut current = root;
    for (idx, seg) in segments.iter().enumerate() {
        let is_last = idx + 1 == segments.len();
        if is_last {
            match current.get(*seg) {
                Some(Value::Object(_)) => {
                    // Namespace object already exists at this key; store leaf under `<seg>_value`.
                    let fallback = format!("{seg}_value");
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::FlattenedAttribute,
                            format!(
                                "key '{}' collides with a next-intl namespace object; emitted as '{fallback}'",
                                entry.key
                            ),
                        )
                        .with_target(&target.id, target.format)
                        .with_locale(locale)
                        .with_message_id(&entry.key)
                        .with_location(
                            entry.span.file.clone(),
                            entry.span.line,
                            entry.span.column,
                        ),
                    );
                    current.insert(fallback, Value::String(value));
                }
                _ => {
                    current.insert((*seg).to_string(), Value::String(value));
                }
            }
            return;
        }

        // Intermediate namespace segment.
        if matches!(current.get(*seg), Some(Value::String(_))) {
            // A leaf string already occupies this segment (e.g. `greeting` + `greeting.tooltip`).
            // Collapse remaining segments into a dot-free key `<seg>_<rest>` at the current level
            // so both the existing string and this child remain valid in next-intl.
            let remainder = segments[idx..].join("_");
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::FlattenedAttribute,
                    format!(
                        "key '{}' collides with leaf message '{seg}' in next-intl; flattened without dots as '{remainder}'",
                        entry.key
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key)
                .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
            );
            current.insert(remainder, Value::String(value));
            return;
        }

        let next = current
            .entry((*seg).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(map) = next {
            current = map;
        } else {
            return;
        }
    }
}

fn format_next_intl_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => out.push_str(&escape_icu_v1_literal(t)),
            PatternElement::StringLiteral(s) | PatternElement::NumberLiteral(s) => {
                out.push_str(&escape_icu_v1_literal(s));
            }
            PatternElement::Variable(name) => {
                let safe = sanitize_next_intl_var(name, entry, locale, target, diagnostics);
                out.push_str(&format!("{{{safe}}}"));
            }
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                out.push_str(&format_next_intl_function(
                    name,
                    positional,
                    named,
                    entry,
                    locale,
                    target,
                    diagnostics,
                ));
            }
            PatternElement::Select { selector, variants } => {
                let raw_var = selector.primary_var_name().unwrap_or("value");
                let selector_var =
                    sanitize_next_intl_var(raw_var, entry, locale, target, diagnostics);
                let kind = classify_select(variants);
                let icu_type = match kind {
                    SelectKind::CldrPlural | SelectKind::PluralWithNumeric => "plural",
                    SelectKind::EnumSelect => "select",
                };
                out.push_str(&format!("{{{selector_var}, {icu_type}, "));
                for (idx, v) in variants.iter().enumerate() {
                    if idx > 0 {
                        out.push(' ');
                    }
                    let branch_key = match &v.key {
                        VariantKey::Number(n) => format!("={n}"),
                        VariantKey::Identifier(id) => {
                            if v.is_default && icu_type == "select" && id != "other" {
                                "other".to_string()
                            } else {
                                id.clone()
                            }
                        }
                    };
                    let inner = format_next_intl_pattern(
                        &v.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                    );
                    out.push_str(&format!("{branch_key} {{{inner}}}"));
                }
                out.push('}');
            }
            PatternElement::MultiSelect { variants, .. } => {
                warn_multi_selector(target, locale, entry, diagnostics);
                if let Some(def) = default_match_variant(variants) {
                    out.push_str(&format_next_intl_pattern(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                    ));
                }
            }
            PatternElement::Markup {
                name,
                kind,
                options,
            } => {
                if !options.is_empty() {
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::UnsupportedMarkup,
                            format!(
                                "markup options on '{{#{name}}}' in '{}' are omitted in next-intl rich-text tags",
                                entry.key
                            ),
                        )
                        .with_target(&target.id, target.format)
                        .with_locale(locale)
                        .with_message_id(&entry.key)
                        .with_location(
                            entry.span.file.clone(),
                            entry.span.line,
                            entry.span.column,
                        ),
                    );
                }
                match kind {
                    MarkupKind::Open => out.push_str(&format!("<{name}>")),
                    MarkupKind::Standalone => out.push_str(&format!("<{name}/>")),
                    MarkupKind::Close => out.push_str(&format!("</{name}>")),
                }
            }
            PatternElement::MessageRef { id, .. } | PatternElement::TermRef { id, .. } => {
                let safe = sanitize_next_intl_var(id, entry, locale, target, diagnostics);
                out.push_str(&format!("{{{safe}}}"));
            }
        }
    }
    out
}

fn format_next_intl_function(
    name: &str,
    positional: &[InlineExpr],
    named: &IndexMap<String, InlineExpr>,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let raw_var = positional
        .first()
        .and_then(|a| a.primary_var_name())
        .unwrap_or("value");
    let var = sanitize_next_intl_var(raw_var, entry, locale, target, diagnostics);

    match name {
        "NUMBER" => {
            if !named.is_empty() {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "NUMBER() options in '{}' are simplified to '{{{var}, number}}' in next-intl",
                            entry.key
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
            }
            format!("{{{var}, number}}")
        }
        "DATETIME" => {
            if !named.is_empty() {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "DATETIME() options in '{}' are simplified to '{{{var}, date}}' in next-intl",
                            entry.key
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
            }
            format!("{{{var}, date}}")
        }
        other => {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "custom function '{other}()' in '{}' is unsupported in next-intl; emitted as '{{{var}}}'",
                        entry.key
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key)
                .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
            );
            format!("{{{var}}}")
        }
    }
}

/// Ensures ICU placeholder names contain only `[A-Za-z0-9_]` as required by `next-intl`.
fn sanitize_next_intl_var(
    raw: &str,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    if raw
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !raw.is_empty()
    {
        return raw.to_string();
    }
    let sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    diagnostics.push(
        CompilerDiagnostic::warning(
            WarningCode::LossyFunctionCall,
            format!(
                "variable '{raw}' in '{}' contains characters unsupported by next-intl; sanitized to '{sanitized}'",
                entry.key
            ),
        )
        .with_target(&target.id, target.format)
        .with_locale(locale)
        .with_message_id(&entry.key)
        .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
    );
    sanitized
}
