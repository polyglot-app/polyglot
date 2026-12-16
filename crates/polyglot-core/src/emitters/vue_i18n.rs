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
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Internal tree node for building deterministic nested Vue I18n objects (JSON & YAML).
enum VueNode {
    Leaf {
        value: String,
        comment: Option<String>,
    },
    Object(IndexMap<String, VueNode>),
}

/// Emits Vue I18n nested JSON files (`<locale>.json`).
pub fn emit_vue_i18n_json(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let tree = build_vue_tree(&entries, target, &locale_str, &mut diagnostics);
        let mut root = Map::new();
        root.insert("$comment".to_string(), Value::String(preamble.clone()));
        for (k, node) in tree {
            root.insert(k, vue_node_to_json(&node));
        }

        let json = serde_json::to_string_pretty(&Value::Object(root))?;
        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}.json")),
            format!("{json}\n"),
        ));
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}

/// Emits Vue I18n nested YAML 1.2 files (`<locale>.yaml`) using a deterministic,
/// zero-dependency YAML serializer.
pub fn emit_vue_i18n_yaml(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let tree = build_vue_tree(&entries, target, &locale_str, &mut diagnostics);
        let mut yaml = format!("# {preamble}\n");
        if !tree.is_empty() {
            yaml.push('\n');
            write_yaml_map(&tree, 0, target.include_comments, &mut yaml);
        }

        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}.yaml")),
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

fn build_vue_tree(
    entries: &[FlattenedEntry],
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> IndexMap<String, VueNode> {
    let mut root: IndexMap<String, VueNode> = IndexMap::new();

    // Detect keys that are both a leaf and a prefix of another key (e.g. `greeting` + `greeting.tooltip`).
    let leaf_keys: std::collections::HashSet<&str> =
        entries.iter().map(|e| e.key.as_str()).collect();

    for entry in entries {
        let value = render_vue_value(entry, target, locale, diagnostics);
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

        let parts: Vec<&str> = entry.key.split('.').filter(|s| !s.is_empty()).collect();
        // If any strict prefix is itself a leaf key, keep this key flat at root to avoid collision.
        let collides_with_leaf = (1..parts.len()).any(|len| {
            let prefix = parts[..len].join(".");
            leaf_keys.contains(prefix.as_str())
        });

        if parts.len() <= 1 || collides_with_leaf {
            root.insert(entry.key.clone(), VueNode::Leaf { value, comment });
        } else {
            insert_nested(&mut root, &parts, value, comment);
        }
    }

    root
}

fn insert_nested(
    map: &mut IndexMap<String, VueNode>,
    parts: &[&str],
    value: String,
    comment: Option<String>,
) {
    if parts.len() == 1 {
        map.insert(parts[0].to_string(), VueNode::Leaf { value, comment });
        return;
    }
    let head = parts[0].to_string();
    let child = map
        .entry(head)
        .or_insert_with(|| VueNode::Object(IndexMap::new()));
    if let VueNode::Object(child_map) = child {
        insert_nested(child_map, &parts[1..], value, comment);
    } else {
        // Fallback if a leaf already existed at this segment.
        map.insert(parts.join("."), VueNode::Leaf { value, comment });
    }
}

fn vue_node_to_json(node: &VueNode) -> Value {
    match node {
        VueNode::Leaf { value, .. } => Value::String(value.clone()),
        VueNode::Object(map) => {
            let mut obj = Map::new();
            for (k, v) in map {
                obj.insert(k.clone(), vue_node_to_json(v));
            }
            Value::Object(obj)
        }
    }
}

fn write_yaml_map(
    map: &IndexMap<String, VueNode>,
    indent: usize,
    include_comments: bool,
    out: &mut String,
) {
    let pad = " ".repeat(indent);
    for (key, node) in map {
        let formatted_key = format_yaml_key(key);
        match node {
            VueNode::Leaf { value, comment } => {
                if include_comments && let Some(comment) = comment {
                    write_yaml_comment(&pad, comment, out);
                }
                let formatted_val = format_yaml_double_quoted(value);
                out.push_str(&format!("{pad}{formatted_key}: {formatted_val}\n"));
            }
            VueNode::Object(child) => {
                if child.is_empty() {
                    out.push_str(&format!("{pad}{formatted_key}: {{}}\n"));
                } else {
                    out.push_str(&format!("{pad}{formatted_key}:\n"));
                    write_yaml_map(child, indent + 2, include_comments, out);
                }
            }
        }
    }
}

fn write_yaml_comment(pad: &str, comment: &str, out: &mut String) {
    for line in comment.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            out.push_str(&format!("{pad}# {trimmed}\n"));
        }
    }
}

/// Formats a YAML 1.2 mapping key, quoting whenever it could be misparsed as a boolean,
/// null, number, or YAML indicator.
fn format_yaml_key(key: &str) -> String {
    if is_safe_bare_yaml_key(key) {
        key.to_string()
    } else {
        format_yaml_double_quoted(key)
    }
}

fn is_safe_bare_yaml_key(key: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let lower = key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~" | ".nan" | ".inf" | "-.inf"
    ) {
        return false;
    }
    if key.parse::<f64>().is_ok() {
        return false;
    }
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Formats a string as a double-quoted YAML 1.2 scalar (strictly compatible with JSON escaping).
fn format_yaml_double_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn render_vue_value(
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
                        "function '{name}(...)' in '{}' is not natively supported by {}; emitting named placeholder",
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
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let mut zero_branch: Option<String> = None;
            let mut one_branch: Option<String> = None;
            let mut other_branch: Option<String> = None;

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
                )
                .replace('|', "{'|'}");

                match &variant.key {
                    VariantKey::Identifier(id) if id == "zero" => zero_branch = Some(rendered),
                    VariantKey::Identifier(id) if id == "one" => one_branch = Some(rendered),
                    VariantKey::Identifier(id) if id == "other" => other_branch = Some(rendered),
                    VariantKey::Number(n) if n == "0" => zero_branch = Some(rendered),
                    other_key => {
                        diagnostics.push(
                            CompilerDiagnostic::warning(
                                WarningCode::UnsupportedExactNumericSelector,
                                format!(
                                    "plural variant '[{}]' in '{}' cannot be represented in Vue I18n pipe-separated plurals",
                                    other_key.as_str(),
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

            let other = other_branch.unwrap_or_else(|| {
                default_variant(variants)
                    .map(|def| {
                        let mut combined = Pattern {
                            elements: prefix.to_vec(),
                        };
                        combined.elements.extend(def.pattern.elements.clone());
                        combined.elements.extend_from_slice(suffix);
                        render_flat_pattern(
                            &combined,
                            target,
                            locale,
                            entry,
                            diagnostics,
                            &format_inline,
                        )
                        .replace('|', "{'|'}")
                    })
                    .unwrap_or_default()
            });

            return match (zero_branch, one_branch) {
                (Some(zero), Some(one)) => format!("{zero} | {one} | {other}"),
                (None, Some(one)) => format!("{one} | {other}"),
                (Some(zero), None) => format!("{zero} | {other} | {other}"),
                (None, None) => other,
            };
        }

        // Non-plural enum selector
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
        return render_flat_pattern(
            &combined,
            target,
            locale,
            entry,
            diagnostics,
            &format_inline,
        );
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
