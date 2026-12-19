//! Importers for YAML, Ruby i18n, PHP arrays, Laravel JSON, and GNU gettext PO Templates (`.pot`).

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use crate::importers::common::{
    clean_comment, get_or_create_locale, insert_imported_message, parse_brace_pattern,
    try_parse_locale_token,
};
use crate::ir::{InlineExpr, LocaleResource, Pattern, PatternElement, SelectVariant, VariantKey};
use indexmap::IndexMap;
use serde_json::Value as JsonValue;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Imports a generic YAML (`.yaml`/`.yml`) or Ruby on Rails i18n (`.yml`) file, preserving
/// `#` translator comments, nested keys, CLDR plural maps, and `%{var}` / `%var%` / `{var}`
/// placeholders.
pub fn import_yaml_or_ruby(
    path: &Path,
    content: &str,
    fallback_locale: &str,
    is_ruby_i18n: bool,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let entries = parse_yaml_flat_entries(content);
    if entries.is_empty() {
        return Ok(());
    }

    // For Ruby i18n, check whether all entries share a top-level BCP 47 locale key (e.g. `en.welcome`).
    let mut grouped_by_locale: IndexMap<String, Vec<(String, String, Option<String>)>> =
        IndexMap::new();
    for (full_key, val, comment) in entries {
        if is_ruby_i18n
            && let Some((first, rest)) = full_key.split_once('.')
            && let Some(loc) = try_parse_locale_token(first)
            && !rest.is_empty()
        {
            grouped_by_locale
                .entry(loc)
                .or_default()
                .push((rest.to_string(), val, comment));
        } else {
            grouped_by_locale
                .entry(fallback_locale.to_string())
                .or_default()
                .push((full_key, val, comment));
        }
    }

    for (loc_tag, items) in grouped_by_locale {
        let Some(res) = get_or_create_locale(locales, &loc_tag, source_format) else {
            continue;
        };
        insert_yaml_items_with_plurals(res, items, is_ruby_i18n, path);
    }

    Ok(())
}

fn insert_yaml_items_with_plurals(
    res: &mut LocaleResource,
    items: Vec<(String, String, Option<String>)>,
    is_ruby_i18n: bool,
    path: &Path,
) {
    // Group trailing CLDR plural subkeys (`items.one`, `items.other`, `items.zero`, ...).
    let mut plural_groups: IndexMap<String, Vec<(String, String, Option<String>)>> =
        IndexMap::new();
    let mut non_plural_parents: std::collections::HashSet<String> =
        std::collections::HashSet::new();

    for (key, _, _) in &items {
        if let Some((parent, leaf)) = key.rsplit_once('.')
            && !is_cldr_plural_leaf(leaf)
        {
            non_plural_parents.insert(parent.to_string());
        }
    }

    let mut ordered_keys: Vec<String> = Vec::new();
    let mut direct_items: IndexMap<String, (String, Option<String>)> = IndexMap::new();

    for (key, val, comment) in items {
        if let Some((parent, leaf)) = key.rsplit_once('.')
            && is_cldr_plural_leaf(leaf)
            && !non_plural_parents.contains(parent)
        {
            if !plural_groups.contains_key(parent) {
                ordered_keys.push(parent.to_string());
            }
            plural_groups.entry(parent.to_string()).or_default().push((
                leaf.to_string(),
                val,
                comment,
            ));
        } else {
            ordered_keys.push(key.clone());
            direct_items.insert(key, (val, comment));
        }
    }

    for key in ordered_keys {
        if let Some(forms) = plural_groups.shift_remove(&key) {
            let has_plural = forms.iter().any(|(k, _, _)| k == "other" || k == "one");
            if has_plural && forms.len() >= 2 {
                let comment = forms.iter().find_map(|(_, _, c)| c.clone());
                let variants: Vec<SelectVariant> = forms
                    .into_iter()
                    .map(|(form_key, val, _)| {
                        let is_default = form_key == "other";
                        SelectVariant {
                            key: VariantKey::Identifier(form_key),
                            is_default,
                            pattern: parse_yaml_placeholder_pattern(&val, is_ruby_i18n),
                        }
                    })
                    .collect();
                let pattern = Pattern {
                    elements: vec![PatternElement::Select {
                        selector: InlineExpr::Variable("count".to_string()),
                        variants,
                    }],
                };
                insert_imported_message(res, key, pattern, comment, Some(path), None);
            } else {
                for (leaf, val, comment) in forms {
                    let full = format!("{key}.{leaf}");
                    let pattern = parse_yaml_placeholder_pattern(&val, is_ruby_i18n);
                    insert_imported_message(res, full, pattern, comment, Some(path), None);
                }
            }
        } else if let Some((val, comment)) = direct_items.shift_remove(&key) {
            let pattern = parse_yaml_placeholder_pattern(&val, is_ruby_i18n);
            insert_imported_message(res, key, pattern, comment, Some(path), None);
        }
    }
}

fn is_cldr_plural_leaf(s: &str) -> bool {
    matches!(s, "zero" | "one" | "two" | "few" | "many" | "other")
}

/// Parses `%{var}` (Ruby i18n), `%var%` (Symfony), and `{var}` (generic) placeholders.
pub fn parse_yaml_placeholder_pattern(input: &str, is_ruby_i18n: bool) -> Pattern {
    if !is_ruby_i18n && !input.contains("%{") && !input.contains('%') {
        return parse_brace_pattern(input);
    }
    let mut elements = Vec::new();
    let mut text = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        // Ruby `%{var}`
        if chars[i] == '%'
            && i + 1 < chars.len()
            && chars[i + 1] == '{'
            && let Some(end) = find_closing_char(&chars, i + 2, '}')
        {
            let var: String = chars[i + 2..end].iter().collect();
            if is_simple_var(&var) {
                flush_text(&mut elements, &mut text);
                elements.push(PatternElement::Variable(var));
                i = end + 1;
                continue;
            }
        }
        // Symfony `%var%`
        if chars[i] == '%'
            && i + 1 < chars.len()
            && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
            && let Some(end) = find_closing_char(&chars, i + 1, '%')
        {
            let var: String = chars[i + 1..end].iter().collect();
            if is_simple_var(&var) {
                flush_text(&mut elements, &mut text);
                elements.push(PatternElement::Variable(var));
                i = end + 1;
                continue;
            }
        }
        // Generic `{var}`
        if chars[i] == '{'
            && let Some(end) = find_closing_char(&chars, i + 1, '}')
        {
            let var: String = chars[i + 1..end].iter().collect();
            if is_simple_var(&var) {
                flush_text(&mut elements, &mut text);
                elements.push(PatternElement::Variable(var));
                i = end + 1;
                continue;
            }
        }
        text.push(chars[i]);
        i += 1;
    }

    flush_text(&mut elements, &mut text);
    Pattern { elements }
}

fn find_closing_char(chars: &[char], start: usize, delim: char) -> Option<usize> {
    (start..chars.len()).find(|&idx| chars[idx] == delim)
}

fn is_simple_var(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

fn flush_text(elements: &mut Vec<PatternElement>, text: &mut String) {
    if !text.is_empty() {
        elements.push(PatternElement::Text(std::mem::take(text)));
    }
}

/// Comment-preserving nested YAML mapping flattener.
pub(crate) fn parse_yaml_flat_entries(content: &str) -> Vec<(String, String, Option<String>)> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut pending_comment: Option<String> = None;

    for raw_line in content.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
            continue;
        }
        if let Some(cmt) = trimmed.strip_prefix('#') {
            if let Some(cleaned) = clean_comment(Some(cmt.to_string())) {
                pending_comment = Some(match pending_comment {
                    Some(prev) => format!("{prev}\n{cleaned}"),
                    None => cleaned,
                });
            }
            continue;
        }

        let indent = line.len() - line.trim_start_matches(' ').len();
        while stack.last().is_some_and(|(ind, _)| *ind >= indent) {
            stack.pop();
        }

        let Some((raw_k, raw_v)) = split_yaml_kv(trimmed) else {
            pending_comment = None;
            continue;
        };
        let key = unquote_yaml_scalar(raw_k);
        if key.is_empty() {
            pending_comment = None;
            continue;
        }

        let val_trimmed = raw_v.trim();
        if val_trimmed.is_empty() {
            stack.push((indent, key));
        } else if val_trimmed.starts_with('&') || val_trimmed.starts_with('*') {
            pending_comment = None;
        } else {
            let full_key = if stack.is_empty() {
                key
            } else {
                let prefix: Vec<&str> = stack.iter().map(|(_, s)| s.as_str()).collect();
                format!("{}.{}", prefix.join("."), key)
            };
            let val = unquote_yaml_scalar(val_trimmed);
            out.push((full_key, val, pending_comment.take()));
        }
    }

    out
}

fn split_yaml_kv(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if !in_double && b == b'\'' {
            in_single = !in_single;
            continue;
        }
        if !in_single && b == b'"' {
            in_double = !in_double;
            continue;
        }
        if !in_single && !in_double && b == b':' {
            let next_ok = i + 1 == bytes.len() || bytes[i + 1] == b' ' || bytes[i + 1] == b'\t';
            if next_ok {
                return Some((line[..i].trim(), &line[i + 1..]));
            }
        }
    }
    None
}

fn unquote_yaml_scalar(s: &str) -> String {
    let trimmed = s.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => out.push(other),
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if let Some(inner) = trimmed
        .strip_prefix('\'')
        .and_then(|x| x.strip_suffix('\''))
    {
        return inner.replace("''", "'");
    }
    trimmed.to_string()
}

/// Imports a Laravel flat `.json` translation file with `:param` placeholders and pipe plurals.
pub fn import_laravel_json(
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
    for (k, v) in obj {
        if k == "$comment" {
            continue;
        }
        if let Some(s) = v.as_str() {
            let pattern = parse_laravel_pattern(s);
            insert_imported_message(res, k.clone(), pattern, None, Some(path), None);
        }
    }
    Ok(())
}

/// Imports a PHP array translation file (`<?php return [ ... ];` or `array(...)`), preserving
/// `//`, `#`, and `/* ... */` translator comments, nested keys, `:param` placeholders, and
/// Laravel pipe plurals.
pub fn import_php_array(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let entries = parse_php_return_array(content);
    for (key, val, comment) in entries {
        let pattern = parse_laravel_pattern(&val);
        insert_imported_message(res, key, pattern, comment, Some(path), None);
    }
    Ok(())
}

/// Imports a GNU gettext `.pot` template file via `polib`, importing `msgid` / `msgid_plural`
/// into the project's source language and preserving `#.` extracted comments.
pub fn import_gettext_pot(
    path: &Path,
    content: &str,
    source_locale: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let catalog = polib::po_file::parse_from_reader(content.as_bytes()).map_err(|e| {
        PolyglotError::InvalidConfig(format!("failed to parse .pot {}: {e}", path.display()))
    })?;
    let Some(res) = get_or_create_locale(locales, source_locale, source_format) else {
        return Ok(());
    };

    for msg in catalog.messages() {
        let msgid = msg.msgid();
        if msgid.is_empty() {
            continue;
        }
        let key = if let Some(ctx) = msg.msgctxt()
            && !ctx.trim().is_empty()
        {
            ctx.to_string()
        } else {
            msgid.to_string()
        };

        let comment = clean_comment(
            (!msg.extracted_comments().trim().is_empty())
                .then(|| msg.extracted_comments().to_string())
                .or_else(|| {
                    (!msg.translator_comments().trim().is_empty())
                        .then(|| msg.translator_comments().to_string())
                }),
        );

        let pattern = if msg.is_plural() {
            let plural_id = msg.msgid_plural().unwrap_or(msgid);
            Pattern {
                elements: vec![PatternElement::Select {
                    selector: InlineExpr::Variable("count".to_string()),
                    variants: vec![
                        SelectVariant {
                            key: VariantKey::Identifier("one".to_string()),
                            is_default: false,
                            pattern: parse_brace_pattern(msgid),
                        },
                        SelectVariant {
                            key: VariantKey::Identifier("other".to_string()),
                            is_default: true,
                            pattern: parse_brace_pattern(plural_id),
                        },
                    ],
                }],
            }
        } else {
            parse_brace_pattern(msgid)
        };

        insert_imported_message(res, key, pattern, comment, Some(path), None);
    }

    Ok(())
}

/// Parses Laravel `:param` placeholders and pipe/range plurals (`{0} ...|{1} ...|[2,*] ...` or
/// `one|many`) into IR [`Pattern`].
pub fn parse_laravel_pattern(input: &str) -> Pattern {
    if input.contains('|') {
        let parts: Vec<&str> = input.split('|').collect();
        if parts.len() >= 2 {
            let mut variants = Vec::new();
            for (idx, raw_part) in parts.iter().enumerate() {
                let part = raw_part.trim();
                let (vkey, body, is_default) = parse_laravel_plural_branch(part, idx, parts.len());
                variants.push(SelectVariant {
                    key: vkey,
                    is_default,
                    pattern: parse_laravel_inline_params(body),
                });
            }
            if !variants.iter().any(|v| v.is_default)
                && let Some(last) = variants.last_mut()
            {
                last.is_default = true;
            }
            return Pattern {
                elements: vec![PatternElement::Select {
                    selector: InlineExpr::Variable("count".to_string()),
                    variants,
                }],
            };
        }
    }
    parse_laravel_inline_params(input)
}

fn parse_laravel_plural_branch(part: &str, idx: usize, total: usize) -> (VariantKey, &str, bool) {
    if let Some(rest) = part.strip_prefix('{')
        && let Some((num, body)) = rest.split_once('}')
    {
        let trimmed_num = num.trim();
        let body = body.trim_start();
        if trimmed_num == "0" {
            return (VariantKey::Identifier("zero".to_string()), body, false);
        }
        if trimmed_num == "1" {
            return (VariantKey::Identifier("one".to_string()), body, false);
        }
        return (VariantKey::Number(trimmed_num.to_string()), body, false);
    }
    if let Some(rest) = part.strip_prefix('[')
        && let Some((_range, body)) = rest.split_once(']')
    {
        return (
            VariantKey::Identifier("other".to_string()),
            body.trim_start(),
            true,
        );
    }
    if total == 2 {
        if idx == 0 {
            (VariantKey::Identifier("one".to_string()), part, false)
        } else {
            (VariantKey::Identifier("other".to_string()), part, true)
        }
    } else if idx + 1 == total {
        (VariantKey::Identifier("other".to_string()), part, true)
    } else if idx == 0 {
        (VariantKey::Identifier("zero".to_string()), part, false)
    } else {
        (VariantKey::Identifier("one".to_string()), part, false)
    }
}

fn parse_laravel_inline_params(input: &str) -> Pattern {
    let mut elements = Vec::new();
    let mut text = String::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        if chars[i] == ':'
            && i + 1 < chars.len()
            && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
            && (i == 0 || !(chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == ':'))
        {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            let var: String = chars[start..end].iter().collect();
            flush_text(&mut elements, &mut text);
            elements.push(PatternElement::Variable(var));
            i = end;
            continue;
        }
        text.push(chars[i]);
        i += 1;
    }

    flush_text(&mut elements, &mut text);
    Pattern { elements }
}

/// Checks whether a JSON string value contains Laravel `:param` placeholders or range plurals.
pub(crate) fn has_laravel_syntax(s: &str) -> bool {
    if s.contains("|[") || (s.starts_with("{0}") && s.contains('|')) {
        return true;
    }
    let chars: Vec<char> = s.chars().collect();
    for i in 0..chars.len() {
        if chars[i] == ':'
            && i + 1 < chars.len()
            && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
            && (i == 0
                || !(chars[i - 1].is_ascii_alphanumeric()
                    || matches!(chars[i - 1], ':' | '/' | '{')))
        {
            // Ignore URL schemes like `http://` or `https://`
            let mut end = i + 1;
            while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                end += 1;
            }
            if end < chars.len() && chars[end] == '/' {
                continue;
            }
            return true;
        }
    }
    false
}

/// Zero-dependency static parser for PHP `return [ ... ];` and `array(...)` translation files.
#[derive(Debug)]
enum PhpTok {
    LBracket,
    RBracket,
    LParen,
    RParen,
    FatArrow,
    Comma,
    Dot,
    Semicolon,
    Str(String),
    Ident(String),
    Comment(String),
}

fn parse_php_return_array(content: &str) -> Vec<(String, String, Option<String>)> {
    let tokens = lex_php(content);
    let mut pos = 0usize;
    while pos < tokens.len() {
        if matches!(&tokens[pos], PhpTok::Ident(id) if id.eq_ignore_ascii_case("return")) {
            pos += 1;
            break;
        }
        pos += 1;
    }
    skip_php_comments(&tokens, &mut pos);

    let mut out = Vec::new();
    let mut prefix = Vec::new();
    if is_php_array_start(&tokens, pos) {
        parse_php_array_body(&tokens, &mut pos, &mut prefix, &mut out);
    }
    out
}

fn is_php_array_start(tokens: &[PhpTok], pos: usize) -> bool {
    match tokens.get(pos) {
        Some(PhpTok::LBracket) => true,
        Some(PhpTok::Ident(id)) if id.eq_ignore_ascii_case("array") => {
            matches!(tokens.get(pos + 1), Some(PhpTok::LParen))
        }
        _ => false,
    }
}

fn parse_php_array_body(
    tokens: &[PhpTok],
    pos: &mut usize,
    prefix: &mut Vec<String>,
    out: &mut Vec<(String, String, Option<String>)>,
) {
    let closing_is_paren = match tokens.get(*pos) {
        Some(PhpTok::LBracket) => {
            *pos += 1;
            false
        }
        Some(PhpTok::Ident(id)) if id.eq_ignore_ascii_case("array") => {
            *pos += 2;
            true
        }
        _ => return,
    };

    let mut pending_comment: Option<String> = None;

    while *pos < tokens.len() {
        match &tokens[*pos] {
            PhpTok::RBracket if !closing_is_paren => {
                *pos += 1;
                return;
            }
            PhpTok::RParen if closing_is_paren => {
                *pos += 1;
                return;
            }
            PhpTok::Comma | PhpTok::Semicolon => {
                *pos += 1;
                pending_comment = None;
            }
            PhpTok::Comment(c) => {
                if let Some(cleaned) = clean_comment(Some(c.clone())) {
                    pending_comment = Some(match pending_comment {
                        Some(prev) => format!("{prev}\n{cleaned}"),
                        None => cleaned,
                    });
                }
                *pos += 1;
            }
            PhpTok::Str(key) => {
                let key_owned = key.clone();
                *pos += 1;
                skip_php_comments(tokens, pos);
                if !matches!(tokens.get(*pos), Some(PhpTok::FatArrow)) {
                    pending_comment = None;
                    continue;
                }
                *pos += 1;
                skip_php_comments(tokens, pos);

                if is_php_array_start(tokens, *pos) {
                    pending_comment = None;
                    prefix.push(key_owned);
                    parse_php_array_body(tokens, pos, prefix, out);
                    prefix.pop();
                } else if let Some(val) = parse_php_string_expr(tokens, pos) {
                    let full_key = if prefix.is_empty() {
                        key_owned
                    } else {
                        format!("{}.{}", prefix.join("."), key_owned)
                    };
                    out.push((full_key, val, pending_comment.take()));
                } else {
                    pending_comment = None;
                    skip_php_unknown_expr(tokens, pos, closing_is_paren);
                }
            }
            _ => {
                pending_comment = None;
                *pos += 1;
            }
        }
    }
}

fn parse_php_string_expr(tokens: &[PhpTok], pos: &mut usize) -> Option<String> {
    let PhpTok::Str(first) = tokens.get(*pos)? else {
        return None;
    };
    let mut out = first.clone();
    *pos += 1;
    loop {
        let saved = *pos;
        skip_php_comments(tokens, pos);
        if matches!(tokens.get(*pos), Some(PhpTok::Dot)) {
            *pos += 1;
            skip_php_comments(tokens, pos);
            if let Some(PhpTok::Str(next)) = tokens.get(*pos) {
                out.push_str(next);
                *pos += 1;
                continue;
            }
        }
        *pos = saved;
        break;
    }
    Some(out)
}

fn skip_php_comments(tokens: &[PhpTok], pos: &mut usize) {
    while matches!(tokens.get(*pos), Some(PhpTok::Comment(_))) {
        *pos += 1;
    }
}

fn skip_php_unknown_expr(tokens: &[PhpTok], pos: &mut usize, closing_is_paren: bool) {
    let mut depth = 0usize;
    while *pos < tokens.len() {
        match tokens[*pos] {
            PhpTok::LBracket | PhpTok::LParen => {
                depth += 1;
                *pos += 1;
            }
            PhpTok::RBracket => {
                if depth == 0 && !closing_is_paren {
                    return;
                }
                depth = depth.saturating_sub(1);
                *pos += 1;
            }
            PhpTok::RParen => {
                if depth == 0 && closing_is_paren {
                    return;
                }
                depth = depth.saturating_sub(1);
                *pos += 1;
            }
            PhpTok::Comma if depth == 0 => return,
            _ => *pos += 1,
        }
    }
}

fn lex_php(content: &str) -> Vec<PhpTok> {
    let mut tokens = Vec::new();
    let normalized = if content.contains('\r') {
        std::borrow::Cow::Owned(content.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(content)
    };
    let chars: Vec<char> = normalized.chars().collect();
    let mut i = 0usize;

    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '<' && i + 1 < chars.len() && chars[i + 1] == '?' {
            i += 2;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            tokens.push(PhpTok::Comment(chars[start..i].iter().collect()));
            continue;
        }
        if c == '#' {
            i += 1;
            let start = i;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            tokens.push(PhpTok::Comment(chars[start..i].iter().collect()));
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            let start = i;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            tokens.push(PhpTok::Comment(chars[start..i].iter().collect()));
            i = (i + 2).min(chars.len());
            continue;
        }
        if c == '\'' || c == '"' {
            let (s, next_i) = lex_php_string(&chars, i, c);
            tokens.push(PhpTok::Str(s));
            i = next_i;
            continue;
        }
        if c == '=' && i + 1 < chars.len() && chars[i + 1] == '>' {
            tokens.push(PhpTok::FatArrow);
            i += 2;
            continue;
        }
        match c {
            '[' => tokens.push(PhpTok::LBracket),
            ']' => tokens.push(PhpTok::RBracket),
            '(' => tokens.push(PhpTok::LParen),
            ')' => tokens.push(PhpTok::RParen),
            ',' => tokens.push(PhpTok::Comma),
            '.' => tokens.push(PhpTok::Dot),
            ';' => tokens.push(PhpTok::Semicolon),
            _ if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                tokens.push(PhpTok::Ident(chars[start..i].iter().collect()));
                continue;
            }
            _ => {}
        }
        i += 1;
    }

    tokens
}

fn lex_php_string(chars: &[char], start: usize, quote: char) -> (String, usize) {
    let mut out = String::new();
    let mut i = start + 1;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if quote == '"' {
                match next {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '$' => out.push('$'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else if next == '\'' || next == '\\' {
                out.push(next);
            } else {
                out.push('\\');
                out.push(next);
            }
            i += 2;
            continue;
        }
        if c == quote {
            return (out, i + 1);
        }
        out.push(c);
        i += 1;
    }
    (out, i)
}
