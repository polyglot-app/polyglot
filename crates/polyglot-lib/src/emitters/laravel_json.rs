use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, TargetCompileResult, generated_preamble, resolve_locale_entries,
    warn_missing_locale_messages, warn_standalone_terms,
};
use crate::emitters::php::render_laravel_value;
use crate::error::PolyglotError;
use crate::ir::ProjectCatalog;
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Emits flat Laravel JSON translation files (`<locale>.json`) using `:param` placeholders and
/// pipe pluralization.
pub fn emit_laravel_json(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let preamble = generated_preamble();
    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut map = Map::new();
        map.insert("$comment".to_string(), Value::String(preamble.clone()));

        for entry in &entries {
            if target.include_comments && entry.comment.is_some() {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::UnsupportedComment,
                        format!(
                            "translator comment on '{}' is omitted in {} JSON map",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(
                        entry.span.file.clone(),
                        entry.span.line,
                        entry.span.column,
                    ),
                );
            }
            let rendered = render_laravel_value(entry, target, &locale_str, &mut diagnostics);
            map.insert(entry.key.clone(), Value::String(rendered));
        }

        let json = serde_json::to_string_pretty(&Value::Object(map))?;
        files.push(CompiledFile::text(
            PathBuf::from(format!("{locale_str}.json")),
            format!("{json}\n"),
        ));
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}
