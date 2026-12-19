//! Importers for XML-based localization formats:
//! - Android XML (`strings.xml`) & JetBrains Compose Resources (`strings.xml`)
//! - XLIFF 1.2 & XLIFF 2.0 (`.xlf` / `.xliff`)
//! - Qt Linguist ID-based & Context-based (`.ts`)
//! - WiX Localization (`.wxl`)
//! - WPF XAML (`ResourceDictionary` `.xaml`)

use crate::config::SourceFormat;
use crate::diagnostics::CompilerDiagnostic;
use crate::error::PolyglotError;
use crate::importers::common::{
    clean_comment, get_or_create_locale, insert_imported_message, parse_brace_pattern,
    parse_icu_v1_pattern, parse_printf_pattern,
};
use crate::ir::{InlineExpr, LocaleResource, Pattern, PatternElement, SelectVariant, VariantKey};
use indexmap::IndexMap;
use quick_xml::Reader;
use quick_xml::events::{BytesRef, BytesStart, Event};
use std::borrow::Cow;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Normalizes XML 1.0 end-of-line sequences (`\r\n` and bare `\r` -> `\n`) so multiline
/// text nodes never leak `\r` into imported IR on Windows CRLF files.
fn normalize_xml_eol(content: &str) -> Cow<'_, str> {
    if content.contains('\r') {
        Cow::Owned(content.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(content)
    }
}

/// Imports Android XML (`strings.xml`) or Compose Resources (`strings.xml`).
pub fn import_android_xml(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let normalized = normalize_xml_eol(content);
    let mut reader = Reader::from_str(&normalized);
    let mut pending_comment: Option<String> = None;

    let mut current_string_name: Option<String> = None;
    let mut current_string_buf = String::new();

    let mut current_plural_name: Option<String> = None;
    let mut current_plural_comment: Option<String> = None;
    let mut current_plural_items: Vec<SelectVariant> = Vec::new();
    let mut current_item_qty: Option<String> = None;
    let mut current_item_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Comment(e)) => {
                if let Some(cleaned) = clean_comment(Some(e.xml10_content().into_owned())) {
                    pending_comment = Some(cleaned);
                }
            }
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                "string" => {
                    current_string_name = attr_value(e, "name");
                    current_string_buf.clear();
                }
                "plurals" => {
                    current_plural_name = attr_value(e, "name");
                    current_plural_comment = pending_comment.take();
                    current_plural_items.clear();
                }
                "item" if current_plural_name.is_some() => {
                    current_item_qty = attr_value(e, "quantity");
                    current_item_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Text(e)) => {
                let txt = e.xml10_content();
                if current_string_name.is_some() {
                    current_string_buf.push_str(&txt);
                } else if current_item_qty.is_some() {
                    current_item_buf.push_str(&txt);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                let decoded = decode_general_ref(&e);
                if current_string_name.is_some() {
                    current_string_buf.push_str(&decoded);
                } else if current_item_qty.is_some() {
                    current_item_buf.push_str(&decoded);
                }
            }
            Ok(Event::CData(e)) => {
                let txt = e.xml10_content();
                if current_string_name.is_some() {
                    current_string_buf.push_str(&txt);
                } else if current_item_qty.is_some() {
                    current_item_buf.push_str(&txt);
                }
            }
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                "string" => {
                    if let Some(name) = current_string_name.take() {
                        let unescaped = unescape_android_string(&current_string_buf);
                        let pat = parse_android_value(&unescaped);
                        insert_imported_message(
                            res,
                            name,
                            pat,
                            pending_comment.take(),
                            Some(path),
                            None,
                        );
                    }
                }
                "item" if current_plural_name.is_some() => {
                    if let Some(qty) = current_item_qty.take() {
                        let unescaped = unescape_android_string(&current_item_buf);
                        current_plural_items.push(SelectVariant {
                            key: VariantKey::Identifier(qty.clone()),
                            is_default: qty == "other",
                            pattern: parse_android_value(&unescaped),
                        });
                    }
                }
                "plurals" => {
                    if let Some(name) = current_plural_name.take()
                        && !current_plural_items.is_empty()
                    {
                        if !current_plural_items.iter().any(|v| v.is_default)
                            && let Some(last) = current_plural_items.last_mut()
                        {
                            last.is_default = true;
                        }
                        let pat = Pattern {
                            elements: vec![PatternElement::Select {
                                selector: InlineExpr::FunctionCall {
                                    name: "NUMBER".to_string(),
                                    positional: vec![InlineExpr::Variable("count".to_string())],
                                    named: IndexMap::new(),
                                },
                                variants: std::mem::take(&mut current_plural_items),
                            }],
                        };
                        insert_imported_message(
                            res,
                            name,
                            pat,
                            current_plural_comment.take(),
                            Some(path),
                            None,
                        );
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
    }
    Ok(())
}

fn unescape_android_string(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    let mut out = String::with_capacity(unquoted.len());
    let mut chars = unquoted.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(&next) = chars.peek()
        {
            match next {
                'n' => {
                    chars.next();
                    out.push('\n');
                    continue;
                }
                't' => {
                    chars.next();
                    out.push('\t');
                    continue;
                }
                '\'' | '"' | '\\' | '@' | '?' => {
                    chars.next();
                    out.push(next);
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
    }
    out
}

fn parse_android_value(text: &str) -> Pattern {
    if text.contains('{')
        && (text.contains(", plural,") || text.contains(", select,") || text.contains(", number"))
    {
        parse_icu_v1_pattern(text, false)
    } else if text.contains('%') {
        parse_printf_pattern(text)
    } else {
        parse_icu_v1_pattern(text, false)
    }
}

/// Imports XLIFF 1.2 or XLIFF 2.0 (`.xlf` / `.xliff`), returning the discovered source locale.
pub fn import_xliff_str(
    path: &Path,
    content: &str,
    fallback_target_locale: Option<&str>,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
    _diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<Option<String>, PolyglotError> {
    let normalized = normalize_xml_eol(content);
    let mut reader = Reader::from_str(&normalized);
    let mut src_lang: Option<String> = None;
    let mut trg_lang: Option<String> = fallback_target_locale.map(str::to_string);

    let mut unit_id: Option<String> = None;
    let mut in_source = false;
    let mut in_target = false;
    let mut in_note = false;
    let mut source_buf = String::new();
    let mut target_buf = String::new();
    let mut note_buf = String::new();
    let mut notes: Vec<String> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                "xliff" => {
                    if let Some(s) = attr_value(e, "srcLang") {
                        src_lang = Some(s);
                    }
                    if let Some(t) = attr_value(e, "trgLang") {
                        trg_lang = Some(t);
                    }
                }
                "file" => {
                    if let Some(s) = attr_value(e, "source-language") {
                        src_lang = Some(s);
                    }
                    if let Some(t) = attr_value(e, "target-language") {
                        trg_lang = Some(t);
                    }
                }
                "trans-unit" | "unit" => {
                    unit_id = attr_value(e, "id").or_else(|| attr_value(e, "resname"));
                    source_buf.clear();
                    target_buf.clear();
                    notes.clear();
                }
                "source" if unit_id.is_some() => {
                    in_source = true;
                    source_buf.clear();
                }
                "target" if unit_id.is_some() => {
                    in_target = true;
                    target_buf.clear();
                }
                "note" if unit_id.is_some() => {
                    in_note = true;
                    note_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Text(e)) => {
                let txt = e.xml10_content();
                if in_source {
                    source_buf.push_str(&txt);
                } else if in_target {
                    target_buf.push_str(&txt);
                } else if in_note {
                    note_buf.push_str(&txt);
                }
            }
            Ok(Event::GeneralRef(e)) => {
                let decoded = decode_general_ref(&e);
                if in_source {
                    source_buf.push_str(&decoded);
                } else if in_target {
                    target_buf.push_str(&decoded);
                } else if in_note {
                    note_buf.push_str(&decoded);
                }
            }
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                "source" => in_source = false,
                "target" => in_target = false,
                "note" => {
                    in_note = false;
                    if let Some(c) = clean_comment(Some(std::mem::take(&mut note_buf))) {
                        notes.push(c);
                    }
                }
                "trans-unit" | "unit" => {
                    if let Some(id) = unit_id.take() {
                        let comment = if notes.is_empty() {
                            None
                        } else {
                            Some(notes.join("\n"))
                        };
                        if let Some(ref s_loc) = src_lang
                            && !source_buf.is_empty()
                            && let Some(res) = get_or_create_locale(locales, s_loc, source_format)
                        {
                            insert_imported_message(
                                res,
                                id.clone(),
                                parse_xliff_value(&source_buf),
                                comment.clone(),
                                Some(path),
                                None,
                            );
                        }
                        if let Some(ref t_loc) = trg_lang
                            && !target_buf.is_empty()
                            && let Some(res) = get_or_create_locale(locales, t_loc, source_format)
                        {
                            insert_imported_message(
                                res,
                                id,
                                parse_xliff_value(&target_buf),
                                comment,
                                Some(path),
                                None,
                            );
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
    }

    Ok(src_lang)
}

fn parse_xliff_value(text: &str) -> Pattern {
    if text.contains('%') {
        parse_printf_pattern(text)
    } else if text.contains('{') {
        parse_icu_v1_pattern(text, false)
    } else {
        Pattern {
            elements: vec![PatternElement::Text(text.to_string())],
        }
    }
}

/// Imports Qt Linguist `.ts` files (both ID-based and Context-based).
pub fn import_qt_ts(
    path: &Path,
    content: &str,
    fallback_locale: Option<&str>,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<Option<String>, PolyglotError> {
    let normalized = normalize_xml_eol(content);
    let mut reader = Reader::from_str(&normalized);
    let mut ts_lang: Option<String> = fallback_locale.map(str::to_string);

    let mut current_context = String::new();
    let mut in_context_name = false;
    let mut in_message = false;
    let mut msg_id: Option<String> = None;
    let mut is_numerus = false;
    let mut in_source = false;
    let mut in_translation = false;
    let mut in_numerusform = false;
    let mut in_comment = false;

    let mut source_buf = String::new();
    let mut trans_buf = String::new();
    let mut numerus_forms: Vec<String> = Vec::new();
    let mut numerus_buf = String::new();
    let mut comment_buf = String::new();
    let mut comments: Vec<String> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                "TS" => {
                    if let Some(l) = attr_value(e, "language") {
                        ts_lang = Some(l);
                    }
                }
                "context" => current_context.clear(),
                "name" if !in_message => in_context_name = true,
                "message" => {
                    in_message = true;
                    msg_id = attr_value(e, "id");
                    is_numerus = attr_value(e, "numerus").as_deref() == Some("yes");
                    source_buf.clear();
                    trans_buf.clear();
                    numerus_forms.clear();
                    comments.clear();
                }
                "source" if in_message => {
                    in_source = true;
                    source_buf.clear();
                }
                "translation" if in_message => {
                    in_translation = true;
                    trans_buf.clear();
                }
                "numerusform" if in_translation => {
                    in_numerusform = true;
                    numerus_buf.clear();
                }
                "comment" | "extracomment" if in_message => {
                    in_comment = true;
                    comment_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Text(e)) => {
                let txt = e.xml10_content();
                append_qt_text(
                    &txt,
                    in_context_name,
                    in_source,
                    in_numerusform,
                    in_translation,
                    in_comment,
                    &mut current_context,
                    &mut source_buf,
                    &mut numerus_buf,
                    &mut trans_buf,
                    &mut comment_buf,
                );
            }
            Ok(Event::GeneralRef(e)) => {
                let decoded = decode_general_ref(&e);
                append_qt_text(
                    &decoded,
                    in_context_name,
                    in_source,
                    in_numerusform,
                    in_translation,
                    in_comment,
                    &mut current_context,
                    &mut source_buf,
                    &mut numerus_buf,
                    &mut trans_buf,
                    &mut comment_buf,
                );
            }
            Ok(Event::End(ref e)) => match e.name().as_ref() {
                "name" => in_context_name = false,
                "source" => in_source = false,
                "numerusform" => {
                    in_numerusform = false;
                    numerus_forms.push(std::mem::take(&mut numerus_buf));
                }
                "translation" => in_translation = false,
                "comment" | "extracomment" => {
                    in_comment = false;
                    if let Some(c) = clean_comment(Some(std::mem::take(&mut comment_buf))) {
                        comments.push(c);
                    }
                }
                "message" => {
                    in_message = false;
                    let key = build_qt_message_key(msg_id.take(), &current_context, &source_buf);
                    let comment = if comments.is_empty() {
                        None
                    } else {
                        Some(comments.join("\n"))
                    };
                    if let Some(ref loc) = ts_lang
                        && let Some(res) = get_or_create_locale(locales, loc, source_format)
                    {
                        let pattern = build_qt_message_pattern(
                            is_numerus,
                            &numerus_forms,
                            &source_buf,
                            &trans_buf,
                        );
                        insert_imported_message(res, key, pattern, comment, Some(path), None);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
    }

    Ok(ts_lang)
}

#[allow(clippy::too_many_arguments)]
fn append_qt_text(
    txt: &str,
    in_context_name: bool,
    in_source: bool,
    in_numerusform: bool,
    in_translation: bool,
    in_comment: bool,
    current_context: &mut String,
    source_buf: &mut String,
    numerus_buf: &mut String,
    trans_buf: &mut String,
    comment_buf: &mut String,
) {
    if in_context_name {
        current_context.push_str(txt);
    } else if in_source {
        source_buf.push_str(txt);
    } else if in_numerusform {
        numerus_buf.push_str(txt);
    } else if in_translation {
        trans_buf.push_str(txt);
    } else if in_comment {
        comment_buf.push_str(txt);
    }
}

fn build_qt_message_key(id: Option<String>, context: &str, source: &str) -> String {
    if let Some(id) = id.filter(|s| !s.trim().is_empty()) {
        return id;
    }
    let clean_ctx = context.trim();
    let clean_src = source.trim();
    if clean_ctx.is_empty() {
        clean_src.to_string()
    } else {
        format!("{clean_ctx}.{clean_src}")
    }
}

fn build_qt_message_pattern(
    is_numerus: bool,
    numerus_forms: &[String],
    source_buf: &str,
    trans_buf: &str,
) -> Pattern {
    if is_numerus && !numerus_forms.is_empty() {
        return build_qt_plural_pattern(numerus_forms);
    }
    let val = if trans_buf.trim().is_empty() {
        source_buf
    } else {
        trans_buf
    };
    parse_qt_placeholders(val)
}

fn build_qt_plural_pattern(forms: &[String]) -> Pattern {
    let cats = if forms.len() == 2 {
        vec!["one", "other"]
    } else {
        vec!["zero", "one", "two", "few", "many", "other"]
    };
    let variants: Vec<SelectVariant> = forms
        .iter()
        .enumerate()
        .map(|(ix, form)| {
            let cat = cats.get(ix).copied().unwrap_or("other");
            let is_default = ix + 1 == forms.len() || cat == "other";
            SelectVariant {
                key: VariantKey::Identifier(cat.to_string()),
                is_default,
                pattern: parse_qt_placeholders(form),
            }
        })
        .collect();
    Pattern {
        elements: vec![PatternElement::Select {
            selector: InlineExpr::FunctionCall {
                name: "NUMBER".to_string(),
                positional: vec![InlineExpr::Variable("n".to_string())],
                named: IndexMap::new(),
            },
            variants,
        }],
    }
}

fn parse_qt_placeholders(input: &str) -> Pattern {
    // Qt uses `%n` for plural count and `%1`, `%2`, ... for positional args.
    let mut elements = Vec::new();
    let mut text = String::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'n' {
                if !text.is_empty() {
                    elements.push(PatternElement::Text(std::mem::take(&mut text)));
                }
                elements.push(PatternElement::FunctionCall {
                    name: "NUMBER".to_string(),
                    positional: vec![InlineExpr::Variable("n".to_string())],
                    named: IndexMap::new(),
                });
                i += 2;
                continue;
            }
            if bytes[i + 1].is_ascii_digit() {
                if !text.is_empty() {
                    elements.push(PatternElement::Text(std::mem::take(&mut text)));
                }
                let start = i + 1;
                let mut end = start;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                let num = &input[start..end];
                elements.push(PatternElement::Variable(format!("arg{num}")));
                i = end;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\0');
        text.push(ch);
        i += ch.len_utf8();
    }

    if !text.is_empty() {
        elements.push(PatternElement::Text(text));
    }
    Pattern { elements }
}

/// Imports a WiX Localization (`.wxl`) XML file.
pub fn import_wix_wxl(
    path: &Path,
    content: &str,
    fallback_locale: Option<&str>,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<Option<String>, PolyglotError> {
    let normalized = normalize_xml_eol(content);
    let mut reader = Reader::from_str(&normalized);
    let mut culture: Option<String> = fallback_locale.map(str::to_string);
    let mut pending_comment: Option<String> = None;
    let mut current_id: Option<String> = None;
    let mut text_buf = String::new();
    let mut entries: Vec<(String, String, Option<String>)> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Comment(e)) => {
                if let Some(cleaned) = clean_comment(Some(e.xml10_content().into_owned())) {
                    pending_comment = Some(cleaned);
                }
            }
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                "WixLocalization" => {
                    if let Some(c) = attr_value(e, "Culture") {
                        culture = Some(c);
                    }
                }
                "String" => {
                    current_id = attr_value(e, "Id");
                    text_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) if e.name().as_ref() == "String" => {
                if let Some(id) = attr_value(e, "Id") {
                    let val = attr_value(e, "Value").unwrap_or_default();
                    entries.push((id, val, pending_comment.take()));
                }
            }
            Ok(Event::Text(e)) if current_id.is_some() => {
                text_buf.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(e)) if current_id.is_some() => {
                text_buf.push_str(&decode_general_ref(&e));
            }
            Ok(Event::End(ref e)) if e.name().as_ref() == "String" => {
                if let Some(id) = current_id.take() {
                    entries.push((id, std::mem::take(&mut text_buf), pending_comment.take()));
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
    }

    if let Some(ref loc) = culture
        && let Some(res) = get_or_create_locale(locales, loc, source_format)
    {
        for (id, val, comment) in entries {
            insert_imported_message(
                res,
                id,
                parse_brace_pattern(&val),
                comment,
                Some(path),
                None,
            );
        }
    }
    Ok(culture)
}

/// Imports a WPF XAML `ResourceDictionary` (`.xaml`) file.
pub fn import_wpf_xaml(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };
    let normalized = normalize_xml_eol(content);
    let mut reader = Reader::from_str(&normalized);
    let mut pending_comment: Option<String> = None;
    let mut current_key: Option<String> = None;
    let mut text_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Comment(e)) => {
                if let Some(cleaned) = clean_comment(Some(e.xml10_content().into_owned())) {
                    pending_comment = Some(cleaned);
                }
            }
            Ok(Event::Start(ref e)) => {
                if local_xml_name(e.name().as_ref()) == "String" {
                    current_key = attr_value(e, "x:Key").or_else(|| attr_value(e, "Key"));
                    text_buf.clear();
                }
            }
            Ok(Event::Text(e)) if current_key.is_some() => {
                text_buf.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(e)) if current_key.is_some() => {
                text_buf.push_str(&decode_general_ref(&e));
            }
            Ok(Event::End(ref e)) => {
                if local_xml_name(e.name().as_ref()) == "String"
                    && let Some(key) = current_key.take()
                {
                    let unescaped = text_buf.strip_prefix("{}").unwrap_or(&text_buf);
                    insert_imported_message(
                        res,
                        key,
                        parse_brace_pattern(unescaped),
                        pending_comment.take(),
                        Some(path),
                        None,
                    );
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
    }
    Ok(())
}

fn local_xml_name(raw: &str) -> &str {
    match raw.rfind(':') {
        Some(pos) => &raw[pos + 1..],
        None => raw,
    }
}

fn decode_general_ref(e: &BytesRef<'_>) -> String {
    if let Ok(Some(ch)) = e.resolve_char_ref() {
        return ch.to_string();
    }
    let name = e.xml10_content();
    match name.as_ref() {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        other => format!("&{other};"),
    }
}

fn attr_value(e: &BytesStart<'_>, name: &str) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == name
            && let Ok(v) = attr.normalized_value(quick_xml::XmlVersion::default())
        {
            return Some(v.into_owned());
        }
    }
    None
}

/// Imports a .NET `.resx` or UWP/WinUI `.resw` XML resource file (`<data name="..."><value>...
/// </value><comment>...</comment></data>`), preserving `<comment>` translator comments and
/// `{name}` / `{0}` placeholders.
pub fn import_resx_or_resw(
    path: &Path,
    content: &str,
    locale_tag: &str,
    source_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
) -> Result<(), PolyglotError> {
    let Some(res) = get_or_create_locale(locales, locale_tag, source_format) else {
        return Ok(());
    };

    let normalized = normalize_xml_eol(content);
    let mut reader = Reader::from_str(&normalized);
    let mut in_data = false;
    let mut current_name: Option<String> = None;
    let mut current_value: Option<String> = None;
    let mut current_comment: Option<String> = None;
    let mut active_child: Option<&'static str> = None;
    let mut text_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let qname = e.name();
                let tag = local_xml_name(qname.as_ref());
                if tag == "data" {
                    // Skip non-string resource entries (e.g. `type="System.Drawing.Bitmap"`).
                    let is_binary =
                        attr_value(e, "type").is_some() || attr_value(e, "mimetype").is_some();
                    if !is_binary {
                        in_data = true;
                        current_name = attr_value(e, "name");
                        current_value = None;
                        current_comment = None;
                    }
                } else if in_data && tag == "value" {
                    active_child = Some("value");
                    text_buf.clear();
                } else if in_data && tag == "comment" {
                    active_child = Some("comment");
                    text_buf.clear();
                }
            }
            Ok(Event::Text(e)) if active_child.is_some() => {
                text_buf.push_str(&e.xml10_content());
            }
            Ok(Event::GeneralRef(e)) if active_child.is_some() => {
                text_buf.push_str(&decode_general_ref(&e));
            }
            Ok(Event::CData(e)) if active_child.is_some() => {
                text_buf.push_str(e.as_ref());
            }
            Ok(Event::End(ref e)) => {
                let qname = e.name();
                let tag = local_xml_name(qname.as_ref());
                if tag == "value" && active_child == Some("value") {
                    current_value = Some(std::mem::take(&mut text_buf));
                    active_child = None;
                } else if tag == "comment" && active_child == Some("comment") {
                    current_comment = clean_comment(Some(std::mem::take(&mut text_buf)));
                    active_child = None;
                } else if tag == "data" && in_data {
                    if let (Some(name), Some(val)) = (current_name.take(), current_value.take())
                        && !name.trim().is_empty()
                    {
                        let pattern = parse_brace_pattern(&val);
                        insert_imported_message(
                            res,
                            name,
                            pattern,
                            current_comment.take(),
                            Some(path),
                            None,
                        );
                    }
                    in_data = false;
                    active_child = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => return Err(PolyglotError::Xml(err.to_string())),
            _ => {}
        }
    }

    Ok(())
}
