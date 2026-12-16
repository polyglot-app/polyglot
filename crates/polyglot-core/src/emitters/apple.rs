use crate::config::{TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::{
    CompiledFile, FlattenedEntry, SelectKind, TargetCompileResult, apple_lproj_dir,
    classify_select, collect_ordered_vars, default_variant, find_primary_select,
    generated_preamble, render_flat_pattern, resolve_locale_entries, warn_missing_locale_messages,
    warn_standalone_terms,
};
use crate::error::PolyglotError;
use crate::ir::{Pattern, PatternElement, ProjectCatalog};
use indexmap::IndexMap;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Serialize)]
struct XcstringsCatalog {
    #[serde(rename = "$comment")]
    comment: String,
    #[serde(rename = "sourceLanguage")]
    source_language: String,
    strings: IndexMap<String, XcstringsEntry>,
    version: String,
}

#[derive(Serialize)]
struct XcstringsEntry {
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
    #[serde(rename = "extractionState")]
    extraction_state: &'static str,
    localizations: IndexMap<String, XcstringsLocalization>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum XcstringsLocalization {
    Unit {
        #[serde(rename = "stringUnit")]
        string_unit: XcstringsStringUnit,
    },
    Variations {
        variations: XcstringsVariations,
    },
}

#[derive(Serialize)]
struct XcstringsVariations {
    plural: IndexMap<String, XcstringsPluralBranch>,
}

#[derive(Serialize)]
struct XcstringsPluralBranch {
    #[serde(rename = "stringUnit")]
    string_unit: XcstringsStringUnit,
}

#[derive(Serialize)]
struct XcstringsStringUnit {
    state: &'static str,
    value: String,
}

/// Emits Xcode 15+ String Catalog (`Localizable.xcstrings`).
pub fn emit_apple_xcstrings(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let mut strings: IndexMap<String, XcstringsEntry> = IndexMap::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        for entry in entries {
            let vars = collect_ordered_vars(&entry.pattern);
            let var_positions: HashMap<String, usize> = vars
                .iter()
                .enumerate()
                .map(|(i, v)| (v.clone(), i + 1))
                .collect();

            let loc = build_xcstrings_localization(
                &entry,
                &locale_str,
                target,
                &var_positions,
                &mut diagnostics,
            );

            let record = strings
                .entry(entry.key.clone())
                .or_insert_with(|| XcstringsEntry {
                    comment: if target.include_comments {
                        entry.comment.clone()
                    } else {
                        None
                    },
                    extraction_state: "manual",
                    localizations: IndexMap::new(),
                });
            if target.include_comments && record.comment.is_none() {
                record.comment = entry.comment.clone();
            }
            record.localizations.insert(locale_str.clone(), loc);
        }
    }

    let doc = XcstringsCatalog {
        comment: generated_preamble(),
        source_language: catalog.source_locale.to_string(),
        strings,
        version: "1.0".to_string(),
    };
    let json = serde_json::to_string_pretty(&doc)?;

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::AppleXcstrings,
        files: vec![CompiledFile {
            relative_path: PathBuf::from("Localizable.xcstrings"),
            content: format!("{json}\n"),
            binary_content: None,
        }],
        diagnostics,
    })
}

/// Emits legacy Apple `<locale>.lproj/Localizable.strings` and `.stringsdict` plist files.
pub fn emit_apple_strings(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let lproj = apple_lproj_dir(locale);
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut strings_buf = format!("/* {} */\n\n", generated_preamble());
        let mut dict_root = plist::Dictionary::new();

        for entry in entries {
            let vars = collect_ordered_vars(&entry.pattern);
            let var_positions: HashMap<String, usize> = vars
                .iter()
                .enumerate()
                .map(|(i, v)| (v.clone(), i + 1))
                .collect();

            if let Some((prefix, selector, variants, suffix)) = find_primary_select(&entry.pattern)
            {
                let kind = classify_select(variants);
                if matches!(kind, SelectKind::CldrPlural | SelectKind::PluralWithNumeric) {
                    let plural_map = collect_apple_plurals(
                        prefix,
                        variants,
                        suffix,
                        &entry,
                        &locale_str,
                        target,
                        &var_positions,
                        &mut diagnostics,
                    );
                    let var_name = selector.primary_var_name().unwrap_or("count");
                    let mut entry_dict = plist::Dictionary::new();
                    entry_dict.insert(
                        "NSStringLocalizedFormatKey".to_string(),
                        plist::Value::String("%#@value@".to_string()),
                    );
                    let mut inner = plist::Dictionary::new();
                    inner.insert(
                        "NSStringFormatSpecTypeKey".to_string(),
                        plist::Value::String("NSStringPluralRuleType".to_string()),
                    );
                    inner.insert(
                        "NSStringFormatValueTypeKey".to_string(),
                        plist::Value::String("lld".to_string()),
                    );
                    for (k, v) in plural_map {
                        inner.insert(k, plist::Value::String(v));
                    }
                    entry_dict.insert("value".to_string(), plist::Value::Dictionary(inner));
                    dict_root.insert(entry.key.clone(), plist::Value::Dictionary(entry_dict));

                    // Also include a comment/placeholder entry in Localizable.strings if helpful,
                    // or keep plural exclusively in .stringsdict (standard Apple convention).
                    let _ = var_name;
                    continue;
                }
            }

            let formatted = format_apple_flat_pattern(
                &entry.pattern,
                &entry,
                &locale_str,
                target,
                &var_positions,
                &mut diagnostics,
            );
            if target.include_comments
                && let Some(comment) = &entry.comment
            {
                strings_buf.push_str(&format!("/* {} */\n", comment.replace("*/", "* /")));
            }
            strings_buf.push_str(&format!(
                "\"{}\" = \"{}\";\n\n",
                escape_strings(&entry.key),
                escape_strings(&formatted)
            ));
        }

        files.push(CompiledFile {
            relative_path: PathBuf::from(&lproj).join("Localizable.strings"),
            content: strings_buf,
            binary_content: None,
        });

        if !dict_root.is_empty() {
            let mut xml_bytes = Vec::new();
            plist::to_writer_xml(&mut xml_bytes, &plist::Value::Dictionary(dict_root))?;
            let raw_xml = String::from_utf8_lossy(&xml_bytes).into_owned();
            let comment = format!("<!-- {} -->\n", generated_preamble());
            let xml_str = if let Some(idx) = raw_xml.find("<plist") {
                format!("{}{comment}{}", &raw_xml[..idx], &raw_xml[idx..])
            } else {
                format!("{comment}{raw_xml}")
            };
            files.push(CompiledFile {
                relative_path: PathBuf::from(&lproj).join("Localizable.stringsdict"),
                content: xml_str,
                binary_content: None,
            });
        }
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::AppleStrings,
        files,
        diagnostics,
    })
}

/// Emits Apple Property List files (`<locale>.lproj/Localizable.plist`) in either XML 1.0 or
/// binary (`bplist00`) format depending on `target.plist_format`.
pub fn emit_apple_plist(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    use crate::config::PlistFormat;

    let mut diagnostics = Vec::new();
    warn_standalone_terms(catalog, target, &mut diagnostics);
    warn_missing_locale_messages(catalog, target, &mut diagnostics);

    let mut files = Vec::new();

    for (locale, resource) in &catalog.locales {
        let locale_str = locale.to_string();
        let lproj = apple_lproj_dir(locale);
        let entries = resolve_locale_entries(resource, target, ".", &mut diagnostics);

        let mut dict = plist::Dictionary::new();
        for entry in &entries {
            if target.include_comments
                && let Some(comment) = &entry.comment
                && !comment.trim().is_empty()
            {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::UnsupportedComment,
                        format!(
                            "translator comment on '{}' cannot be preserved in {}",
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

            let ordered_vars = collect_ordered_vars(&entry.pattern);
            let var_positions: HashMap<String, usize> = ordered_vars
                .iter()
                .enumerate()
                .map(|(i, v)| (v.clone(), i + 1))
                .collect();

            let formatted = if let Some((prefix, _selector, variants, suffix)) =
                find_primary_select(&entry.pattern)
            {
                let has_numeric = variants
                    .iter()
                    .any(|v| matches!(v.key, crate::ir::VariantKey::Number(_)));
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
                    .with_locale(&locale_str)
                    .with_message_id(&entry.key)
                    .with_location(entry.span.file.clone(), entry.span.line, entry.span.column),
                );
                let mut combined = crate::ir::Pattern {
                    elements: prefix.to_vec(),
                };
                if let Some(def) = default_variant(variants) {
                    combined.elements.extend(def.pattern.elements.clone());
                }
                combined.elements.extend_from_slice(suffix);
                format_apple_flat_pattern(
                    &combined,
                    entry,
                    &locale_str,
                    target,
                    &var_positions,
                    &mut diagnostics,
                )
            } else {
                format_apple_flat_pattern(
                    &entry.pattern,
                    entry,
                    &locale_str,
                    target,
                    &var_positions,
                    &mut diagnostics,
                )
            };

            dict.insert(entry.key.clone(), plist::Value::String(formatted));
        }

        let rel_path = PathBuf::from(&lproj).join("Localizable.plist");
        let plist_value = plist::Value::Dictionary(dict);
        match target.plist_format {
            PlistFormat::Xml => {
                let mut xml_bytes = Vec::new();
                plist::to_writer_xml(&mut xml_bytes, &plist_value)?;
                let raw_xml = String::from_utf8_lossy(&xml_bytes).into_owned();
                let comment = format!("<!-- {} -->\n", generated_preamble());
                let xml_str = if let Some(idx) = raw_xml.find("<plist") {
                    format!("{}{comment}{}", &raw_xml[..idx], &raw_xml[idx..])
                } else {
                    format!("{comment}{raw_xml}")
                };
                files.push(CompiledFile::text(rel_path, xml_str));
            }
            PlistFormat::Binary => {
                let mut bin_bytes = Vec::new();
                plist::to_writer_binary(&mut bin_bytes, &plist_value)?;
                files.push(CompiledFile::binary(rel_path, bin_bytes));
            }
        }
    }

    Ok(TargetCompileResult {
        target_id: target.id.clone(),
        format: TargetFormat::ApplePlist,
        files,
        diagnostics,
    })
}

fn build_xcstrings_localization(
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> XcstringsLocalization {
    if let Some((prefix, _selector, variants, suffix)) = find_primary_select(&entry.pattern) {
        let kind = classify_select(variants);
        match kind {
            SelectKind::CldrPlural | SelectKind::PluralWithNumeric => {
                let plural_map = collect_apple_plurals(
                    prefix,
                    variants,
                    suffix,
                    entry,
                    locale,
                    target,
                    var_positions,
                    diagnostics,
                );
                let mut branches = IndexMap::new();
                for (k, v) in plural_map {
                    branches.insert(
                        k,
                        XcstringsPluralBranch {
                            string_unit: XcstringsStringUnit {
                                state: "translated",
                                value: v,
                            },
                        },
                    );
                }
                return XcstringsLocalization::Variations {
                    variations: XcstringsVariations { plural: branches },
                };
            }
            SelectKind::EnumSelect => {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::UnsupportedSelector,
                        format!(
                            "non-plural selector in '{}' is unsupported by {}; using default variant",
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
                let pat = Pattern { elements: combined };
                let value = format_apple_flat_pattern(
                    &pat,
                    entry,
                    locale,
                    target,
                    var_positions,
                    diagnostics,
                );
                return XcstringsLocalization::Unit {
                    string_unit: XcstringsStringUnit {
                        state: "translated",
                        value,
                    },
                };
            }
        }
    }

    let value = format_apple_flat_pattern(
        &entry.pattern,
        entry,
        locale,
        target,
        var_positions,
        diagnostics,
    );
    XcstringsLocalization::Unit {
        string_unit: XcstringsStringUnit {
            state: "translated",
            value,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_apple_plurals(
    prefix: &[PatternElement],
    variants: &[crate::ir::SelectVariant],
    suffix: &[PatternElement],
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> IndexMap<String, String> {
    let mut map = IndexMap::new();
    for v in variants {
        let mut combined = prefix.to_vec();
        combined.extend(v.pattern.elements.clone());
        combined.extend_from_slice(suffix);
        let pat = Pattern { elements: combined };
        let rendered =
            format_apple_flat_pattern(&pat, entry, locale, target, var_positions, diagnostics);

        if v.key.is_cldr_plural_keyword() {
            map.insert(v.key.as_str().to_string(), rendered);
        } else {
            diagnostics.push(
                CompilerDiagnostic::warning(
                    WarningCode::UnsupportedExactNumericSelector,
                    format!(
                        "exact numeric variant '[{}]' in '{}' is unsupported by Apple plural catalogs; omitted from plural variations",
                        v.key.as_str(),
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
    map
}

fn format_apple_flat_pattern(
    pattern: &Pattern,
    entry: &FlattenedEntry,
    locale: &str,
    target: &TargetConfig,
    var_positions: &HashMap<String, usize>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> String {
    let use_positional = var_positions.len() > 1;
    let formatter = |el: &PatternElement, diags: &mut Vec<CompilerDiagnostic>| match el {
        PatternElement::Variable(name) => {
            if use_positional {
                let pos = var_positions.get(name).copied().unwrap_or(1);
                format!("%{pos}$@")
            } else {
                "%@".to_string()
            }
        }
        PatternElement::FunctionCall {
            name,
            positional,
            named,
        } => {
            if name == "NUMBER" {
                if !named.is_empty() {
                    diags.push(
                        CompilerDiagnostic::warning(
                            WarningCode::LossyFunctionCall,
                            format!(
                                "NUMBER() options in '{}' cannot be represented in Apple string unit; emitting integer/numeric placeholder",
                                entry.key
                            ),
                        )
                        .with_target(&target.id, target.format)
                        .with_locale(locale)
                        .with_message_id(&entry.key),
                    );
                }
                let var = positional.first().and_then(|a| a.primary_var_name());
                if use_positional {
                    let pos = var.and_then(|n| var_positions.get(n).copied()).unwrap_or(1);
                    format!("%{pos}$lld")
                } else {
                    "%lld".to_string()
                }
            } else {
                diags.push(
                    CompilerDiagnostic::warning(
                        WarningCode::LossyFunctionCall,
                        format!(
                            "Fluent function '{name}()' in '{}' is unsupported in {}; falling back to '%@'",
                            entry.key,
                            target.format.display_name()
                        ),
                    )
                    .with_target(&target.id, target.format)
                    .with_locale(locale)
                    .with_message_id(&entry.key),
                );
                "%@".to_string()
            }
        }
        _ => String::new(),
    };

    render_flat_pattern(pattern, target, locale, entry, diagnostics, &formatter)
}

fn escape_strings(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}
