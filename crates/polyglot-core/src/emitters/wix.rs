use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, default_variant, find_primary_select,
    generated_preamble, render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{PatternElement, ProjectCatalog, VariantKey};
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use std::collections::HashSet;
use std::io::Cursor;
use std::path::PathBuf;

const WIX_V4_XMLNS: &str = "http://wixtoolset.org/schemas/v4/wxl";

/// Emits Windows Installer WiX v4 localization files (`<locale>.wxl`).
pub fn emit_wix_wxl(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble_comment = format!(" {} ", generated_preamble());
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 2);
        writer
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        writer
            .write_event(Event::Comment(BytesText::new(&preamble_comment)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut root = BytesStart::new("WixLocalization");
        root.push_attribute(("Culture", locale_str.as_str()));
        root.push_attribute(("xmlns", WIX_V4_XMLNS));
        writer
            .write_event(Event::Start(root))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut used_ids = HashSet::new();
        for entry in &entries {
            let base_id = sanitize_wix_id(&entry.key);
            let final_id =
                if used_ids.insert(base_id.clone()) {
                    base_id
                } else {
                    let mut suffix = 2usize;
                    let dedup = loop {
                        let candidate = format!("{base_id}_{suffix}");
                        if used_ids.insert(candidate.clone()) {
                            break candidate;
                        }
                        suffix += 1;
                    };
                    diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::DuplicateRustIdentifier,
                        format!(
                            "key '{}' normalized to duplicate WiX String Id '{}'; renamed to '{}'",
                            entry.key, base_id, dedup
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
                    dedup
                };

            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                let safe = sanitize_xml_comment(comment);
                if !safe.is_empty() {
                    writer
                        .write_event(Event::Comment(BytesText::new(&format!(" {safe} "))))
                        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                }
            }

            let rendered = render_wix_value(entry, target, &locale_str, &mut diagnostics);
            let mut elem = BytesStart::new("String");
            elem.push_attribute(("Id", final_id.as_str()));
            elem.push_attribute(("Value", rendered.as_str()));
            writer
                .write_event(Event::Empty(elem))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        }

        writer
            .write_event(Event::End(BytesEnd::new("WixLocalization")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let xml = String::from_utf8(writer.into_inner().into_inner())
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.wxl")),
            content: format!("{xml}\n"),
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

/// Sanitizes a key to a valid WiX `String/@Id` (`[A-Za-z_][A-Za-z0-9_.]*`).
fn sanitize_wix_id(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for (idx, ch) in key.chars().enumerate() {
        let valid = if idx == 0 {
            ch.is_ascii_alphabetic() || ch == '_'
        } else {
            ch.is_ascii_alphanumeric() || ch == '_' || ch == '.'
        };
        if valid {
            out.push(ch);
        } else if idx == 0 && ch.is_ascii_digit() {
            out.push('_');
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push_str("_unnamed");
    }
    out
}

fn sanitize_xml_comment(comment: &str) -> String {
    comment.trim().replace("--", "- -")
}

fn render_wix_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let format_inline = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("[{name}]"),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            diags.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "function '{name}(...)' in '{}' is not natively supported by {}; emitting plain placeholder",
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
            format!("[{var}]")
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
                    "select/plural expression in '{}' is not natively supported by {}; emitting default variant",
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
