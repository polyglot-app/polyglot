//! Multi-format localization importer and smart directory scanner.
//!
//! Imports localizations from all 28 translation-bearing [`TargetFormat`] formats into
//! Polyglot's [`ProjectCatalog`] IR (preserving translator comments, placeholders, and plurals)
//! and emits them as ICU MessageFormat 2 (`.mf2`, default) or Project Fluent (`.ftl`).

pub mod apple;
pub mod common;
pub mod json_formats;
pub mod php_yaml;
pub mod text_formats;
pub mod web_formats;
pub mod xml_formats;

use crate::config::{
    AndroidPluralStyle, PolyglotConfig, ProjectConfig, SourceFormat, TargetConfig, TargetFormat,
    parse_langid,
};
use crate::diagnostics::{CompilerDiagnostic, WarningCode};
use crate::emitters::common::CompiledFile;
use crate::emitters::mf2_source::serialize_locale_source;
use crate::error::PolyglotError;
use crate::importers::common::{
    infer_locale_from_path, infer_logical_stem, try_parse_locale_token,
};
use crate::ir::{LocaleResource, MessageEntry, ProjectCatalog};
use crate::locales::parse_and_canonicalize_bcp47;
use crate::status::{hash_pattern, preview_pattern};
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use unic_langid::LanguageIdentifier;
use walkdir::WalkDir;

/// Directories ignored during recursive smart localization scanning.
const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    ".build",
    "DerivedData",
    "dist",
    "build",
    "__pycache__",
];

/// A single localization file (or `.xcloc` bundle) discovered by [`scan_directory_for_imports`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredImportFile {
    /// Full filesystem path to the discovered file or `.xcloc` bundle.
    pub path: PathBuf,
    /// Path relative to the scanned root directory.
    pub relative_path: PathBuf,
    /// Detected localization format.
    pub format: TargetFormat,
    /// Inferred logical file stem used to group related locale files.
    pub logical_stem: String,
    /// Canonical BCP 47 locale tags detected in this file or its path (empty if default/unknown).
    pub detected_locales: Vec<String>,
    /// Embedded source locale when the format explicitly declares one (e.g. `.xcstrings`, XLIFF).
    pub embedded_source_locale: Option<String>,
    /// Whether this file appears to be the default/base locale (e.g. Android `values/strings.xml`).
    pub is_default_locale_file: bool,
}

/// Summary returned by [`scan_directory_for_imports`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScanResult {
    /// Root directory that was scanned.
    pub root_dir: PathBuf,
    /// All supported localization files discovered under `root_dir`.
    pub files: Vec<DiscoveredImportFile>,
    /// All unique canonical BCP 47 locales discovered across `files`.
    pub candidate_locales: Vec<String>,
    /// Best-guess source locale based on embedded metadata or common defaults (`en` / `en-US`).
    pub suggested_source_locale: Option<String>,
}

/// User-selected file to import (allowing format or locale override from the wizard/CLI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSelection {
    /// Filesystem path to the localization file or `.xcloc` bundle.
    pub path: PathBuf,
    /// Format used to parse the selected file.
    pub format: TargetFormat,
    /// Optional logical file stem override; inferred from `path` when `None`.
    pub logical_stem: Option<String>,
    /// Optional BCP 47 locale override for single-locale files.
    pub locale_override: Option<String>,
}

/// Policy applied when multiple imported files define the same message key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateKeyStrategy {
    /// Keep the first stem's definition and drop subsequent duplicates (warning if values differ).
    #[default]
    Deduplicate,
    /// Namespace colliding keys with their file stem (`<stem>.<key>` for MF2, `<stem>-<key>` for Fluent).
    PrefixWithStem,
    /// Preserve all colliding keys as-is so the user can resolve them manually in the editor.
    KeepAll,
}

/// Per-key override chosen by the user in a conflict resolver UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyConflictResolution {
    /// Keep the message from this logical stem and drop it from other stems.
    KeepStem(String),
    /// Namespace this key across all colliding stems (`<stem>.<key>` or `<stem>-<key>`).
    PrefixWithStem,
}

/// One candidate definition of a duplicate key discovered before writing an imported project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateKeyCandidate {
    /// Logical stem where this candidate definition originates.
    pub stem: String,
    /// Source format of the file defining this candidate.
    pub format: TargetFormat,
    /// Representative source file path for this stem.
    pub source_path: PathBuf,
    /// Short human-readable preview of the message pattern.
    pub preview: String,
    /// Optional translator comment attached to the candidate message.
    pub comment: Option<String>,
    /// Canonical BCP 47 locale tags containing this key in `stem`.
    pub locales: Vec<String>,
}

/// Report for a single message key defined in more than one imported logical stem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateKeyReport {
    /// Colliding message identifier.
    pub key: String,
    /// `true` when at least two stems have different message patterns in the same language.
    pub has_value_conflict: bool,
    /// Candidate definitions found across stems.
    pub candidates: Vec<DuplicateKeyCandidate>,
}

/// Summary of all cross-stem duplicate keys detected prior to writing an import.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportDuplicateAnalysis {
    /// Duplicate key reports ordered with conflicting keys first.
    pub duplicates: Vec<DuplicateKeyReport>,
}

impl ImportDuplicateAnalysis {
    /// Returns `true` if no cross-stem duplicate keys were detected.
    pub fn is_empty(&self) -> bool {
        self.duplicates.is_empty()
    }

    /// Returns the total number of duplicate keys across all stems.
    pub fn total_count(&self) -> usize {
        self.duplicates.len()
    }

    /// Returns the number of duplicate keys whose patterns differ across stems.
    pub fn conflicting_count(&self) -> usize {
        self.duplicates
            .iter()
            .filter(|d| d.has_value_conflict)
            .count()
    }

    /// Returns the number of duplicate keys whose patterns match across stems.
    pub fn identical_count(&self) -> usize {
        self.duplicates
            .iter()
            .filter(|d| !d.has_value_conflict)
            .count()
    }
}

/// Configuration for [`import_sources`].
#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// Display name written into the generated `polyglot.toml`.
    pub project_name: String,
    /// BCP 47 tag of the project's source locale.
    pub source_locale: String,
    /// Source format (`.mf2` or `.ftl`) to emit for imported files.
    pub output_format: SourceFormat,
    /// Whether to preserve translator comments in emitted source files and target configs.
    pub include_comments: bool,
    /// Whether to add compiler targets matching the imported formats to `polyglot.toml`.
    pub add_imported_targets: bool,
    /// Files selected for import.
    pub selected_files: Vec<ImportSelection>,
    /// Default policy for resolving cross-stem duplicate keys.
    pub duplicate_strategy: DuplicateKeyStrategy,
    /// Optional per-key conflict overrides taking precedence over `duplicate_strategy`.
    pub key_resolutions: BTreeMap<String, KeyConflictResolution>,
}

/// Output produced by [`import_sources`], ready to be inspected or written via [`write_imported_project`].
#[derive(Debug, Clone)]
pub struct ImportResult {
    /// Generated project configuration for `polyglot.toml`.
    pub config: PolyglotConfig,
    /// Merged in-memory catalog across all imported stems and locales.
    pub catalog: ProjectCatalog,
    /// Emitted Polyglot source files relative to the project root (e.g. `locales/en/strings.mf2`).
    pub files: Vec<CompiledFile>,
    /// Warnings and diagnostics emitted during import.
    pub diagnostics: Vec<CompilerDiagnostic>,
    /// Distinct target formats imported from the selected files.
    pub imported_formats: Vec<TargetFormat>,
}

/// Recursively scans `root` for supported localization files (including mixed-format folders).
pub fn scan_directory_for_imports(root: &Path) -> Result<ScanResult, PolyglotError> {
    if !root.exists() {
        return Err(PolyglotError::InvalidConfig(format!(
            "import directory does not exist: {}",
            root.display()
        )));
    }

    let mut raw_paths: Vec<PathBuf> = Vec::new();
    let mut xcloc_dirs: Vec<PathBuf> = Vec::new();

    let mut iter = WalkDir::new(root).sort_by_file_name().into_iter();
    while let Some(Ok(entry)) = iter.next() {
        let path = entry.path();
        if path != root
            && entry.file_type().is_dir()
            && let Some(name) = path.file_name().and_then(|n| n.to_str())
        {
            if IGNORED_DIRS.contains(&name) {
                iter.skip_current_dir();
                continue;
            }
            if name.ends_with(".xcloc") {
                xcloc_dirs.push(path.to_path_buf());
                iter.skip_current_dir();
                continue;
            }
        }
        if entry.file_type().is_file() {
            raw_paths.push(path.to_path_buf());
        }
    }

    let strings_stems: HashSet<PathBuf> = raw_paths
        .iter()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("strings"))
        })
        .map(|p| p.with_extension(""))
        .collect();

    let mut files = Vec::new();
    let mut candidate_set: IndexSet<String> = IndexSet::new();
    let mut embedded_sources: Vec<String> = Vec::new();

    for bundle in xcloc_dirs {
        let rel = bundle.strip_prefix(root).unwrap_or(&bundle).to_path_buf();
        let (locs, src) = sniff_xcloc_metadata(&bundle);
        for l in &locs {
            candidate_set.insert(l.clone());
        }
        if let Some(ref s) = src {
            embedded_sources.push(s.clone());
        }
        files.push(DiscoveredImportFile {
            logical_stem: infer_logical_stem(&bundle),
            path: bundle,
            relative_path: rel,
            format: TargetFormat::AppleXcloc,
            detected_locales: locs,
            embedded_source_locale: src,
            is_default_locale_file: false,
        });
    }

    for path in raw_paths {
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("polyglot.toml"))
        {
            continue;
        }
        // Skip `.stringsdict` when a sibling `.strings` will automatically merge it.
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("stringsdict"))
            && strings_stems.contains(&path.with_extension(""))
        {
            continue;
        }

        let Some(discovered) = sniff_import_file(root, &path) else {
            continue;
        };
        for l in &discovered.detected_locales {
            candidate_set.insert(l.clone());
        }
        if let Some(ref s) = discovered.embedded_source_locale {
            embedded_sources.push(s.clone());
        }
        files.push(discovered);
    }

    let candidate_locales: Vec<String> = candidate_set.into_iter().collect();
    let suggested_source_locale =
        pick_suggested_source_locale(&embedded_sources, &candidate_locales);

    Ok(ScanResult {
        root_dir: root.to_path_buf(),
        files,
        candidate_locales,
        suggested_source_locale,
    })
}

fn pick_suggested_source_locale(embedded: &[String], candidates: &[String]) -> Option<String> {
    if let Some(first_embedded) = embedded.first() {
        return Some(first_embedded.clone());
    }
    for preferred in ["en", "en-US", "en-GB"] {
        if let Some(found) = candidates
            .iter()
            .find(|c| c.eq_ignore_ascii_case(preferred))
        {
            return Some(found.clone());
        }
    }
    candidates.first().cloned()
}

fn sniff_xcloc_metadata(bundle_dir: &Path) -> (Vec<String>, Option<String>) {
    let mut locs = IndexSet::new();
    let mut src = None;
    let contents_path = bundle_dir.join("contents.json");
    if let Ok(raw) = std::fs::read_to_string(&contents_path)
        && let Ok(val) = serde_json::from_str::<JsonValue>(&raw)
    {
        if let Some(dev) = val
            .get("developmentRegion")
            .and_then(JsonValue::as_str)
            .and_then(|s| parse_and_canonicalize_bcp47(s).ok())
        {
            locs.insert(dev.clone());
            src = Some(dev);
        }
        if let Some(trg) = val
            .get("targetLocale")
            .and_then(JsonValue::as_str)
            .and_then(|s| parse_and_canonicalize_bcp47(s).ok())
        {
            locs.insert(trg);
        }
    }
    (locs.into_iter().collect(), src)
}

fn sniff_import_file(root: &Path, path: &Path) -> Option<DiscoveredImportFile> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let content = std::fs::read_to_string(path).ok()?;
    let rel = path.strip_prefix(root).unwrap_or(path).to_path_buf();
    let path_loc = infer_locale_from_path(path);
    let is_default_values = ext == "pot"
        || path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "values" || n.eq_ignore_ascii_case("Base.lproj"));

    let (format, embedded_locs, embedded_src) = match ext.as_str() {
        "xcstrings" => sniff_xcstrings(&content)?,
        "strings" | "stringsdict" => (TargetFormat::AppleStrings, Vec::new(), None),
        "plist" => (TargetFormat::ApplePlist, Vec::new(), None),
        "arb" => sniff_arb(&content)?,
        "ftl" => (TargetFormat::Fluent, Vec::new(), None),
        "mf2" => (TargetFormat::IcuV2, Vec::new(), None),
        "po" => sniff_po(&content),
        "pot" => (TargetFormat::GettextPot, Vec::new(), None),
        "xlf" | "xliff" => sniff_xliff(&content)?,
        "ts" => sniff_qt_ts(&content)?,
        "resjson" => (TargetFormat::WindowsResjson, Vec::new(), None),
        "rc" => sniff_rc(&content)?,
        "wxl" => sniff_wxl(&content),
        "xaml" => sniff_xaml(&content)?,
        "resx" => (TargetFormat::DotnetResx, Vec::new(), None),
        "resw" => (TargetFormat::WindowsResw, Vec::new(), None),
        "dtd" => sniff_dtd(&content)?,
        "properties" => (TargetFormat::JavaProperties, Vec::new(), None),
        "php" => sniff_php(&content)?,
        "toml" => sniff_toml(&content, path)?,
        "neon" => (TargetFormat::NetteNeon, Vec::new(), None),
        "yaml" | "yml" => sniff_yaml(&content)?,
        "csv" => sniff_tabular(&content, b',', TargetFormat::Csv)?,
        "tsv" => sniff_tabular(&content, b'\t', TargetFormat::Tsv)?,
        "xml" => sniff_xml(&content, path)?,
        "json" => sniff_json(&content)?,
        _ => return None,
    };

    let mut detected_locales = IndexSet::new();
    for l in embedded_locs {
        if let Ok(c) = parse_and_canonicalize_bcp47(&l) {
            detected_locales.insert(c);
        }
    }
    if detected_locales.is_empty()
        && let Some(loc) = path_loc
    {
        detected_locales.insert(loc);
    }

    let embedded_source_locale = embedded_src.and_then(|s| parse_and_canonicalize_bcp47(&s).ok());

    Some(DiscoveredImportFile {
        logical_stem: infer_logical_stem(path),
        path: path.to_path_buf(),
        relative_path: rel,
        format,
        detected_locales: detected_locales.into_iter().collect(),
        embedded_source_locale,
        is_default_locale_file: is_default_values,
    })
}

fn sniff_xcstrings(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    let val: JsonValue = serde_json::from_str(content).ok()?;
    let src = val
        .get("sourceLanguage")
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    let mut locs = IndexSet::new();
    if let Some(ref s) = src {
        locs.insert(s.clone());
    }
    if let Some(strings) = val.get("strings").and_then(JsonValue::as_object) {
        for entry in strings.values() {
            if let Some(map) = entry.get("localizations").and_then(JsonValue::as_object) {
                for k in map.keys() {
                    locs.insert(k.clone());
                }
            }
        }
    }
    Some((
        TargetFormat::AppleXcstrings,
        locs.into_iter().collect(),
        src,
    ))
}

fn sniff_arb(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    let val: JsonValue = serde_json::from_str(content).ok()?;
    let mut locs = Vec::new();
    if let Some(loc) = val.get("@@locale").and_then(JsonValue::as_str) {
        locs.push(loc.to_string());
    }
    Some((TargetFormat::FlutterArb, locs, None))
}

fn sniff_po(content: &str) -> (TargetFormat, Vec<String>, Option<String>) {
    let mut locs = Vec::new();
    for line in content.lines().take(40) {
        if let Some(rest) = line.trim().strip_prefix("\"Language:") {
            let tag = rest.trim_end_matches('"').trim_end_matches("\\n").trim();
            if !tag.is_empty() {
                locs.push(tag.to_string());
                break;
            }
        }
    }
    (TargetFormat::GettextPo, locs, None)
}

fn sniff_xliff(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if !content.contains("<xliff") {
        return None;
    }
    let format = if content.contains("version=\"2.2\"") {
        TargetFormat::XliffV22
    } else if content.contains("version=\"2.1\"") {
        TargetFormat::XliffV21
    } else if content.contains("version=\"2.") || content.contains("srcLang=") {
        TargetFormat::XliffV2
    } else {
        TargetFormat::XliffV1
    };
    let mut locs = Vec::new();
    let src = extract_xml_attr(content, "srcLang")
        .or_else(|| extract_xml_attr(content, "source-language"));
    let trg = extract_xml_attr(content, "trgLang")
        .or_else(|| extract_xml_attr(content, "target-language"));
    if let Some(ref s) = src {
        locs.push(s.clone());
    }
    if let Some(t) = trg {
        locs.push(t);
    }
    Some((format, locs, src))
}

fn sniff_qt_ts(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if !content.contains("<TS") {
        return None;
    }
    let format = if content.contains("<message id=") {
        TargetFormat::QtTsId
    } else {
        TargetFormat::QtTsContext
    };
    let mut locs = Vec::new();
    if let Some(lang) = extract_xml_attr(content, "language") {
        locs.push(lang);
    }
    Some((format, locs, None))
}

fn sniff_rc(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if content.to_ascii_uppercase().contains("STRINGTABLE") {
        Some((TargetFormat::WindowsRc, Vec::new(), None))
    } else {
        None
    }
}

fn sniff_wxl(content: &str) -> (TargetFormat, Vec<String>, Option<String>) {
    let mut locs = Vec::new();
    if let Some(culture) = extract_xml_attr(content, "Culture") {
        locs.push(culture);
    }
    (TargetFormat::WixWxl, locs, None)
}

fn sniff_xaml(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if content.contains("ResourceDictionary") {
        Some((TargetFormat::WpfXaml, Vec::new(), None))
    } else {
        None
    }
}

fn sniff_dtd(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if content.contains("<!ENTITY") {
        Some((TargetFormat::MozillaDtd, Vec::new(), None))
    } else {
        None
    }
}

fn sniff_php(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if content.contains("<?php")
        && content.contains("return")
        && (content.contains('[') || content.contains("array("))
    {
        Some((TargetFormat::PhpArray, Vec::new(), None))
    } else {
        None
    }
}

fn sniff_yaml(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    let entries = php_yaml::parse_yaml_flat_entries(content);
    if entries.is_empty() {
        return None;
    }

    let mut top_keys: IndexSet<String> = IndexSet::new();
    let mut has_ruby_interp = false;
    let mut has_pipe_plural = false;

    for (key, val, _) in &entries {
        if let Some((first, _)) = key.split_once('.') {
            top_keys.insert(first.to_string());
        } else {
            top_keys.insert(key.clone());
        }
        if val.contains("%{") {
            has_ruby_interp = true;
        }
        if val.contains(" | ") {
            has_pipe_plural = true;
        }
    }

    // If every top-level key is a valid BCP 47 locale tag (e.g. `en:` wrapping all keys), it's Ruby i18n.
    let top_locales: Vec<String> = top_keys
        .iter()
        .filter_map(|k| try_parse_locale_token(k))
        .collect();
    if (!top_locales.is_empty() && top_locales.len() == top_keys.len()) || has_ruby_interp {
        return Some((TargetFormat::RubyI18n, top_locales, None));
    }
    if has_pipe_plural {
        return Some((TargetFormat::VueI18nYaml, Vec::new(), None));
    }
    Some((TargetFormat::Yaml, Vec::new(), None))
}

fn sniff_toml(content: &str, path: &Path) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if matches!(
        fname.as_str(),
        "polyglot.toml"
            | "cargo.toml"
            | "pyproject.toml"
            | "rustfmt.toml"
            | "clippy.toml"
            | "taplo.toml"
            | "poetry.toml"
            | "netlify.toml"
            | "fly.toml"
            | "wrangler.toml"
            | "config.toml"
    ) {
        return None;
    }
    let val: toml::Value = toml::from_str(content).ok()?;
    let table = val.as_table()?;
    let looks_go_i18n = table.values().any(|v| {
        v.as_table()
            .is_some_and(|t| t.contains_key("other") || t.contains_key("one"))
    });
    if looks_go_i18n {
        Some((TargetFormat::GoI18nToml, Vec::new(), None))
    } else if toml_table_has_strings(table) {
        Some((TargetFormat::Toml, Vec::new(), None))
    } else {
        None
    }
}

fn toml_table_has_strings(table: &toml::map::Map<String, toml::Value>) -> bool {
    table.values().any(|v| match v {
        toml::Value::String(_) => true,
        toml::Value::Table(nested) => toml_table_has_strings(nested),
        _ => false,
    })
}

fn sniff_tabular(
    content: &str,
    delimiter: u8,
    format: TargetFormat,
) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    let header_line = content
        .lines()
        .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))?;
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .from_reader(header_line.as_bytes());
    let record = reader.records().next()?.ok()?;
    let mut locs = Vec::new();
    for field in record.iter() {
        let lower = field.trim().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "key" | "id" | "message_id" | "comment" | "description"
        ) {
            continue;
        }
        if let Some(loc) = try_parse_locale_token(field) {
            locs.push(loc);
        }
    }
    if locs.is_empty() {
        return None;
    }
    Some((format, locs, None))
}

fn sniff_xml(content: &str, path: &Path) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    if content.contains("<xliff") {
        return sniff_xliff(content);
    }
    if content.contains("<WixLocalization") {
        return Some(sniff_wxl(content));
    }
    if content.contains("<ResourceDictionary") {
        return Some((TargetFormat::WpfXaml, Vec::new(), None));
    }
    if content.contains("<resources") {
        let is_compose = path
            .to_string_lossy()
            .to_ascii_lowercase()
            .contains("compose");
        let fmt = if is_compose {
            TargetFormat::ComposeResources
        } else {
            TargetFormat::AndroidXml
        };
        return Some((fmt, Vec::new(), None));
    }
    None
}

fn sniff_json(content: &str) -> Option<(TargetFormat, Vec<String>, Option<String>)> {
    let val: JsonValue = serde_json::from_str(content).ok()?;
    if let Some(obj) = val.as_object() {
        if obj.contains_key("sourceLanguage") && obj.contains_key("strings") {
            return sniff_xcstrings(content);
        }
        if obj.contains_key("@@locale") {
            return sniff_arb(content);
        }
        if obj
            .keys()
            .any(|k| k.starts_with('_') && k.ends_with(".comment"))
        {
            return Some((TargetFormat::WindowsResjson, Vec::new(), None));
        }
        // Chrome Extension messages.json (`{ "key": { "message": "..." } }`)
        let is_chrome = obj.iter().any(|(k, v)| {
            k != "$comment"
                && v.as_object()
                    .and_then(|m| m.get("message"))
                    .is_some_and(JsonValue::is_string)
        });
        if is_chrome {
            return Some((TargetFormat::ChromeJson, Vec::new(), None));
        }
        // React Intl / FormatJS descriptor JSON (`{ "key": { "defaultMessage": "..." } }`)
        let is_react_intl = obj.iter().any(|(k, v)| {
            k != "$comment"
                && v.as_object()
                    .and_then(|m| m.get("defaultMessage"))
                    .is_some_and(JsonValue::is_string)
        });
        if is_react_intl {
            return Some((TargetFormat::ReactIntlJson, Vec::new(), None));
        }
        // Go go-i18n object map (`{ "key": { "other": "..." } }`)
        let is_go_i18n = obj.iter().any(|(k, v)| {
            k != "$comment"
                && v.as_object()
                    .is_some_and(|m| m.contains_key("other") || m.contains_key("one"))
        });
        if is_go_i18n {
            return Some((TargetFormat::GoI18nJson, Vec::new(), None));
        }

        // Inspect string values to distinguish MF2, ICU v1, i18next, next-intl, Angular Translate, Vue I18n, Laravel JSON
        let mut has_mf2 = false;
        let mut has_mustache = false;
        let mut has_i18next_plural = false;
        let mut has_icu_v1 = false;
        let mut has_nested = false;
        let mut has_pipe_plural = false;
        let mut has_laravel = false;
        let mut has_strings = false;

        inspect_json_clues(
            obj,
            0,
            &mut has_mf2,
            &mut has_mustache,
            &mut has_i18next_plural,
            &mut has_icu_v1,
            &mut has_nested,
            &mut has_pipe_plural,
            &mut has_laravel,
            &mut has_strings,
        );
        if !has_strings {
            return None;
        }
        let fmt = if has_mf2 {
            TargetFormat::IcuV2
        } else if has_icu_v1 && has_nested {
            TargetFormat::NextIntl
        } else if has_icu_v1 {
            TargetFormat::IcuV1
        } else if has_mustache && has_nested && !has_i18next_plural {
            TargetFormat::AngularTranslateJson
        } else if has_mustache || has_i18next_plural {
            TargetFormat::I18next
        } else if has_laravel && !has_nested {
            TargetFormat::LaravelJson
        } else if has_pipe_plural {
            TargetFormat::VueI18nJson
        } else if has_nested {
            TargetFormat::NextIntl
        } else {
            TargetFormat::IcuV1
        };
        return Some((fmt, Vec::new(), None));
    }

    if let Some(arr) = val.as_array() {
        let is_go = arr.iter().any(|item| {
            item.as_object()
                .is_some_and(|o| o.contains_key("id") || o.contains_key("ID"))
        });
        if is_go {
            return Some((TargetFormat::GoI18nJson, Vec::new(), None));
        }
    }
    None
}

fn has_mustache_placeholder(s: &str) -> bool {
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let inner = &after[..end];
            if !inner.is_empty() && !inner.contains('{') && !inner.contains('}') {
                return true;
            }
        }
        rest = after;
    }
    false
}

fn has_icu_v1_syntax(s: &str) -> bool {
    if s.contains(", plural,") || s.contains(", select,") {
        return true;
    }
    !has_mustache_placeholder(s) && s.contains(", number")
}

#[allow(clippy::too_many_arguments)]
fn inspect_json_clues(
    obj: &serde_json::Map<String, JsonValue>,
    depth: usize,
    has_mf2: &mut bool,
    has_mustache: &mut bool,
    has_i18next_plural: &mut bool,
    has_icu_v1: &mut bool,
    has_nested: &mut bool,
    has_pipe_plural: &mut bool,
    has_laravel: &mut bool,
    has_strings: &mut bool,
) {
    for (k, v) in obj {
        if k == "$comment" {
            continue;
        }
        if matches!(
            k.rsplit_once('_').map(|(_, s)| s),
            Some("zero" | "one" | "two" | "few" | "many" | "other")
        ) {
            *has_i18next_plural = true;
        }
        match v {
            JsonValue::String(s) => {
                *has_strings = true;
                if s.contains("{$") || s.starts_with(".input") || s.starts_with(".match") {
                    *has_mf2 = true;
                }
                if has_mustache_placeholder(s) {
                    *has_mustache = true;
                }
                if has_icu_v1_syntax(s) {
                    *has_icu_v1 = true;
                }
                if s.contains(" | ") {
                    *has_pipe_plural = true;
                }
                if php_yaml::has_laravel_syntax(s) {
                    *has_laravel = true;
                }
            }
            JsonValue::Object(child) => {
                if depth == 0 {
                    *has_nested = true;
                }
                inspect_json_clues(
                    child,
                    depth + 1,
                    has_mf2,
                    has_mustache,
                    has_i18next_plural,
                    has_icu_v1,
                    has_nested,
                    has_pipe_plural,
                    has_laravel,
                    has_strings,
                );
            }
            _ => {}
        }
    }
}

fn extract_xml_attr(content: &str, attr_name: &str) -> Option<String> {
    let needle = format!("{attr_name}=\"");
    let start = content.find(&needle)? + needle.len();
    let end = content[start..].find('"')?;
    let val = content[start..start + end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

struct LoadedStems {
    stem_locales: IndexMap<String, IndexMap<LanguageIdentifier, LocaleResource>>,
    stem_meta: IndexMap<String, (TargetFormat, PathBuf)>,
    imported_formats: IndexSet<TargetFormat>,
    diagnostics: Vec<CompilerDiagnostic>,
}

fn load_stems_from_selections(
    selections: &[ImportSelection],
    source_locale_canonical: &str,
    output_format: SourceFormat,
) -> Result<LoadedStems, PolyglotError> {
    let mut stem_locales: IndexMap<String, IndexMap<LanguageIdentifier, LocaleResource>> =
        IndexMap::new();
    let mut stem_meta: IndexMap<String, (TargetFormat, PathBuf)> = IndexMap::new();
    let mut diagnostics = Vec::new();
    let mut imported_formats: IndexSet<TargetFormat> = IndexSet::new();

    for selection in selections {
        if !selection.format.is_importable() {
            continue;
        }
        imported_formats.insert(selection.format);
        let stem = selection
            .logical_stem
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| infer_logical_stem(&selection.path));
        stem_meta
            .entry(stem.clone())
            .or_insert_with(|| (selection.format, selection.path.clone()));
        let locales_map = stem_locales.entry(stem).or_default();

        import_single_selection(
            selection,
            source_locale_canonical,
            output_format,
            locales_map,
            &mut diagnostics,
        )?;
    }

    Ok(LoadedStems {
        stem_locales,
        stem_meta,
        imported_formats,
        diagnostics,
    })
}

/// Analyzes `selected_files` for message keys that collide across multiple logical file stems,
/// distinguishing identical duplicates from conflicting values so the CLI or GUI can resolve them.
pub fn analyze_import_duplicates(
    selected_files: &[ImportSelection],
    source_locale: &str,
    output_format: SourceFormat,
) -> Result<ImportDuplicateAnalysis, PolyglotError> {
    let source_locale_canonical = parse_and_canonicalize_bcp47(source_locale)?;
    let source_langid = parse_langid(&source_locale_canonical)?;
    let loaded =
        load_stems_from_selections(selected_files, &source_locale_canonical, output_format)?;

    let mut key_stems: IndexMap<String, Vec<String>> = IndexMap::new();
    for (stem, loc_map) in &loaded.stem_locales {
        let mut keys_in_stem: IndexSet<String> = IndexSet::new();
        for res in loc_map.values() {
            for key in res.messages.keys() {
                keys_in_stem.insert(key.clone());
            }
        }
        for key in keys_in_stem {
            key_stems.entry(key).or_default().push(stem.clone());
        }
    }

    let mut duplicates = Vec::new();
    for (key, stems) in key_stems {
        if stems.len() < 2 {
            continue;
        }
        let report = build_duplicate_key_report(&key, &stems, &source_langid, &loaded);
        duplicates.push(report);
    }

    // Sort conflicting keys first, then identical duplicates, preserving order within each group.
    duplicates.sort_by_key(|d| !d.has_value_conflict);

    Ok(ImportDuplicateAnalysis { duplicates })
}

fn build_duplicate_key_report(
    key: &str,
    stems: &[String],
    source_langid: &LanguageIdentifier,
    loaded: &LoadedStems,
) -> DuplicateKeyReport {
    let mut locale_hashes: IndexMap<LanguageIdentifier, HashSet<u64>> = IndexMap::new();
    let mut candidates = Vec::with_capacity(stems.len());

    for stem in stems {
        let Some(loc_map) = loaded.stem_locales.get(stem) else {
            continue;
        };
        let (format, source_path) = loaded
            .stem_meta
            .get(stem)
            .cloned()
            .unwrap_or_else(|| (TargetFormat::IcuV2, PathBuf::from(stem)));

        let mut locs = Vec::new();
        let mut preview = String::new();
        let mut comment = None;

        if let Some(src_res) = loc_map.get(source_langid)
            && let Some(msg) = src_res.messages.get(key)
        {
            preview = message_preview(msg);
            comment = msg.comment.clone();
        }

        for (langid, res) in loc_map {
            let Some(msg) = res.messages.get(key) else {
                continue;
            };
            locs.push(langid.to_string());
            locale_hashes
                .entry(langid.clone())
                .or_default()
                .insert(message_hash(msg));
            if preview.is_empty() {
                preview = message_preview(msg);
                comment = msg.comment.clone();
            }
        }

        candidates.push(DuplicateKeyCandidate {
            stem: stem.clone(),
            format,
            source_path,
            preview,
            comment,
            locales: locs,
        });
    }

    let has_value_conflict = locale_hashes.values().any(|hashes| hashes.len() > 1);

    DuplicateKeyReport {
        key: key.to_string(),
        has_value_conflict,
        candidates,
    }
}

/// Imports all `options.selected_files` into IR, preserving logical file stems, resolving any
/// duplicate keys according to `options.duplicate_strategy` and `options.key_resolutions`, and
/// emits Polyglot source files in `options.output_format` (`.mf2` or `.ftl`).
pub fn import_sources(options: &ImportOptions) -> Result<ImportResult, PolyglotError> {
    let source_locale_canonical = parse_and_canonicalize_bcp47(&options.source_locale)?;
    let source_langid = parse_langid(&source_locale_canonical)?;

    let LoadedStems {
        mut stem_locales,
        imported_formats: imported_formats_set,
        mut diagnostics,
        ..
    } = load_stems_from_selections(
        &options.selected_files,
        &source_locale_canonical,
        options.output_format,
    )?;

    resolve_stem_duplicates(
        &mut stem_locales,
        options.duplicate_strategy,
        &options.key_resolutions,
        options.output_format,
        &mut diagnostics,
    );

    // Build merged catalog + emit per-stem source files.
    let ext = options
        .output_format
        .extensions()
        .first()
        .copied()
        .unwrap_or("mf2");
    let mut merged_locales: IndexMap<LanguageIdentifier, LocaleResource> = IndexMap::new();
    let mut all_locale_tags: IndexSet<String> = IndexSet::new();
    all_locale_tags.insert(source_locale_canonical.clone());

    let mut emitted_files = Vec::new();

    for (stem, loc_map) in &stem_locales {
        for (langid, res) in loc_map {
            if res.messages.is_empty() {
                continue;
            }
            let content = serialize_locale_source(
                res,
                options.output_format,
                options.include_comments,
                &mut diagnostics,
            );
            if content.trim().is_empty() {
                continue;
            }
            let loc_str = langid.to_string();
            all_locale_tags.insert(loc_str.clone());
            emitted_files.push(CompiledFile::text(
                PathBuf::from(format!("locales/{loc_str}/{stem}.{ext}")),
                content,
            ));

            let merged = merged_locales
                .entry(langid.clone())
                .or_insert_with(|| LocaleResource::new(langid.clone(), options.output_format));
            merged
                .resource_comments
                .extend(res.resource_comments.clone());
            for (k, t) in &res.terms {
                merged.terms.insert(k.clone(), t.clone());
            }
            for (k, m) in &res.messages {
                merged.messages.insert(k.clone(), m.clone());
            }
        }
    }

    let imported_formats: Vec<TargetFormat> = imported_formats_set.into_iter().collect();
    let targets = if options.add_imported_targets {
        build_targets_for_imported_formats(&imported_formats, options.include_comments)
    } else {
        Vec::new()
    };

    let config = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: if options.project_name.trim().is_empty() {
                "Imported Project".to_string()
            } else {
                options.project_name.trim().to_string()
            },
            source_format: options.output_format,
            source_locale: source_locale_canonical,
            locales: all_locale_tags.into_iter().collect(),
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets,
    };

    let catalog = ProjectCatalog {
        source_format: options.output_format,
        source_locale: source_langid,
        locales: merged_locales,
        diagnostics: diagnostics.clone(),
    };

    Ok(ImportResult {
        config,
        catalog,
        files: emitted_files,
        diagnostics,
        imported_formats,
    })
}

fn resolve_stem_duplicates(
    stem_locales: &mut IndexMap<String, IndexMap<LanguageIdentifier, LocaleResource>>,
    strategy: DuplicateKeyStrategy,
    key_resolutions: &BTreeMap<String, KeyConflictResolution>,
    output_format: SourceFormat,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    let mut key_stems: IndexMap<String, Vec<String>> = IndexMap::new();
    for (stem, loc_map) in stem_locales.iter() {
        let mut seen_in_stem: IndexSet<String> = IndexSet::new();
        for res in loc_map.values() {
            for key in res.messages.keys() {
                seen_in_stem.insert(key.clone());
            }
        }
        for key in seen_in_stem {
            key_stems.entry(key).or_default().push(stem.clone());
        }
    }

    for (key, stems) in key_stems {
        if stems.len() < 2 {
            continue;
        }
        let resolution = match key_resolutions.get(&key) {
            Some(explicit) => Some(explicit.clone()),
            None => match strategy {
                DuplicateKeyStrategy::Deduplicate => {
                    stems.first().cloned().map(KeyConflictResolution::KeepStem)
                }
                DuplicateKeyStrategy::PrefixWithStem => Some(KeyConflictResolution::PrefixWithStem),
                DuplicateKeyStrategy::KeepAll => None,
            },
        };
        let Some(resolution) = resolution else {
            continue;
        };

        match resolution {
            KeyConflictResolution::KeepStem(winner) => {
                keep_single_stem_for_key(stem_locales, &key, &stems, &winner, diagnostics);
            }
            KeyConflictResolution::PrefixWithStem => {
                prefix_key_across_stems(stem_locales, &key, &stems, output_format);
            }
        }
    }
}

fn keep_single_stem_for_key(
    stem_locales: &mut IndexMap<String, IndexMap<LanguageIdentifier, LocaleResource>>,
    key: &str,
    stems: &[String],
    winner: &str,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) {
    let chosen_stem = if stems.iter().any(|s| s == winner) {
        winner
    } else if let Some(first) = stems.first() {
        first.as_str()
    } else {
        return;
    };

    let mut winner_hashes: IndexMap<LanguageIdentifier, u64> = IndexMap::new();
    if let Some(win_map) = stem_locales.get(chosen_stem) {
        for (langid, res) in win_map {
            if let Some(msg) = res.messages.get(key) {
                winner_hashes.insert(langid.clone(), message_hash(msg));
            }
        }
    }

    for stem in stems {
        if stem == chosen_stem {
            continue;
        }
        let Some(loc_map) = stem_locales.get_mut(stem) else {
            continue;
        };
        for (langid, res) in loc_map.iter_mut() {
            let Some(dropped) = res.messages.shift_remove(key) else {
                continue;
            };
            let differs = winner_hashes
                .get(langid)
                .is_some_and(|&h| h != message_hash(&dropped));
            if differs {
                diagnostics.push(
                    CompilerDiagnostic::warning(
                        WarningCode::BundleValidation,
                        format!(
                            "duplicate key '{}' in '{}' differed from '{}' ({}) and was dropped",
                            key, stem, chosen_stem, langid
                        ),
                    )
                    .with_locale(langid.to_string())
                    .with_message_id(key),
                );
            }
        }
    }
}

fn message_hash(msg: &MessageEntry) -> u64 {
    msg.value.as_ref().map(hash_pattern).unwrap_or(0)
}

fn message_preview(msg: &MessageEntry) -> String {
    msg.value
        .as_ref()
        .map(|p| preview_pattern(p, 120))
        .unwrap_or_default()
}

fn prefix_key_across_stems(
    stem_locales: &mut IndexMap<String, IndexMap<LanguageIdentifier, LocaleResource>>,
    key: &str,
    stems: &[String],
    output_format: SourceFormat,
) {
    for stem in stems {
        let Some(loc_map) = stem_locales.get_mut(stem) else {
            continue;
        };
        let base_prefixed = format_prefixed_key(stem, key, output_format);
        for res in loc_map.values_mut() {
            let Some(mut msg) = res.messages.shift_remove(key) else {
                continue;
            };
            let mut new_key = base_prefixed.clone();
            let mut n = 2usize;
            while res.messages.contains_key(&new_key) {
                new_key = format!("{base_prefixed}_{n}");
                n += 1;
            }
            msg.id = new_key.clone();
            res.messages.insert(new_key, msg);
        }
    }
}

fn format_prefixed_key(stem: &str, key: &str, output_format: SourceFormat) -> String {
    let sep = match output_format {
        SourceFormat::IcuV2 => '.',
        SourceFormat::Fluent => '-',
    };
    let clean_stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = clean_stem.trim_matches('-');
    let prefix = if trimmed.is_empty() {
        "imported"
    } else if trimmed
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
    {
        trimmed
    } else {
        "imported"
    };
    format!("{prefix}{sep}{key}")
}

fn build_targets_for_imported_formats(
    formats: &[TargetFormat],
    include_comments: bool,
) -> Vec<TargetConfig> {
    let mut seen_ids = HashSet::new();
    let mut targets = Vec::new();
    for &fmt in formats {
        let base_id = fmt.default_id();
        let mut id = base_id.to_string();
        let mut n = 2usize;
        while !seen_ids.insert(id.clone()) {
            id = format!("{base_id}_{n}");
            n += 1;
        }
        targets.push(TargetConfig {
            id,
            format: fmt,
            output: fmt.default_output(),
            plural_style: AndroidPluralStyle::default(),
            include_comments,
        });
    }
    targets
}

fn import_single_selection(
    selection: &ImportSelection,
    source_locale: &str,
    output_format: SourceFormat,
    locales: &mut IndexMap<LanguageIdentifier, LocaleResource>,
    diagnostics: &mut Vec<CompilerDiagnostic>,
) -> Result<(), PolyglotError> {
    let path = &selection.path;
    let fallback_locale = selection
        .locale_override
        .clone()
        .or_else(|| infer_locale_from_path(path))
        .unwrap_or_else(|| source_locale.to_string());

    if selection.format == TargetFormat::AppleXcloc {
        apple::import_apple_xcloc(path, output_format, locales, diagnostics)?;
        return Ok(());
    }
    if selection.format == TargetFormat::GettextPo {
        text_formats::import_gettext_po(path, Some(&fallback_locale), output_format, locales)?;
        return Ok(());
    }

    let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
        path: path.clone(),
        source,
    })?;

    match selection.format {
        TargetFormat::AppleXcstrings => {
            apple::import_apple_xcstrings(path, &content, output_format, locales, diagnostics)?;
        }
        TargetFormat::AppleStrings => {
            apple::import_apple_strings(path, &content, &fallback_locale, output_format, locales)?;
        }
        TargetFormat::ApplePlist => {
            apple::import_apple_plist(path, &content, &fallback_locale, output_format, locales)?;
        }
        TargetFormat::AndroidXml | TargetFormat::ComposeResources => {
            xml_formats::import_android_xml(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::XliffV1
        | TargetFormat::XliffV2
        | TargetFormat::XliffV21
        | TargetFormat::XliffV22 => {
            xml_formats::import_xliff_str(
                path,
                &content,
                Some(&fallback_locale),
                output_format,
                locales,
                diagnostics,
            )?;
        }
        TargetFormat::QtTsId | TargetFormat::QtTsContext => {
            xml_formats::import_qt_ts(
                path,
                &content,
                Some(&fallback_locale),
                output_format,
                locales,
            )?;
        }
        TargetFormat::WixWxl => {
            xml_formats::import_wix_wxl(
                path,
                &content,
                Some(&fallback_locale),
                output_format,
                locales,
            )?;
        }
        TargetFormat::WpfXaml => {
            xml_formats::import_wpf_xaml(path, &content, &fallback_locale, output_format, locales)?;
        }
        TargetFormat::DotnetResx | TargetFormat::WindowsResw => {
            xml_formats::import_resx_or_resw(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::FlutterArb => {
            json_formats::import_flutter_arb(
                path,
                &content,
                Some(&fallback_locale),
                output_format,
                locales,
            )?;
        }
        TargetFormat::IcuV1 => {
            json_formats::import_icu_v1_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::IcuV2 => {
            json_formats::import_icu_v2(path, &content, &fallback_locale, output_format, locales)?;
        }
        TargetFormat::I18next => {
            json_formats::import_i18next_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::NextIntl => {
            json_formats::import_next_intl_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::WindowsResjson => {
            json_formats::import_windows_resjson(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::GoI18nJson => {
            json_formats::import_go_i18n_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::VueI18nJson => {
            json_formats::import_vue_i18n_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::Csv => {
            text_formats::import_tabular(path, &content, b',', output_format, locales)?;
        }
        TargetFormat::Tsv => {
            text_formats::import_tabular(path, &content, b'\t', output_format, locales)?;
        }
        TargetFormat::GoI18nToml => {
            text_formats::import_go_i18n_toml(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::VueI18nYaml => {
            text_formats::import_vue_i18n_yaml(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::WindowsRc => {
            text_formats::import_windows_rc(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::MozillaDtd => {
            text_formats::import_mozilla_dtd(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::Fluent => {
            text_formats::import_fluent_ftl(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::JavaProperties => {
            text_formats::import_java_properties(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::Yaml => {
            php_yaml::import_yaml_or_ruby(
                path,
                &content,
                &fallback_locale,
                false,
                output_format,
                locales,
            )?;
        }
        TargetFormat::RubyI18n => {
            php_yaml::import_yaml_or_ruby(
                path,
                &content,
                &fallback_locale,
                true,
                output_format,
                locales,
            )?;
        }
        TargetFormat::PhpArray => {
            php_yaml::import_php_array(path, &content, &fallback_locale, output_format, locales)?;
        }
        TargetFormat::LaravelJson => {
            php_yaml::import_laravel_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::GettextPot => {
            php_yaml::import_gettext_pot(path, &content, source_locale, output_format, locales)?;
        }
        TargetFormat::Toml => {
            web_formats::import_generic_toml(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::ChromeJson => {
            web_formats::import_chrome_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::ReactIntlJson => {
            web_formats::import_react_intl_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::AngularTranslateJson => {
            web_formats::import_angular_translate_json(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::NetteNeon => {
            web_formats::import_nette_neon(
                path,
                &content,
                &fallback_locale,
                output_format,
                locales,
            )?;
        }
        TargetFormat::AppleXcloc
        | TargetFormat::GettextPo
        | TargetFormat::RustKeys
        | TargetFormat::Documents => {}
    }

    Ok(())
}

/// Writes `result`'s `polyglot.toml` and emitted source files into `dest_dir`, returning the
/// written `polyglot.toml` path.
pub fn write_imported_project(
    dest_dir: &Path,
    result: &ImportResult,
) -> Result<PathBuf, PolyglotError> {
    std::fs::create_dir_all(dest_dir).map_err(|source| PolyglotError::Io {
        path: dest_dir.to_path_buf(),
        source,
    })?;

    let config_path = dest_dir.join("polyglot.toml");
    let toml_text = toml::to_string_pretty(&result.config)?;
    std::fs::write(&config_path, toml_text).map_err(|source| PolyglotError::Io {
        path: config_path.clone(),
        source,
    })?;

    for file in &result.files {
        let dest = dest_dir.join(&file.relative_path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|source| PolyglotError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        std::fs::write(&dest, &file.content)
            .map_err(|source| PolyglotError::Io { path: dest, source })?;
    }

    Ok(config_path)
}
