//! Importers for Generic TOML, Chrome Extension JSON, React Intl (FormatJS) JSON,
//! Angular Translate (`@ngx-translate`) JSON, and Nette NEON (`.neon`).

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use crate::importers::common::{
    clean_comment, get_or_create_locale, insert_imported_message, parse_icu_v1_pattern,
    parse_mustache_pattern,
};
use crate::importers::php_yaml::import_yaml_or_ruby;
use crate::ir::{LocaleResource, Pattern, PatternElement};
use indexmap::IndexMap;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Imports a generic flat or nested TOML localization file, preserving `#` translator comments.
pub fn import_generic_toml(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let val: toml::Value = toml::from_str(content).map_err(|e| {
        PolyglotError::InvalidConfig(format!("invalid TOML {}: {e}", path.display()))
    })?;
    let Some(table) = val.as_table() else {
        return Ok(());
    };
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    let comments = extract_toml_key_comments(content);
    let mut flat = Vec::new();
    flatten_toml_table(table, "", &mut flat);

    for (key, s) in flat {
        let comment = comments.get(&key).cloned().or_else(|| {
            key.rsplit_once('.')
                .and_then(|(_, leaf)| comments.get(leaf).cloned())
        });
        let pattern = parse_icu_v1_pattern(&s, false);
        insert_imported_message(res, key, pattern, comment, Some(path), None);
    }

    Ok(())
}

fn flatten_toml_table(
    table: &toml::map::Map<String, toml::Value>,
    prefix: &str,
    out: &mut Vec<(String, String)>,
) {
    for (k, v) in table {
        let full = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            toml::Value::String(s) => out.push((full, s.clone())),
            toml::Value::Table(child) => flatten_toml_table(child, &full, out),
            _ => {}
        }
    }
}

fn extract_toml_key_comments(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut pending: Vec<String> = Vec::new();
    let mut section = String::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            pending.clear();
            continue;
        }
        if let Some(cmt) = trimmed.strip_prefix('#') {
            if let Some(cleaned) = clean_comment(Some(cmt.to_string())) {
                pending.push(cleaned);
            }
            continue;
        }
        if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
            && !inner.starts_with('[')
        {
            section = inner.trim().to_string();
            pending.clear();
            continue;
        }
        if let Some((lhs, _)) = trimmed.split_once('=') {
            let key = lhs.trim().trim_matches('"').trim_matches('\'');
            if !key.is_empty() && !pending.is_empty() {
                let full = if section.is_empty() {
                    key.to_string()
                } else {
                    format!("{section}.{key}")
                };
                map.insert(full, pending.join("\n"));
            }
            pending.clear();
        }
    }
    map
}

/// Imports a Chrome Extension `_locales/<locale>/messages.json` file, preserving `description`
/// translator notes and `$PLACEHOLDER$` variables.
pub fn import_chrome_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let val: JsonValue = serde_json::from_str(content)?;
    let Some(obj) = val.as_object() else {
        return Ok(());
    };
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    for (key, entry) in obj {
        if key == "$comment" {
            continue;
        }
        let Some(map) = entry.as_object() else {
            continue;
        };
        let Some(msg) = map.get("message").and_then(JsonValue::as_str) else {
            continue;
        };
        let comment = clean_comment(
            map.get("description")
                .and_then(JsonValue::as_str)
                .map(str::to_string),
        );
        let pattern = parse_chrome_placeholders(msg);
        insert_imported_message(res, key.clone(), pattern, comment, Some(path), None);
    }

    Ok(())
}

fn try_parse_chrome_token(chars: &[char], start: usize) -> Option<(String, usize)> {
    let end = (start + 1..chars.len()).find(|&idx| chars[idx] == '$')?;
    let token: String = chars[start + 1..end].iter().collect();
    if token.is_empty() || !token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some((token.to_ascii_lowercase(), end + 1))
}

fn parse_chrome_placeholders(input: &str) -> Pattern {
    let mut elements = Vec::new();
    let mut text = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '$' {
            text.push('$');
            i += 2;
            continue;
        }
        if chars[i] == '$'
            && let Some((var_name, next_idx)) = try_parse_chrome_token(&chars, i)
        {
            if !text.is_empty() {
                elements.push(PatternElement::Text(std::mem::take(&mut text)));
            }
            elements.push(PatternElement::Variable(var_name));
            i = next_idx;
            continue;
        }
        text.push(chars[i]);
        i += 1;
    }

    if !text.is_empty() {
        elements.push(PatternElement::Text(text));
    }
    Pattern { elements }
}

/// Imports a React Intl / FormatJS descriptor JSON file (`{ "key": { "defaultMessage": "...",
/// "description": "..." } }`), preserving `description` notes and ICU v1 plurals/placeholders.
pub fn import_react_intl_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let val: JsonValue = serde_json::from_str(content)?;
    let Some(obj) = val.as_object() else {
        return Ok(());
    };
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    for (key, entry) in obj {
        if key == "$comment" {
            continue;
        }
        let Some(map) = entry.as_object() else {
            continue;
        };
        let Some(msg) = map.get("defaultMessage").and_then(JsonValue::as_str) else {
            continue;
        };
        let comment = clean_comment(
            map.get("description")
                .and_then(JsonValue::as_str)
                .map(str::to_string),
        );
        let pattern = parse_icu_v1_pattern(msg, false);
        insert_imported_message(res, key.clone(), pattern, comment, Some(path), None);
    }

    Ok(())
}

/// Imports an Angular Translate (`@ngx-translate`) nested JSON file using `{{param}}` interpolation.
pub fn import_angular_translate_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let val: JsonValue = serde_json::from_str(content)?;
    let Some(obj) = val.as_object() else {
        return Ok(());
    };
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    let mut flat = Vec::new();
    flatten_ngx_json(obj, "", &mut flat);
    for (key, s) in flat {
        let pattern = parse_mustache_pattern(&s);
        insert_imported_message(res, key, pattern, None, Some(path), None);
    }
    Ok(())
}

fn flatten_ngx_json(
    obj: &serde_json::Map<String, JsonValue>,
    prefix: &str,
    out: &mut Vec<(String, String)>,
) {
    for (k, v) in obj {
        if k == "$comment" {
            continue;
        }
        let full = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            JsonValue::String(s) => out.push((full, s.clone())),
            JsonValue::Object(child) => flatten_ngx_json(child, &full, out),
            _ => {}
        }
    }
}

/// Imports a Nette NEON (`.neon`) localization file, supporting `#` comments, nested keys,
/// `key: value` / `key = value`, `{var}` placeholders, and CLDR plural sub-maps.
pub fn import_nette_neon(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    // Normalize NEON's optional `=` key-value delimiter and leading tabs to YAML-compatible spaces.
    let mut normalized = String::with_capacity(content.len());
    for raw_line in content.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let leading_tabs = line.bytes().take_while(|&b| b == b'\t').count();
        if leading_tabs > 0 {
            for _ in 0..leading_tabs {
                normalized.push_str("  ");
            }
            normalized.push_str(&line[leading_tabs..]);
        } else {
            normalized.push_str(line);
        }
        normalized.push('\n');
    }
    import_yaml_or_ruby(path, &normalized, locale_tag, false, source_format, locales)
}
