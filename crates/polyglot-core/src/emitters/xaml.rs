use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, collect_ordered_vars, default_variant,
    find_primary_select, generated_preamble, render_flat_pattern, resolve_locale_entries,
    warn_missing_locale_messages, warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{PatternElement, ProjectCatalog, VariantKey};
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use std::io::Cursor;
use std::path::PathBuf;

const XAML_PRESENTATION_NS: &str = "http://schemas.microsoft.com/winfx/2006/xaml/presentation";
const XAML_X_NS: &str = "http://schemas.microsoft.com/winfx/2006/xaml";
const XAML_SYS_NS: &str = "clr-namespace:System;assembly=mscorlib";

/// Emits .NET / WPF XAML `ResourceDictionary` files (`Strings.<locale>.xaml`).
pub fn emit_wpf_xaml(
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

        let mut root = BytesStart::new("ResourceDictionary");
        root.push_attribute(("xmlns", XAML_PRESENTATION_NS));
        root.push_attribute(("xmlns:x", XAML_X_NS));
        root.push_attribute(("xmlns:sys", XAML_SYS_NS));
        writer
            .write_event(Event::Start(root))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        for entry in &entries {
            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                let safe = comment.trim().replace("--", "- -");
                if !safe.is_empty() {
                    writer
                        .write_event(Event::Comment(BytesText::new(&format!(" {safe} "))))
                        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                }
            }

            let rendered = render_xaml_value(entry, target, &locale_str, &mut diagnostics);
            // XAML treats any element content starting with `{` as a MarkupExtension unless
            // escaped with a leading `{}` sequence.
            let xaml_text = if rendered.starts_with('{') {
                format!("{{}}{rendered}")
            } else {
                rendered
            };

            let needs_preserve = xaml_text.starts_with(char::is_whitespace)
                || xaml_text.ends_with(char::is_whitespace)
                || xaml_text.contains('\n')
                || xaml_text.contains('\t');

            let mut elem = BytesStart::new("sys:String");
            elem.push_attribute(("x:Key", entry.key.as_str()));
            if needs_preserve {
                elem.push_attribute(("xml:space", "preserve"));
            }
            writer
                .write_event(Event::Start(elem))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::Text(BytesText::new(&xaml_text)))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::End(BytesEnd::new("sys:String")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        }

        writer
            .write_event(Event::End(BytesEnd::new("ResourceDictionary")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let xml = String::from_utf8(writer.into_inner().into_inner())
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("Strings.{locale_str}.xaml")),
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

fn render_xaml_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let ordered_vars = collect_ordered_vars(&entry.pattern);
    let var_slot =
        |name: &str| -> usize { ordered_vars.iter().position(|v| v == name).unwrap_or(0) };

    let format_inline = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{}}}", var_slot(name)),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            diags.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "function '{name}(...)' in '{}' is not natively supported by {}; emitting positional placeholder",
                        entry.key,
                        target.format.display_name()
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key)
                .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
            );
            let slot = positional
                .first()
                .and_then(|a| a.primary_var_name())
                .map(&var_slot)
                .unwrap_or(0);
            format!("{{{slot}}}")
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
