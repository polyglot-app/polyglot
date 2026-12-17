use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    default_variant, find_primary_select, generated_preamble, render_flat_pattern,
    resolve_locale_entries, warn_missing_locale_messages, warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use indexmap::IndexMap;
use polib::catalog::Catalog;
use polib::message::Message;
use polib::metadata::CatalogMetadata;
use polib::po_file;
use std::io::BufWriter;
use std::path::PathBuf;

/// Emits GNU gettext `.po` files per locale using `polib`.
pub fn emit_gettext_po(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    // Pre-resolve source locale entries to supply English `msgid` / `msgid_plural`.
    let mut source_entries: IndexMap<String, FlattenedEntry> = IndexMap::new();
    if let Some(src_res) = catalog.locales.get(&catalog.source_locale) {
        let mut dummy_diags = Vec::new();
        for entry in resolve_locale_entries(src_res, target, ".", &mut dummy_diags) {
            source_entries.insert(entry.key.clone(), entry);
        }
    }

    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut meta = CatalogMetadata::parse(
            "Project-Id-Version: polyglot 1.0\n\
             MIME-Version: 1.0\n\
             Content-Type: text/plain; charset=UTF-8\n\
             Content-Transfer-Encoding: 8bit\n\
             Plural-Forms: nplurals=2; plural=(n != 1);\n",
        )
        .unwrap_or_default();
        meta.language = locale_str.clone();

        let mut po_cat = Catalog::new(meta);

        for entry in entries {
            let src_entry = source_entries.get(&entry.key);
            let msg = build_po_message(&entry, src_entry, &locale_str, target, &mut diagnostics);
            po_cat.append_or_update(msg);
        }

        let mut buf = BufWriter::new(Vec::new());
        po_file::write(&po_cat, &mut buf).map_err(|e| PolyglotError::Io {
            path: PathBuf::from(format!("{locale_str}.po")),
            source: e,
        })?;
        let bytes = buf.into_inner().map_err(|e| PolyglotError::Io {
            path: PathBuf::from(format!("{locale_str}.po")),
            source: e.into_error(),
        })?;
        let body = String::from_utf8_lossy(&bytes);
        let content = format!("# {}\n{body}", generated_preamble());

        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.po")),
            content,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::GettextPo,
        files,
        diagnostics,
    })
}

/// Emits a GNU gettext Portable Object Template (`.pot`) source catalog (`messages.pot`) from
/// `catalog.source_locale` with empty `msgstr` entries using `polib`.
pub fn emit_gettext_pot(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);

    let source_locale_str = catalog.source_locale.to_string();
    let entries = if let Some(src_res) = catalog.locales.get(&catalog.source_locale) {
        resolve_locale_entries(src_res, target, ".", &mut diagnostics)
    } else {
        Vec::new()
    };

    let meta = CatalogMetadata::parse(
        "Project-Id-Version: polyglot 1.0\n\
         MIME-Version: 1.0\n\
         Content-Type: text/plain; charset=UTF-8\n\
         Content-Transfer-Encoding: 8bit\n",
    )
    .unwrap_or_default();

    let mut pot_cat = Catalog::new(meta);
    for entry in &entries {
        let msg = build_pot_message(entry, &source_locale_str, target, &mut diagnostics);
        pot_cat.append_or_update(msg);
    }

    let file_name = target
        .output
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.ends_with(".pot"))
        .unwrap_or("messages.pot");

    let mut buf = BufWriter::new(Vec::new());
    po_file::write(&pot_cat, &mut buf).map_err(|e| PolyglotError::Io {
        path: PathBuf::from(file_name),
        source: e,
    })?;
    let bytes = buf.into_inner().map_err(|e| PolyglotError::Io {
        path: PathBuf::from(file_name),
        source: e.into_error(),
    })?;
    let body = String::from_utf8_lossy(&bytes);
    let content = format!("# {}\n{body}", generated_preamble());

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::GettextPot,
        files: vec![CompiledFile::text(PathBuf::from(file_name), content)],
        diagnostics,
    })
}

fn build_pot_message(
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Message {
    let comments = if target.include_comments {
        entry.comment.clone().unwrap_or_default()
    } else {
        String::new()
    };

    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let (msgid, msgid_plural) = extract_source_plural(Some(entry), &entry.key);
            let mut builder = Message::build_plural();
            builder
                .with_extracted_comments(comments)
                .with_msgctxt(entry.key.clone())
                .with_msgid(msgid)
                .with_msgid_plural(msgid_plural)
                .with_msgstr_plural(vec![String::new(), String::new()]);
            return builder.done();
        }
        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "non-plural selector in '{}' is unsupported in gettext .pot; using default variant",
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
        let msgid = format_po_pattern(
            &Pattern { elements: combined },
            entry,
            locale,
            target,
            diagnostics,
        );
        let mut builder = Message::build_singular();
        builder
            .with_extracted_comments(comments)
            .with_msgctxt(entry.key.clone())
            .with_msgid(msgid)
            .with_msgstr(String::new());
        return builder.done();
    }

    let msgid = format_po_pattern(&entry.pattern, entry, locale, target, diagnostics);
    let mut builder = Message::build_singular();
    builder
        .with_extracted_comments(comments)
        .with_msgctxt(entry.key.clone())
        .with_msgid(msgid)
        .with_msgstr(String::new());
    builder.done()
}

fn build_po_message(
    entry: &FlattenedEntry,
    source_entry: Option<&FlattenedEntry>,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Message {
    let comments = if target.include_comments {
        entry.comment.clone().unwrap_or_default()
    } else {
        String::new()
    };

    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
            let mut msgstr_plural = Vec::new();
            let mut one_str = None;
            let mut other_str = None;

            for v in variants {
                let mut combined = prefix.to_vec();
                combined.extend(v.pattern.elements.clone());
                combined.extend_from_slice(suffix);
                let pat = Pattern { elements: combined };
                let rendered = format_po_pattern(&pat, entry, locale, target, diagnostics);

                match v.key.as_str() {
                    "one" => one_str = Some(rendered),
                    "other" => other_str = Some(rendered),
                    other_key if v.key.is_cldr_plural_keyword() => {
                        msgstr_plural.push(rendered);
                        let _ = other_key;
                    }
                    num_key => {
                        diagnostics.push(
                            CompilerDiagnostic::warning(
                                WarningCode::UnsupportedExactNumericSelector,
                                format!(
                                    "exact numeric variant '[{num_key}]' in '{}' cannot be represented in gettext .po plural slots",
                                    entry.key
                                ),
                            )
                            .with_target(&target.id, target.format)
                            .with_locale(locale)
                            .with_message_id(&entry.key)
                            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                        );
                    }
                }
            }

            let mut ordered_forms = Vec::new();
            if let Some(s) = one_str {
                ordered_forms.push(s);
            }
            if let Some(s) = other_str {
                ordered_forms.push(s);
            }
            ordered_forms.extend(msgstr_plural);

            let (src_singular, src_plural) = extract_source_plural(source_entry, &entry.key);

            let mut builder = Message::build_plural();
            builder
                .with_extracted_comments(comments)
                .with_msgctxt(entry.key.clone())
                .with_msgid(src_singular)
                .with_msgid_plural(src_plural)
                .with_msgstr_plural(ordered_forms);
            return builder.done();
        } else {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::UnsupportedSelector,
                    format!(
                        "non-plural selector in '{}' is unsupported in gettext .po; using default variant",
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
            let msgstr = format_po_pattern(&pat, entry, locale, target, diagnostics);
            let msgid = source_flat_or_key(source_entry, &entry.key);

            let mut builder = Message::build_singular();
            builder
                .with_extracted_comments(comments)
                .with_msgctxt(entry.key.clone())
                .with_msgid(msgid)
                .with_msgstr(msgstr);
            return builder.done();
        }
    }

    let msgstr = format_po_pattern(&entry.pattern, entry, locale, target, diagnostics);
    let msgid = source_flat_or_key(source_entry, &entry.key);

    let mut builder = Message::build_singular();
    builder
        .with_extracted_comments(comments)
        .with_msgctxt(entry.key.clone())
        .with_msgid(msgid)
        .with_msgstr(msgstr);
    builder.done()
}

fn source_flat_or_key(source_entry: Option<&FlattenedEntry>, fallback_key: &str) -> String {
    let Some(src) = source_entry else {
        return fallback_key.to_string();
    };
    let mut dummy = Vec::new();
    let dummy_target = TargetConfig {
        id: "src".to_string(),
        format: TargetFormat::GettextPo,
        output: PathBuf::new(),
        plural_style: Default::default(),
        include_comments: false,
    };
    format_po_pattern(&src.pattern, src, "source", &dummy_target, &mut dummy)
}

fn extract_source_plural(
    source_entry: Option<&FlattenedEntry>,
    fallback_key: &str,
) -> (String, String) {
    let Some(src) = source_entry else {
        return (fallback_key.to_string(), format!("{fallback_key}_plural"));
    };
    let mut dummy = Vec::new();
    let dummy_target = TargetConfig {
        id: "src".to_string(),
        format: TargetFormat::GettextPo,
        output: PathBuf::new(),
        plural_style: Default::default(),
        include_comments: false,
    };
    if let Some((prefix, _sel, variants, suffix)) = find_primary_select(&src.pattern) {
        let mut one = None;
        let mut other = None;
        for v in variants {
            let mut combined = prefix.to_vec();
            combined.extend(v.pattern.elements.clone());
            combined.extend_from_slice(suffix);
            let pat = Pattern { elements: combined };
            let text = format_po_pattern(&pat, src, "source", &dummy_target, &mut dummy);
            match v.key.as_str() {
                "one" => one = Some(text),
                "other" => other = Some(text),
                _ => {}
            }
        }
        let singular =
            one.unwrap_or_else(|| other.clone().unwrap_or_else(|| fallback_key.to_string()));
        let plural = other.unwrap_or_else(|| singular.clone());
        return (singular, plural);
    }
    let s = source_flat_or_key(Some(src), fallback_key);
    (s.clone(), s)
}

fn format_po_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let formatter = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format!("{{{name}}}"),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            diags.push(
                CompilerDiagnostic::warning(
                    WarningCode::LossyFunctionCall,
                    format!(
                        "Fluent function '{name}()' in '{}' is unsupported in gettext .po; mapped to placeholder",
                        entry.key
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale)
                .with_message_id(&entry.key),
            );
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
