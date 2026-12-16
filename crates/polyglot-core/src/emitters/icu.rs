use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_match_variant, generated_preamble, resolve_locale_entries,
    warn_missing_locale_messages, warn_multi_selector, warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{
    InlineExpr, MarkupKind, MatchVariant, Pattern, PatternElement, ProjectCatalog, VariantKey,
};
use indexmap::IndexMap;
use std::path::PathBuf;

/// Emits ICU MessageFormat v1 locale JSON files (`<locale>.json`).
pub fn emit_icu_v1(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_icu_common(catalog, target, IcuVersion::V1)
}

/// Emits ICU MessageFormat v2 locale JSON files (`<locale>.json`).
pub fn emit_icu_v2(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_icu_common(catalog, target, IcuVersion::V2)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IcuVersion {
    V1,
    V2,
}

fn emit_icu_common(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    version: IcuVersion,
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
                            "translator comment on '{}' is omitted in {} JSON map",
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

            let formatted = match version {
                IcuVersion::V1 => format_icu_v1_pattern(
                    &entry.pattern,
                    &entry,
                    &locale_str,
                    target,
                    &mut diagnostics,
                ),
                IcuVersion::V2 => format_icu_v2_pattern(
                    &entry.pattern,
                    &entry,
                    &locale_str,
                    target,
                    &mut diagnostics,
                ),
            };
            map.insert(entry.key, formatted);
        }

        let json = serde_json::to_string_pretty(&map)?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.json")),
            content: format!("{json}\n"),
            binary_content: None,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}

/// Formats a resolved Fluent pattern into ICU MessageFormat v1 syntax.
pub fn format_icu_v1_pattern(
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
            PatternElement::Variable(name) => out.push_str(&format!("{{{name}}}")),
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                out.push_str(&format_icu_v1_function(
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
                let selector_var = selector.primary_var_name().unwrap_or("value");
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
                    let inner =
                        format_icu_v1_pattern(&v.pattern, entry, locale, target, diagnostics);
                    out.push_str(&format!("{branch_key} {{{inner}}}"));
                }
                out.push('}');
            }
            PatternElement::MultiSelect { variants, .. } => {
                warn_multi_selector(target, locale, entry, diagnostics);
                if let Some(def) = default_match_variant(variants) {
                    out.push_str(&format_icu_v1_pattern(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                    ));
                }
            }
            PatternElement::Markup { .. } => {}
            PatternElement::MessageRef { id, .. } | PatternElement::TermRef { id, .. } => {
                out.push_str(&format!("{{{id}}}"));
            }
        }
    }
    out
}

/// Formats a resolved Fluent pattern into Unicode ICU MessageFormat 2.0 syntax.
pub fn format_icu_v2_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    // Check if top-level is a single Select or MultiSelect (canonical MF2 matcher form)
    if pattern.elements.len() == 1 {
        if let Some(PatternElement::Select { selector, variants }) = pattern.elements.first() {
            return format_icu_v2_matcher(selector, variants, entry, locale, target, diagnostics);
        }
        if let Some(PatternElement::MultiSelect {
            selectors,
            variants,
        }) = pattern.elements.first()
        {
            return format_icu_v2_multi_matcher(
                selectors,
                variants,
                entry,
                locale,
                target,
                diagnostics,
            );
        }
    }

    // Check if there is a Select embedded with prefix/suffix text: promote to MF2 matcher
    if let Some((prefix, selector, variants, suffix)) =
        crate::emitters::common::find_primary_select(pattern)
    {
        let promoted: Vec<crate::ir::SelectVariant> = variants
            .iter()
            .map(|v| {
                let mut els = prefix.to_vec();
                els.extend(v.pattern.elements.clone());
                els.extend_from_slice(suffix);
                crate::ir::SelectVariant {
                    key: v.key.clone(),
                    is_default: v.is_default,
                    pattern: Pattern { elements: els },
                }
            })
            .collect();
        return format_icu_v2_matcher(selector, &promoted, entry, locale, target, diagnostics);
    }

    format_icu_v2_quoted_body(pattern, entry, locale, target, diagnostics)
}

fn format_icu_v2_matcher(
    selector: &InlineExpr,
    variants: &[crate::ir::SelectVariant],
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let selector_var = selector.primary_var_name().unwrap_or("value");
    let kind = classify_select(variants);

    let mut lines = Vec::new();
    match (selector, kind) {
        (InlineExpr::FunctionCall { name, .. }, _) if name == "NUMBER" => {
            lines.push(format!(".input {{${selector_var} :number}}"));
        }
        (_, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) => {
            lines.push(format!(".input {{${selector_var} :number}}"));
        }
        _ => {}
    }
    lines.push(format!(".match ${selector_var}"));

    for v in variants {
        let key_str = if v.is_default {
            "*".to_string()
        } else {
            v.key.as_str().to_string()
        };
        let body = if v.pattern.has_select() {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::NestedSelector,
                    format!(
                        "nested select expression in '{}' flattened to default branch inside ICU MF2 matcher",
                        entry.key
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key)
                .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
            );
            format_icu_v2_flat_body(&v.pattern, entry, locale, target, diagnostics)
        } else {
            format_icu_v2_quoted_body(&v.pattern, entry, locale, target, diagnostics)
        };
        lines.push(format!("{key_str} {{{{{body}}}}}"));
    }

    // Ensure a fallback `*` exists for valid MF2 syntax.
    if !variants.iter().any(|v| v.is_default)
        && let Some(last) = variants.last()
    {
        let body = format_icu_v2_flat_body(&last.pattern, entry, locale, target, diagnostics);
        lines.push(format!("* {{{{{body}}}}}"));
    }

    lines.join("\n")
}

fn format_icu_v2_multi_matcher(
    selectors: &[InlineExpr],
    variants: &[MatchVariant],
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let mut lines = Vec::new();
    let mut match_vars = Vec::with_capacity(selectors.len());

    for sel in selectors {
        let var = sel.primary_var_name().unwrap_or("value");
        if let InlineExpr::FunctionCall { name, .. } = sel {
            let fn_lower = name.to_ascii_lowercase();
            lines.push(format!(".input {{${var} :{fn_lower}}}"));
        } else {
            lines.push(format!(".input {{${var} :string}}"));
        }
        match_vars.push(format!("${var}"));
    }
    lines.push(format!(".match {}", match_vars.join(" ")));

    for v in variants {
        let key_str: Vec<String> = if v.is_default {
            vec!["*".to_string(); selectors.len()]
        } else {
            v.keys
                .iter()
                .map(|k| match k {
                    VariantKey::Identifier(s) if s == "other" => "*".to_string(),
                    other => other.as_str().to_string(),
                })
                .collect()
        };
        let body = if v.pattern.has_select() {
            format_icu_v2_flat_body(&v.pattern, entry, locale, target, diagnostics)
        } else {
            format_icu_v2_quoted_body(&v.pattern, entry, locale, target, diagnostics)
        };
        lines.push(format!("{} {{{{{body}}}}}", key_str.join(" ")));
    }

    lines.join("\n")
}

fn format_icu_v2_flat_body(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Select { variants, .. } => {
                if let Some(def) = crate::emitters::common::default_variant(variants) {
                    out.push_str(&format_icu_v2_flat_body(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                    ));
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                if let Some(def) = default_match_variant(variants) {
                    out.push_str(&format_icu_v2_flat_body(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                    ));
                }
            }
            _ => {
                let single = Pattern {
                    elements: vec![el.clone()],
                };
                out.push_str(&format_icu_v2_quoted_body(
                    &single,
                    entry,
                    locale,
                    target,
                    diagnostics,
                ));
            }
        }
    }
    out
}

fn format_icu_v2_quoted_body(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => out.push_str(&escape_icu_v2_literal(t)),
            PatternElement::StringLiteral(s) | PatternElement::NumberLiteral(s) => {
                out.push_str(&escape_icu_v2_literal(s));
            }
            PatternElement::Variable(name) => out.push_str(&format!("{{${name}}}")),
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                let var = positional
                    .first()
                    .and_then(|a| a.primary_var_name())
                    .unwrap_or("value");
                let fn_lower = match name.as_str() {
                    "NUMBER" => ":number",
                    "DATETIME" => ":datetime",
                    other => {
                        diagnostics.push(
                            CompilerDiagnostic::warning(
                                WarningCode::LossyFunctionCall,
                                format!(
                                    "custom Fluent function '{other}()' in '{}' emitted as ':{other}' in ICU MF2",
                                    entry.key
                                ),
                            )
                            .with_target(&target.id, target.format)
                            .with_locale(locale)
                            .with_message_id(&entry.key),
                        );
                        return format!("{{${var} :{}}}", other.to_ascii_lowercase());
                    }
                };
                let mut opts = String::new();
                for (k, v) in named {
                    match v {
                        InlineExpr::StringLiteral(s) => {
                            opts.push_str(&format!(" {k}={s}"));
                        }
                        InlineExpr::NumberLiteral(n) => {
                            opts.push_str(&format!(" {k}={n}"));
                        }
                        _ => {
                            diagnostics.push(
                                CompilerDiagnostic::warning(
                                    WarningCode::LossyFunctionCall,
                                    format!(
                                        "non-literal option '{k}' in '{name}()' for '{}' dropped in ICU MF2",
                                        entry.key
                                    ),
                                )
                                .with_target(&target.id, target.format)
                                .with_locale(locale)
                                .with_message_id(&entry.key),
                            );
                        }
                    }
                }
                out.push_str(&format!("{{${var} {fn_lower}{opts}}}"));
            }
            PatternElement::MessageRef { id, .. } | PatternElement::TermRef { id, .. } => {
                out.push_str(&format!("{{${id}}}"));
            }
            PatternElement::Markup {
                name,
                kind,
                options,
            } => {
                let mut opts = String::new();
                for (k, v) in options {
                    match v {
                        InlineExpr::StringLiteral(s) => opts.push_str(&format!(" {k}={s}")),
                        InlineExpr::NumberLiteral(n) => opts.push_str(&format!(" {k}={n}")),
                        InlineExpr::Variable(var) => opts.push_str(&format!(" {k}=${var}")),
                        _ => {}
                    }
                }
                match kind {
                    MarkupKind::Open => out.push_str(&format!("{{#{name}{opts}}}")),
                    MarkupKind::Standalone => out.push_str(&format!("{{#{name}{opts} /}}")),
                    MarkupKind::Close => out.push_str(&format!("{{/{name}{opts}}}")),
                }
            }
            PatternElement::Select { .. } | PatternElement::MultiSelect { .. } => {}
        }
    }
    out
}

fn format_icu_v1_function(
    name: &str,
    positional: &[InlineExpr],
    named: &indexmap::IndexMap<String, InlineExpr>,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let var = positional
        .first()
        .and_then(|a| a.primary_var_name())
        .unwrap_or("value");
    match name {
        "NUMBER" => {
            if !named.is_empty() {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "Fluent NUMBER() options in '{}' are simplified to '{{var, number}}' in {}",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key),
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
                            "Fluent DATETIME() options in '{}' are simplified to '{{var, date}}' in {}",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key),
                );
            }
            format!("{{{var}, date}}")
        }
        other => {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "custom Fluent function '{other}()' in '{}' is unsupported in {}; emitted as '{{{var}}}'",
                        entry.key,
                        target.format.display_name()
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key),
            );
            format!("{{{var}}}")
        }
    }
}

pub(crate) fn escape_icu_v1_literal(text: &str) -> String {
    text.replace('\'', "''")
        .replace('{', "'{'")
        .replace('}', "'}'")
}

fn escape_icu_v2_literal(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
}
