//! Importers for text, tabular, TOML, YAML, PO, RC, DTD, and Fluent localization formats:
//! - GNU Gettext (`.po`) via `polib`
//! - CSV / TSV (`.csv`, `.tsv`) via `csv`
//! - Go `go-i18n` TOML (`.toml`) via `toml`
//! - Vue I18n YAML (`.yaml` / `.yml`) via zero-dependency comment-preserving YAML mapping parser
//! - Windows RC `STRINGTABLE` (`.rc`)
//! - Mozilla DTD (`.dtd`)
//! - Project Fluent (`.ftl`)

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use crate::importers::common::{
    clean_comment, get_or_create_locale, insert_imported_message, parse_brace_pattern,
    parse_icu_v1_pattern, parse_mustache_pattern, parse_printf_pattern, try_parse_locale_token,
};
use crate::importers::json_formats::parse_vue_pattern;
use crate::ir::{InlineExpr, LocaleResource, Pattern, PatternElement, SelectVariant, VariantKey};
use crate::parser::SourceParser as _;
use crate::parser::fluent::FluentSourceParser;
use indexmap::IndexMap;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Imports a GNU Gettext `.po` file via `polib` (preserving extracted & translator comments).
pub fn import_gettext_po(
    path: &Path,
    fallback_locale: Option<&str>,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<Option<String>, PolyglotError> {
    let catalog = polib::po_file::parse(path).map_err(|e| {
        PolyglotError::InvalidConfig(format!("failed to parse PO file {}: {e}", path.display()))
    })?;

    let header_lang = catalog.metadata.language.trim().to_string();
    let locale = if !header_lang.is_empty() {
        Some(header_lang)
    } else {
        fallback_locale.map(str::to_string)
    };

    let Some(ref loc) = locale else {
        return Ok(None);
    };
    let Some(res) = get_or_create_locale(locales, loc, source_format) else {
        return Ok(locale);
    };

    for msg in catalog.messages() {
        let msgid = msg.msgid();
        if msgid.is_empty() {
            continue;
        }
        let key = if let Some(ctx) = msg.msgctxt().filter(|c| !c.is_empty()) {
            format!("{ctx}.{msgid}")
        } else {
            msgid.to_string()
        };

        let mut comment_parts = Vec::new();
        if let Some(c) = clean_comment(Some(msg.extracted_comments().to_string())) {
            comment_parts.push(c);
        }
        if let Some(c) = clean_comment(Some(msg.translator_comments().to_string()))
            && !comment_parts.contains(&c)
        {
            comment_parts.push(c);
        }
        let comment = if comment_parts.is_empty() {
            None
        } else {
            Some(comment_parts.join("\n"))
        };

        let pattern = if msg.is_plural() {
            let forms: Vec<String> = msg.msgstr_plural().cloned().unwrap_or_default();
            if forms.is_empty() {
                parse_printf_pattern(msgid)
            } else {
                build_po_plural_pattern(&forms)
            }
        } else {
            let text = msg.msgstr().ok().filter(|s| !s.is_empty()).unwrap_or(msgid);
            parse_printf_pattern(text)
        };

        insert_imported_message(res, key, pattern, comment, Some(path), None);
    }

    Ok(locale)
}

fn build_po_plural_pattern(forms: &[String]) -> Pattern {
    let cats: &[&str] = if forms.len() == 2 {
        &["one", "other"]
    } else {
        &["zero", "one", "two", "few", "many", "other"]
    };
    let variants: Vec<SelectVariant> = forms
        .iter()
        .enumerate()
        .map(|(ix, text)| {
            let cat = cats.get(ix).copied().unwrap_or("other");
            SelectVariant {
                key: VariantKey::Identifier(cat.to_string()),
                is_default: ix + 1 == forms.len() || cat == "other",
                pattern: parse_printf_pattern(text),
            }
        })
        .collect();
    Pattern {
        elements: vec![PatternElement::Select {
            selector: InlineExpr::FunctionCall {
                name: "NUMBER".to_string(),
                positional: vec![InlineExpr::Variable("arg1".to_string())],
                named: IndexMap::new(),
            },
            variants,
        }],
    }
}

/// Imports a CSV or TSV localization table (`key,comment,<locale1>,<locale2>,...`).
pub fn import_tabular(
    path: &Path,
    content: &str,
    delimiter: u8,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<Vec<String>, PolyglotError> {
    // Strip leading `# ...` preamble comment lines emitted by Polyglot.
    let body: String = content
        .lines()
        .skip_while(|line| line.trim_start().starts_with('#') || line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .from_reader(body.as_bytes());

    let headers = reader
        .headers()
        .map_err(|e| {
            PolyglotError::InvalidConfig(format!(
                "failed to read header in {}: {e}",
                path.display()
            ))
        })?
        .clone();

    let key_col = headers
        .iter()
        .position(|h| {
            matches!(
                h.trim().to_ascii_lowercase().as_str(),
                "key" | "id" | "message_id"
            )
        })
        .unwrap_or(0);
    let comment_col = headers.iter().position(|h| {
        matches!(
            h.trim().to_ascii_lowercase().as_str(),
            "comment" | "description" | "note" | "notes"
        )
    });

    let mut locale_cols: Vec<(usize, String)> = Vec::new();
    for (ix, header) in headers.iter().enumerate() {
        if ix == key_col || Some(ix) == comment_col {
            continue;
        }
        if let Some(loc) = try_parse_locale_token(header) {
            locale_cols.push((ix, loc));
        }
    }

    let discovered: Vec<String> = locale_cols.iter().map(|(_, l)| l.clone()).collect();

    for record in reader.records().flatten() {
        let Some(key) = record.get(key_col).map(str::trim).filter(|k| !k.is_empty()) else {
            continue;
        };
        let comment = comment_col.and_then(|c| record.get(c)).map(str::to_string);

        for (col_ix, loc) in &locale_cols {
            let Some(val) = record.get(*col_ix) else {
                continue;
            };
            if val.is_empty() {
                continue;
            }
            if let Some(res) = get_or_create_locale(locales, loc, source_format) {
                insert_imported_message(
                    res,
                    key.to_string(),
                    parse_brace_pattern(val),
                    comment.clone(),
                    Some(path),
                    None,
                );
            }
        }
    }

    Ok(discovered)
}

/// Imports a Go `go-i18n` TOML file (`[key]\ndescription = "..."\nother = "..."`).
pub fn import_go_i18n_toml(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let root: toml::Value =
        toml::from_str(content).map_err(|source| PolyglotError::ConfigParse {
            path: path.to_path_buf(),
            source,
        })?;
    let Some(table) = root.as_table() else {
        return Ok(());
    };
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    for (key, val) in table {
        match val {
            toml::Value::String(s) => {
                insert_imported_message(
                    res,
                    key.clone(),
                    parse_mustache_pattern(s),
                    None,
                    Some(path),
                    None,
                );
            }
            toml::Value::Table(entry) => {
                let comment = entry
                    .get("description")
                    .and_then(toml::Value::as_str)
                    .map(str::to_string);
                let mut forms = Vec::new();
                for cat in ["zero", "one", "two", "few", "many", "other"] {
                    if let Some(text) = entry.get(cat).and_then(toml::Value::as_str) {
                        forms.push((cat, text));
                    }
                }
                let pat = if forms.len() == 1 && forms[0].0 == "other" {
                    parse_mustache_pattern(forms[0].1)
                } else if !forms.is_empty() {
                    let variants = forms
                        .into_iter()
                        .map(|(cat, text)| SelectVariant {
                            key: VariantKey::Identifier(cat.to_string()),
                            is_default: cat == "other",
                            pattern: parse_mustache_pattern(text),
                        })
                        .collect();
                    Pattern {
                        elements: vec![PatternElement::Select {
                            selector: InlineExpr::FunctionCall {
                                name: "NUMBER".to_string(),
                                positional: vec![InlineExpr::Variable("Count".to_string())],
                                named: IndexMap::new(),
                            },
                            variants,
                        }],
                    }
                } else {
                    continue;
                };
                insert_imported_message(res, key.clone(), pat, comment, Some(path), None);
            }
            _ => {}
        }
    }

    Ok(())
}

/// Imports a Vue I18n YAML file using a zero-dependency, comment-preserving YAML mapping parser.
pub fn import_vue_i18n_yaml(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    for (key, value, comment, line) in parse_yaml_mappings(content) {
        insert_imported_message(
            res,
            key,
            parse_vue_pattern(&value),
            comment,
            Some(path),
            Some(line),
        );
    }
    Ok(())
}

/// Lightweight, zero-dependency indentation-based YAML mapping parser that preserves `#` comments.
///
/// Supports nested mappings, plain / single-quoted / double-quoted scalars, and `|` / `>` block
/// scalars, which covers Vue I18n and standard i18n YAML catalogs while retaining translator comments.
pub fn parse_yaml_mappings(content: &str) -> Vec<(String, String, Option<String>, usize)> {
    let lines: Vec<&str> = content.lines().collect();
    let mut entries = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut pending_comment: Option<String> = None;
    let mut idx = 0usize;

    while idx < lines.len() {
        let raw_line = lines[idx];
        let trimmed = raw_line.trim();
        let line_no = idx + 1;

        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            idx += 1;
            continue;
        }

        if let Some(comment_body) = trimmed.strip_prefix('#') {
            if let Some(cleaned) = clean_comment(Some(comment_body.to_string())) {
                pending_comment = match pending_comment {
                    Some(prev) => Some(format!("{prev}\n{cleaned}")),
                    None => Some(cleaned),
                };
            }
            idx += 1;
            continue;
        }

        let indent = raw_line.chars().take_while(|c| *c == ' ').count();
        while stack.last().is_some_and(|(lvl, _)| *lvl >= indent) {
            stack.pop();
        }

        let Some((raw_key, raw_val)) = split_yaml_key_value(trimmed) else {
            pending_comment = None;
            idx += 1;
            continue;
        };

        let key_part = unquote_yaml_scalar(raw_key.trim());
        let val_trimmed = raw_val.trim();

        if val_trimmed.is_empty() {
            // Nested mapping container
            stack.push((indent, key_part));
            pending_comment = None;
            idx += 1;
            continue;
        }

        let full_key = if stack.is_empty() {
            key_part
        } else {
            let prefix: Vec<&str> = stack.iter().map(|(_, k)| k.as_str()).collect();
            format!("{}.{key_part}", prefix.join("."))
        };

        // Block scalar (`|`, `|-`, `>`, `>-`)
        if matches!(val_trimmed, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
            let fold = val_trimmed.starts_with('>');
            idx += 1;
            let mut block_lines = Vec::new();
            let mut block_indent: Option<usize> = None;
            while idx < lines.len() {
                let b_line = lines[idx];
                if b_line.trim().is_empty() {
                    block_lines.push(String::new());
                    idx += 1;
                    continue;
                }
                let b_indent = b_line.chars().take_while(|c| *c == ' ').count();
                if b_indent <= indent {
                    break;
                }
                let base = *block_indent.get_or_insert(b_indent);
                let slice = if b_line.len() >= base {
                    &b_line[base..]
                } else {
                    b_line.trim_start()
                };
                block_lines.push(slice.to_string());
                idx += 1;
            }
            let joined = if fold {
                block_lines.join(" ").trim().to_string()
            } else {
                block_lines.join("\n").trim_end_matches('\n').to_string()
            };
            entries.push((full_key, joined, pending_comment.take(), line_no));
            continue;
        }

        let value = unquote_yaml_scalar(val_trimmed);
        entries.push((full_key, value, pending_comment.take(), line_no));
        idx += 1;
    }

    entries
}

fn split_yaml_key_value(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_double => {
                i += 2;
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b':' if !in_single && !in_double => {
                let next_is_sep = i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace();
                if next_is_sep {
                    return Some((&line[..i], &line[i + 1..]));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                match next {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => out.push(other),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    trimmed.to_string()
}

/// Imports a Windows RC `.rc` file (`STRINGTABLE` `BEGIN ... END`), preserving `//` and `/* */` comments.
pub fn import_windows_rc(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    let mut in_table = false;
    let mut pending_comment: Option<String> = None;

    for (ix, raw_line) in content.lines().enumerate() {
        let trimmed = raw_line.trim();
        let upper = trimmed.to_ascii_uppercase();

        if trimmed.is_empty() {
            continue;
        }
        if let Some(c) = trimmed.strip_prefix("//") {
            if let Some(cleaned) = clean_comment(Some(c.to_string())) {
                pending_comment = Some(cleaned);
            }
            continue;
        }
        if trimmed.starts_with("/*") && trimmed.ends_with("*/") && trimmed.len() >= 4 {
            let inner = &trimmed[2..trimmed.len() - 2];
            if let Some(cleaned) = clean_comment(Some(inner.to_string())) {
                pending_comment = Some(cleaned);
            }
            continue;
        }
        if upper == "BEGIN" || upper == "{" {
            in_table = true;
            continue;
        }
        if upper == "END" || upper == "}" {
            in_table = false;
            pending_comment = None;
            continue;
        }
        if !in_table {
            continue;
        }

        if let Some((id, value)) = parse_rc_string_line(trimmed) {
            insert_imported_message(
                res,
                id,
                parse_printf_pattern(&value),
                pending_comment.take(),
                Some(path),
                Some(ix + 1),
            );
        }
    }

    Ok(())
}

fn parse_rc_string_line(line: &str) -> Option<(String, String)> {
    let quote_start = line.find('"')?;
    let id = line[..quote_start].trim().trim_end_matches(',').trim();
    if id.is_empty() {
        return None;
    }
    let rest = &line[quote_start + 1..];
    let mut out = String::new();
    let mut chars = rest.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            if chars.peek() == Some(&'"') {
                chars.next();
                out.push('"');
            } else {
                break;
            }
        } else if ch == '\\'
            && let Some(next) = chars.next()
        {
            match next {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                other => out.push(other),
            }
        } else {
            out.push(ch);
        }
    }
    Some((id.to_string(), out))
}

/// Imports a Mozilla DTD (`.dtd`) file (`<!ENTITY key "value">`), preserving `<!-- ... -->` comments.
pub fn import_mozilla_dtd(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    let mut rest = content;
    let mut pending_comment: Option<String> = None;

    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        if let Some(after_open) = rest.strip_prefix("<!--") {
            let Some(end) = after_open.find("-->") else {
                break;
            };
            let raw_comment = &after_open[..end];
            if let Some(cleaned) = clean_comment(Some(raw_comment.to_string())) {
                pending_comment = Some(cleaned);
            }
            rest = &after_open[end + 3..];
            continue;
        }
        if let Some(after_ent) = rest.strip_prefix("<!ENTITY") {
            let Some(end) = after_ent.find('>') else {
                break;
            };
            let body = after_ent[..end].trim();
            if let Some((key, val)) = parse_dtd_entity(body) {
                insert_imported_message(
                    res,
                    key,
                    parse_printf_pattern(&val),
                    pending_comment.take(),
                    Some(path),
                    None,
                );
            }
            rest = &after_ent[end + 1..];
            continue;
        }
        rest = &rest[1..];
    }

    Ok(())
}

fn parse_dtd_entity(body: &str) -> Option<(String, String)> {
    let mut parts = body.splitn(2, |c: char| c.is_ascii_whitespace());
    let key = parts.next()?.trim();
    let val_raw = parts.next()?.trim();
    if key.is_empty() || val_raw.len() < 2 {
        return None;
    }
    let quote = val_raw.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = val_raw.strip_prefix(quote)?.strip_suffix(quote)?;
    let unescaped = inner
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#37;", "%")
        .replace("&amp;", "&");
    Some((key.to_string(), unescaped))
}

/// Imports a Project Fluent (`.ftl`) file via the existing `FluentSourceParser`.
pub fn import_fluent_ftl(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let parsed = FluentSourceParser.parse_file(content, path, locale_tag);
    for rc in parsed.resource_comments {
        if let Some(c) = clean_comment(Some(rc)) {
            res.resource_comments.push(c);
        }
    }
    for (id, term) in parsed.terms {
        res.terms.insert(id, term);
    }
    for (id, msg) in parsed.messages {
        res.messages.insert(id, msg);
    }
    Ok(())
}

/// Imports a Java `.properties` file (`key = value`, `key: value`, `key value`), supporting
/// `#` and `!` translator comments, backslash line continuations, and `\uXXXX` escapes.
pub fn import_java_properties(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    let logical_lines = join_properties_logical_lines(content);
    let mut pending_comments: Vec<String> = Vec::new();

    for line in logical_lines {
        let trimmed = line.trim_start_matches([' ', '\t', '\u{000C}']);
        if trimmed.is_empty() {
            pending_comments.clear();
            continue;
        }
        if let Some(comment_body) = trimmed
            .strip_prefix('#')
            .or_else(|| trimmed.strip_prefix('!'))
        {
            if let Some(cleaned) = clean_comment(Some(comment_body.to_string())) {
                pending_comments.push(cleaned);
            }
            continue;
        }

        let comment = if pending_comments.is_empty() {
            None
        } else {
            let joined = pending_comments.join("\n");
            pending_comments.clear();
            Some(joined)
        };

        if let Some((raw_key, raw_val)) = split_properties_entry(trimmed) {
            let key = unescape_properties(raw_key);
            if key.is_empty() {
                continue;
            }
            let val = unescape_properties(raw_val);
            let pattern = parse_icu_v1_pattern(&val, false);
            insert_imported_message(res, key, pattern, comment, Some(path), None);
        }
    }

    Ok(())
}

fn join_properties_logical_lines(content: &str) -> Vec<String> {
    let mut logical = Vec::new();
    let mut current = String::new();
    let mut continuing = false;

    for raw_line in content.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if continuing {
            current.push_str(line.trim_start_matches([' ', '\t', '\u{000C}']));
        } else {
            current.clear();
            current.push_str(line);
        }

        let trimmed_start = current.trim_start_matches([' ', '\t', '\u{000C}']);
        let is_comment =
            !continuing && (trimmed_start.starts_with('#') || trimmed_start.starts_with('!'));
        if !is_comment && ends_with_odd_backslashes(&current) {
            current.pop();
            continuing = true;
        } else {
            logical.push(std::mem::take(&mut current));
            continuing = false;
        }
    }
    if continuing {
        logical.push(current);
    }
    logical
}

fn ends_with_odd_backslashes(s: &str) -> bool {
    let count = s.chars().rev().take_while(|&c| c == '\\').count();
    count % 2 == 1
}

fn split_properties_entry(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if matches!(b, b'=' | b':' | b' ' | b'\t' | 0x0C) {
            break;
        }
        i += 1;
    }

    let key = &line[..i];
    if key.is_empty() {
        return None;
    }

    let mut j = i;
    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | 0x0C) {
        j += 1;
    }
    if j < bytes.len() && matches!(bytes[j], b'=' | b':') {
        j += 1;
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | 0x0C) {
            j += 1;
        }
    }
    Some((key, &line[j..]))
}

fn unescape_properties(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('f') => out.push('\u{000C}'),
            Some('u') => {
                let mut hex = String::with_capacity(4);
                for _ in 0..4 {
                    if let Some(h) = chars.next() {
                        hex.push(h);
                    }
                }
                if hex.len() == 4
                    && let Ok(code) = u32::from_str_radix(&hex, 16)
                    && let Some(decoded) = char::from_u32(code)
                {
                    out.push(decoded);
                } else {
                    out.push_str("\\u");
                    out.push_str(&hex);
                }
            }
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}
