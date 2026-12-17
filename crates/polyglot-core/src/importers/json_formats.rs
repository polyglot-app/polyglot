//! Importers for JSON-based localization formats:
//! - Flutter ARB (`.arb`)
//! - ICU MessageFormat v1 & v2 JSON (`.json`)
//! - i18next JSON v4 (`.json`)
//! - next-intl nested JSON (`.json`)
//! - Windows RESJSON (`.resjson`)
//! - Go `go-i18n` JSON (`.json`)
//! - Vue I18n JSON (`.json`)

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use crate::importers::common::{
    clean_comment, get_or_create_locale, insert_imported_message, parse_brace_pattern,
    parse_icu_v1_pattern, parse_mustache_pattern,
};
use crate::ir::{InlineExpr, LocaleResource, Pattern, PatternElement, SelectVariant, VariantKey};
use crate::parser::icu_mf2::parse_mf2_resource;
use indexmap::IndexMap;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Imports a Flutter `.arb` file (preserving `@key.description` comments and `@@locale`).
pub fn import_flutter_arb(
    path: &Path,
    content: &str,
    fallback_locale: Option<&str>,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<Option<String>, PolyglotError> {
    let root: Map<String, Value> = serde_json::from_str(content)?;
    let locale = root
        .get("@@locale")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| fallback_locale.map(str::to_string));

    let Some(ref loc) = locale else {
        return Ok(None);
    };
    let Some(res) = get_or_create_locale(locales, loc, source_format) else {
        return Ok(locale);
    };

    for (key, val) in &root {
        if key.starts_with('@') || key == "$comment" {
            continue;
        }
        let Some(text) = val.as_str() else {
            continue;
        };
        let meta_key = format!("@{key}");
        let comment = root
            .get(&meta_key)
            .and_then(Value::as_object)
            .and_then(|m| m.get("description"))
            .and_then(Value::as_str)
            .map(str::to_string);
        insert_imported_message(
            res,
            key.clone(),
            parse_icu_v1_pattern(text, false),
            comment,
            Some(path),
            None,
        );
    }

    Ok(locale)
}

/// Imports an ICU MessageFormat v1 flat JSON file.
pub fn import_icu_v1_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: Map<String, Value> = serde_json::from_str(content)?;
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let mut flat = Vec::new();
    flatten_json_strings(&root, "", &mut flat);
    for (key, text) in flat {
        insert_imported_message(
            res,
            key,
            parse_icu_v1_pattern(&text, false),
            None,
            Some(path),
            None,
        );
    }
    Ok(())
}

/// Imports an ICU MessageFormat v2 file (either Polyglot `.mf2` source or `<locale>.json` map).
pub fn import_icu_v2(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mf2"))
    {
        let parsed = parse_mf2_resource(content, path, locale_tag);
        res.resource_comments.extend(parsed.resource_comments);
        for (id, msg) in parsed.messages {
            res.messages.insert(id, msg);
        }
        return Ok(());
    }

    let root: Map<String, Value> = serde_json::from_str(content)?;
    let mut flat = Vec::new();
    flatten_json_strings(&root, "", &mut flat);
    for (key, mf2_body) in flat {
        let synthetic = if mf2_body.contains('\n') {
            let indented: String = mf2_body.lines().map(|l| format!("    {l}\n")).collect();
            format!("{key} =\n{indented}")
        } else {
            format!("{key} = {mf2_body}\n")
        };
        let parsed = parse_mf2_resource(&synthetic, path, locale_tag);
        if let Some((_, msg)) = parsed.messages.into_iter().next()
            && let Some(pat) = msg.value
        {
            insert_imported_message(res, key, pat, msg.comment, Some(path), None);
            continue;
        }
        insert_imported_message(
            res,
            key,
            parse_icu_v1_pattern(&mf2_body, false),
            None,
            Some(path),
            None,
        );
    }
    Ok(())
}

/// Imports an i18next JSON v4 file (reassembling `_zero`/`_one`/`_two`/`_few`/`_many`/`_other` plurals).
pub fn import_i18next_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: Map<String, Value> = serde_json::from_str(content)?;
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let mut flat = Vec::new();
    flatten_json_strings(&root, "", &mut flat);

    // Group plural suffix keys (`foo_one`, `foo_other`) into `Select` expressions.
    let mut plural_groups: IndexMap<String, Vec<(String, String)>> = IndexMap::new();
    let mut consumed_keys: HashSet<String> = HashSet::new();

    for (key, val) in &flat {
        if let Some((base, cat)) = split_i18next_plural_key(key) {
            plural_groups
                .entry(base.to_string())
                .or_default()
                .push((cat.to_string(), val.clone()));
            consumed_keys.insert(key.clone());
        }
    }

    // Only treat as a plural group if at least 2 forms exist or `_other` is present.
    let mut active_plurals: HashSet<String> = HashSet::new();
    for (base, forms) in &plural_groups {
        if forms.len() >= 2 || forms.iter().any(|(c, _)| c == "other") {
            active_plurals.insert(base.clone());
        } else {
            for (cat, _) in forms {
                consumed_keys.remove(&format!("{base}_{cat}"));
            }
        }
    }

    let mut emitted_plurals: HashSet<String> = HashSet::new();
    for (key, val) in &flat {
        if consumed_keys.contains(key) {
            if let Some((base, _)) = split_i18next_plural_key(key)
                && active_plurals.contains(base)
                && emitted_plurals.insert(base.to_string())
                && let Some(forms) = plural_groups.get(base)
            {
                let variants: Vec<SelectVariant> = forms
                    .iter()
                    .map(|(cat, text)| SelectVariant {
                        key: VariantKey::Identifier(cat.clone()),
                        is_default: cat == "other",
                        pattern: parse_mustache_pattern(text),
                    })
                    .collect();
                let pat = Pattern {
                    elements: vec![PatternElement::Select {
                        selector: InlineExpr::FunctionCall {
                            name: "NUMBER".to_string(),
                            positional: vec![InlineExpr::Variable("count".to_string())],
                            named: IndexMap::new(),
                        },
                        variants,
                    }],
                };
                insert_imported_message(res, base.to_string(), pat, None, Some(path), None);
            }
            continue;
        }
        insert_imported_message(
            res,
            key.clone(),
            parse_mustache_pattern(val),
            None,
            Some(path),
            None,
        );
    }

    Ok(())
}

fn split_i18next_plural_key(key: &str) -> Option<(&str, &str)> {
    for suffix in ["zero", "one", "two", "few", "many", "other"] {
        if let Some(base) = key.strip_suffix(&format!("_{suffix}"))
            && !base.is_empty()
        {
            return Some((base, suffix));
        }
    }
    None
}

/// Imports a `next-intl` nested JSON file (ICU MF1 + rich-text inline markup tags).
pub fn import_next_intl_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: Map<String, Value> = serde_json::from_str(content)?;
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let mut flat = Vec::new();
    flatten_json_strings(&root, "", &mut flat);
    for (key, text) in flat {
        insert_imported_message(
            res,
            key,
            parse_icu_v1_pattern(&text, true),
            None,
            Some(path),
            None,
        );
    }
    Ok(())
}

/// Imports a Windows `.resjson` file (preserving `_<key>.comment` sibling keys).
pub fn import_windows_resjson(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: Map<String, Value> = serde_json::from_str(content)?;
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    for (key, val) in &root {
        if key.starts_with('_') || key == "$comment" {
            continue;
        }
        let Some(text) = val.as_str() else {
            continue;
        };
        let comment_key = format!("_{key}.comment");
        let comment = root
            .get(&comment_key)
            .and_then(Value::as_str)
            .map(str::to_string);
        insert_imported_message(
            res,
            key.clone(),
            parse_brace_pattern(text),
            comment,
            Some(path),
            None,
        );
    }

    Ok(())
}

/// Imports a Go `go-i18n` JSON file (supporting both v2 object-map and array-of-objects layouts).
pub fn import_go_i18n_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: Value = serde_json::from_str(content)?;
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    match root {
        Value::Object(map) => {
            for (key, val) in map {
                if key == "$comment" {
                    continue;
                }
                if let Some((pat, comment)) = parse_go_i18n_value(&val) {
                    insert_imported_message(res, key, pat, comment, Some(path), None);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let Some(id) = obj
                    .get("id")
                    .or_else(|| obj.get("ID"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                if let Some((pat, comment)) = parse_go_i18n_value(&Value::Object(obj.clone())) {
                    insert_imported_message(res, id.to_string(), pat, comment, Some(path), None);
                }
            }
        }
        _ => {}
    }

    Ok(())
}

fn parse_go_i18n_value(val: &Value) -> Option<(Pattern, Option<String>)> {
    if let Some(s) = val.as_str() {
        return Some((parse_mustache_pattern(s), None));
    }
    let obj = val.as_object()?;
    let comment = obj
        .get("description")
        .and_then(Value::as_str)
        .and_then(|s| clean_comment(Some(s.to_string())));

    // Check plural forms (`zero`, `one`, `two`, `few`, `many`, `other`)
    let mut forms = Vec::new();
    for cat in ["zero", "one", "two", "few", "many", "other"] {
        if let Some(text) = obj.get(cat).and_then(Value::as_str) {
            forms.push((cat, text));
        }
    }
    if forms.len() == 1 && forms[0].0 == "other" {
        return Some((parse_mustache_pattern(forms[0].1), comment));
    }
    if !forms.is_empty() {
        let variants: Vec<SelectVariant> = forms
            .into_iter()
            .map(|(cat, text)| SelectVariant {
                key: VariantKey::Identifier(cat.to_string()),
                is_default: cat == "other",
                pattern: parse_mustache_pattern(text),
            })
            .collect();
        return Some((
            Pattern {
                elements: vec![PatternElement::Select {
                    selector: InlineExpr::FunctionCall {
                        name: "NUMBER".to_string(),
                        positional: vec![InlineExpr::Variable("Count".to_string())],
                        named: IndexMap::new(),
                    },
                    variants,
                }],
            },
            comment,
        ));
    }
    if let Some(trans) = obj.get("translation").and_then(Value::as_str) {
        return Some((parse_mustache_pattern(trans), comment));
    }
    None
}

/// Imports a Vue I18n nested JSON file (`{var}` placeholders and pipe-delimited plurals).
pub fn import_vue_i18n_json(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: Map<String, Value> = serde_json::from_str(content)?;
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let mut flat = Vec::new();
    flatten_json_strings(&root, "", &mut flat);
    for (key, text) in flat {
        insert_imported_message(res, key, parse_vue_pattern(&text), None, Some(path), None);
    }
    Ok(())
}

/// Parses a Vue I18n string value (handling pipe-separated plurals `zero | one | other`).
pub fn parse_vue_pattern(text: &str) -> Pattern {
    if text.contains(" | ") {
        let parts: Vec<&str> = text.split(" | ").collect();
        let cats: &[&str] = match parts.len() {
            2 => &["one", "other"],
            3 => &["zero", "one", "other"],
            _ => &[],
        };
        if !cats.is_empty() {
            let variants: Vec<SelectVariant> = parts
                .into_iter()
                .zip(cats.iter())
                .map(|(part, &cat)| SelectVariant {
                    key: VariantKey::Identifier(cat.to_string()),
                    is_default: cat == "other",
                    pattern: parse_brace_pattern(part.trim()),
                })
                .collect();
            return Pattern {
                elements: vec![PatternElement::Select {
                    selector: InlineExpr::FunctionCall {
                        name: "NUMBER".to_string(),
                        positional: vec![InlineExpr::Variable("count".to_string())],
                        named: IndexMap::new(),
                    },
                    variants,
                }],
            };
        }
    }
    parse_brace_pattern(text)
}

fn flatten_json_strings(map: &Map<String, Value>, prefix: &str, out: &mut Vec<(String, String)>) {
    for (k, v) in map {
        if k == "$comment" || k.starts_with("@@") {
            continue;
        }
        let full_key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        match v {
            Value::String(s) => out.push((full_key, s.clone())),
            Value::Object(child) => flatten_json_strings(child, &full_key, out),
            _ => {}
        }
    }
}
