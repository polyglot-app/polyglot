use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_variant, find_primary_select, generated_preamble, render_flat_pattern,
    resolve_locale_entries, warn_missing_locale_messages, warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Default, Serialize)]
struct GoI18nMessage {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zero: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    one: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    two: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    few: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    many: Option<String>,
    other: String,
}

#[derive(Serialize)]
#[serde(untagged)]
enum GoI18nJsonEntry {
    Comment(String),
    Message(GoI18nMessage),
}

/// Emits Go `go-i18n` v2 JSON files (`active.<locale>.json`).
pub fn emit_go_i18n_json(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_go_i18n(catalog, target, false)
}

/// Emits Go `go-i18n` v2 TOML files (`active.<locale>.toml`).
pub fn emit_go_i18n_toml(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_go_i18n(catalog, target, true)
}

fn emit_go_i18n(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    is_toml: bool,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        if is_toml {
            let mut map: IndexMap<String, GoI18nMessage> = IndexMap::new();
            for entry in &entries {
                let msg = build_go_i18n_message(entry, target, &locale_str, &mut diagnostics);
                map.insert(entry.key.clone(), msg);
            }
            let body = toml::to_string_pretty(&map)
                .map_err(|e| PolyglotError::InvalidConfig(format!("go-i18n TOML error: {e}")))?;
            let content = format!("# {preamble}\n\n{body}");
            files.push(CompiledFile::text(
                PathBuf::from(format!("active.{locale_str}.toml")),
                content,
            ));
        } else {
            let mut map: IndexMap<String, GoI18nJsonEntry> = IndexMap::new();
            map.insert(
                "$comment".to_string(),
                GoI18nJsonEntry::Comment(preamble.clone()),
            );
            for entry in &entries {
                let msg = build_go_i18n_message(entry, target, &locale_str, &mut diagnostics);
                map.insert(entry.key.clone(), GoI18nJsonEntry::Message(msg));
            }
            let json = serde_json::to_string_pretty(&map)?;
            files.push(CompiledFile::text(
                PathBuf::from(format!("active.{locale_str}.json")),
                format!("{json}\n"),
            ));
        }
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}

fn build_go_i18n_message(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> GoI18nMessage {
    let description = if target.include_comments {
        entry
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        None
    };

    let format_inline = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{{.{name}}}}}"),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            diags.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "function '{name}(...)' in '{}' is not natively supported by {}; emitting Go template placeholder",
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
            format!("{{{{.{var}}}}}")
        }
        _ => String::new(),
    };

    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let mut msg = GoI18nMessage {
                description,
                ..Default::default()
            };
            for variant in variants {
                let mut combined = Pattern {
                    elements: prefix.to_vec(),
                };
                combined.elements.extend(variant.pattern.elements.clone());
                combined.elements.extend_from_slice(suffix);
                let rendered = render_flat_pattern(
                    &combined,
                    target,
                    locale,
                    entry,
                    diagnostics,
                    &format_inline,
                );
                match &variant.key {
                    VariantKey::Identifier(id) => match id.as_str() {
                        "zero" => msg.zero = Some(rendered),
                        "one" => msg.one = Some(rendered),
                        "two" => msg.two = Some(rendered),
                        "few" => msg.few = Some(rendered),
                        "many" => msg.many = Some(rendered),
                        "other" => msg.other = rendered,
                        _ => {}
                    },
                    VariantKey::Number(num) if num == "0" => {
                        msg.zero = Some(rendered);
                    }
                    VariantKey::Number(num) => {
                        diagnostics.push(
                            CompilerDiagnostic::warning(
                                WarningCode::UnsupportedExactNumericSelector,
                                format!(
                                    "exact numeric selector '[{num}]' in '{}' is not natively supported by {}",
                                    entry.key,
                                    target.format.display_name()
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
            if msg.other.is_empty()
                && let Some(def) = default_variant(variants)
            {
                let mut combined = Pattern {
                    elements: prefix.to_vec(),
                };
                combined.elements.extend(def.pattern.elements.clone());
                combined.elements.extend_from_slice(suffix);
                msg.other = render_flat_pattern(
                    &combined,
                    target,
                    locale,
                    entry,
                    diagnostics,
                    &format_inline,
                );
            }
            return msg;
        }

        // Non-plural enum selector (e.g. gender) is not supported natively in go-i18n.
        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "non-plural select expression in '{}' is not natively supported by {}; emitting default variant",
                    entry.key,
                    target.format.display_name()
                ),
            )
            .with_target(&target.id, target.format)
            .with_locale(locale)
            .with_message_id(&entry.key)
            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
        );
        let mut combined = Pattern {
            elements: prefix.to_vec(),
        };
        if let Some(def) = default_variant(variants) {
            combined.elements.extend(def.pattern.elements.clone());
        }
        combined.elements.extend_from_slice(suffix);
        let other = render_flat_pattern(
            &combined,
            target,
            locale,
            entry,
            diagnostics,
            &format_inline,
        );
        return GoI18nMessage {
            description,
            other,
            ..Default::default()
        };
    }

    let other = render_flat_pattern(
        &entry.pattern,
        target,
        locale,
        entry,
        diagnostics,
        &format_inline,
    );
    GoI18nMessage {
        description,
        other,
        ..Default::default()
    }
}
