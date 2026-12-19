//! Importers for Apple localization formats:
//! - Apple String Catalog (`.xcstrings`)
//! - Apple Legacy Strings (`.strings` + optional sibling `.stringsdict`)
//! - Apple Property List (`.plist`)
//! - Apple Xcode Localization Catalog (`.xcloc`)

use crate::config::SourceFormat;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::error::PolyglotError;
use crate::importers::common::{
    clean_comment, get_or_create_locale, infer_locale_from_path, insert_imported_message,
    parse_printf_pattern,
};
use crate::importers::xml_formats::import_xliff_str;
use crate::ir::{InlineExpr, LocaleResource, Pattern, PatternElement, SelectVariant, VariantKey};
use indexmap::IndexMap;
use plist::Value as PlistValue;
use quick_xml::Reader;
use quick_xml::events::Event;
use serde_json::Value as JsonValue;
use std::collections::HashMap;
use std::path::Path;
use unic_langid::LanguageIdentifier;
use walkdir::WalkDir;

/// Imports an Apple String Catalog (`.xcstrings`).
pub fn import_apple_xcstrings(
    path: &Path,
    content: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<Option<String>, PolyglotError> {
    let root: JsonValue = serde_json::from_str(content)?;
    let source_lang = root
        .get("sourceLanguage")
        .and_then(JsonValue::as_str)
        .map(str::to_string);

    let Some(strings) = root.get("strings").and_then(JsonValue::as_object) else {
        return Ok(source_lang);
    };

    for (key, entry) in strings {
        let comment = entry
            .get("comment")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
        let Some(locs) = entry.get("localizations").and_then(JsonValue::as_object) else {
            // Untranslated source-only key in xcstrings
            if let Some(ref src) = source_lang
                && let Some(res) = get_or_create_locale(locales, src, source_format)
            {
                insert_imported_message(
                    res,
                    key.clone(),
                    parse_printf_pattern(key),
                    comment.clone(),
                    Some(path),
                    None,
                );
            }
            continue;
        };

        for (loc_tag, loc_val) in locs {
            let Some(pattern) = parse_xcstrings_localization(loc_val) else {
                continue;
            };
            let Some(res) = get_or_create_locale(locales, loc_tag, source_format) else {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::SyntaxError,
                        format!("skipping invalid locale '{loc_tag}' in {}", path.display()),
                    )
                    .with_location(Some(path.to_path_buf()), None, None),
                );
                continue;
            };
            insert_imported_message(res, key.clone(), pattern, comment.clone(), Some(path), None);
        }
    }

    Ok(source_lang)
}

fn parse_xcstrings_localization(loc_val: &JsonValue) -> Option<Pattern> {
    if let Some(plural) = loc_val
        .get("variations")
        .and_then(|v| v.get("plural"))
        .and_then(JsonValue::as_object)
    {
        let mut variants = Vec::new();
        for (cat, branch) in plural {
            let Some(val) = branch
                .get("stringUnit")
                .and_then(|u| u.get("value"))
                .and_then(JsonValue::as_str)
            else {
                continue;
            };
            let is_default = cat == "other";
            variants.push(SelectVariant {
                key: VariantKey::Identifier(cat.clone()),
                is_default,
                pattern: parse_printf_pattern(val),
            });
        }
        if !variants.is_empty() {
            if !variants.iter().any(|v| v.is_default)
                && let Some(last) = variants.last_mut()
            {
                last.is_default = true;
            }
            return Some(Pattern {
                elements: vec![PatternElement::Select {
                    selector: InlineExpr::FunctionCall {
                        name: "NUMBER".to_string(),
                        positional: vec![InlineExpr::Variable("arg1".to_string())],
                        named: IndexMap::new(),
                    },
                    variants,
                }],
            });
        }
    }

    let val = loc_val
        .get("stringUnit")
        .and_then(|u| u.get("value"))
        .and_then(JsonValue::as_str)?;
    Some(parse_printf_pattern(val))
}

/// Imports an Apple `.strings` file (and optionally merges a sibling `.stringsdict` file).
pub fn import_apple_strings(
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
        .is_some_and(|e| e.eq_ignore_ascii_case("stringsdict"))
    {
        import_stringsdict_into(path, content, res)?;
        return Ok(());
    }

    for (key, value, comment, line) in parse_dot_strings(content) {
        insert_imported_message(
            res,
            key,
            parse_printf_pattern(&value),
            comment,
            Some(path),
            Some(line),
        );
    }

    // Automatically merge a sibling `.stringsdict` if present next to `.strings`.
    let sibling_dict = path.with_extension("stringsdict");
    if sibling_dict.is_file()
        && let Ok(dict_content) = std::fs::read_to_string(&sibling_dict)
    {
        let _ = import_stringsdict_into(&sibling_dict, &dict_content, res);
    }

    Ok(())
}

/// Lexes an Apple `.strings` file preserving `/* ... */` and `// ...` comments.
pub fn parse_dot_strings(content: &str) -> Vec<(String, String, Option<String>, usize)> {
    let mut entries = Vec::new();
    let normalized = if content.contains('\r') {
        std::borrow::Cow::Owned(content.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(content)
    };
    let chars: Vec<char> = normalized.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut pending_comment: Option<String> = None;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            if ch == '\n' {
                line += 1;
            }
            i += 1;
            continue;
        }

        // `/* block comment */`
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            let mut buf = String::new();
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                if chars[i] == '\n' {
                    line += 1;
                }
                buf.push(chars[i]);
                i += 1;
            }
            if i + 1 < chars.len() {
                i += 2;
            }
            if let Some(c) = clean_comment(Some(buf)) {
                pending_comment = Some(c);
            }
            continue;
        }

        // `// line comment`
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            let mut buf = String::new();
            while i < chars.len() && chars[i] != '\n' {
                buf.push(chars[i]);
                i += 1;
            }
            if let Some(c) = clean_comment(Some(buf)) {
                pending_comment = match pending_comment {
                    Some(prev) => Some(format!("{prev}\n{c}")),
                    None => Some(c),
                };
            }
            continue;
        }

        if ch == '"' {
            let entry_line = line;
            if let Some((key, val)) = read_dot_strings_entry(&chars, &mut i, &mut line) {
                entries.push((key, val, pending_comment.take(), entry_line));
            } else {
                pending_comment = None;
            }
            continue;
        }

        i += 1;
    }

    entries
}

fn read_dot_strings_entry(
    chars: &[char],
    i: &mut usize,
    line: &mut usize,
) -> Option<(String, String)> {
    let key = read_quoted_strings_literal(chars, i, line);
    skip_ws_and_comments(chars, i, line);
    if *i >= chars.len() || chars[*i] != '=' {
        return None;
    }
    *i += 1;
    skip_ws_and_comments(chars, i, line);
    if *i >= chars.len() || chars[*i] != '"' {
        return None;
    }
    let val = read_quoted_strings_literal(chars, i, line);
    skip_ws_and_comments(chars, i, line);
    if *i < chars.len() && chars[*i] == ';' {
        *i += 1;
    }
    Some((key, val))
}

fn read_quoted_strings_literal(chars: &[char], i: &mut usize, line: &mut usize) -> String {
    let mut out = String::new();
    if *i < chars.len() && chars[*i] == '"' {
        *i += 1;
    }
    while *i < chars.len() {
        let ch = chars[*i];
        if ch == '\\' && *i + 1 < chars.len() {
            let next = chars[*i + 1];
            match next {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
            *i += 2;
            continue;
        }
        if ch == '"' {
            *i += 1;
            break;
        }
        if ch == '\n' {
            *line += 1;
        }
        out.push(ch);
        *i += 1;
    }
    out
}

fn skip_ws_and_comments(chars: &[char], i: &mut usize, line: &mut usize) {
    while *i < chars.len() && chars[*i].is_whitespace() {
        if chars[*i] == '\n' {
            *line += 1;
        }
        *i += 1;
    }
}

fn import_stringsdict_into(
    path: &Path,
    content: &str,
    res: &mut LocaleResource,
) -> Result<(), PolyglotError> {
    let val = PlistValue::from_reader_xml(content.as_bytes())?;
    let Some(dict) = val.as_dictionary() else {
        return Ok(());
    };
    let comments = scan_xml_plist_comments(content);

    for (key, entry_val) in dict {
        let Some(entry_dict) = entry_val.as_dictionary() else {
            continue;
        };
        let Some(pattern) = parse_stringsdict_entry(entry_dict) else {
            continue;
        };
        let comment = comments.get(key).cloned();
        insert_imported_message(res, key.clone(), pattern, comment, Some(path), None);
    }
    Ok(())
}

fn parse_stringsdict_entry(dict: &plist::Dictionary) -> Option<Pattern> {
    let mut variants = Vec::new();
    let mut var_name = "count".to_string();

    for (k, v) in dict {
        if k == "NSStringLocalizedFormatKey" {
            continue;
        }
        let Some(rule_dict) = v.as_dictionary() else {
            continue;
        };
        var_name = k.clone();
        for cat in ["zero", "one", "two", "few", "many", "other"] {
            if let Some(text) = rule_dict.get(cat).and_then(PlistValue::as_string) {
                variants.push(SelectVariant {
                    key: VariantKey::Identifier(cat.to_string()),
                    is_default: cat == "other",
                    pattern: parse_printf_pattern(text),
                });
            }
        }
        break;
    }

    if variants.is_empty() {
        return None;
    }
    if !variants.iter().any(|v| v.is_default)
        && let Some(last) = variants.last_mut()
    {
        last.is_default = true;
    }
    Some(Pattern {
        elements: vec![PatternElement::Select {
            selector: InlineExpr::FunctionCall {
                name: "NUMBER".to_string(),
                positional: vec![InlineExpr::Variable(var_name)],
                named: IndexMap::new(),
            },
            variants,
        }],
    })
}

/// Imports an Apple Property List (`.plist`) flat key-value string dictionary.
pub fn import_apple_plist(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let val = PlistValue::from_reader_xml(content.as_bytes())?;
    let Some(dict) = val.as_dictionary() else {
        return Ok(());
    };
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let comments = scan_xml_plist_comments(content);

    for (key, v) in dict {
        let Some(text) = v.as_string() else {
            continue;
        };
        insert_imported_message(
            res,
            key.clone(),
            parse_printf_pattern(text),
            comments.get(key).cloned(),
            Some(path),
            None,
        );
    }
    Ok(())
}

/// Scans XML `<plist>` `<dict>` comments immediately preceding `<key>...</key>` tags.
fn scan_xml_plist_comments(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut reader = Reader::from_str(content);
    let mut pending_comment: Option<String> = None;
    let mut in_key = false;
    let mut key_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Comment(e)) => {
                let raw = e.xml10_content().into_owned();
                if let Some(cleaned) = clean_comment(Some(raw)) {
                    pending_comment = Some(cleaned);
                }
            }
            Ok(Event::Start(ref e)) if e.name().as_ref() == "key" => {
                in_key = true;
                key_buf.clear();
            }
            Ok(Event::Text(e)) if in_key => {
                key_buf.push_str(&e.xml10_content());
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == "key" => {
                if let Some(c) = pending_comment.take() {
                    map.insert(std::mem::take(&mut key_buf), c);
                }
                in_key = false;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

/// Imports an Apple `.xcloc` bundle directory (reading `contents.json` and embedded `.xliff` files).
pub fn import_apple_xcloc(
    bundle_dir: &Path,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<Option<String>, PolyglotError> {
    let mut dev_region = None;
    let contents_path = bundle_dir.join("contents.json");
    if contents_path.is_file()
        && let Ok(raw) = std::fs::read_to_string(&contents_path)
        && let Ok(val) = serde_json::from_str::<JsonValue>(&raw)
    {
        dev_region = val
            .get("developmentRegion")
            .and_then(JsonValue::as_str)
            .map(str::to_string);
    }

    for entry in WalkDir::new(bundle_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        let is_xliff = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("xliff") || e.eq_ignore_ascii_case("xlf"));
        if !is_xliff {
            continue;
        }
        let content = std::fs::read_to_string(p).map_err(|source| PolyglotError::Io {
            path: p.to_path_buf(),
            source,
        })?;
        let fallback_loc = infer_locale_from_path(p);
        let src = import_xliff_str(
            p,
            &content,
            fallback_loc.as_deref(),
            source_format,
            locales,
            diagnostics,
        )?;
        if dev_region.is_none() {
            dev_region = src;
        }
    }

    Ok(dev_region)
}
