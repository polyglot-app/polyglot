use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_match_variant, default_variant, find_primary_select, generated_preamble,
    render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages, warn_multi_selector,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{InlineExpr, MatchVariant, Pattern, PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use std::path::PathBuf;

/// Emits i18next JSON v4 translation files (`<locale>/translation.json`).
///
/// - Variables map to i18next interpolation (`{{var}}`).
/// - Built-in `NUMBER` / `DATETIME` calls map to i18next Intl formatters (`{{var, number}}`,
///   `{{var, datetime}}`, with literal options formatted as `k: v; ...`).
/// - CLDR plurals emit v4 suffixes (`<key>_zero`, `<key>_one`, `<key>_other`, etc.), mapping
///   exact `[0]` to `_zero`.
/// - Enum / context selectors emit i18next context keys (`<key>_<context>` with base `<key>`
///   for the default branch).
/// - Two-axis MF2 `.match` combining plural + context emits `<key>_<context>_<plural>`.
pub fn emit_i18next(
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
        let mut map: IndexMap<String, String> = IndexMap::new();
        map.insert("$comment".to_string(), generated_preamble());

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
                    .with_location(
                        entry.span.file.clone(),
                        entry.span.line,
                        entry.span.column,
                    ),
                );
            }

            emit_i18next_entry(&entry, &locale_str, target, &mut map, &mut diagnostics);
        }

        let json = serde_json::to_string_pretty(&map)?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(&locale_str).join("translation.json"),
            content: format!("{json}\n"),
            binary_content: None,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::I18next,
        files,
        diagnostics,
    })
}

fn emit_i18next_entry(
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    map: &mut IndexMap<String, String>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    // 1. Top-level MultiSelect: support i18next v4 combined `<key>_<context>_<plural>` when possible.
    if entry.pattern.elements.len() == 1
        && let Some(PatternElement::MultiSelect {
            selectors,
            variants,
        }) = entry.pattern.elements.first()
    {
        if emit_combined_context_plural(
            selectors,
            variants,
            entry,
            locale,
            target,
            map,
            diagnostics,
        ) {
            return;
        }
        warn_multi_selector(target, locale, entry, diagnostics);
        if let Some(def) = default_match_variant(variants) {
            let rendered = format_i18next_pattern(&def.pattern, entry, locale, target, diagnostics);
            map.insert(entry.key.clone(), rendered);
        }
        return;
    }

    // 2. Top-level Select: CLDR plural (`_one`, `_other`, `_zero`) or context (`_<ctx>` + base key).
    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        match kind {
            SelectKind::CldrPlural | SelectKind::PluralWithNumeric => {
                let has_explicit_zero = variants.iter().any(|v| v.key.as_str() == "zero");
                for v in variants {
                    let plural_suffix = match &v.key {
                        VariantKey::Identifier(id) if v.key.is_cldr_plural_keyword() => id.as_str(),
                        VariantKey::Number(n) if n == "0" && !has_explicit_zero => "zero",
                        other => {
                            diagnostics.push(
                                CompilerDiagnostic::warning(
                                    WarningCode::UnsupportedExactNumericSelector,
                                    format!(
                                        "exact numeric variant '[{}]' in '{}' is unsupported in i18next JSON v4 plural keys",
                                        other.as_str(),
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
                            continue;
                        }
                    };
                    let mut combined = prefix.to_vec();
                    combined.extend(v.pattern.elements.clone());
                    combined.extend_from_slice(suffix);
                    let pat = Pattern { elements: combined };
                    let rendered = format_i18next_pattern(&pat, entry, locale, target, diagnostics);
                    map.insert(format!("{}_{plural_suffix}", entry.key), rendered);
                }
            }
            SelectKind::EnumSelect => {
                for v in variants {
                    let mut combined = prefix.to_vec();
                    combined.extend(v.pattern.elements.clone());
                    combined.extend_from_slice(suffix);
                    let pat = Pattern { elements: combined };
                    let rendered = format_i18next_pattern(&pat, entry, locale, target, diagnostics);
                    let out_key = if v.is_default || v.key.as_str() == "other" {
                        entry.key.clone()
                    } else {
                        format!("{}_{}", entry.key, v.key.as_str())
                    };
                    map.insert(out_key, rendered);
                }
                // Guarantee a fallback base key if no variant was marked default or "other".
                if !map.contains_key(&entry.key)
                    && let Some(def) = default_variant(variants)
                {
                    let mut combined = prefix.to_vec();
                    combined.extend(def.pattern.elements.clone());
                    combined.extend_from_slice(suffix);
                    let pat = Pattern { elements: combined };
                    let rendered = format_i18next_pattern(&pat, entry, locale, target, diagnostics);
                    map.insert(entry.key.clone(), rendered);
                }
            }
        }
        return;
    }

    // 3. Flat pattern.
    let rendered = format_i18next_pattern(&entry.pattern, entry, locale, target, diagnostics);
    map.insert(entry.key.clone(), rendered);
}

/// Attempts to emit a 2-selector `.match` as i18next v4 combined context + plural keys
/// (`<key>_<context>_<plural>` and `<key>_<plural>` for wildcard context).
fn emit_combined_context_plural(
    selectors: &[InlineExpr],
    variants: &[MatchVariant],
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    map: &mut IndexMap<String, String>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> bool {
    if selectors.len() != 2 || variants.is_empty() {
        return false;
    }

    let is_plural_axis = |axis: usize| -> bool {
        let mut saw_plural_kw = false;
        for v in variants {
            let Some(k) = v.keys.get(axis) else {
                return false;
            };
            let s = k.as_str();
            if s == "*" || k.is_cldr_plural_keyword() {
                if k.is_cldr_plural_keyword() {
                    saw_plural_kw = true;
                }
            } else if matches!(k, VariantKey::Number(n) if n == "0") {
                saw_plural_kw = true;
            } else {
                return false;
            }
        }
        saw_plural_kw
    };

    let (plural_axis, context_axis) = if is_plural_axis(0) && !is_plural_axis(1) {
        (0usize, 1usize)
    } else if is_plural_axis(1) && !is_plural_axis(0) {
        (1usize, 0usize)
    } else {
        return false;
    };

    for v in variants {
        let (Some(p_key), Some(c_key)) = (v.keys.get(plural_axis), v.keys.get(context_axis)) else {
            continue;
        };
        let plural_suffix = match p_key {
            VariantKey::Identifier(s) if s == "*" => "other",
            VariantKey::Identifier(s) => s.as_str(),
            VariantKey::Number(n) if n == "0" => "zero",
            _ => "other",
        };
        let context_str = c_key.as_str();
        let out_key = if context_str == "*" || context_str == "other" {
            format!("{}_{plural_suffix}", entry.key)
        } else {
            format!("{}_{context_str}_{plural_suffix}", entry.key)
        };
        let rendered = format_i18next_pattern(&v.pattern, entry, locale, target, diagnostics);
        map.insert(out_key, rendered);
    }
    true
}

fn format_i18next_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let formatter = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{{{name}}}}}"),
        PatternElement::FunctionCall {
            name,
            positional,
            named,
        } => format_i18next_function(name, positional, named, entry, locale, target, diags),
        PatternElement::MessageRef { id, .. } | PatternElement::TermRef { id, .. } => {
            format!("{{{{{id}}}}}")
        }
        _ => String::new(),
    };
    render_flat_pattern(pattern, target, locale, entry, diagnostics, &formatter)
}

fn format_i18next_function(
    name: &str,
    positional: &[InlineExpr],
    named: &IndexMap<String, InlineExpr>,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let var = positional
        .first()
        .and_then(|a| a.primary_var_name())
        .unwrap_or("value");

    let formatter_name = match name {
        "NUMBER" => "number",
        "DATETIME" => "datetime",
        other => {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "custom function '{other}()' in '{}' is unsupported in i18next; emitted as '{{{{{var}}}}}'",
                        entry.key
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key)
                .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
            );
            return format!("{{{{{var}}}}}");
        }
    };

    if named.is_empty() {
        return format!("{{{{{var}, {formatter_name}}}}}");
    }

    let mut params = Vec::new();
    for (k, v) in named {
        match v {
            InlineExpr::StringLiteral(s) => params.push(format!("{k}: {s}")),
            InlineExpr::NumberLiteral(n) => params.push(format!("{k}: {n}")),
            _ => {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "non-literal option '{k}' in '{name}()' for '{}' dropped in i18next",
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
        }
    }

    if params.is_empty() {
        format!("{{{{{var}, {formatter_name}}}}}")
    } else {
        format!("{{{{{var}, {formatter_name}({})}}}}", params.join("; "))
    }
}
