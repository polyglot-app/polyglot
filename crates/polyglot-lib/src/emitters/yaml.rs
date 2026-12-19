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

enum YamlNode {
    Leaf {
        value: String,
        comment: Option<String>,
    },
    PluralMap {
        forms: IndexMap<String, String>,
        comment: Option<String>,
    },
    Object(IndexMap<String, YamlNode>),
}

/// Emits generic nested YAML localization files (`<locale>.yaml`) for Symfony, Rails, and generic
/// YAML localization workflows.
pub fn emit_yaml(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    emit_yaml_common(catalog, target, false)
}

/// Emits Ruby on Rails i18n YAML files (`<locale>.yml`) wrapped under a top-level `<locale>:`
/// root key, using `%{var}` interpolation and CLDR plural sub-maps (`zero`/`one`/`other`).
pub fn emit_ruby_i18n(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    emit_yaml_common(catalog, target, true)
}

fn emit_yaml_common(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    is_ruby_i18n: bool,
) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);
        let tree = build_yaml_tree(
            &entries,
            target,
            &locale_str,
            is_ruby_i18n,
            &mut diagnostics,
        );

        let mut yaml = format!("# {preamble}\n");
        if is_ruby_i18n {
            yaml.push('\n');
            yaml.push_str(&format_yaml_key(&locale_str));
            yaml.push_str(":\n");
            write_yaml_map(&tree, 1, target.include_comments, &mut yaml);
        } else if !tree.is_empty() {
            yaml.push('\n');
            write_yaml_map(&tree, 0, target.include_comments, &mut yaml);
        }

        let ext = if is_ruby_i18n { "yml" } else { "yaml" };
        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}.{ext}")),
            yaml,
        ));
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    }
}

fn build_yaml_tree(
    entries: &[FlattenedEntry],
    target: &TargetConfig,
    locale: &str,
    is_ruby_i18n: bool,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> IndexMap<String, YamlNode> {
    let mut root: IndexMap<String, YamlNode> = IndexMap::new();
    let leaf_keys: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();

    for entry in entries {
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

        let node = build_yaml_entry_node(entry, comment, target, locale, is_ruby_i18n, diagnostics);
        let segments = safe_segments(&entry.key, &leaf_keys);
        insert_yaml_node(&mut root, &segments, node);
    }

    root
}

fn build_yaml_entry_node(
    entry: &FlattenedEntry,
    comment: Option<String>,
    target: &TargetConfig,
    locale: &str,
    is_ruby_i18n: bool,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> YamlNode {
    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let mut forms = IndexMap::new();
            for v in variants {
                let form_key = match &v.key {
                    VariantKey::Number(n) if n == "0" => "zero".to_string(),
                    VariantKey::Number(n) if n == "1" => "one".to_string(),
                    VariantKey::Number(n) => n.clone(),
                    VariantKey::Identifier(k) => k.clone(),
                };
                let mut combined = prefix.to_vec();
                combined.extend(v.pattern.elements.clone());
                combined.extend_from_slice(suffix);
                let pat = Pattern { elements: combined };
                let rendered = format_yaml_pattern(&pat, is_ruby_i18n);
                forms.insert(form_key, rendered);
            }
            return YamlNode::PluralMap { forms, comment };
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
        let pat = Pattern { elements: combined };
        return YamlNode::Leaf {
            value: format_yaml_pattern(&pat, is_ruby_i18n),
            comment,
        };
    }

    let value = format_yaml_pattern(&entry.pattern, is_ruby_i18n);
    YamlNode::Leaf { value, comment }
}

fn format_yaml_pattern(pattern: &Pattern, is_ruby_i18n: bool) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t)
            | PatternElement::StringLiteral(t)
            | PatternElement::NumberLiteral(t) => out.push_str(t),
            PatternElement::Variable(v) => {
                if is_ruby_i18n {
                    out.push_str(&format!("%{{{v}}}"));
                } else {
                    out.push_str(&format!("{{{v}}}"));
                }
            }
            PatternElement::FunctionCall { positional, .. } => {
                if let Some(var) = positional.first().and_then(|a| a.primary_var_name()) {
                    if is_ruby_i18n {
                        out.push_str(&format!("%{{{var}}}"));
                    } else {
                        out.push_str(&format!("{{{var}}}"));
                    }
                }
            }
            PatternElement::Select { variants, .. } => {
                if let Some(def) = default_variant(variants) {
                    out.push_str(&format_yaml_pattern(&def.pattern, is_ruby_i18n));
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                if let Some(def) = variants.iter().find(|v| v.is_default).or(variants.first()) {
                    out.push_str(&format_yaml_pattern(&def.pattern, is_ruby_i18n));
                }
            }
            PatternElement::TermRef { id, .. } | PatternElement::MessageRef { id, .. } => {
                if is_ruby_i18n {
                    out.push_str(&format!("%{{{id}}}"));
                } else {
                    out.push_str(&format!("{{{id}}}"));
                }
            }
            PatternElement::Markup { .. } => {}
        }
    }
    out
}

fn safe_segments(key: &str, leaf_keys: &HashSet<&str>) -> Vec<String> {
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

fn insert_yaml_node(map: &mut IndexMap<String, YamlNode>, segments: &[String], node: YamlNode) {
    let Some((first, rest)) = segments.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.insert(first.clone(), node);
        return;
    }
    let child = map
        .entry(first.clone())
        .or_insert_with(|| YamlNode::Object(IndexMap::new()));
    if let YamlNode::Object(sub) = child {
        insert_yaml_node(sub, rest, node);
    } else {
        map.insert(segments.join("."), node);
    }
}

fn write_yaml_map(
    map: &IndexMap<String, YamlNode>,
    indent: usize,
    include_comments: bool,
    out: &mut String,
) {
    let pad = "  ".repeat(indent);
    for (key, node) in map {
        let yaml_key = format_yaml_key(key);
        match node {
            YamlNode::Leaf { value, comment } => {
                if include_comments && let Some(c) = comment {
                    write_yaml_comment(out, &pad, c);
                }
                out.push_str(&pad);
                out.push_str(&yaml_key);
                out.push_str(": ");
                out.push_str(&format_yaml_double_quoted(value));
                out.push('\n');
            }
            YamlNode::PluralMap { forms, comment } => {
                if include_comments && let Some(c) = comment {
                    write_yaml_comment(out, &pad, c);
                }
                out.push_str(&pad);
                out.push_str(&yaml_key);
                out.push_str(":\n");
                let child_pad = "  ".repeat(indent + 1);
                for (form_key, form_val) in forms {
                    out.push_str(&child_pad);
                    out.push_str(&format_yaml_key(form_key));
                    out.push_str(": ");
                    out.push_str(&format_yaml_double_quoted(form_val));
                    out.push('\n');
                }
            }
            YamlNode::Object(children) => {
                out.push_str(&pad);
                out.push_str(&yaml_key);
                out.push_str(":\n");
                write_yaml_map(children, indent + 1, include_comments, out);
            }
        }
    }
}

fn write_yaml_comment(out: &mut String, pad: &str, comment: &str) {
    for line in comment.lines() {
        out.push_str(pad);
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push_str("#\n");
        } else {
            out.push_str("# ");
            out.push_str(trimmed);
            out.push('\n');
        }
    }
}

fn format_yaml_key(key: &str) -> String {
    let lower = key.to_ascii_lowercase();
    let is_reserved = matches!(
        lower.as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~" | ""
    );
    let safe_chars = key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    let starts_ok = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !is_reserved && safe_chars && starts_ok {
        key.to_string()
    } else {
        format_yaml_double_quoted(key)
    }
}

fn format_yaml_double_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
