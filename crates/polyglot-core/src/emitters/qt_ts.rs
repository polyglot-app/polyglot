use crate::config::TargetConfig;
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, classify_select,
    collect_ordered_vars, default_variant, find_primary_select, generated_preamble,
    render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use indexmap::IndexMap;
use quick_xml::Writer;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QtTsMode {
    IdBased,
    ContextBased,
}

/// Emits Qt 6 Linguist `.ts` (v2.1) files in ID-based mode (`<message id="...">`)
/// for use with `qtTrId()` / `qsTrId()` and `lrelease -idbased`.
pub fn emit_qt_ts_id(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_qt_ts(catalog, target, QtTsMode::IdBased)
}

/// Emits Qt 6 Linguist `.ts` (v2.1) files in context-based mode (`<context><name>...</name>`)
/// for use with `tr()` / `qsTr()` / `QCoreApplication::translate()` and standard `lrelease`.
pub fn emit_qt_ts_context(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    emit_qt_ts(catalog, target, QtTsMode::ContextBased)
}

struct PreparedMessage {
    id: String,
    source: String,
    extra_comment: Option<String>,
    translation: PreparedTranslation,
}

enum PreparedTranslation {
    /// Singular translated text.
    Text(String),
    /// Singular untranslated message (`<translation type="unfinished"></translation>`).
    Unfinished,
    /// Plural translated forms (`numerus="yes"`).
    Numerus(Vec<String>),
    /// Plural untranslated message with empty `<numerusform>` slots.
    UnfinishedNumerus(usize),
}

impl PreparedTranslation {
    fn is_numerus(&self) -> bool {
        matches!(self, Self::Numerus(_) | Self::UnfinishedNumerus(_))
    }
}

fn emit_qt_ts(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
    mode: QtTsMode,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let source_qt_locale = qt_locale_code(&catalog.source_locale);

    // Pre-resolve source locale entries so every target locale file carries accurate `<source>` text
    // and consistent context grouping / placeholder numbering.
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
        let qt_locale = qt_locale_code(locale);
        let is_source_locale = locale == &catalog.source_locale;

        let resolved = resolve_locale_entries(resource, target, ".", &mut diagnostics);
        let mut locale_entries: IndexMap<String, FlattenedEntry> = IndexMap::new();
        for entry in resolved {
            locale_entries.insert(entry.key.clone(), entry);
        }

        // Group prepared messages by `<context><name>` while preserving deterministic order.
        let mut contexts: IndexMap<String, Vec<PreparedMessage>> = IndexMap::new();
        if mode == QtTsMode::IdBased {
            contexts.insert(String::new(), Vec::new());
        }

        if is_source_locale {
            for entry in locale_entries.values() {
                let ctx_name = resolve_context_name(mode, entry, &catalog.source_locale, locale);
                let prepared = prepare_message(
                    entry,
                    Some(entry),
                    true,
                    locale,
                    &locale_str,
                    target,
                    &mut diagnostics,
                );
                contexts.entry(ctx_name).or_default().push(prepared);
            }
        } else {
            // Emit all source keys first (translated when present, unfinished when missing).
            for (key, src_entry) in &source_entries {
                let trg_entry = locale_entries.get(key);
                let ctx_name =
                    resolve_context_name(mode, src_entry, &catalog.source_locale, locale);
                let prepared = prepare_message(
                    src_entry,
                    trg_entry,
                    false,
                    locale,
                    &locale_str,
                    target,
                    &mut diagnostics,
                );
                contexts.entry(ctx_name).or_default().push(prepared);
            }

            // Emit any target-only entries not present in the source locale.
            for (key, trg_entry) in &locale_entries {
                if !source_entries.contains_key(key) {
                    let ctx_name =
                        resolve_context_name(mode, trg_entry, &catalog.source_locale, locale);
                    let prepared = prepare_message(
                        trg_entry,
                        Some(trg_entry),
                        false,
                        locale,
                        &locale_str,
                        target,
                        &mut diagnostics,
                    );
                    contexts.entry(ctx_name).or_default().push(prepared);
                }
            }
        }

        let xml = render_ts_xml(&qt_locale, &source_qt_locale, mode, &contexts)?;
        files.push(CompiledFile {
            relative_path: PathBuf::from(format!("{qt_locale}.ts")),
            content: xml,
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

fn prepare_message(
    source_entry: &FlattenedEntry,
    target_entry: Option<&FlattenedEntry>,
    is_source_locale: bool,
    locale: &LanguageIdentifier,
    locale_str: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> PreparedMessage {
    let extra_comment = if target.include_comments {
        target_entry
            .and_then(|e| e.comment.as_deref())
            .or(source_entry.comment.as_deref())
            .map(str::to_owned)
    } else {
        None
    };

    let source_select = find_primary_select(&source_entry.pattern);
    let source_is_plural = source_select.is_some_and(|(_, _, variants, _)| {
        matches!(
            classify_select(variants),
            SelectKind::CldrPlural | SelectKind::PluralWithNumeric
        )
    });

    let target_select = target_entry.and_then(|e| find_primary_select(&e.pattern));
    let target_is_plural = target_select.is_some_and(|(_, _, variants, _)| {
        matches!(
            classify_select(variants),
            SelectKind::CldrPlural | SelectKind::PluralWithNumeric
        )
    });

    let is_plural = source_is_plural || target_is_plural;

    // Collect deterministic variable ordering from source first, then target.
    let mut ordered_vars = collect_ordered_vars(&source_entry.pattern);
    if let Some(trg) = target_entry {
        let mut seen: HashSet<String> = ordered_vars.iter().cloned().collect();
        for v in collect_ordered_vars(&trg.pattern) {
            if seen.insert(v.clone()) {
                ordered_vars.push(v);
            }
        }
    }

    if is_plural {
        let plural_var = target_select
            .filter(|_| target_is_plural)
            .and_then(|(_, sel, _, _)| sel.primary_var_name())
            .or_else(|| {
                source_select
                    .filter(|_| source_is_plural)
                    .and_then(|(_, sel, _, _)| sel.primary_var_name())
            });

        let var_positions = build_var_positions(&ordered_vars, plural_var);
        let slots = qt_plural_slots(locale);

        // Render `<source>` using the source entry's `other`/default variant (with `%n`).
        let mut dummy_diags = Vec::new();
        let source_text = render_plural_source(
            source_entry,
            plural_var,
            &var_positions,
            locale_str,
            target,
            &mut dummy_diags,
        );

        let translation = match target_entry {
            None => PreparedTranslation::UnfinishedNumerus(slots.len()),
            Some(trg) => {
                let diag_sink: &mut Vec<CompilerDiagnostic> = diagnostics;
                if let Some((prefix, _, variants, suffix)) = find_primary_select(&trg.pattern)
                    && matches!(
                        classify_select(variants),
                        SelectKind::CldrPlural | SelectKind::PluralWithNumeric
                    )
                {
                    let (by_category, default_rendered) = collect_qt_plural_forms(
                        prefix,
                        variants,
                        suffix,
                        trg,
                        locale_str,
                        target,
                        &var_positions,
                        plural_var,
                        diag_sink,
                    );

                    let fallback = by_category
                        .get("other")
                        .cloned()
                        .or(default_rendered)
                        .or_else(|| by_category.values().next().cloned())
                        .unwrap_or_default();

                    let forms: Vec<String> = slots
                        .iter()
                        .map(|candidates| {
                            candidates
                                .iter()
                                .find_map(|cat| by_category.get(*cat).cloned())
                                .unwrap_or_else(|| fallback.clone())
                        })
                        .collect();

                    PreparedTranslation::Numerus(forms)
                } else {
                    // Target locale uses a single flat pattern (e.g. a 1-form language like Japanese)
                    // for a message that is plural in the source locale.
                    let rendered = format_qt_pattern(
                        &trg.pattern,
                        trg,
                        locale_str,
                        target,
                        &var_positions,
                        plural_var,
                        diag_sink,
                    );
                    let forms = vec![rendered; slots.len()];
                    PreparedTranslation::Numerus(forms)
                }
            }
        };

        return PreparedMessage {
            id: source_entry.key.clone(),
            source: source_text,
            extra_comment,
            translation,
        };
    }

    // Non-plural message (plain pattern or unsupported enum selector).
    let var_positions = build_var_positions(&ordered_vars, None);

    let mut source_dummy_diags = Vec::new();
    let source_text = render_singular_entry(
        source_entry,
        locale_str,
        target,
        &var_positions,
        if is_source_locale {
            diagnostics
        } else {
            &mut source_dummy_diags
        },
    );

    let translation = if is_source_locale {
        PreparedTranslation::Text(source_text.clone())
    } else if let Some(trg) = target_entry {
        let rendered = render_singular_entry(trg, locale_str, target, &var_positions, diagnostics);
        PreparedTranslation::Text(rendered)
    } else {
        PreparedTranslation::Unfinished
    };

    PreparedMessage {
        id: source_entry.key.clone(),
        source: source_text,
        extra_comment,
        translation,
    }
}

fn render_plural_source(
    source_entry: &FlattenedEntry,
    plural_var: Option<&str>,
    var_positions: &HashMap<String, usize>,
    locale_str: &str,
    target: &TargetConfig,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    if let Some((prefix, _, variants, suffix)) = find_primary_select(&source_entry.pattern) {
        let chosen = variants
            .iter()
            .find(|v| v.key.as_str() == "other")
            .or_else(|| default_variant(variants));
        let mut combined = prefix.to_vec();
        if let Some(v) = chosen {
            combined.extend(v.pattern.elements.clone());
        }
        combined.extend_from_slice(suffix);
        let pat = Pattern { elements: combined };
        return format_qt_pattern(
            &pat,
            source_entry,
            locale_str,
            target,
            var_positions,
            plural_var,
            diagnostics,
        );
    }

    format_qt_pattern(
        &source_entry.pattern,
        source_entry,
        locale_str,
        target,
        var_positions,
        plural_var,
        diagnostics,
    )
}

fn render_singular_entry(
    entry: &FlattenedEntry,
    locale_str: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    if let Some((prefix, _, variants, suffix)) = find_primary_select(&entry.pattern) {
        diagnostics.push(
            CompilerDiagnostic::warning(
                WarningCode::UnsupportedSelector,
                format!(
                    "non-plural selector in '{}' is unsupported in {}; using default variant",
                    entry.key,
                    target.format.display_name()
                ),
            )
            .with_target(&target.id, target.format)
            .with_locale(locale_str)
            .with_message_id(&entry.key)
            .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
        );
        let mut combined = prefix.to_vec();
        if let Some(def) = default_variant(variants) {
            combined.extend(def.pattern.elements.clone());
        }
        combined.extend_from_slice(suffix);
        let pat = Pattern { elements: combined };
        return format_qt_pattern(
            &pat,
            entry,
            locale_str,
            target,
            var_positions,
            None,
            diagnostics,
        );
    }

    format_qt_pattern(
        &entry.pattern,
        entry,
        locale_str,
        target,
        var_positions,
        None,
        diagnostics,
    )
}

#[allow(clippy::too_many_arguments)]
fn collect_qt_plural_forms(
    prefix: &[PatternElement],
    variants: &[crate::ir::SelectVariant],
    suffix: &[PatternElement],
    trg: &FlattenedEntry,
    locale_str: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    plural_var: Option<&str>,
    diag_sink: &mut Vec<CompilerDiagnostic>,
) -> (HashMap<String, String>, Option<String>) {
    let mut by_category: HashMap<String, String> = HashMap::new();
    let mut default_rendered: Option<String> = None;

    for v in variants {
        if !v.key.is_cldr_plural_keyword() {
            diag_sink.push(
                CompilerDiagnostic::warning(
                    WarningCode::UnsupportedExactNumericSelector,
                    format!(
                        "exact numeric variant '[{}]' in '{}' cannot be represented in Qt Linguist <numerusform> slots",
                        v.key.as_str(),
                        trg.key
                    ),
                )
                .with_target(&target.id, target.format)
                .with_locale(locale_str)
                .with_message_id(&trg.key)
                .with_location(trg.span.file.clone(), trg.span.line, trg.span.column),
            );
            continue;
        }

        let mut combined = prefix.to_vec();
        combined.extend(v.pattern.elements.clone());
        combined.extend_from_slice(suffix);
        let pat = Pattern { elements: combined };
        let rendered = format_qt_pattern(
            &pat,
            trg,
            locale_str,
            target,
            var_positions,
            plural_var,
            diag_sink,
        );
        if v.is_default {
            default_rendered = Some(rendered.clone());
        }
        by_category.insert(v.key.as_str().to_string(), rendered);
    }

    (by_category, default_rendered)
}

fn format_qt_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale_str: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    plural_var: Option<&str>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let formatter = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => format_qt_var(name, plural_var, var_positions),
        PatternElement::FunctionCall {
            name,
            positional,
            named,
        } => {
            let primary_var = positional.first().and_then(|a| a.primary_var_name());
            // In numerus="yes" messages, plain NUMBER($count) maps cleanly to Qt's localized `%n`.
            let is_clean_plural_number = name.eq_ignore_ascii_case("NUMBER")
                && named.is_empty()
                && plural_var.is_some()
                && primary_var == plural_var;

            if !is_clean_plural_number {
                diags.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "function '{name}()' in '{}' is unsupported in {}; mapped to Qt placeholder",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
            }

            if let Some(var) = primary_var {
                format_qt_var(var, plural_var, var_positions)
            } else {
                "%1".to_string()
            }
        }
        PatternElement::MessageRef { id, .. } | PatternElement::TermRef { id, .. } => {
            format!("{{{id}}}")
        }
        _ => String::new(),
    };

    render_flat_pattern(pattern, target, locale_str, entry, diagnostics, &formatter)
}

fn format_qt_var(
    name: &str,
    plural_var: Option<&str>,
    var_positions: &HashMap<String, usize>,
) -> String {
    if plural_var == Some(name) {
        return "%n".to_string();
    }
    let pos = var_positions.get(name).copied().unwrap_or(1);
    format!("%{pos}")
}

fn build_var_positions(
    ordered_vars: &[String],
    plural_var: Option<&str>,
) -> HashMap<String, usize> {
    let mut positions = HashMap::new();
    let mut next_pos = 1usize;
    for v in ordered_vars {
        if plural_var == Some(v.as_str()) {
            continue;
        }
        positions.entry(v.clone()).or_insert_with(|| {
            let p = next_pos;
            next_pos += 1;
            p
        });
    }
    positions
}

fn resolve_context_name(
    mode: QtTsMode,
    entry: &FlattenedEntry,
    source_locale: &LanguageIdentifier,
    current_locale: &LanguageIdentifier,
) -> String {
    if mode == QtTsMode::IdBased {
        return String::new();
    }
    if let Some(file) = &entry.span.file
        && let Some(stem) = file.file_stem().and_then(|s| s.to_str())
    {
        let trimmed = stem.trim();
        let src_str = source_locale.to_string();
        let src_qt = qt_locale_code(source_locale);
        let cur_str = current_locale.to_string();
        let cur_qt = qt_locale_code(current_locale);
        let is_locale_filename = trimmed.eq_ignore_ascii_case(&src_str)
            || trimmed.eq_ignore_ascii_case(&src_qt)
            || trimmed.eq_ignore_ascii_case(&cur_str)
            || trimmed.eq_ignore_ascii_case(&cur_qt);

        if !trimmed.is_empty() && trimmed != "<memory>" && !is_locale_filename {
            return trimmed.to_string();
        }
    }
    "messages".to_string()
}

/// Converts a BCP-47 `LanguageIdentifier` (`es-MX`, `zh-Hans-CN`) into Qt's underscore convention
/// (`es_MX`, `zh_Hans_CN`).
fn qt_locale_code(locale: &LanguageIdentifier) -> String {
    locale.to_string().replace('-', "_")
}

/// Returns the ordered Qt `<numerusform>` plural slots for a target locale, where each slot lists
/// CLDR plural categories to probe in preference order before falling back to `other`.
///
/// Mirrors Qt 6 `numerus.cpp` slot counts and ordering across major language families.
fn qt_plural_slots(locale: &LanguageIdentifier) -> &'static [&'static [&'static str]] {
    const ONE_FORM: &[&[&str]] = &[&["other"]];
    const TWO_FORMS: &[&[&str]] = &[&["one"], &["other"]];
    const THREE_SLAVIC_EAST: &[&[&str]] = &[&["one"], &["few"], &["many", "other"]];
    const THREE_SLAVIC_WEST: &[&[&str]] = &[&["one"], &["few"], &["other", "many"]];
    const THREE_LATVIAN: &[&[&str]] = &[&["zero"], &["one"], &["other"]];
    const FOUR_SLOVENE: &[&[&str]] = &[&["one"], &["two"], &["few"], &["other"]];
    const FOUR_MALTESE: &[&[&str]] = &[&["one"], &["few"], &["many"], &["other"]];
    const FIVE_IRISH: &[&[&str]] = &[&["one"], &["two"], &["few"], &["many"], &["other"]];
    const SIX_ARABIC: &[&[&str]] = &[
        &["zero"],
        &["one"],
        &["two"],
        &["few"],
        &["many"],
        &["other"],
    ];

    match locale.language.as_str() {
        // 1-form languages (no grammatical singular/plural distinction in Qt)
        "ja" | "ko" | "zh" | "vi" | "th" | "id" | "ms" | "lo" | "my" | "km" | "bo" | "dz" => {
            ONE_FORM
        }
        // 3-form East/South Slavic & Polish (one / few / many|other)
        "ru" | "uk" | "be" | "sr" | "hr" | "bs" | "pl" => THREE_SLAVIC_EAST,
        // 3-form West Slavic, Lithuanian, Romanian (one / few / other)
        "cs" | "sk" | "lt" | "ro" | "mo" => THREE_SLAVIC_WEST,
        // 3-form Latvian (zero / one / other)
        "lv" => THREE_LATVIAN,
        // 4-form Slovene & Scottish Gaelic
        "sl" | "gd" => FOUR_SLOVENE,
        // 4-form Maltese
        "mt" => FOUR_MALTESE,
        // 5-form Irish
        "ga" => FIVE_IRISH,
        // 6-form Arabic & Welsh
        "ar" | "cy" => SIX_ARABIC,
        // Standard 2-form languages (en, de, es, fr, it, pt, nl, sv, etc.)
        _ => TWO_FORMS,
    }
}

fn render_ts_xml(
    qt_locale: &str,
    source_qt_locale: &str,
    mode: QtTsMode,
    contexts: &IndexMap<String, Vec<PreparedMessage>>,
) -> Result<String, PolyglotError> {
    let mut writer = Writer::new(Cursor::new(Vec::new()));

    writer
        .write_event(Event::Decl(BytesDecl::new("1.0", Some("utf-8"), None)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(&mut writer)?;

    let preamble_comment = format!(" {} ", generated_preamble());
    writer
        .write_event(Event::Comment(BytesText::from_escaped(&preamble_comment)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(&mut writer)?;

    writer
        .write_event(Event::DocType(BytesText::new("TS")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(&mut writer)?;

    let mut ts_start = BytesStart::new("TS");
    ts_start.push_attribute(("version", "2.1"));
    ts_start.push_attribute(("language", qt_locale));
    ts_start.push_attribute(("sourcelanguage", source_qt_locale));
    writer
        .write_event(Event::Start(ts_start))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(&mut writer)?;

    for (ctx_name, messages) in contexts {
        write_indent(&mut writer, 1)?;
        writer
            .write_event(Event::Start(BytesStart::new("context")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;

        write_simple_tag(&mut writer, "name", ctx_name, 2)?;

        // In context-based mode, count `<source>` occurrences within this context so duplicate
        // source strings automatically get a Qt `<comment>` disambiguator (`entry.key`).
        let mut source_counts: HashMap<&str, usize> = HashMap::new();
        if mode == QtTsMode::ContextBased {
            for msg in messages {
                *source_counts.entry(msg.source.as_str()).or_insert(0) += 1;
            }
        }

        for msg in messages {
            write_indent(&mut writer, 2)?;
            let mut msg_start = BytesStart::new("message");
            if mode == QtTsMode::IdBased {
                msg_start.push_attribute(("id", msg.id.as_str()));
            }
            if msg.translation.is_numerus() {
                msg_start.push_attribute(("numerus", "yes"));
            }
            writer
                .write_event(Event::Start(msg_start))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(&mut writer)?;

            write_simple_tag(&mut writer, "source", &msg.source, 3)?;

            if mode == QtTsMode::ContextBased
                && source_counts.get(msg.source.as_str()).copied().unwrap_or(0) > 1
            {
                write_simple_tag(&mut writer, "comment", &msg.id, 3)?;
            }

            if let Some(extra) = &msg.extra_comment {
                write_simple_tag(&mut writer, "extracomment", extra, 3)?;
            }

            write_translation(&mut writer, &msg.translation, 3)?;

            write_indent(&mut writer, 2)?;
            writer
                .write_event(Event::End(BytesEnd::new("message")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(&mut writer)?;
        }

        write_indent(&mut writer, 1)?;
        writer
            .write_event(Event::End(BytesEnd::new("context")))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
        write_newline(&mut writer)?;
    }

    writer
        .write_event(Event::End(BytesEnd::new("TS")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(&mut writer)?;

    Ok(String::from_utf8_lossy(&writer.into_inner().into_inner()).into_owned())
}

fn write_translation(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    translation: &PreparedTranslation,
    depth: usize,
) -> Result<(), PolyglotError> {
    write_indent(writer, depth)?;
    let mut start = BytesStart::new("translation");
    match translation {
        PreparedTranslation::Text(text) => {
            writer
                .write_event(Event::Start(start))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::Text(BytesText::new(text)))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::End(BytesEnd::new("translation")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
        }
        PreparedTranslation::Unfinished => {
            start.push_attribute(("type", "unfinished"));
            writer
                .write_event(Event::Start(start))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            writer
                .write_event(Event::End(BytesEnd::new("translation")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
        }
        PreparedTranslation::Numerus(forms) => {
            writer
                .write_event(Event::Start(start))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
            for form in forms {
                write_simple_tag(writer, "numerusform", form, depth + 1)?;
            }
            write_indent(writer, depth)?;
            writer
                .write_event(Event::End(BytesEnd::new("translation")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
        }
        PreparedTranslation::UnfinishedNumerus(slot_count) => {
            start.push_attribute(("type", "unfinished"));
            writer
                .write_event(Event::Start(start))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
            for _ in 0..*slot_count {
                write_simple_tag(writer, "numerusform", "", depth + 1)?;
            }
            write_indent(writer, depth)?;
            writer
                .write_event(Event::End(BytesEnd::new("translation")))
                .map_err(|e| PolyglotError::Xml(e.to_string()))?;
            write_newline(writer)?;
        }
    }
    Ok(())
}

fn write_simple_tag(
    writer: &mut Writer<Cursor<Vec<u8>>>,
    tag: &str,
    text: &str,
    depth: usize,
) -> Result<(), PolyglotError> {
    write_indent(writer, depth)?;
    writer
        .write_event(Event::Start(BytesStart::new(tag)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    if !text.is_empty() {
        writer
            .write_event(Event::Text(BytesText::new(text)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    }
    writer
        .write_event(Event::End(BytesEnd::new(tag)))
        .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    write_newline(writer)?;
    Ok(())
}

fn write_indent(writer: &mut Writer<Cursor<Vec<u8>>>, depth: usize) -> Result<(), PolyglotError> {
    if depth > 0 {
        let spaces = "  ".repeat(depth);
        writer
            .write_event(Event::Text(BytesText::from_escaped(&spaces)))
            .map_err(|e| PolyglotError::Xml(e.to_string()))?;
    }
    Ok(())
}

fn write_newline(writer: &mut Writer<Cursor<Vec<u8>>>) -> Result<(), PolyglotError> {
    writer
        .write_event(Event::Text(BytesText::from_escaped("\n")))
        .map_err(|e| PolyglotError::Xml(e.to_string()))
}
