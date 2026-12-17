use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, TargetCompileResult, default_match_variant, default_variant,
    find_primary_select, generated_preamble, resolve_locale_entries, warn_missing_locale_messages,
    warn_multi_selector, warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{InlineExpr, Pattern, PatternElement, ProjectCatalog};
use indexmap::IndexMap;
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;

const XLIFF_1_2_NS: &str = "urn:oasis:names:tc:xliff:document:1.2";
const XLIFF_2_0_NS: &str = "urn:oasis:names:tc:xliff:document:2.0";

/// Emits OASIS XLIFF 1.2 (`.xlf`) files per locale.
///
/// - The source locale emits `<file original="messages" source-language="..." datatype="plaintext">`
///   with `<source>` elements inside each `<trans-unit>`.
/// - Target locales add `target-language="..."` and emit `<target state="translated">` for
///   translated keys and `<target state="needs-translation"/>` for untranslated keys.
/// - Placeholders and function calls are represented with inline `<ph id="..." equiv-text="...">`
///   elements containing the original expression.
/// - Top-level plural/selector messages are grouped in `<group>` elements with one `<trans-unit>`
///   per variant.
pub fn emit_xliff_v1(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let source_lang = catalog.source_locale.to_string();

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
        let is_source_locale = locale == &catalog.source_locale;
        let resolved = resolve_locale_entries(resource, target, ".", &mut diagnostics);
        let mut locale_entries: IndexMap<String, FlattenedEntry> = IndexMap::new();
        for entry in resolved {
            locale_entries.insert(entry.key.clone(), entry);
        }

        let mut writer = Writer::new(Cursor::new(Vec::new()));
        write_xml_declaration(&mut writer)?;
        write_newline(&mut writer)?;

        let preamble_comment = format!(" {} ", generated_preamble());
        writer
            .write_event(Event::Comment(BytesText::from_escaped(&preamble_comment)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        let mut xliff_start = BytesStart::new("xliff");
        xliff_start.push_attribute(("xmlns", XLIFF_1_2_NS));
        xliff_start.push_attribute(("version", "1.2"));
        writer
            .write_event(Event::Start(xliff_start))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        write_indent(&mut writer, 1)?;
        let mut file_start = BytesStart::new("file");
        file_start.push_attribute(("original", "messages"));
        file_start.push_attribute(("source-language", source_lang.as_str()));
        if !is_source_locale {
            file_start.push_attribute(("target-language", locale_str.as_str()));
        }
        file_start.push_attribute(("datatype", "plaintext"));
        writer
            .write_event(Event::Start(file_start))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        write_indent(&mut writer, 2)?;
        writer
            .write_event(Event::Start(BytesStart::new("body")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        let mut used_ids: HashSet<String> = HashSet::new();

        if is_source_locale {
            for entry in locale_entries.values() {
                emit_v1_entry(
                    &mut writer,
                    entry,
                    None,
                    true,
                    &locale_str,
                    target,
                    &mut used_ids,
                    &mut diagnostics,
                )?;
            }
        } else {
            for (key, src_entry) in &source_entries {
                if let Some(trg_entry) = locale_entries.get(key) {
                    emit_v1_entry(
                        &mut writer,
                        src_entry,
                        Some(trg_entry),
                        false,
                        &locale_str,
                        target,
                        &mut used_ids,
                        &mut diagnostics,
                    )?;
                } else {
                    emit_v1_entry(
                        &mut writer,
                        src_entry,
                        None,
                        false,
                        &locale_str,
                        target,
                        &mut used_ids,
                        &mut diagnostics,
                    )?;
                }
            }

            for (key, trg_entry) in &locale_entries {
                if !source_entries.contains_key(key) {
                    emit_v1_entry(
                        &mut writer,
                        trg_entry,
                        Some(trg_entry),
                        false,
                        &locale_str,
                        target,
                        &mut used_ids,
                        &mut diagnostics,
                    )?;
                }
            }
        }

        write_indent(&mut writer, 2)?;
        writer
            .write_event(Event::End(BytesEnd::new("body")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        write_indent(&mut writer, 1)?;
        writer
            .write_event(Event::End(BytesEnd::new("file")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        writer
            .write_event(Event::End(BytesEnd::new("xliff")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        let xml = String::from_utf8_lossy(&writer.into_inner().into_inner()).into_owned();
        files.push(CompiledFile::text(format!("{locale_str}.xlf"), xml));
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::XliffV1,
        files,
        diagnostics,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_v1_entry(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    source_entry: &FlattenedEntry,
    target_entry: Option<&FlattenedEntry>,
    is_source_locale: bool,
    locale: &str,
    target: &TargetConfig,
    used_ids: &mut HashSet<String>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<(), PolyglotError> {
    let comment = if target.include_comments {
        target_entry
            .and_then(|e| e.comment.as_deref())
            .or(source_entry.comment.as_deref())
    } else {
        None
    };

    let active_entry = target_entry.unwrap_or(source_entry);
    if let Some((trg_prefix, _sel, trg_variants, trg_suffix)) =
        find_primary_select(&active_entry.pattern)
    {
        let group_id = unique_nmtoken(&active_entry.key, used_ids);
        write_indent(writer, 3)?;
        let mut group_start = BytesStart::new("group");
        group_start.push_attribute(("id", group_id.as_str()));
        group_start.push_attribute(("resname", active_entry.key.as_str()));
        writer
            .write_event(Event::Start(group_start))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(writer)?;

        if let Some(note) = comment {
            write_v1_note(writer, note, 4)?;
        }

        let source_select = find_primary_select(&source_entry.pattern);

        for variant in trg_variants {
            let var_key = variant.key.as_str();
            let raw_unit_id = format!("{}.{var_key}", active_entry.key);
            let unit_id = unique_nmtoken(&raw_unit_id, used_ids);

            let mut active_combined = trg_prefix.to_vec();
            active_combined.extend(variant.pattern.elements.clone());
            active_combined.extend_from_slice(trg_suffix);
            let active_pat = Pattern {
                elements: active_combined,
            };

            let (src_pat, trg_pat_opt) = if is_source_locale {
                (active_pat, None)
            } else if target_entry.is_some() {
                let matched_src = match source_select {
                    Some((src_prefix, _, src_variants, src_suffix)) => {
                        let chosen = src_variants
                            .iter()
                            .find(|sv| sv.key == variant.key)
                            .or_else(|| default_variant(src_variants));
                        let mut combined = src_prefix.to_vec();
                        combined.extend(
                            chosen
                                .into_iter()
                                .flat_map(|sv| sv.pattern.elements.iter().cloned()),
                        );
                        combined.extend_from_slice(src_suffix);
                        Pattern { elements: combined }
                    }
                    None => source_entry.pattern.clone(),
                };
                (matched_src, Some(active_pat))
            } else {
                (active_pat, None)
            };

            write_v1_trans_unit(
                writer,
                &unit_id,
                Some(var_key),
                None,
                &src_pat,
                trg_pat_opt.as_ref(),
                source_entry,
                target_entry,
                is_source_locale,
                locale,
                target,
                4,
                diagnostics,
            )?;
        }

        write_indent(writer, 3)?;
        writer
            .write_event(Event::End(BytesEnd::new("group")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(writer)?;
        return Ok(());
    }

    let unit_id = unique_nmtoken(&active_entry.key, used_ids);
    let (src_pat, trg_pat) = if is_source_locale {
        (&source_entry.pattern, None)
    } else {
        (&source_entry.pattern, target_entry.map(|e| &e.pattern))
    };

    write_v1_trans_unit(
        writer,
        &unit_id,
        None,
        comment,
        src_pat,
        trg_pat,
        source_entry,
        target_entry,
        is_source_locale,
        locale,
        target,
        3,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_v1_trans_unit(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    unit_id: &str,
    resname: Option<&str>,
    comment: Option<&str>,
    source_pattern: &Pattern,
    target_pattern: Option<&Pattern>,
    source_entry: &FlattenedEntry,
    target_entry: Option<&FlattenedEntry>,
    is_source_locale: bool,
    locale: &str,
    target: &TargetConfig,
    depth: usize,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<(), PolyglotError> {
    let mut source_dummy_diags = Vec::new();
    let source_chunks = collect_inline_chunks(
        source_pattern,
        source_entry,
        locale,
        target,
        if is_source_locale || target_pattern.is_none() {
            diagnostics
        } else {
            &mut source_dummy_diags
        },
    );
    let target_chunks = target_pattern.map(|pat| {
        collect_inline_chunks(
            pat,
            target_entry.unwrap_or(source_entry),
            locale,
            target,
            diagnostics,
        )
    });

    let mut code_table = UnitCodeTable::default();
    let rendered_source = code_table.bind_chunks(&source_chunks);
    let rendered_target = target_chunks
        .as_deref()
        .map(|chunks| code_table.bind_chunks(chunks));

    write_indent(writer, depth)?;
    let mut unit_start = BytesStart::new("trans-unit");
    unit_start.push_attribute(("id", unit_id));
    if let Some(name) = resname {
        unit_start.push_attribute(("resname", name));
    }
    writer
        .write_event(Event::Start(unit_start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;

    write_v1_segment_text(writer, "source", None, &rendered_source, depth + 1)?;
    if !is_source_locale {
        if let Some(trg) = &rendered_target {
            write_v1_segment_text(writer, "target", Some("translated"), trg, depth + 1)?;
        } else {
            write_indent(writer, depth + 1)?;
            let mut empty_target = BytesStart::new("target");
            empty_target.push_attribute(("state", "needs-translation"));
            writer
                .write_event(Event::Empty(empty_target))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
        }
    }

    if let Some(note) = comment {
        write_v1_note(writer, note, depth + 1)?;
    }

    write_indent(writer, depth)?;
    writer
        .write_event(Event::End(BytesEnd::new("trans-unit")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

fn write_v1_note(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    note: &str,
    depth: usize,
) -> Result<(), PolyglotError> {
    write_indent(writer, depth)?;
    writer
        .write_event(Event::Start(BytesStart::new("note")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::Text(BytesText::new(note)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new("note")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

fn write_v1_segment_text(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    tag: &str,
    state: Option<&str>,
    parts: &[BoundInlinePart],
    depth: usize,
) -> Result<(), PolyglotError> {
    write_indent(writer, depth)?;
    let mut start = BytesStart::new(tag);
    if let Some(st) = state {
        start.push_attribute(("state", st));
    }
    if parts_need_space_preserve(parts) {
        start.push_attribute(("xml:space", "preserve"));
    }
    writer
        .write_event(Event::Start(start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;

    for part in parts {
        match part {
            BoundInlinePart::Text(text) => {
                writer
                    .write_event(Event::Text(BytesText::new(text)))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            }
            BoundInlinePart::Ph {
                id, orig, equiv, ..
            } => {
                let mut ph = BytesStart::new("ph");
                ph.push_attribute(("id", id.as_str()));
                ph.push_attribute(("equiv-text", equiv.as_str()));
                if text_needs_space_preserve(orig) {
                    ph.push_attribute(("xml:space", "preserve"));
                }
                writer
                    .write_event(Event::Start(ph))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                writer
                    .write_event(Event::Text(BytesText::new(orig)))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
                writer
                    .write_event(Event::End(BytesEnd::new("ph")))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            }
        }
    }

    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

/// Emits OASIS XLIFF 2.0 (`.xlf`) files per locale.
///
/// - The source locale emits `<xliff version="2.0" srcLang="...">` with `<source>` segments.
/// - Target locales emit `<xliff version="2.0" srcLang="..." trgLang="...">` with `<source>`
///   and `<target>` segments (and `state="initial"` source-only segments for untranslated keys).
/// - Placeholders and function calls are represented with `<originalData>` + `<ph>` inline codes.
/// - Top-level plural/selector messages are grouped in `<group>` elements with one `<unit>` per variant.
pub fn emit_xliff_v2(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_xliff_v2_with_version(catalog, target, "2.0", TargetFormat::XliffV2)
}

/// Emits OASIS XLIFF 2.1 (`.xlf`) files per locale.
pub fn emit_xliff_v21(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_xliff_v2_with_version(catalog, target, "2.1", TargetFormat::XliffV21)
}

/// Emits OASIS XLIFF 2.2 (`.xlf`) files per locale.
pub fn emit_xliff_v22(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_xliff_v2_with_version(catalog, target, "2.2", TargetFormat::XliffV22)
}

fn emit_xliff_v2_with_version(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    version: &str,
    format: TargetFormat,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let source_lang = catalog.source_locale.to_string();

    // Pre-resolve source locale entries so every target locale file carries accurate `<source>` segments.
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
        let is_source_locale = locale == &catalog.source_locale;
        let resolved = resolve_locale_entries(resource, target, ".", &mut diagnostics);
        let mut locale_entries: IndexMap<String, FlattenedEntry> = IndexMap::new();
        for entry in resolved {
            locale_entries.insert(entry.key.clone(), entry);
        }

        let mut writer = Writer::new(Cursor::new(Vec::new()));
        write_xml_declaration(&mut writer)?;
        write_newline(&mut writer)?;

        let preamble_comment = format!(" {} ", generated_preamble());
        writer
            .write_event(Event::Comment(BytesText::from_escaped(&preamble_comment)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        let mut xliff_start = BytesStart::new("xliff");
        xliff_start.push_attribute(("xmlns", XLIFF_2_0_NS));
        xliff_start.push_attribute(("version", version));
        xliff_start.push_attribute(("srcLang", source_lang.as_str()));
        if !is_source_locale {
            xliff_start.push_attribute(("trgLang", locale_str.as_str()));
        }
        writer
            .write_event(Event::Start(xliff_start))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        write_indent(&mut writer, 1)?;
        let mut file_start = BytesStart::new("file");
        file_start.push_attribute(("id", "messages"));
        writer
            .write_event(Event::Start(file_start))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        let mut used_ids: HashSet<String> = HashSet::new();

        if is_source_locale {
            for entry in locale_entries.values() {
                emit_entry(
                    &mut writer,
                    entry,
                    None,
                    true,
                    &locale_str,
                    target,
                    &mut used_ids,
                    &mut diagnostics,
                )?;
            }
        } else {
            // Emit all source keys first (translated when present, initial untranslated when missing).
            for (key, src_entry) in &source_entries {
                if let Some(trg_entry) = locale_entries.get(key) {
                    emit_entry(
                        &mut writer,
                        src_entry,
                        Some(trg_entry),
                        false,
                        &locale_str,
                        target,
                        &mut used_ids,
                        &mut diagnostics,
                    )?;
                } else {
                    emit_entry(
                        &mut writer,
                        src_entry,
                        None,
                        false,
                        &locale_str,
                        target,
                        &mut used_ids,
                        &mut diagnostics,
                    )?;
                }
            }

            // Emit any target-only entries not present in the source locale.
            for (key, trg_entry) in &locale_entries {
                if !source_entries.contains_key(key) {
                    emit_entry(
                        &mut writer,
                        trg_entry,
                        Some(trg_entry),
                        false,
                        &locale_str,
                        target,
                        &mut used_ids,
                        &mut diagnostics,
                    )?;
                }
            }
        }

        write_indent(&mut writer, 1)?;
        writer
            .write_event(Event::End(BytesEnd::new("file")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        writer
            .write_event(Event::End(BytesEnd::new("xliff")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        let xml = String::from_utf8_lossy(&writer.into_inner().into_inner()).into_owned();
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{locale_str}.xlf")),
            content: xml,
        });
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format,
        files,
        diagnostics,
    })
}

#[allow(clippy::too_many_arguments)]
fn emit_entry(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    source_entry: &FlattenedEntry,
    target_entry: Option<&FlattenedEntry>,
    is_source_locale: bool,
    locale: &str,
    target: &TargetConfig,
    used_ids: &mut HashSet<String>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<(), PolyglotError> {
    let comment = if target.include_comments {
        target_entry
            .and_then(|e| e.comment.as_deref())
            .or(source_entry.comment.as_deref())
    } else {
        None
    };

    // Determine if the active entry (target if present, otherwise source) has a top-level Select.
    let active_entry = target_entry.unwrap_or(source_entry);
    if let Some((trg_prefix, _sel, trg_variants, trg_suffix)) =
        find_primary_select(&active_entry.pattern)
    {
        let group_id = unique_nmtoken(&active_entry.key, used_ids);
        write_indent(writer, 2)?;
        let mut group_start = BytesStart::new("group");
        group_start.push_attribute(("id", group_id.as_str()));
        group_start.push_attribute(("name", active_entry.key.as_str()));
        writer
            .write_event(Event::Start(group_start))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(writer)?;

        if let Some(note) = comment {
            write_notes(writer, note, 3)?;
        }

        let source_select = find_primary_select(&source_entry.pattern);
        let mut group_unit_ids: HashSet<String> = HashSet::new();

        for variant in trg_variants {
            let var_key = variant.key.as_str();
            let raw_unit_id = format!("{}.{var_key}", active_entry.key);
            let unit_id = unique_nmtoken(&raw_unit_id, &mut group_unit_ids);

            let mut active_combined = trg_prefix.to_vec();
            active_combined.extend(variant.pattern.elements.clone());
            active_combined.extend_from_slice(trg_suffix);
            let active_pat = Pattern {
                elements: active_combined,
            };

            let (src_pat, trg_pat_opt) = if is_source_locale {
                (active_pat, None)
            } else if target_entry.is_some() {
                let matched_src = match source_select {
                    Some((src_prefix, _, src_variants, src_suffix)) => {
                        let chosen = src_variants
                            .iter()
                            .find(|sv| sv.key == variant.key)
                            .or_else(|| default_variant(src_variants));
                        let mut combined = src_prefix.to_vec();
                        combined.extend(
                            chosen
                                .into_iter()
                                .flat_map(|sv| sv.pattern.elements.iter().cloned()),
                        );
                        combined.extend_from_slice(src_suffix);
                        Pattern { elements: combined }
                    }
                    None => source_entry.pattern.clone(),
                };
                (matched_src, Some(active_pat))
            } else {
                // Missing in target locale: emit untranslated `<source>` per source variant.
                (active_pat, None)
            };

            write_unit(
                writer,
                &unit_id,
                Some(var_key),
                None,
                &src_pat,
                trg_pat_opt.as_ref(),
                source_entry,
                target_entry,
                is_source_locale,
                locale,
                target,
                3,
                diagnostics,
            )?;
        }

        write_indent(writer, 2)?;
        writer
            .write_event(Event::End(BytesEnd::new("group")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(writer)?;
        return Ok(());
    }

    let unit_id = unique_nmtoken(&active_entry.key, used_ids);
    let (src_pat, trg_pat) = if is_source_locale {
        (&source_entry.pattern, None)
    } else {
        (&source_entry.pattern, target_entry.map(|e| &e.pattern))
    };

    write_unit(
        writer,
        &unit_id,
        None,
        comment,
        src_pat,
        trg_pat,
        source_entry,
        target_entry,
        is_source_locale,
        locale,
        target,
        2,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_unit(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    unit_id: &str,
    unit_name: Option<&str>,
    comment: Option<&str>,
    source_pattern: &Pattern,
    target_pattern: Option<&Pattern>,
    source_entry: &FlattenedEntry,
    target_entry: Option<&FlattenedEntry>,
    is_source_locale: bool,
    locale: &str,
    target: &TargetConfig,
    depth: usize,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<(), PolyglotError> {
    // Only emit diagnostics for the locale currently being compiled (avoid duplicating source warnings).
    let mut source_dummy_diags = Vec::new();
    let source_chunks = collect_inline_chunks(
        source_pattern,
        source_entry,
        locale,
        target,
        if is_source_locale || target_pattern.is_none() {
            diagnostics
        } else {
            &mut source_dummy_diags
        },
    );
    let target_chunks = target_pattern.map(|pat| {
        collect_inline_chunks(
            pat,
            target_entry.unwrap_or(source_entry),
            locale,
            target,
            diagnostics,
        )
    });

    let mut code_table = UnitCodeTable::default();
    let rendered_source = code_table.bind_chunks(&source_chunks);
    let rendered_target = target_chunks
        .as_deref()
        .map(|chunks| code_table.bind_chunks(chunks));

    write_indent(writer, depth)?;
    let mut unit_start = BytesStart::new("unit");
    unit_start.push_attribute(("id", unit_id));
    if let Some(name) = unit_name {
        unit_start.push_attribute(("name", name));
    }
    writer
        .write_event(Event::Start(unit_start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;

    if let Some(note) = comment {
        write_notes(writer, note, depth + 1)?;
    }

    if !code_table.data_entries.is_empty() {
        write_indent(writer, depth + 1)?;
        writer
            .write_event(Event::Start(BytesStart::new("originalData")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(writer)?;

        for (data_id, orig) in &code_table.data_entries {
            write_indent(writer, depth + 2)?;
            let mut data_start = BytesStart::new("data");
            data_start.push_attribute(("id", data_id.as_str()));
            if text_needs_space_preserve(orig) {
                data_start.push_attribute(("xml:space", "preserve"));
            }
            writer
                .write_event(Event::Start(data_start))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::Text(BytesText::new(orig)))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::End(BytesEnd::new("data")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
        }

        write_indent(writer, depth + 1)?;
        writer
            .write_event(Event::End(BytesEnd::new("originalData")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(writer)?;
    }

    write_indent(writer, depth + 1)?;
    let mut seg_start = BytesStart::new("segment");
    if !is_source_locale {
        if rendered_target.is_some() {
            seg_start.push_attribute(("state", "translated"));
        } else {
            seg_start.push_attribute(("state", "initial"));
        }
    }
    writer
        .write_event(Event::Start(seg_start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;

    write_segment_text(writer, "source", &rendered_source, depth + 2)?;
    if let Some(trg) = &rendered_target {
        write_segment_text(writer, "target", trg, depth + 2)?;
    }

    write_indent(writer, depth + 1)?;
    writer
        .write_event(Event::End(BytesEnd::new("segment")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;

    write_indent(writer, depth)?;
    writer
        .write_event(Event::End(BytesEnd::new("unit")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

fn write_notes(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    note: &str,
    depth: usize,
) -> Result<(), PolyglotError> {
    write_indent(writer, depth)?;
    writer
        .write_event(Event::Start(BytesStart::new("notes")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;

    write_indent(writer, depth + 1)?;
    let mut note_start = BytesStart::new("note");
    note_start.push_attribute(("category", "description"));
    writer
        .write_event(Event::Start(note_start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::Text(BytesText::new(note)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    writer
        .write_event(Event::End(BytesEnd::new("note")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;

    write_indent(writer, depth)?;
    writer
        .write_event(Event::End(BytesEnd::new("notes")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

fn write_segment_text(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    tag: &str,
    parts: &[BoundInlinePart],
    depth: usize,
) -> Result<(), PolyglotError> {
    write_indent(writer, depth)?;
    let mut start = BytesStart::new(tag);
    if parts_need_space_preserve(parts) {
        start.push_attribute(("xml:space", "preserve"));
    }
    writer
        .write_event(Event::Start(start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;

    for part in parts {
        match part {
            BoundInlinePart::Text(text) => {
                writer
                    .write_event(Event::Text(BytesText::new(text)))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            }
            BoundInlinePart::Ph {
                id,
                data_ref,
                equiv,
                ..
            } => {
                let mut ph = BytesStart::new("ph");
                ph.push_attribute(("id", id.as_str()));
                ph.push_attribute(("dataRef", data_ref.as_str()));
                ph.push_attribute(("equiv", equiv.as_str()));
                writer
                    .write_event(Event::Empty(ph))
                    .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            }
        }
    }

    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

#[derive(Debug, Clone)]
enum InlineChunk {
    Text(String),
    Placeholder {
        key: String,
        orig: String,
        equiv: String,
    },
}

#[derive(Debug, Clone)]
enum BoundInlinePart {
    Text(String),
    Ph {
        id: String,
        data_ref: String,
        orig: String,
        equiv: String,
    },
}

#[derive(Default)]
struct UnitCodeTable {
    data_entries: Vec<(String, String)>,
    orig_to_data_id: HashMap<String, String>,
    /// Ordered list of allocated `<ph id="...">` values per placeholder key (so `<target>` aligns with `<source>`).
    key_ph_ids: HashMap<String, Vec<String>>,
    next_ph_num: usize,
}

impl UnitCodeTable {
    fn intern_data(&mut self, orig: &str) -> String {
        if let Some(existing) = self.orig_to_data_id.get(orig) {
            return existing.clone();
        }
        let id = format!("d{}", self.data_entries.len() + 1);
        self.data_entries.push((id.clone(), orig.to_string()));
        self.orig_to_data_id.insert(orig.to_string(), id.clone());
        id
    }

    fn bind_chunks(&mut self, chunks: &[InlineChunk]) -> Vec<BoundInlinePart> {
        let mut per_key_occurrence: HashMap<String, usize> = HashMap::new();
        let mut out = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            match chunk {
                InlineChunk::Text(t) => out.push(BoundInlinePart::Text(t.clone())),
                InlineChunk::Placeholder { key, orig, equiv } => {
                    let data_ref = self.intern_data(orig);
                    let occ = *per_key_occurrence.get(key).unwrap_or(&0);
                    per_key_occurrence.insert(key.clone(), occ + 1);

                    let ids = self.key_ph_ids.entry(key.clone()).or_default();
                    let ph_id = if let Some(existing) = ids.get(occ) {
                        existing.clone()
                    } else {
                        self.next_ph_num += 1;
                        let created = self.next_ph_num.to_string();
                        ids.push(created.clone());
                        created
                    };
                    out.push(BoundInlinePart::Ph {
                        id: ph_id,
                        data_ref,
                        orig: orig.clone(),
                        equiv: equiv.clone(),
                    });
                }
            }
        }
        out
    }
}

fn collect_inline_chunks(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Vec<InlineChunk> {
    let mut chunks = Vec::new();
    collect_inline_chunks_inner(pattern, entry, locale, target, diagnostics, &mut chunks);
    merge_adjacent_text_chunks(chunks)
}

fn collect_inline_chunks_inner(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
    out: &mut Vec<InlineChunk>,
) {
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => out.push(InlineChunk::Text(t.clone())),
            PatternElement::StringLiteral(s) | PatternElement::NumberLiteral(s) => {
                out.push(InlineChunk::Text(s.clone()));
            }
            PatternElement::Variable(name) => {
                let expr = format!("{{${name}}}");
                out.push(InlineChunk::Placeholder {
                    key: format!("var:{name}"),
                    orig: expr.clone(),
                    equiv: expr,
                });
            }
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "function '{name}()' in '{}' is emitted as an opaque XLIFF <ph> placeholder",
                            entry.key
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
                let orig = format_function_orig(name, positional, named);
                out.push(InlineChunk::Placeholder {
                    key: format!("fn:{name}:{var}"),
                    orig,
                    equiv: format!("{{${var}}}"),
                });
            }
            PatternElement::MessageRef { id, .. } | PatternElement::TermRef { id, .. } => {
                let expr = format!("{{{id}}}");
                out.push(InlineChunk::Placeholder {
                    key: format!("ref:{id}"),
                    orig: expr.clone(),
                    equiv: expr,
                });
            }
            PatternElement::Select { variants, .. } => {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::NestedSelector,
                        format!(
                            "nested or inline select expression in '{}' cannot be represented in {}; using default variant",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
                if let Some(def) = default_variant(variants) {
                    collect_inline_chunks_inner(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                        out,
                    );
                }
            }
            PatternElement::MultiSelect { variants, .. } => {
                warn_multi_selector(target, locale, entry, diagnostics);
                if let Some(def) = default_match_variant(variants) {
                    collect_inline_chunks_inner(
                        &def.pattern,
                        entry,
                        locale,
                        target,
                        diagnostics,
                        out,
                    );
                }
            }
            PatternElement::Markup { .. } => {}
        }
    }
}

fn merge_adjacent_text_chunks(chunks: Vec<InlineChunk>) -> Vec<InlineChunk> {
    let mut merged: Vec<InlineChunk> = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        match (merged.last_mut(), chunk) {
            (Some(InlineChunk::Text(prev)), InlineChunk::Text(next)) => prev.push_str(&next),
            (_, InlineChunk::Text(t)) if t.is_empty() => {}
            (_, other) => merged.push(other),
        }
    }
    merged
}

fn format_function_orig(
    name: &str,
    positional: &[InlineExpr],
    named: &IndexMap<String, InlineExpr>,
) -> String {
    let mut args = Vec::new();
    for arg in positional {
        args.push(format_inline_expr(arg));
    }
    for (k, v) in named {
        args.push(format!("{k}: {}", format_inline_expr(v)));
    }
    format!("{{{name}({})}}", args.join(", "))
}

fn format_inline_expr(expr: &InlineExpr) -> String {
    match expr {
        InlineExpr::Variable(v) => format!("${v}"),
        InlineExpr::StringLiteral(s) => format!("\"{s}\""),
        InlineExpr::NumberLiteral(n) => n.clone(),
        InlineExpr::FunctionCall {
            name,
            positional,
            named,
        } => {
            let mut args = Vec::new();
            for a in positional {
                args.push(format_inline_expr(a));
            }
            for (k, v) in named {
                args.push(format!("{k}: {}", format_inline_expr(v)));
            }
            format!("{name}({})", args.join(", "))
        }
        InlineExpr::MessageRef { id, attribute } => match attribute {
            Some(a) => format!("{id}.{a}"),
            None => id.clone(),
        },
        InlineExpr::TermRef { id, attribute, .. } => match attribute {
            Some(a) => format!("-{id}.{a}"),
            None => format!("-{id}"),
        },
    }
}

fn parts_need_space_preserve(parts: &[BoundInlinePart]) -> bool {
    let mut flat = String::new();
    for part in parts {
        match part {
            BoundInlinePart::Text(t) => flat.push_str(t),
            BoundInlinePart::Ph { .. } => flat.push('X'),
        }
    }
    text_needs_space_preserve(&flat)
}

fn text_needs_space_preserve(text: &str) -> bool {
    text.starts_with(char::is_whitespace)
        || text.ends_with(char::is_whitespace)
        || text.contains('\n')
        || text.contains('\r')
        || text.contains('\t')
        || text.contains("  ")
}

fn unique_nmtoken(raw: &str, used: &mut HashSet<String>) -> String {
    let base: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = if base.is_empty() {
        "unit".to_string()
    } else {
        base
    };
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn write_xml_declaration(writer: &mut Writer<Cursor<Vec<u8>>>) -> Result<(), PolyglotError> {
    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))
}

fn write_newline(writer: &mut Writer<Cursor<Vec<u8>>>) -> Result<(), PolyglotError> {
    writer
        .write_event(Event::Text(BytesText::from_escaped("\n")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))
}

fn write_indent(writer: &mut Writer<Cursor<Vec<u8>>>, depth: usize) -> Result<(), PolyglotError> {
    if depth == 0 {
        return Ok(());
    }
    let spaces = "  ".repeat(depth);
    writer
        .write_event(Event::Text(BytesText::from_escaped(spaces)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))
}
