//! Emitters for Generic TOML, Chrome Extension JSON, React Intl (FormatJS) JSON,
//! Angular Translate (`@ngx-translate`) JSON, and Nette NEON (`.neon`).

use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, default_variant, find_primary_select,
    generated_preamble, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::emitters::icu::format_icu_v1_pattern;
use crate::emitters::yaml::emit_yaml;
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::path::PathBuf;

/// Emits generic TOML localization files (`<locale>.toml`) using ICU MessageFormat v1 strings
/// and `#` translator comments.
pub fn emit_toml(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut out = format!("# {preamble}\n\n");
        for entry in &entries {
            if target.include_comments
                && let Some(comment) = entry.comment.as_deref().map(str::trim)
                && !comment.is_empty()
            {
                append_hash_comment(&mut out, comment);
            }
            let rendered =
                format_icu_v1_pattern(&entry.pattern, entry, &locale_str, target, &mut diagnostics);
            let k = format_toml_key(&entry.key);
            let v = format_toml_string(&rendered);
            out.push_str(&format!("{k} = {v}\n"));
        }

        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}.toml")),
            out,
        ));
    }

    TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    }
}

fn append_hash_comment(out: &mut String, comment: &str) {
    for line in comment.lines() {
        let t = line.trim();
        if t.is_empty() {
            out.push_str("#\n");
        } else {
            out.push_str(&format!("# {t}\n"));
        }
    }
}

fn format_toml_key(key: &str) -> String {
    let bare_ok = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    if bare_ok {
        key.to_string()
    } else {
        format_toml_string(key)
    }
}

fn format_toml_string(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for ch in val.chars() {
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

/// Emits Chrome Extension `_locales/<locale>/messages.json` files with `$PLACEHOLDER$` tokens
/// and translator `description` fields.
pub fn emit_chrome_json(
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
        let chrome_loc = locale_str.replace('-', "_");
        let entries = resolve_locale_entries(resource, target, "_", &mut diagnostics);

        let mut root = Map::new();
        let mut meta = Map::new();
        meta.insert("message".to_string(), Value::String(String::new()));
        meta.insert("description".to_string(), Value::String(preamble.clone()));
        root.insert("$comment".to_string(), Value::Object(meta));

        for entry in &entries {
            let safe_key = sanitize_chrome_key(&entry.key);
            let (msg_text, placeholders) =
                render_chrome_message(entry, target, &locale_str, &mut diagnostics);

            let mut item = Map::new();
            item.insert("message".to_string(), Value::String(msg_text));
            if target.include_comments
                && let Some(comment) = entry.comment.as_deref().map(str::trim)
                && !comment.is_empty()
            {
                item.insert(
                    "description".to_string(),
                    Value::String(comment.to_string()),
                );
            }
            if !placeholders.is_empty() {
                let mut ph_map = Map::new();
                for (idx, var) in placeholders.iter().enumerate() {
                    let mut ph = Map::new();
                    ph.insert(
                        "content".to_string(),
                        Value::String(format!("${}", idx + 1)),
                    );
                    ph_map.insert(var.clone(), Value::Object(ph));
                }
                item.insert("placeholders".to_string(), Value::Object(ph_map));
            }
            root.insert(safe_key, Value::Object(item));
        }

        let json = serde_json::to_string_pretty(&Value::Object(root))?;
        files.push(CompiledFile::text(
            PathBuf::from(format!("_locales/{chrome_loc}/messages.json")),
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

fn sanitize_chrome_key(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '@') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn render_chrome_message(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> (String, Vec<String>) {
    let mut vars: Vec<String> = Vec::new();
    let pat = if let Some((prefix, _selector, variants, suffix)) =
        find_primary_select(&entry.pattern)
    {
        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "selector on '{}' is unsupported in {}; using default variant",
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
        Pattern { elements: combined }
    } else {
        entry.pattern.clone()
    };

    let mut out = String::new();
    collect_chrome_pattern(&pat, &mut out, &mut vars);
    (out, vars)
}

fn collect_chrome_pattern(pattern: &Pattern, out: &mut String, vars: &mut Vec<String>) {
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t)
            | PatternElement::StringLiteral(t)
            | PatternElement::NumberLiteral(t) => out.push_str(&t.replace('$', "$$")),
            PatternElement::Variable(v) => {
                let lower = v.to_ascii_lowercase();
                if !vars.contains(&lower) {
                    vars.push(lower.clone());
                }
                out.push('$');
                out.push_str(&lower.to_ascii_uppercase());
                out.push('$');
            }
            PatternElement::FunctionCall { positional, .. } => {
                if let Some(v) = positional.first().and_then(|a| a.primary_var_name()) {
                    let lower = v.to_ascii_lowercase();
                    if !vars.contains(&lower) {
                        vars.push(lower.clone());
                    }
                    out.push('$');
                    out.push_str(&lower.to_ascii_uppercase());
                    out.push('$');
                }
            }
            PatternElement::Select { variants, .. } => {
                if let Some(def) = default_variant(variants) {
                    collect_chrome_pattern(&def.pattern, out, vars);
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                if let Some(def) = variants.iter().find(|v| v.is_default).or(variants.first()) {
                    collect_chrome_pattern(&def.pattern, out, vars);
                }
            }
            PatternElement::TermRef { id, .. } | PatternElement::MessageRef { id, .. } => {
                let lower = id.to_ascii_lowercase();
                if !vars.contains(&lower) {
                    vars.push(lower.clone());
                }
                out.push('$');
                out.push_str(&lower.to_ascii_uppercase());
                out.push('$');
            }
            PatternElement::Markup { .. } => {}
        }
    }
}

/// Emits React Intl / FormatJS descriptor JSON files (`<locale>.json`) with `defaultMessage`
/// (ICU MessageFormat v1) and `description` translator notes.
pub fn emit_react_intl_json(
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

        let mut root = Map::new();
        root.insert("$comment".to_string(), Value::String(preamble.clone()));

        for entry in &entries {
            let rendered =
                format_icu_v1_pattern(&entry.pattern, entry, &locale_str, target, &mut diagnostics);
            let mut item = Map::new();
            item.insert("defaultMessage".to_string(), Value::String(rendered));
            if target.include_comments
                && let Some(comment) = entry.comment.as_deref().map(str::trim)
                && !comment.is_empty()
            {
                item.insert(
                    "description".to_string(),
                    Value::String(comment.to_string()),
                );
            }
            root.insert(entry.key.clone(), Value::Object(item));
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

enum NgxNode {
    Leaf(String),
    Object(IndexMap<String, NgxNode>),
}

/// Emits Angular Translate (`@ngx-translate`) nested JSON files (`<locale>.json`) using
/// `{{param}}` Mustache interpolation.
pub fn emit_angular_translate_json(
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
        let leaf_keys: HashSet<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        let mut tree: IndexMap<String, NgxNode> = IndexMap::new();

        for entry in &entries {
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
            let rendered = render_ngx_value(entry, target, &locale_str, &mut diagnostics);
            let segments = safe_dot_segments(&entry.key, &leaf_keys);
            insert_ngx_node(&mut tree, &segments, NgxNode::Leaf(rendered));
        }

        let mut root = Map::new();
        root.insert("$comment".to_string(), Value::String(preamble.clone()));
        for (k, node) in tree {
            root.insert(k, ngx_node_to_json(&node));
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

fn render_ngx_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let pat = if let Some((prefix, _selector, variants, suffix)) =
        find_primary_select(&entry.pattern)
    {
        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "selector on '{}' is unsupported in {}; using default variant",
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
        Pattern { elements: combined }
    } else {
        entry.pattern.clone()
    };
    format_mustache_pattern(&pat)
}

fn format_mustache_pattern(pattern: &Pattern) -> String {
    let mut out = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t)
            | PatternElement::StringLiteral(t)
            | PatternElement::NumberLiteral(t) => out.push_str(t),
            PatternElement::Variable(v) => out.push_str(&format!("{{{{{v}}}}}")),
            PatternElement::FunctionCall { positional, .. } => {
                if let Some(v) = positional.first().and_then(|a| a.primary_var_name()) {
                    out.push_str(&format!("{{{{{v}}}}}"));
                }
            }
            PatternElement::Select { variants, .. } => {
                if let Some(def) = default_variant(variants) {
                    out.push_str(&format_mustache_pattern(&def.pattern));
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                if let Some(def) = variants.iter().find(|v| v.is_default).or(variants.first()) {
                    out.push_str(&format_mustache_pattern(&def.pattern));
                }
            }
            PatternElement::TermRef { id, .. } | PatternElement::MessageRef { id, .. } => {
                out.push_str(&format!("{{{{{id}}}}}"));
            }
            PatternElement::Markup { .. } => {}
        }
    }
    out
}

fn safe_dot_segments(key: &str, leaf_keys: &HashSet<&str>) -> Vec<String> {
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

fn insert_ngx_node(map: &mut IndexMap<String, NgxNode>, segments: &[String], node: NgxNode) {
    let Some((first, rest)) = segments.split_first() else {
        return;
    };
    if rest.is_empty() {
        map.insert(first.clone(), node);
        return;
    }
    let child = map
        .entry(first.clone())
        .or_insert_with(|| NgxNode::Object(IndexMap::new()));
    if let NgxNode::Object(sub) = child {
        insert_ngx_node(sub, rest, node);
    } else {
        map.insert(segments.join("."), node);
    }
}

fn ngx_node_to_json(node: &NgxNode) -> Value {
    match node {
        NgxNode::Leaf(s) => Value::String(s.clone()),
        NgxNode::Object(map) => {
            let mut obj = Map::new();
            for (k, v) in map {
                obj.insert(k.clone(), ngx_node_to_json(v));
            }
            Value::Object(obj)
        }
    }
}

/// Emits Nette NEON (`.neon`) localization files (`<locale>.neon`) using valid NEON 3.x
/// indentation-based key-value syntax, `#` comments, `{var}` placeholders, and plural sub-maps.
pub fn emit_nette_neon(catalog: &ProjectCatalog, target: &TargetConfig) -> TargetCompileResult {
    let mut res = emit_yaml(catalog, target);
    for file in &mut res.files {
        file.relative_path.set_extension("neon");
    }
    res
}
