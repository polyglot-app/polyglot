use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_match_variant, generated_preamble, resolve_locale_entries, sanitize_identifier_key,
    warn_missing_locale_messages, warn_multi_selector, warn_standalone_terms,
};
use crate::emitters::icu::escape_icu_v1_literal;
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize)]
#[serde(untagged)]
enum ArbEntry {
    Text(String),
    Meta(ArbMetadata),
}

#[derive(Serialize)]
struct ArbMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "IndexMap::is_empty")]
    placeholders: IndexMap<String, ArbPlaceholder>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArbPlaceholderKind {
    String,
    Int,
    Num,
    DateTime,
}

impl ArbPlaceholderKind {
    fn upgrade(self, next: Self) -> Self {
        match (self, next) {
            (Self::DateTime, _) | (_, Self::DateTime) => Self::DateTime,
            (Self::Num, _) | (_, Self::Num) => Self::Num,
            (Self::Int, _) | (_, Self::Int) => Self::Int,
            (Self::String, Self::String) => Self::String,
        }
    }

    fn as_dart_type(self) -> &'static str {
        match self {
            Self::String => "String",
            Self::Int => "int",
            Self::Num => "num",
            Self::DateTime => "DateTime",
        }
    }

    fn default_format(self) -> Option<&'static str> {
        match self {
            Self::Num => Some("decimalPattern"),
            Self::DateTime => Some("yMd"),
            Self::String | Self::Int => None,
        }
    }
}

#[derive(Serialize)]
struct ArbPlaceholder {
    #[serde(rename = "type")]
    ty: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'static str>,
}

/// Emits Flutter Application Resource Bundle files (`app_<locale>.arb`).
pub fn emit_flutter_arb(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let arb_locale = locale_str.replace('-', "_");
        let entries = resolve_locale_entries(resource, target, "_", &mut diagnostics);

        let mut doc: IndexMap<String, ArbEntry> = IndexMap::new();
        doc.insert(
            "@@x-generated".to_string(),
            ArbEntry::Text(generated_preamble()),
        );
        doc.insert("@@locale".to_string(), ArbEntry::Text(arb_locale.clone()));

        for entry in entries {
            let mut key = sanitize_identifier_key(&entry.key);
            if key.is_empty() || key.starts_with(|c: char| c.is_ascii_digit()) {
                key.insert(0, '_');
            }

            let mut var_kinds: IndexMap<String, ArbPlaceholderKind> = IndexMap::new();
            let message_text = format_arb_pattern(
                &entry.pattern,
                &entry,
                &locale_str,
                target,
                &mut var_kinds,
                &mut diagnostics,
            );

            doc.insert(key.clone(), ArbEntry::Text(message_text));

            let description = if target.include_comments {
                entry.comment.clone()
            } else {
                None
            };
            let placeholders: IndexMap<String, ArbPlaceholder> = var_kinds
                .into_iter()
                .map(|(var_name, kind)| {
                    (
                        var_name,
                        ArbPlaceholder {
                            ty: kind.as_dart_type(),
                            format: kind.default_format(),
                        },
                    )
                })
                .collect();

            if description.is_some() || !placeholders.is_empty() {
                doc.insert(
                    format!("@{key}"),
                    ArbEntry::Meta(ArbMetadata {
                        description,
                        placeholders,
                    }),
                );
            }
        }

        let json = serde_json::to_string_pretty(&doc)?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("app_{arb_locale}.arb")),
            content: format!("{json}\n"),
            binary_content: None,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::FlutterArb,
        files,
        diagnostics,
    })
}

fn record_placeholder(
    var_kinds: &mut IndexMap<String, ArbPlaceholderKind>,
    name: &str,
    kind: ArbPlaceholderKind,
) {
    var_kinds
        .entry(name.to_string())
        .and_modify(|existing| *existing = existing.upgrade(kind))
        .or_insert(kind);
}

fn format_arb_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    var_kinds: &mut IndexMap<String, ArbPlaceholderKind>,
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
                record_placeholder(var_kinds, name, ArbPlaceholderKind::String);
                out.push_str(&format!("{{{name}}}"));
            }
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                let var = positional
                    .first()
                    .and_then(|arg| arg.primary_var_name())
                    .unwrap_or("value");
                match name.as_str() {
                    "NUMBER" => {
                        if !named.is_empty() {
                            warn_arb_function(
                                format!(
                                    "Fluent NUMBER() options in '{}' are simplified to Dart 'num' (decimalPattern) in {}",
                                    entry.key,
                                    target.format.display_name()
                                ),
                                entry,
                                locale,
                                target,
                                diagnostics,
                            );
                        }
                        record_placeholder(var_kinds, var, ArbPlaceholderKind::Num);
                    }
                    "DATETIME" => {
                        if !named.is_empty() {
                            warn_arb_function(
                                format!(
                                    "Fluent DATETIME() options in '{}' are simplified to Dart 'DateTime' (yMd) in {}",
                                    entry.key,
                                    target.format.display_name()
                                ),
                                entry,
                                locale,
                                target,
                                diagnostics,
                            );
                        }
                        record_placeholder(var_kinds, var, ArbPlaceholderKind::DateTime);
                    }
                    other => {
                        warn_arb_function(
                            format!(
                                "custom Fluent function '{other}()' in '{}' is unsupported in {}; emitted as '{{{var}}}'",
                                entry.key,
                                target.format.display_name()
                            ),
                            entry,
                            locale,
                            target,
                            diagnostics,
                        );
                        record_placeholder(var_kinds, var, ArbPlaceholderKind::String);
                    }
                }
                out.push_str(&format!("{{{var}}}"));
            }
            PatternElement::Select { selector, variants } => {
                let selector_var = selector.primary_var_name().unwrap_or("value");
                let kind = classify_select(variants);
                let icu_type = match kind {
                    SelectKind::CldrPlural | SelectKind::PluralWithNumeric => {
                        record_placeholder(var_kinds, selector_var, ArbPlaceholderKind::Int);
                        "plural"
                    }
                    SelectKind::EnumSelect => {
                        record_placeholder(var_kinds, selector_var, ArbPlaceholderKind::String);
                        "select"
                    }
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
                    let inner = format_arb_pattern(
                        &v.pattern,
                        entry,
                        locale,
                        target,
                        var_kinds,
                        diagnostics,
                    );
                    out.push_str(&format!("{branch_key}{{{inner}}}"));
                }
                out.push('}');
            }
            PatternElement::MultiSelect { variants, .. } => {
                warn_multi_selector(target, locale, entry, diagnostics);
                if let Some(def) = default_match_variant(variants) {
                    out.push_str(&format_arb_pattern(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        var_kinds,
                        diagnostics,
                    ));
                }
            }
            PatternElement::Markup { .. } => {}
            PatternElement::MessageRef { id, attribute } => {
                let name = match attribute {
                    Some(attr) => format!("{id}_{attr}"),
                    None => id.clone(),
                };
                record_placeholder(var_kinds, &name, ArbPlaceholderKind::String);
                out.push_str(&format!("{{{name}}}"));
            }
            PatternElement::TermRef { id, .. } => {
                record_placeholder(var_kinds, id, ArbPlaceholderKind::String);
                out.push_str(&format!("{{{id}}}"));
            }
        }
    }
    out
}

fn warn_arb_function(
    message: impl Into<String>,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    diagnostics.push(
        CompilerDiagnostic::warning(WarningCode::LossyFunctionCall, message)
            .with_target(&target.id, target.format)
            .with_locale(locale)
            .with_message_id(&entry.key)
            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
    );
}
