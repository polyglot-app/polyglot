//! Pass-through emitter for localized plain-text documents (`.md`, `.mdx`, `.txt`, `.rst`, `.adoc`).

use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{CompiledFile, TargetCompileResult};
use crate::error::PolyglotError;
use crate::ir::ProjectCatalog;
use std::path::PathBuf;

/// Emits localized plain-text documents verbatim under `<output>/<locale>/<rel_path>`.
///
/// When a target locale is missing a document that exists in the source locale, the emitter falls
/// back to the source-locale document and records a [`WarningCode::MissingTargetKey`] warning.
pub fn emit_documents(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut files = Vec::new();
    let mut diagnostics = Vec::new();
    let source_docs = catalog
        .locales
        .get(&catalog.source_locale)
        .map(|res| &res.documents);

    for (locale, resource) in &catalog.locales {
        let loc_str = locale.to_string();
        for (rel_key, doc) in &resource.documents {
            files.push(CompiledFile {
                relative_path: PathBuf::from(&loc_str).join(&doc.relative_path),
                content: doc.content.clone(),
            });
            let _ = rel_key;
        }

        if locale != &catalog.source_locale
            && let Some(src_docs) = source_docs
        {
            for (rel_key, src_doc) in src_docs {
                if !resource.documents.contains_key(rel_key) {
                    files.push(CompiledFile {
                        relative_path: PathBuf::from(&loc_str).join(&src_doc.relative_path),
                        content: src_doc.content.clone(),
                    });
                    diagnostics.push(
                        CompilerDiagnostic::warning(
                            WarningCode::MissingLocaleMessage,
                            format!(
                                "document '{rel_key}' exists in source locale '{}' but is missing in '{loc_str}'; falling back to source document",
                                catalog.source_locale
                            ),
                        )
                        .with_locale(loc_str.clone())
                        .with_message_id(rel_key.clone())
                        .with_target(target.id.clone(), target.format),
                    );
                }
            }
        }
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: target.format,
        files,
        diagnostics,
    })
}
