use crate::config::{AndroidPluralStyle, TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, android_values_dir,
    classify_select, collect_ordered_vars, default_variant, find_primary_select,
    generated_preamble, render_flat_pattern, resolve_locale_entries, sanitize_identifier_key,
    warn_missing_locale_messages, warn_standalone_terms,
};
use crate::emitters::icu::format_icu_v1_pattern;
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use quick_xml::Writer;
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use std::collections::HashMap;
use std::io::Cursor;
use std::path::PathBuf;

/// Emits Android `res/values[-qualifiers]/strings.xml` files.
pub fn emit_android_xml(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let values_dir = android_values_dir(locale, &catalog.source_locale);
        let entries = resolve_locale_entries(resource, target, "_", &mut diagnostics);

        let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 4);
        write_xml_declaration(&mut writer)?;
        let preamble_comment = format!(" {} ", generated_preamble());
        writer
            .write_event(Event::Comment(BytesText::from_escaped(&preamble_comment)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        writer
            .write_event(Event::Start(BytesStart::new("resources")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        for entry in entries {
            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                let safe_comment = format!(" {} ", comment.replace("--", "- -"));
                writer
                    .write_event(Event::Comment(BytesText::from_escaped(&safe_comment)))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            }

            let xml_name = sanitize_identifier_key(&entry.key);
            match target.plural_style {
                AndroidPluralStyle::Icu => {
                    let icu_text = format_icu_v1_pattern(
                        &entry.pattern,
                        &entry,
                        &locale_str,
                        target,
                        &mut diagnostics,
                    );
                    write_string_element(&mut writer, &xml_name, &escape_android_text(&icu_text))?;
                }
                AndroidPluralStyle::PluralsXml => {
                    emit_android_legacy_entry(
                        &mut writer,
                        &xml_name,
                        &entry,
                        &locale_str,
                        target,
                        &mut diagnostics,
                    )?;
                }
            }
        }

        writer
            .write_event(Event::End(BytesEnd::new("resources")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut xml = String::from_utf8_lossy(&writer.into_inner().into_inner()).into_owned();
        if !xml.ends_with('\n') {
            xml.push('\n');
        }
        files.push(CompiledFile {
            relative_path: PathBuf::from(values_dir).join("strings.xml"),
            content: xml,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::AndroidXml,
        files,
        diagnostics,
    })
}

fn emit_android_legacy_entry(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    xml_name: &str,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<(), PolyglotError> {
    let vars = collect_ordered_vars(&entry.pattern);
    let var_positions: HashMap<String, usize> = vars
        .iter()
        .enumerate()
        .map(|(i, v)| (v.clone(), i + 1))
        .collect();

    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let mut plurals_el = BytesStart::new("plurals");
            plurals_el.push_attribute(("name", xml_name));
            writer
                .write_event(Event::Start(plurals_el))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;

            for v in variants {
                if !v.key.is_cldr_plural_keyword() {
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::UnsupportedExactNumericSelector,
                            format!(
                                "exact numeric variant '[{}]' in '{}' is unsupported in Android <plurals> XML (consider plural_style = \"icu\")",
                                v.key.as_str(),
                                entry.key
                            ),
                        )
                        .with_target(&target.id, target.format)
                        .with_locale(locale)
                        .with_message_id(&entry.key)
                        .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                    );
                    continue;
                }
                let mut combined = prefix.to_vec();
                combined.extend(v.pattern.elements.clone());
                combined.extend_from_slice(suffix);
                let pat = Pattern { elements: combined };
                let rendered = format_android_printf(
                    &pat,
                    entry,
                    locale,
                    target,
                    &var_positions,
                    diagnostics,
                );

                let mut item_el = BytesStart::new("item");
                item_el.push_attribute(("quantity", v.key.as_str()));
                writer
                    .write_event(Event::Start(item_el))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                writer
                    .write_event(Event::Text(BytesText::from_escaped(escape_android_text(&rendered))))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                writer
                    .write_event(Event::End(BytesEnd::new("item")))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            }

            writer
                .write_event(Event::End(BytesEnd::new("plurals")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            return Ok(());
        } else {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::UnsupportedSelector,
                    format!(
                        "non-plural selector in '{}' is unsupported in Android <plurals> XML (use plural_style = \"icu\"); falling back to default variant",
                        entry.key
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
            let rendered = format_android_printf(
                &pat,
                entry,
                locale,
                target,
                &var_positions,
                diagnostics,
            );
            return write_string_element(writer, xml_name, &escape_android_text(&rendered));
        }
    }

    let rendered = format_android_printf(
        &entry.pattern,
        entry,
        locale,
        target,
        &var_positions,
        diagnostics,
    );
    write_string_element(writer, xml_name, &escape_android_text(&rendered))
}

fn format_android_printf(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let formatter = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => {
            let pos = var_positions.get(name).copied().unwrap_or(1);
            format!("%{pos}$s")
        }
        PatternElement::FunctionCall { name, positional, .. } => {
            if name == "NUMBER" {
                let var = positional.first().and_then(|a| a.primary_var_name());
                let pos = var
                    .and_then(|n| var_positions.get(n).copied())
                    .unwrap_or(1);
                format!("%{pos}$d")
            } else {
                diags.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "Fluent function '{name}()' in '{}' is unsupported in Android <plurals> mode; falling back to '%s'",
                            entry.key
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key),
                );
                "%s".to_string()
            }
        }
        _ => String::new(),
    };
    render_flat_pattern(pattern, target, locale, entry, diagnostics, &formatter)
}

fn write_xml_declaration(writer: &mut Writer<Cursor<Vec<u8>>>) -> Result<(), PolyglotError> {
    writer
        .write_event(Event::Decl(quick_xml::events::BytesDecl::new(
            "1.0",
            Some("utf-8"),
            None,
        )))
        .map_err(|e| PolyglotError::Xml(e.to_string()))
}

fn write_string_element(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    name: &str,
    escaped_text: &str,
) -> Result<(), PolyglotError> {
    let mut start = BytesStart::new("string");
    start.push_attribute(("name", name));
    writer
        .write_event(Event::Start(start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::Text(BytesText::from_escaped(escaped_text)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new("string")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))
}

fn escape_android_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (i, ch) in input.chars().enumerate() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\'' => out.push_str("\\'"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '@' | '?' if i == 0 => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}
