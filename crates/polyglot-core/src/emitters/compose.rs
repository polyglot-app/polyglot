use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::android::{emit_android_legacy_entry, write_xml_declaration};
use crate::emitters::common::{
    CompiledFile, TargetCompileResult, android_values_dir, generated_preamble,
    resolve_locale_entries, sanitize_identifier_key, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::ProjectCatalog;
use quick_xml::Writer;
use quick_xml::events::{BytesEnd, BytesStart, BytesText, Event};
use std::collections::HashSet;
use std::io::Cursor;
use std::path::PathBuf;

/// Emits Kotlin Multiplatform Compose Resources XML files (`values[-<qualifier>]/strings.xml`).
///
/// Compose Multiplatform uses `<string name="...">` and `<plurals name="...">` with positional
/// `%1$s` / `%1$d` placeholders and Kotlin-valid resource identifiers (`[a-zA-Z_][a-zA-Z0-9_]*`).
pub fn emit_compose_resources(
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
        let values_dir = android_values_dir(locale, &catalog.source_locale);
        let entries = resolve_locale_entries(resource, target, "_", &mut diagnostics);

        let mut writer = Writer::new_with_indent(Cursor::new(Vec::new()), b' ', 4);
        write_xml_declaration(&mut writer)?;
        writer
            .write_event(Event::Comment(BytesText::from_escaped(&preamble_comment)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        writer
            .write_event(Event::Start(BytesStart::new("resources")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut used_names = HashSet::new();
        for entry in entries {
            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                let safe_comment = format!(" {} ", comment.trim().replace("--", "- -"));
                if safe_comment.trim() != "" {
                    writer
                        .write_event(Event::Comment(BytesText::from_escaped(&safe_comment)))
                        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                }
            }

            let base_name = sanitize_compose_resource_name(&entry.key);
            let final_name = if used_names.insert(base_name.clone()) {
                base_name
            } else {
                let mut suffix = 2usize;
                let dedup = loop {
                    let candidate = format!("{base_name}_{suffix}");
                    if used_names.insert(candidate.clone()) {
                        break candidate;
                    }
                    suffix += 1;
                };
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::DuplicateRustIdentifier,
                        format!(
                            "key '{}' normalized to duplicate Compose resource identifier '{}'; renamed to '{}'",
                            entry.key, base_name, dedup
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
                dedup
            };

            emit_android_legacy_entry(
                &mut writer,
                &final_name,
                &entry,
                &locale_str,
                target,
                &mut diagnostics,
            )?;
        }

        writer
            .write_event(Event::End(BytesEnd::new("resources")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;

        let mut xml = String::from_utf8_lossy(&writer.into_inner().into_inner()).into_owned();
        if !xml.ends_with('\n') {
            xml.push('\n');
        }
        files.push(CompiledFile::text(
            PathBuf::from(values_dir).join("strings.xml"),
            xml,
        ));
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}

fn sanitize_compose_resource_name(key: &str) -> String {
    let mut name = sanitize_identifier_key(key);
    if name.is_empty() {
        return "_unnamed".to_string();
    }
    if name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        name.insert(0, '_');
    }
    name
}
