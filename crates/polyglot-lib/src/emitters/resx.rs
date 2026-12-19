use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, default_variant, find_primary_select,
    generated_preamble, render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use std::path::PathBuf;

/// Emits .NET XML resource files (`Strings.<locale>.resx`) for C#, ASP.NET, WinForms, and MAUI.
pub fn emit_dotnet_resx(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_resx_common(catalog, target, false)
}

/// Emits UWP / WinUI 3 XML resource files (`Strings/<locale>/Resources.resw`).
pub fn emit_windows_resw(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_resx_common(catalog, target, true)
}

fn emit_resx_common(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    is_resw: bool,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut xml = String::new();
        xml.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        xml.push_str(&format!("<!-- {preamble} -->\n"));
        xml.push_str("<root>\n");
        xml.push_str("  <resheader name=\"resmimetype\">\n");
        xml.push_str("    <value>text/microsoft-resx</value>\n");
        xml.push_str("  </resheader>\n");
        xml.push_str("  <resheader name=\"version\">\n");
        xml.push_str("    <value>2.0</value>\n");
        xml.push_str("  </resheader>\n");
        xml.push_str("  <resheader name=\"reader\">\n");
        xml.push_str("    <value>System.Resources.ResXResourceReader, System.Windows.Forms, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089</value>\n");
        xml.push_str("  </resheader>\n");
        xml.push_str("  <resheader name=\"writer\">\n");
        xml.push_str("    <value>System.Resources.ResXResourceWriter, System.Windows.Forms, Version=4.0.0.0, Culture=neutral, PublicKeyToken=b77a5c561934e089</value>\n");
        xml.push_str("  </resheader>\n");

        for entry in &entries {
            let rendered = render_resx_value(entry, target, &locale_str, &mut diagnostics);
            let escaped_key = escape_xml_attr(&entry.key);
            let escaped_val = escape_xml_text(&rendered);

            xml.push_str(&format!(
                "  <data name=\"{escaped_key}\" xml:space=\"preserve\">\n"
            ));
            xml.push_str(&format!("    <value>{escaped_val}</value>\n"));
            if target.include_comments
                && let Some(comment) = entry.comment.as_deref().map(str::trim)
                && !comment.is_empty()
            {
                let escaped_cmt = escape_xml_text(comment);
                xml.push_str(&format!("    <comment>{escaped_cmt}</comment>\n"));
            }
            xml.push_str("  </data>\n");
        }

        xml.push_str("</root>\n");

        let rel_path = if is_resw {
            PathBuf::from(format!("Strings/{locale_str}/Resources.resw"))
        } else {
            PathBuf::from(format!("Strings.{locale_str}.resx"))
        };
        files.push(CompiledFile::text(rel_path, xml));
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: if is_resw {
            TargetFormat::WindowsResw
        } else {
            TargetFormat::DotnetResx
        },
        files,
        diagnostics,
    })
}

fn render_resx_value(
    entry: &FlattenedEntry,
    target: &TargetConfig,
    locale: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "selector on '{}' is unsupported in {}; using default variant",
                    entry.key,
                    target.format.display_name()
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
        return format_resx_pattern(
            &Pattern { elements: combined },
            entry,
            locale,
            target,
            diagnostics,
        );
    }

    format_resx_pattern(&entry.pattern, entry, locale, target, diagnostics)
}

fn format_resx_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let formatter = |el: &PatternElement, _diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{name}}}"),
        PatternElement::FunctionCall { positional, .. } => {
            let var = positional
                .first()
                .and_then(|a| a.primary_var_name())
                .unwrap_or("value");
            format!("{{{var}}}")
        }
        _ => String::new(),
    };
    render_flat_pattern(pattern, target, locale, entry, diagnostics, &formatter)
}

fn escape_xml_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

fn escape_xml_attr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}
