use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::ir::{
    InlineExpr, LocaleResource, MatchVariant, Pattern, PatternElement, ProjectCatalog,
    SelectVariant, SpanInfo,
};
use crate::resolver::{ResolveContext, resolve_pattern_for_target};
use serde::Serialize;
use std::collections::HashSet;
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

/// Single compiled output artifact produced by a target emitter.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CompiledFile {
    pub relative_path: PathBuf,
    pub content: String,
}

/// Output and diagnostics produced for one configured target.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TargetCompileResult {
    pub target_id: String,
    pub format: TargetFormat,
    pub files: Vec<CompiledFile>,
    pub diagnostics: Vec<CompilerDiagnostic>,
}

/// Resolved message or flattened attribute ready for target emission.
#[derive(Debug, Clone)]
pub struct FlattenedEntry {
    pub key: String,
    pub comment: Option<String>,
    pub pattern: Pattern,
    pub span: SpanInfo,
    pub is_attribute: bool,
}

/// Emits warnings for standalone `-term` definitions on targets without native term support.
pub fn warn_standalone_terms(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    if target.format.is_native_fluent() {
        return;
    }
    for (locale, resource) in &catalog.locales {
        for term in resource.terms.values() {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::UnsupportedTermDefinition,
                    format!(
                        "standalone Fluent term '-{}' is not natively supported by {}; term references are statically inlined",
                        term.id,
                        target.format.display_name()
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale.to_string())
                .with_message_id(format!("-{}", term.id))
                .with_location(term.span.file.clone(), term.span.line, term.span.column),
            );
        }
    }
}

/// Emits warnings when messages present in `source_locale` are missing in other locales.
pub fn warn_missing_locale_messages(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    let Some(source_res) = catalog.locales.get(&catalog.source_locale) else {
        return;
    };

    for (locale, resource) in &catalog.locales {
        if locale == &catalog.source_locale {
            continue;
        }
        for msg_id in source_res.messages.keys() {
            if !resource.messages.contains_key(msg_id) {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::MissingLocaleMessage,
                        format!(
                            "message '{msg_id}' exists in source locale '{}' but is missing in '{locale}'",
                            catalog.source_locale
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale.to_string())
                    .with_message_id(msg_id),
                );
            }
        }
    }
}

/// Resolves all messages and flattens attributes in a locale for non-Fluent targets.
pub fn resolve_locale_entries(
    resource: &LocaleResource,
    target: &TargetConfig,
    attribute_separator: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Vec<FlattenedEntry> {
    let locale_str = resource.locale.to_string();
    let mut entries = Vec::new();

    for msg in resource.messages.values() {
        if let Some(val) = &msg.value {
            let mut ctx = ResolveContext {
                resource,
                target_id: &target.id,
                target_format: target.format,
                locale: &locale_str,
                message_id: &msg.id,
                span: &msg.span,
                diagnostics,
            };
            let resolved = resolve_pattern_for_target(val, &mut ctx);
            entries.push(FlattenedEntry {
                key: msg.id.clone(),
                comment: msg.comment.clone(),
                pattern: resolved,
                span: msg.span.clone(),
                is_attribute: false,
            });
        }

        for (attr_name, attr_pat) in &msg.attributes {
            let flat_key = format!("{}{attribute_separator}{attr_name}", msg.id);
            if !target.format.is_native_fluent() && target.format != TargetFormat::RustKeys {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::FlattenedAttribute,
                        format!(
                            "Fluent attribute '{}.{attr_name}' is not natively supported by {}; flattened as '{flat_key}'",
                            msg.id,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&msg.id)
                    .with_location(msg.span.file.clone(), msg.span.line, msg.span.column),
                );
            }
            let mut ctx = ResolveContext {
                resource,
                target_id: &target.id,
                target_format: target.format,
                locale: &locale_str,
                message_id: &flat_key,
                span: &msg.span,
                diagnostics,
            };
            let resolved = resolve_pattern_for_target(attr_pat, &mut ctx);
            entries.push(FlattenedEntry {
                key: flat_key,
                comment: msg.comment.clone(),
                pattern: resolved,
                span: msg.span.clone(),
                is_attribute: true,
            });
        }
    }

    entries
}

/// Classification of a `PatternElement::Select`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectKind {
    /// All variants are CLDR plural keywords (`zero`, `one`, `two`, `few`, `many`, `other`).
    CldrPlural,
    /// Variants mix CLDR plural keywords and exact numeric keys (`0`, `1`, etc.).
    PluralWithNumeric,
    /// Arbitrary identifier / enum selector (e.g. `$gender -> [female] ...`).
    EnumSelect,
}

/// Classifies a `Select` expression by inspecting its variant keys.
pub fn classify_select(variants: &[SelectVariant]) -> SelectKind {
    let all_cldr = variants.iter().all(|v| v.key.is_cldr_plural_keyword());
    if all_cldr {
        return SelectKind::CldrPlural;
    }
    let has_cldr_other_or_one = variants
        .iter()
        .any(|v| matches!(v.key.as_str(), "one" | "other" | "few" | "many" | "two"));
    let all_plural_or_num = variants.iter().all(|v| {
        v.key.is_cldr_plural_keyword()
            || matches!(v.key, crate::ir::VariantKey::Number(_))
    });
    if has_cldr_other_or_one && all_plural_or_num {
        SelectKind::PluralWithNumeric
    } else {
        SelectKind::EnumSelect
    }
}

/// Decomposed top-level select expression: `(prefix, selector, variants, suffix)`.
pub type PrimarySelect<'a> = (
    &'a [PatternElement],
    &'a InlineExpr,
    &'a [SelectVariant],
    &'a [PatternElement],
);

/// Extracts the single top-level `Select` if the entire pattern is one select expression,
/// returning `(prefix_text, selector, variants, suffix_text)` if split cleanly, or `None` if no select.
pub fn find_primary_select(pattern: &Pattern) -> Option<PrimarySelect<'_>> {
    let idx = pattern
        .elements
        .iter()
        .position(|el| matches!(el, PatternElement::Select { .. }))?;
    if let PatternElement::Select { selector, variants } = &pattern.elements[idx] {
        Some((
            &pattern.elements[..idx],
            selector,
            variants.as_slice(),
            &pattern.elements[idx + 1..],
        ))
    } else {
        None
    }
}

/// Returns the default variant (marked `*`) or falls back to the last/first variant.
pub fn default_variant(variants: &[SelectVariant]) -> Option<&SelectVariant> {
    variants
        .iter()
        .find(|v| v.is_default)
        .or_else(|| variants.iter().find(|v| v.key.as_str() == "other"))
        .or_else(|| variants.last())
}

/// Returns the default variant (marked `*`) or falls back to the last variant.
pub fn default_match_variant(variants: &[MatchVariant]) -> Option<&MatchVariant> {
    variants
        .iter()
        .find(|v| v.is_default)
        .or_else(|| variants.last())
}

/// Emits an explicit warning when a multi-selector `.match` cannot be represented natively.
pub fn warn_multi_selector(
    target: &TargetConfig,
    locale: &str,
    entry: &FlattenedEntry,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    diagnostics.push(
        CompilerDiagnostic::warning(
            WarningCode::UnsupportedMultiSelector,
            format!(
                "multi-selector '.match' expression in '{}' is not supported natively by {}; using fallback variant",
                entry.key,
                target.format.display_name()
            ),
        )
        .with_target(&target.id, target.format)
        .with_locale(locale)
        .with_message_id(&entry.key)
        .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
    );
}
/// Collects variable names in first-seen order for positional placeholder formatting.
pub fn collect_ordered_vars(pattern: &Pattern) -> Vec<String> {
    let mut vars = Vec::new();
    let mut seen = HashSet::new();
    collect_vars_inner(pattern, &mut vars, &mut seen);
    vars
}

fn collect_vars_inner(pattern: &Pattern, vars: &mut Vec<String>, seen: &mut HashSet<String>) {
    for el in &pattern.elements {
        match el {
            PatternElement::Variable(name) => {
                if seen.insert(name.clone()) {
                    vars.push(name.clone());
                }
            }
            PatternElement::FunctionCall { positional, .. } => {
                for arg in positional {
                    if let Some(name) = arg.primary_var_name()
                        && seen.insert(name.to_string())
                    {
                        vars.push(name.to_string());
                    }
                }
            }
            PatternElement::Select { selector, variants } => {
                if let Some(name) = selector.primary_var_name()
                    && seen.insert(name.to_string())
                {
                    vars.push(name.to_string());
                }
                for v in variants {
                    collect_vars_inner(&v.pattern, vars, seen);
                }
            }
            PatternElement::MultiSelect {
                selectors,
                variants,
            } => {
                for sel in selectors {
                    if let Some(name) = sel.primary_var_name()
                        && seen.insert(name.to_string())
                    {
                        vars.push(name.to_string());
                    }
                }
                for v in variants {
                    collect_vars_inner(&v.pattern, vars, seen);
                }
            }
            PatternElement::Markup { .. } => {}
            _ => {}
        }
    }
}

/// Renders a pattern into a flat string using a caller-provided placeholder formatter.
/// Any nested or leftover `Select` expressions emit a warning and expand to their default branch.
pub fn render_flat_pattern<F>(
    pattern: &Pattern,
    target: &TargetConfig,
    locale: &str,
    entry: &FlattenedEntry,
    diagnostics: &mut Vec<CompilerDiagnostic>,
    format_inline: &F,
) -> String
where
    F: Fn(&PatternElement, &mut Vec<CompilerDiagnostic>) -> String,
{
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => out.push_str(t),
            PatternElement::StringLiteral(s) | PatternElement::NumberLiteral(s) => out.push_str(s),
            PatternElement::Select { variants, .. } => {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::NestedSelector,
                        format!(
                            "nested or inline select expression in '{}' cannot be represented in {}; using default variant",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
                if let Some(def) = default_variant(variants) {
                    out.push_str(&render_flat_pattern(
                        &def.pattern,
                        target,
                        locale,
                        entry,
                        diagnostics,
                        format_inline,
                    ));
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                warn_multi_selector(target, locale, entry, diagnostics);
                if let Some(def) = default_match_variant(variants) {
                    out.push_str(&render_flat_pattern(
                        &def.pattern,
                        target,
                        locale,
                        entry,
                        diagnostics,
                        format_inline,
                    ));
                }
            }
            PatternElement::Markup { .. } => {}
            other => out.push_str(&format_inline(other, diagnostics)),
        }
    }
    out
}

/// Maps a `LanguageIdentifier` to an Android `res/values*` directory name.
pub fn android_values_dir(locale: &LanguageIdentifier, source_locale: &LanguageIdentifier) -> String {
    if locale == source_locale {
        return "values".to_string();
    }
    let lang = locale.language.as_str();
    match (locale.script, locale.region) {
        (None, None) => format!("values-{lang}"),
        (None, Some(region)) => format!("values-{lang}-r{}", region.as_str()),
        (Some(script), None) => format!("values-b+{lang}+{}", script.as_str()),
        (Some(script), Some(region)) => {
            format!("values-b+{lang}+{}+{}", script.as_str(), region.as_str())
        }
    }
}

/// Normalizes an arbitrary Fluent key into an ASCII alphanumeric/underscore identifier.
pub fn sanitize_identifier_key(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Maps a `LanguageIdentifier` to Apple `.lproj` directory name (`en.lproj`, `pt-BR.lproj`).
pub fn apple_lproj_dir(locale: &LanguageIdentifier) -> String {
    format!("{locale}.lproj")
}
