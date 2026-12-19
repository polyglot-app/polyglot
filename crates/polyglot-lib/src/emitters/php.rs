use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_variant, find_primary_select, generated_preamble, resolve_locale_entries,
    warn_missing_locale_messages, warn_standalone_terms,
};
use crate::ir::{Pattern, PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use std::collections::HashSet;
use std::path::PathBuf;

enum PhpNode {
    Leaf {
        value: String,
        comment: Option<String>,
    },
    Array(IndexMap<String, PhpNode>),
}

/// Emits PHP associative array translation files (`<locale>/messages.php`) compatible with
/// Laravel, Symfony, and generic PHP localization workflows.
pub fn emit_php_array(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);
        let tree = build_php_tree(&entries, target, &locale_str, &mut diagnostics);

        let mut php = format!("<?php\n\n// {preamble}\n\nreturn [\n");
        write_php_array(&tree, 1, target.include_comments, &mut php);
        php.push_str("];\n");

        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}/messages.php")),
            php,
        ));
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    }
}

fn build_php_tree(
    entries: &[FlattenedEntry],
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> IndexMap<String, PhpNode> {
    let mut root: IndexMap<String, PhpNode> = IndexMap::new();
    let leaf_keys: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();

    for entry in entries {
        let value = render_laravel_value(entry, target, locale, diagnostics);
        let comment = if target.include_comments {
            entry
                .comment
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            None
        };
        let segments = safe_php_segments(&entry.key, &leaf_keys);
        insert_php_node(&mut root, &segments, PhpNode::Leaf { value, comment });
    }

    root
}

/// Renders a flattened IR entry using Laravel `:param` placeholders and pipe pluralization
/// (shared between PHP arrays and Laravel JSON).
pub(crate) fn render_laravel_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let mut zero_str = None;
            let mut one_str = None;
            let mut other_str = None;

            for v in variants {
                let mut combined = prefix.to_vec();
                combined.extend(v.pattern.elements.clone());
                combined.extend_from_slice(suffix);
                let pat = Pattern { elements: combined };
                let rendered = format_laravel_pattern(&pat);
                match &v.key {
                    VariantKey::Number(n) if n == "0" => zero_str = Some(rendered),
                    VariantKey::Identifier(k) if k == "zero" => zero_str = Some(rendered),
                    VariantKey::Number(n) if n == "1" => one_str = Some(rendered),
                    VariantKey::Identifier(k) if k == "one" => one_str = Some(rendered),
                    VariantKey::Identifier(k) if k == "other" => other_str = Some(rendered),
                    _ => {}
                }
            }

            let one = one_str.or_else(|| other_str.clone()).unwrap_or_default();
            let other = other_str.unwrap_or_else(|| one.clone());
            return if let Some(zero) = zero_str {
                format!("{{0}} {zero}|{{1}} {one}|[2,*] {other}")
            } else {
                format!("{one}|{other}")
            };
        }

        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "non-plural selector on '{}' flattened to default variant for {}",
                    entry.key,
                    target.format.display_name()
                ),
            )
            .with_target(&target.id, target.format)
            .with_locale(locale)
            .with_message_id(&entry.key)
            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
        );
        let mut combined = prefix.to_vec();
        if let Some(def) = default_variant(variants) {
            combined.extend(def.pattern.elements.clone());
        }
        combined.extend_from_slice(suffix);
        return format_laravel_pattern(&Pattern { elements: combined });
    }

    format_laravel_pattern(&entry.pattern)
}

pub(crate) fn format_laravel_pattern(pattern: &Pattern) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t)
            | PatternElement::StringLiteral(t)
            | PatternElement::NumberLiteral(t) => out.push_str(t),
            PatternElement::Variable(v) => {
                out.push(':');
                out.push_str(v);
            }
            PatternElement::FunctionCall { positional, .. } => {
                if let Some(v) = positional.first().and_then(|a| a.primary_var_name()) {
                    out.push(':');
                    out.push_str(v);
                }
            }
            PatternElement::Select { variants, .. } => {
                if let Some(def) = default_variant(variants) {
                    out.push_str(&format_laravel_pattern(&def.pattern));
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                if let Some(def) = variants.iter().find(|v| v.is_default).or(variants.first()) {
                    out.push_str(&format_laravel_pattern(&def.pattern));
                }
            }
            PatternElement::TermRef { id, .. } | PatternElement::MessageRef { id, .. } => {
                out.push(':');
                out.push_str(id);
            }
            PatternElement::Markup { .. } => {}
        }
    }
    out
}

fn safe_php_segments(key: &str, leaf_keys: &HashSet<&str>) -> Vec<String> {
    let parts: Vec<&str> = key.split('.').collect();
    if parts.len() <= 1 {
        return vec![key.to_string()];
    }
    let mut prefix = String::new();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            prefix.push('.');
        }
        prefix.push_str(part);
        if idx + 1 < parts.len() && leaf_keys.contains(prefix.as_str()) {
            return vec![key.to_string()];
        }
    }
    parts.into_iter().map(str::to_string).collect()
}

fn insert_php_node(map: &mut IndexMap<String, PhpNode>, segments: &[String], node: PhpNode) {
    let Some((first, rest)) = segments.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.insert(first.clone(), node);
        return;
    }
    let child = map
        .entry(first.clone())
        .or_insert_with(|| PhpNode::Array(IndexMap::new()));
    if let PhpNode::Array(sub) = child {
        insert_php_node(sub, rest, node);
    } else {
        map.insert(segments.join("."), node);
    }
}

fn write_php_array(
    map: &IndexMap<String, PhpNode>,
    indent: usize,
    include_comments: bool,
    out: &mut String,
) {
    let pad = "    ".repeat(indent);
    for (key, node) in map {
        let escaped_key = escape_php_single_quoted(key);
        match node {
            PhpNode::Leaf { value, comment } => {
                if include_comments && let Some(c) = comment {
                    write_php_comment(out, &pad, c);
                }
                let escaped_val = escape_php_single_quoted(value);
                out.push_str(&format!("{pad}'{escaped_key}' => '{escaped_val}',\n"));
            }
            PhpNode::Array(children) => {
                out.push_str(&format!("{pad}'{escaped_key}' => [\n"));
                write_php_array(children, indent + 1, include_comments, out);
                out.push_str(&format!("{pad}],\n"));
            }
        }
    }
}

fn write_php_comment(out: &mut String, pad: &str, comment: &str) {
    for line in comment.lines() {
        out.push_str(pad);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push_str("//\n");
        } else {
            out.push_str("// ");
            out.push_str(trimmed);
            out.push('\n');
        }
    }
}

fn escape_php_single_quoted(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c => out.push(c),
        }
    }
    out
}
