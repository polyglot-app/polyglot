use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, find_primary_select, generated_preamble,
    render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use indexmap::IndexMap;
use std::path::PathBuf;

/// Emits CSV or TSV tabular localization files.
pub fn emit_tabular(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    delimiter: u8,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let locales: Vec<String> = catalog.locales.keys().map(|l| l.to_string()).collect();

    // Key -> (comment, locale -> value)
    let mut rows: IndexMap<String, (String, IndexMap<String, String>)> = IndexMap::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        for entry in entries {
            if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern)
            {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::UnsupportedSelector,
                        format!(
                            "select expression in '{}' cannot be represented structurally in {}; expanding variants into separate rows",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );

                for v in variants {
                    let row_key = format!("{}[{}]", entry.key, v.key.as_str());
                    let mut combined = prefix.to_vec();
                    combined.extend(v.pattern.elements.clone());
                    combined.extend_from_slice(suffix);
                    let pat = Pattern { elements: combined };
                    let rendered =
                        format_tabular_pattern(&pat, &entry, &locale_str, target, &mut diagnostics);

                    let record = rows.entry(row_key).or_insert_with(|| {
                        let c = if target.include_comments {
                            entry.comment.clone().unwrap_or_default()
                        } else {
                            String::new()
                        };
                        (c, IndexMap::new())
                    });
                    record.1.insert(locale_str.clone(), rendered);
                }
            } else {
                let rendered = format_tabular_pattern(
                    &entry.pattern,
                    &entry,
                    &locale_str,
                    target,
                    &mut diagnostics,
                );
                let record = rows.entry(entry.key.clone()).or_insert_with(|| {
                    let c = if target.include_comments {
                        entry.comment.clone().unwrap_or_default()
                    } else {
                        String::new()
                    };
                    (c, IndexMap::new())
                });
                record.1.insert(locale_str.clone(), rendered);
            }
        }
    }

    let mut wtr = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .from_writer(Vec::new());

    let mut header = vec!["key".to_string(), "comment".to_string()];
    header.extend(locales.clone());
    wtr.write_record(&header)?;

    for (key, (comment, loc_map)) in rows {
        let mut record = vec![key, comment];
        for loc in &locales {
            record.push(loc_map.get(loc).cloned().unwrap_or_default());
        }
        wtr.write_record(&record)?;
    }

    let bytes = wtr
        .into_inner()
        .map_err(|e| PolyglotError::Xml(format!("CSV flush error: {e}")))?;
    let body = String::from_utf8_lossy(&bytes);
    let content = format!("# {}\n{body}", generated_preamble());
    let filename = if target.format == TargetFormat::Tsv {
        "strings.tsv"
    } else {
        "strings.csv"
    };

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files: vec![CompiledFile {
            relative_path: PathBuf::from(filename),
            content,
            binary_content: None,
        }],
        diagnostics,
    })
}

fn format_tabular_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let formatter = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{name}}}"),
        PatternElement::FunctionCall {
            name,
            positional,
            named,
        } => {
            if !named.is_empty() {
                diags.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "function '{name}()' options in '{}' were simplified for {}",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key),
                );
            }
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
