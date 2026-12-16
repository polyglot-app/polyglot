use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, collect_ordered_vars, default_variant,
    find_primary_select, generated_preamble, render_flat_pattern, resolve_locale_entries,
    warn_missing_locale_messages, warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{PatternElement, ProjectCatalog, VariantKey};
use indexmap::IndexMap;
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use serde::Serialize;
use std::io::Cursor;
use std::path::PathBuf;

const XLIFF_1_2_NS: &str = "urn:oasis:names:tc:xliff:document:1.2";

#[derive(Serialize)]
struct XclocContents {
    #[serde(rename = "$comment")]
    comment: String,
    #[serde(rename = "developmentRegion")]
    development_region: String,
    project: String,
    #[serde(rename = "targetLocale")]
    target_locale: String,
    #[serde(rename = "toolInfo")]
    tool_info: XclocToolInfo,
    version: &'static str,
}

#[derive(Serialize)]
struct XclocToolInfo {
    #[serde(rename = "toolBuildNumber")]
    tool_build_number: &'static str,
    #[serde(rename = "toolID")]
    tool_id: &'static str,
    #[serde(rename = "toolName")]
    tool_name: &'static str,
    #[serde(rename = "toolVersion")]
    tool_version: &'static str,
}

/// Emits Apple Xcode Localization Catalog bundles (`<locale>.xcloc/`), each containing
/// `contents.json` and `Localized Contents/<locale>.xliff` (XLIFF 1.2).
pub fn emit_apple_xcloc(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let source_locale_str = catalog.source_locale.to_string();
    let preamble = generated_preamble();
    let preamble_comment = format!(" {preamble} ");

    // Resolve source entries first to provide `<source>` text for every `<trans-unit>`.
    let mut source_entries: IndexMap<String, (String, Option<String>)> = IndexMap::new();
    if let Some(src_res) = catalog.locales.get(&catalog.source_locale) {
        let resolved = resolve_locale_entries(src_res, target, ".", &mut diagnostics);
        for entry in &resolved {
            let rendered = render_apple_value(entry, target, &source_locale_str, &mut diagnostics);
            source_entries.insert(entry.key.clone(), (rendered, entry.comment.clone()));
        }
    }

    // Emit one `.xcloc` bundle per target locale (or source locale if only one locale exists).
    let target_locales: Vec<_> = if catalog.locales.len() > 1 {
        catalog
            .locales
            .keys()
            .filter(|loc| **loc != catalog.source_locale)
            .cloned()
            .collect()
    } else {
        catalog.locales.keys().cloned().collect()
    };

    let mut files = Vec::new();

    for locale in target_locales {
        let locale_str = locale.to_string();
        let resource = &catalog.locales[&locale];

        let mut target_values: IndexMap<String, (String, Option<String>)> = IndexMap::new();
        if locale == catalog.source_locale {
            target_values = source_entries.clone();
        } else {
            let resolved = resolve_locale_entries(resource, target, ".", &mut diagnostics);
            for entry in &resolved {
                let rendered = render_apple_value(entry, target, &locale_str, &mut diagnostics);
                target_values.insert(entry.key.clone(), (rendered, entry.comment.clone()));
            }
        }

        // 1. `<locale>.xcloc/contents.json`
        let contents = XclocContents {
            comment: preamble.clone(),
            development_region: source_locale_str.clone(),
            project: target.id.clone(),
            target_locale: locale_str.clone(),
            tool_info: XclocToolInfo {
                tool_build_number: env!("CARGO_PKG_VERSION"),
                tool_id: "com.polyglot-app.polyglot",
                tool_name: "Polyglot",
                tool_version: env!("CARGO_PKG_VERSION"),
            },
            version: "1.0",
        };
        let contents_json = serde_json::to_string_pretty(&contents)?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.xcloc/contents.json")),
            content: format!("{contents_json}\n"),
            binary_content: None,
        });

        // 2. `<locale>.xcloc/Localized Contents/<locale>.xliff` (XLIFF 1.2)
        let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
        writer
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        writer
            .write_event(Event::Comment(BytesText::new(&preamble_comment)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut xliff = BytesStart::new("xliff");
        xliff.push_attribute(("xmlns", XLIFF_1_2_NS));
        xliff.push_attribute(("version", "1.2"));
        writer
            .write_event(Event::Start(xliff))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut file_el = BytesStart::new("file");
        file_el.push_attribute(("original", "Localizable.strings"));
        file_el.push_attribute(("source-language", source_locale_str.as_str()));
        file_el.push_attribute(("target-language", locale_str.as_str()));
        file_el.push_attribute(("datatype", "plaintext"));
        writer
            .write_event(Event::Start(file_el))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        writer
            .write_event(Event::Start(BytesStart::new("body")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        // Emit all keys in source order, plus any extra target-only keys.
        let mut all_keys: Vec<String> = source_entries.keys().cloned().collect();
        for key in target_values.keys() {
            if !source_entries.contains_key(key) {
                all_keys.push(key.clone());
            }
        }

        for key in &all_keys {
            let src_text = source_entries
                .get(key)
                .map(|(s, _)| s.as_str())
                .unwrap_or("");
            let tgt_text = target_values.get(key).map(|(s, _)| s.as_str());
            let note = source_entries
                .get(key)
                .and_then(|(_, c)| c.as_deref())
                .or_else(|| target_values.get(key).and_then(|(_, c)| c.as_deref()));

            let mut unit = BytesStart::new("trans-unit");
            unit.push_attribute(("id", key.as_str()));
            unit.push_attribute(("xml:space", "preserve"));
            writer
                .write_event(Event::Start(unit))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;

            write_text_element(&mut writer, "source", src_text)?;
            if let Some(tgt) = tgt_text {
                write_text_element(&mut writer, "target", tgt)?;
            }
            if target.include_comments
                && let Some(comment) = note
            {
                let trimmed = comment.trim();
                if !trimmed.is_empty() {
                    write_text_element(&mut writer, "note", trimmed)?;
                }
            }

            writer
                .write_event(Event::End(BytesEnd::new("trans-unit")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        }

        writer
            .write_event(Event::End(BytesEnd::new("body")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        writer
            .write_event(Event::End(BytesEnd::new("file")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        writer
            .write_event(Event::End(BytesEnd::new("xliff")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let xliff_xml = String::from_utf8(writer.into_inner().into_inner())
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!(
                "{locale_str}.xcloc/Localized Contents/{locale_str}.xliff"
            )),
            content: format!("{xliff_xml}\n"),
            binary_content: None,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}

fn write_text_element(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    tag: &str,
    text: &str,
) -> Result<(), PolyglotError> {
    writer
        .write_event(Event::Start(BytesStart::new(tag)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::Text(BytesText::new(text)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    Ok(())
}

fn render_apple_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let ordered_vars = collect_ordered_vars(&entry.pattern);
    let positional_fmt = |name: &str, spec: &str| -> String {
        if ordered_vars.len() <= 1 {
            format!("%{spec}")
        } else {
            let idx = ordered_vars
                .iter()
                .position(|v| v == name)
                .map(|i| i + 1)
                .unwrap_or(1);
            format!("%{idx}${spec}")
        }
    };

    let format_inline = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => positional_fmt(name, "@"),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            let upper = name.to_ascii_uppercase();
            let spec = if upper == "NUMBER" { "lld" } else { "@" };
            diags.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "function '{name}(...)' in '{}' is not natively supported by {}; emitting Apple format specifier",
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
            positional_fmt(var, spec)
        }
        _ => String::new(),
    };

    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let has_numeric = variants
            .iter()
            .any(|v| matches!(v.key, VariantKey::Number(_)));
        diagnostics.push(
            CompilerDiagnostic::warning(
                if has_numeric {
                    WarningCode::UnsupportedExactNumericSelector
                } else {
                    WarningCode::UnsupportedSelector
                },
                format!(
                    "select/plural expression in '{}' is not natively supported in {} XLIFF 1.2; emitting default variant",
                    entry.key,
                    target.format.display_name()
                ),
            )
            .with_target(&target.id, target.format)
            .with_locale(locale)
            .with_message_id(&entry.key)
            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
        );

        let mut out = render_slice(prefix, target, locale, entry, diagnostics, &format_inline);
        if let Some(def) = default_variant(variants) {
            out.push_str(&render_flat_pattern(
                &def.pattern,
                target,
                locale,
                entry,
                diagnostics,
                &format_inline,
            ));
        }
        out.push_str(&render_slice(
            suffix,
            target,
            locale,
            entry,
            diagnostics,
            &format_inline,
        ));
        return out;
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

fn render_slice<F>(
    slice: &[PatternElement],
    target: &TargetConfig,
    locale: &str,
    entry: &FlattenedEntry,
    diagnostics: &mut Vec<CompilerDiagnostic>,
    format_inline: &F,
) -> String
where
    F: Fn(&PatternElement, &mut Vec<CompilerDiagnostic>) -> String,
{
    let pat = crate::ir::Pattern {
        elements: slice.to_vec(),
    };
    render_flat_pattern(&pat, target, locale, entry, diagnostics, format_inline)
}
