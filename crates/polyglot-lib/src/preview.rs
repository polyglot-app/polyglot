//! Message variable inspection, sensible default inference, and live preview formatting
//! across all locales in a [`ProjectCatalog`].

use crate::config::{SourceFormat, TargetConfig, TargetFormat};
use crate::diagnostics::{CompilerDiagnostic, Severity};
use crate::ir::{
    InlineExpr, LocaleResource, MarkupKind, Pattern, PatternElement, ProjectCatalog, VariantKey,
    canonical_function_name,
};
use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use indexmap::IndexMap;
use std::collections::{BTreeMap, HashSet};
use unic_langid::LanguageIdentifier;

/// Broad value kind inferred for a message variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableKind {
    /// Free-form text value.
    Text,
    /// Numeric value used for counts, plurals or number formatting.
    Number,
}

/// Metadata and sensible default value inferred for a single message variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageVariableSpec {
    /// Variable name without leading `$`.
    pub name: String,
    /// Inferred value kind for the variable.
    pub kind: VariableKind,
    /// Sensible default sample value for live previews.
    pub default_value: String,
    /// Non-plural selector keys discovered for this variable (e.g. `["male", "female"]`).
    pub variant_hints: Vec<String>,
}

/// Translation state of a locale entry inside a [`MessagePreviewSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewLocaleStatus {
    /// Entry belongs to the project's source locale.
    Source,
    /// Target locale has a non-empty translation that differs from the source (or an approved
    /// identical loan word / cognate).
    Translated,
    /// Source value exactly matches an active Protected Term and the target keeps it verbatim.
    Protected,
    /// Target locale was translated previously, but the source message changed since then.
    Stale,
    /// Target locale entry is empty or identical to the source.
    Untranslated,
    /// Message key is absent in this target locale.
    Missing,
}

/// Snapshot of a single locale's message resource ready for live preview rendering.
#[derive(Debug, Clone)]
pub struct PreviewLocaleEntry {
    /// BCP 47 locale tag.
    pub locale: String,
    /// Whether this entry is the project's source locale.
    pub is_source: bool,
    /// Translation status of the previewed key in this locale.
    pub status: PreviewLocaleStatus,
    /// `true` when this target entry intentionally matches the source text (accepted identical
    /// or matched by an active per-locale Terminology glossary entry).
    pub is_identical: bool,
    /// Parsed [`LocaleResource`] used to evaluate the message.
    pub resource: LocaleResource,
    /// Value-only message body (without `key =`, `.attr =` or comments) for inline editing.
    pub raw_value: Option<String>,
}

/// Complete preview context for a single message key across a project's locales.
#[derive(Debug, Clone)]
pub struct MessagePreviewSnapshot {
    /// Flattened message key (`msg` or `msg.attr`) being previewed.
    pub key: String,
    /// Source syntax format of the project (`.mf2` or `.ftl`).
    pub source_format: SourceFormat,
    /// BCP 47 tag of the project's source locale.
    pub source_locale: String,
    /// `true` when the source message's literal text exactly matches an active Protected Term.
    pub is_protected: bool,
    /// Discovered message variables with inferred kinds and defaults.
    pub variables: Vec<MessageVariableSpec>,
    /// Per-locale preview entries with the source locale first.
    pub locales: Vec<PreviewLocaleEntry>,
}

impl MessagePreviewSnapshot {
    /// Builds a [`BTreeMap`] populated with each discovered variable's sensible default value.
    pub fn default_values(&self) -> BTreeMap<String, String> {
        self.variables
            .iter()
            .map(|spec| (spec.name.clone(), spec.default_value.clone()))
            .collect()
    }

    /// Formats this message for every locale in `self.locales` using `values`.
    pub fn render_all(&self, values: &BTreeMap<String, String>) -> Vec<Option<String>> {
        self.locales
            .iter()
            .map(|entry| {
                if entry.status == PreviewLocaleStatus::Missing {
                    None
                } else {
                    render_message_key(&entry.resource, &self.key, values)
                }
            })
            .collect()
    }

    /// Re-inspects all non-missing locale patterns (source first, then targets) and refreshes
    /// [`Self::variables`] in place.
    pub fn refresh_variables(&mut self) {
        let mut collector = VariableCollector::default();
        for entry in &self.locales {
            if entry.status == PreviewLocaleStatus::Missing {
                continue;
            }
            if let Some(pat) = find_pattern_by_key(&entry.resource, &self.key) {
                collector.visit_pattern(pat, &entry.resource);
            }
        }
        self.variables = collector.into_specs();
    }
}

/// Looks up a flattened summary key (`msg` or `msg.attr`) inside a [`LocaleResource`].
pub fn find_pattern_by_key<'a>(resource: &'a LocaleResource, key: &str) -> Option<&'a Pattern> {
    if let Some(msg) = resource.messages.get(key)
        && let Some(val) = &msg.value
    {
        return Some(val);
    }
    if let Some((msg_id, attr_name)) = key.rsplit_once('.')
        && let Some(msg) = resource.messages.get(msg_id)
        && let Some(attr) = msg.attributes.get(attr_name)
    {
        return Some(attr);
    }
    None
}

/// Builds a [`MessagePreviewSnapshot`] for `key` from a parsed [`ProjectCatalog`].
///
/// Inspects the source locale's message (and any referenced source messages/terms) for variables,
/// infers sensible default values, and collects all configured locales (source first, then targets).
pub fn build_message_preview(
    catalog: &ProjectCatalog,
    key: &str,
) -> Option<MessagePreviewSnapshot> {
    build_message_preview_with_matchers(
        catalog,
        key,
        &crate::status::ProtectedTermMatcher::default(),
        &crate::status::TerminologyIdenticalMatcher::default(),
        &crate::status::ApprovedIdenticalMatcher::default(),
        &crate::status::StaleEntriesMatcher::default(),
    )
}

/// Builds a [`MessagePreviewSnapshot`] for `key` using Protected Term, per-locale Terminology
/// loan-word, per-entry approved-identical and stale matchers so statuses match
/// [`crate::status::compute_project_status_with_matchers`] exactly.
pub fn build_message_preview_with_matchers(
    catalog: &ProjectCatalog,
    key: &str,
    protected: &crate::status::ProtectedTermMatcher,
    terminology_identical: &crate::status::TerminologyIdenticalMatcher,
    approved_identical: &crate::status::ApprovedIdenticalMatcher,
    stale_entries: &crate::status::StaleEntriesMatcher,
) -> Option<MessagePreviewSnapshot> {
    let source_res = catalog.locales.get(&catalog.source_locale)?;
    let source_pattern = find_pattern_by_key(source_res, key)?;
    let source_hash = crate::status::hash_pattern(source_pattern);
    let source_exact_text = crate::status::exact_plain_text(source_pattern);
    let is_protected = source_exact_text
        .as_deref()
        .is_some_and(|t| protected.is_exact_match(t));
    let variables = inspect_pattern_variables(source_pattern, source_res);

    let mut locales = Vec::with_capacity(catalog.locales.len());
    locales.push(PreviewLocaleEntry {
        locale: catalog.source_locale.to_string(),
        is_source: true,
        status: PreviewLocaleStatus::Source,
        is_identical: false,
        raw_value: extract_raw_value_for_key(catalog.source_format, source_res, key),
        resource: source_res.clone(),
    });

    for (loc, res) in &catalog.locales {
        if loc == &catalog.source_locale {
            continue;
        }
        let loc_str = loc.to_string();
        let (status, is_identical) = match find_pattern_by_key(res, key) {
            None => (PreviewLocaleStatus::Missing, false),
            Some(pat) => {
                let is_empty = pat.elements.iter().all(|el| match el {
                    PatternElement::Text(t) => t.trim().is_empty(),
                    _ => false,
                });
                let matches_source = crate::status::hash_pattern(pat) == source_hash;
                let is_approved_identical = approved_identical.matches(&loc_str, key, source_hash)
                    || source_exact_text
                        .as_deref()
                        .is_some_and(|t| terminology_identical.is_exact_match(&loc_str, t));
                let is_stale = stale_entries.contains(&loc_str, key);
                crate::status::classify_target_status(
                    is_empty,
                    matches_source,
                    is_protected,
                    is_approved_identical,
                    is_stale,
                )
            }
        };
        let raw_value = if status == PreviewLocaleStatus::Missing {
            None
        } else {
            extract_raw_value_for_key(catalog.source_format, res, key)
        };
        locales.push(PreviewLocaleEntry {
            locale: loc_str,
            is_source: false,
            status,
            is_identical,
            resource: res.clone(),
            raw_value,
        });
    }

    Some(MessagePreviewSnapshot {
        key: key.to_string(),
        source_format: catalog.source_format,
        source_locale: catalog.source_locale.to_string(),
        is_protected,
        variables,
        locales,
    })
}

fn extract_raw_value_for_key(
    format: SourceFormat,
    res: &LocaleResource,
    key: &str,
) -> Option<String> {
    for path in &res.files {
        let Ok(content) = std::fs::read_to_string(path) else {
            continue;
        };
        let slices = crate::storage::sync::extract_raw_bodies(format, &content);
        if let Some(entry) = slices.messages.get(key)
            && !entry.body.is_empty()
        {
            return Some(entry.body.clone());
        }
        if let Some((msg_id, attr_name)) = key.rsplit_once('.')
            && let Some(entry) = slices.messages.get(msg_id)
            && let Some(attr_val) = entry.attributes.get(attr_name)
        {
            return Some(attr_val.clone());
        }
    }
    find_pattern_by_key(res, key).map(|pat| crate::status::preview_pattern(pat, 4096))
}

/// First most relevant compiler diagnostic (error or warning) for an inline-edited message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewMessageDiagnostic {
    /// Diagnostic severity (`Error` or `Warning`).
    pub severity: Severity,
    /// Machine-readable diagnostic code (e.g. `W001`, `E002`).
    pub code: String,
    /// Human-readable diagnostic message.
    pub message: String,
}

/// Result of running a fast in-memory compiler check on a single edited message value.
#[derive(Debug, Clone)]
pub struct SingleMessageCheckResult {
    /// Parsed single-message [`LocaleResource`], present when parsing produced no errors.
    pub resource: Option<LocaleResource>,
    /// First most relevant diagnostic (errors take precedence over warnings).
    pub diagnostic: Option<PreviewMessageDiagnostic>,
}

impl SingleMessageCheckResult {
    /// Returns `true` if the check produced a blocking compiler error.
    pub fn has_error(&self) -> bool {
        self.diagnostic
            .as_ref()
            .is_some_and(|d| d.severity == Severity::Error)
    }
}

/// Parses a single value-only message body (`raw_value`, without the `key =` prefix) into a
/// [`LocaleResource`] for instant live preview rendering while editing inline.
pub fn parse_single_message_for_preview(
    format: SourceFormat,
    locale: &str,
    key: &str,
    raw_value: &str,
) -> Result<LocaleResource, String> {
    let checked =
        check_single_message_for_preview(format, locale, locale, key, raw_value, None, None, &[]);
    if checked.has_error() {
        return Err(checked
            .diagnostic
            .map(|d| d.message)
            .unwrap_or_else(|| "Syntax error".to_string()));
    }
    checked
        .resource
        .ok_or_else(|| "Failed to parse message".to_string())
}

/// Runs a fast, in-memory compiler check (parsing, locale validation and target emission) on a
/// single value-only message body without writing to disk or compiling the full project.
///
/// Returns the parsed resource (when error-free) and the first most relevant diagnostic
/// (errors take precedence over warnings).
#[allow(clippy::too_many_arguments)]
pub fn check_single_message_for_preview(
    format: SourceFormat,
    source_locale: &str,
    locale: &str,
    key: &str,
    raw_value: &str,
    existing_locale_resource: Option<&LocaleResource>,
    source_locale_resource: Option<&LocaleResource>,
    targets: &[TargetConfig],
) -> SingleMessageCheckResult {
    let trimmed = raw_value.replace("\r\n", "\n");
    let synthetic = build_synthetic_single_entry(format, key, &trimmed);
    let parser = crate::parser::parser_for(format);
    let parsed = parser.parse_file(&synthetic, std::path::Path::new("<inline-editor>"), locale);
    let mut all_diags = parsed.diagnostics;

    if all_diags.iter().any(|d| d.severity == Severity::Error) {
        return SingleMessageCheckResult {
            resource: None,
            diagnostic: pick_most_relevant_diagnostic(&all_diags),
        };
    }

    let lang_id: LanguageIdentifier = locale
        .parse()
        .unwrap_or_else(|_| "en".parse().unwrap_or_default());
    let mut edited_res = LocaleResource::new(lang_id.clone(), format);
    if let Some(existing) = existing_locale_resource {
        edited_res.terms = existing.terms.clone();
    }
    edited_res.messages = parsed.messages;
    for (id, term) in parsed.terms {
        edited_res.terms.insert(id, term);
    }

    all_diags.extend(parser.validate_locale(&lang_id, &edited_res));

    let message_targets: Vec<&TargetConfig> = targets
        .iter()
        .filter(|t| t.format != TargetFormat::Documents)
        .collect();
    if !message_targets.is_empty() && !all_diags.iter().any(|d| d.severity == Severity::Error) {
        collect_single_message_target_diagnostics(
            format,
            source_locale,
            locale,
            key,
            &lang_id,
            &edited_res,
            source_locale_resource,
            &message_targets,
            &mut all_diags,
        );
    }

    let diagnostic = pick_most_relevant_diagnostic(&all_diags);
    let resource = if diagnostic
        .as_ref()
        .is_some_and(|d| d.severity == Severity::Error)
    {
        None
    } else {
        Some(edited_res)
    };
    SingleMessageCheckResult {
        resource,
        diagnostic,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_single_message_target_diagnostics(
    format: SourceFormat,
    source_locale: &str,
    locale: &str,
    key: &str,
    lang_id: &LanguageIdentifier,
    edited_res: &LocaleResource,
    source_locale_resource: Option<&LocaleResource>,
    message_targets: &[&TargetConfig],
    all_diags: &mut Vec<CompilerDiagnostic>,
) {
    let source_lang: LanguageIdentifier = source_locale.parse().unwrap_or_else(|_| lang_id.clone());
    let mut mini_locales = IndexMap::new();
    if source_lang != *lang_id {
        let mut src_mini = LocaleResource::new(source_lang.clone(), format);
        if let Some(src_res) = source_locale_resource {
            let root_id = key.split('.').next().unwrap_or(key);
            if let Some(msg) = src_res.messages.get(root_id) {
                src_mini.messages.insert(root_id.to_string(), msg.clone());
            }
            src_mini.terms = src_res.terms.clone();
        }
        mini_locales.insert(source_lang.clone(), src_mini);
    }
    mini_locales.insert(lang_id.clone(), edited_res.clone());
    let mini_catalog = ProjectCatalog {
        source_format: format,
        source_locale: source_lang,
        locales: mini_locales,
        diagnostics: Vec::new(),
    };
    for target in message_targets {
        let Ok(result) = crate::emitters::compile_target(&mini_catalog, target) else {
            continue;
        };
        all_diags.extend(
            result
                .diagnostics
                .into_iter()
                .filter(|d| d.locale.as_deref().is_none_or(|loc| loc == locale)),
        );
    }
}

fn pick_most_relevant_diagnostic(
    diagnostics: &[CompilerDiagnostic],
) -> Option<PreviewMessageDiagnostic> {
    let chosen = diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .or_else(|| diagnostics.iter().find(|d| d.severity == Severity::Warning))?;
    Some(PreviewMessageDiagnostic {
        severity: chosen.severity,
        code: chosen.code.as_str().to_string(),
        message: chosen.message.clone(),
    })
}

/// Returns all flattened message keys (`msg` and `msg.attr`) in `catalog`'s source locale in
/// source-file definition order.
pub fn ordered_message_keys(catalog: &ProjectCatalog) -> Vec<String> {
    let Some(source_res) = catalog.locales.get(&catalog.source_locale) else {
        return Vec::new();
    };
    let mut keys = Vec::new();
    for (id, msg) in &source_res.messages {
        if msg.value.is_some() {
            keys.push(id.clone());
        }
        for attr in msg.attributes.keys() {
            keys.push(format!("{id}.{attr}"));
        }
    }
    keys
}

/// Returns the previous flattened message key before `current_key` in `catalog`'s source locale,
/// or `None` if `current_key` is the first message (or not found).
pub fn previous_message_key(catalog: &ProjectCatalog, current_key: &str) -> Option<String> {
    let keys = ordered_message_keys(catalog);
    let pos = keys.iter().position(|k| k == current_key)?;
    pos.checked_sub(1).and_then(|prev| keys.get(prev).cloned())
}

/// Returns the next flattened message key after `current_key` in `catalog`'s source locale, or
/// `None` if `current_key` is the last message (or not found).
pub fn next_message_key(catalog: &ProjectCatalog, current_key: &str) -> Option<String> {
    let keys = ordered_message_keys(catalog);
    let pos = keys.iter().position(|k| k == current_key)?;
    keys.get(pos + 1).cloned()
}

fn build_synthetic_single_entry(format: SourceFormat, key: &str, value: &str) -> String {
    let mut out = String::new();
    match format {
        SourceFormat::IcuV2 => {
            out.push_str(key);
            out.push_str(" =");
            append_indented_value(&mut out, value, "    ");
        }
    }
    out.push('\n');
    out
}

fn append_indented_value(out: &mut String, value: &str, indent: &str) {
    if value.contains('\n') {
        out.push('\n');
        for line in value.lines() {
            out.push_str(indent);
            out.push_str(line);
            out.push('\n');
        }
    } else if !value.is_empty() {
        out.push(' ');
        out.push_str(value);
    }
}

#[derive(Default)]
struct VariableCollector {
    seen: IndexMap<String, CollectedVar>,
    visited_refs: HashSet<String>,
}

#[derive(Default)]
struct CollectedVar {
    is_number: bool,
    is_datetime: bool,
    is_time_only: bool,
    variant_hints: Vec<String>,
}

impl VariableCollector {
    fn touch(&mut self, name: &str) -> &mut CollectedVar {
        self.seen.entry(name.to_string()).or_default()
    }

    fn record_variant_keys(&mut self, var_name: &str, keys: &[&VariantKey]) {
        let entry = self.touch(var_name);
        let looks_numeric = keys
            .iter()
            .any(|k| matches!(k, VariantKey::Number(_)) || k.is_cldr_plural_keyword());
        if looks_numeric {
            entry.is_number = true;
            return;
        }
        for key in keys {
            let s = key.as_str();
            if s != "*" && !entry.variant_hints.iter().any(|h| h == s) {
                entry.variant_hints.push(s.to_string());
            }
        }
    }

    fn visit_pattern(&mut self, pattern: &Pattern, resource: &LocaleResource) {
        for el in &pattern.elements {
            self.visit_element(el, resource);
        }
    }

    fn visit_element(&mut self, el: &PatternElement, resource: &LocaleResource) {
        match el {
            PatternElement::Variable(name) => {
                self.touch(name);
            }
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                self.visit_function_call(name, positional, named, resource);
            }
            PatternElement::Select { selector, variants } => {
                self.visit_inline(selector, resource);
                if let Some(var_name) = selector.primary_var_name() {
                    let keys: Vec<&VariantKey> = variants.iter().map(|v| &v.key).collect();
                    self.record_variant_keys(var_name, &keys);
                }
                for v in variants {
                    self.visit_pattern(&v.pattern, resource);
                }
            }
            PatternElement::MultiSelect {
                selectors,
                variants,
            } => {
                for (ix, sel) in selectors.iter().enumerate() {
                    self.visit_inline(sel, resource);
                    if let Some(var_name) = sel.primary_var_name() {
                        let keys: Vec<&VariantKey> =
                            variants.iter().filter_map(|v| v.keys.get(ix)).collect();
                        self.record_variant_keys(var_name, &keys);
                    }
                }
                for v in variants {
                    self.visit_pattern(&v.pattern, resource);
                }
            }
            PatternElement::MessageRef { id, attribute } => {
                self.visit_message_ref(id, attribute.as_deref(), resource);
            }
            PatternElement::TermRef {
                id,
                attribute,
                named_args,
            } => {
                for expr in named_args.values() {
                    self.visit_inline(expr, resource);
                }
                self.visit_term_ref(id, attribute.as_deref(), resource);
            }
            PatternElement::Markup { options, .. } => {
                for expr in options.values() {
                    self.visit_inline(expr, resource);
                }
            }
            PatternElement::Text(_)
            | PatternElement::StringLiteral(_)
            | PatternElement::NumberLiteral(_) => {}
        }
    }

    fn visit_function_call(
        &mut self,
        name: &str,
        positional: &[InlineExpr],
        named: &IndexMap<String, InlineExpr>,
        resource: &LocaleResource,
    ) {
        let canonical = canonical_function_name(name);
        let raw_trimmed = name.strip_prefix(':').unwrap_or(name);
        for arg in positional {
            self.visit_inline(arg, resource);
            let Some(var_name) = arg.primary_var_name() else {
                continue;
            };
            let entry = self.touch(var_name);
            if canonical == "NUMBER" {
                entry.is_number = true;
            } else if canonical == "DATETIME" {
                entry.is_datetime = true;
                entry.is_time_only |= raw_trimmed.eq_ignore_ascii_case("time");
            }
        }
        for expr in named.values() {
            self.visit_inline(expr, resource);
        }
    }

    fn visit_inline(&mut self, expr: &InlineExpr, resource: &LocaleResource) {
        match expr {
            InlineExpr::Variable(name) => {
                self.touch(name);
            }
            InlineExpr::FunctionCall {
                name,
                positional,
                named,
            } => {
                self.visit_function_call(name, positional, named, resource);
            }
            InlineExpr::MessageRef { id, attribute } => {
                self.visit_message_ref(id, attribute.as_deref(), resource);
            }
            InlineExpr::TermRef {
                id,
                attribute,
                named_args,
            } => {
                for arg in named_args.values() {
                    self.visit_inline(arg, resource);
                }
                self.visit_term_ref(id, attribute.as_deref(), resource);
            }
            InlineExpr::StringLiteral(_) | InlineExpr::NumberLiteral(_) => {}
        }
    }

    fn visit_message_ref(&mut self, id: &str, attribute: Option<&str>, resource: &LocaleResource) {
        let visit_key = match attribute {
            Some(attr) => format!("msg:{id}.{attr}"),
            None => format!("msg:{id}"),
        };
        if !self.visited_refs.insert(visit_key.clone()) {
            return;
        }
        if let Some(msg) = resource.messages.get(id) {
            let pat = match attribute {
                Some(attr) => msg.attributes.get(attr),
                None => msg.value.as_ref(),
            };
            if let Some(p) = pat {
                self.visit_pattern(p, resource);
            }
        }
        self.visited_refs.remove(&visit_key);
    }

    fn visit_term_ref(&mut self, id: &str, attribute: Option<&str>, resource: &LocaleResource) {
        let visit_key = match attribute {
            Some(attr) => format!("term:{id}.{attr}"),
            None => format!("term:{id}"),
        };
        if !self.visited_refs.insert(visit_key.clone()) {
            return;
        }
        if let Some(term) = resource.terms.get(id) {
            let pat = match attribute {
                Some(attr) => term.attributes.get(attr),
                None => Some(&term.value),
            };
            if let Some(p) = pat {
                self.visit_pattern(p, resource);
            }
        }
        self.visited_refs.remove(&visit_key);
    }

    fn into_specs(self) -> Vec<MessageVariableSpec> {
        self.seen
            .into_iter()
            .map(|(name, info)| {
                let (kind, default_value) = infer_default_for_variable(&name, &info);
                MessageVariableSpec {
                    name,
                    kind,
                    default_value,
                    variant_hints: info.variant_hints,
                }
            })
            .collect()
    }
}

/// Inspects `pattern` (and any referenced messages/terms in `resource`) and returns all
/// discovered variables in appearance order along with inferred types and sensible defaults.
pub fn inspect_pattern_variables(
    pattern: &Pattern,
    resource: &LocaleResource,
) -> Vec<MessageVariableSpec> {
    let mut collector = VariableCollector::default();
    collector.visit_pattern(pattern, resource);
    collector.into_specs()
}

fn infer_default_for_variable(name: &str, info: &CollectedVar) -> (VariableKind, String) {
    if info.is_number {
        let lower = name.to_ascii_lowercase();
        let default = if lower.contains("percent") || lower.contains("pct") {
            "75"
        } else if lower.contains("year") {
            "2026"
        } else {
            "3"
        };
        return (VariableKind::Number, default.to_string());
    }

    if info.is_time_only {
        return (VariableKind::Text, "14:30".to_string());
    }
    if info.is_datetime {
        return (VariableKind::Text, "2026-01-15".to_string());
    }

    if let Some(first_hint) = info.variant_hints.first() {
        return (VariableKind::Text, first_hint.clone());
    }

    infer_default_from_name(name)
}

fn infer_default_from_name(name: &str) -> (VariableKind, String) {
    let lower = name.to_ascii_lowercase();
    let normalized = lower.replace(['-', '.'], "_");

    if is_numeric_var_name(&normalized) {
        let default = if normalized.contains("percent") || normalized.contains("pct") {
            "75"
        } else if normalized.contains("year") {
            "2026"
        } else {
            "3"
        };
        return (VariableKind::Number, default.to_string());
    }

    let text = match normalized.as_str() {
        "locale" | "lang" | "language" | "source_locale" | "target_locale" => "en-US",
        "name" | "user" | "username" | "author" | "person" | "first_name" => "Alex",
        "project" | "project_name" | "app" | "app_name" | "product" | "workspace" => "Polyglot",
        "target" | "format" | "source_format" | "target_format" => "Fluent",
        "file" | "filename" | "file_name" => "ui.mf2",
        "path" | "file_path" => "locales/en/ui.mf2",
        "dir" | "directory" | "folder" => "locales",
        "ext" | "extension" => "mf2",
        "key" | "id" | "message" | "message_id" => "welcome-title",
        "email" => "alex@example.com",
        "url" | "link" | "href" => "https://example.com",
        "host" | "domain" => "example.com",
        "version" => "1.0.0",
        "date" => "2026-01-15",
        "time" => "14:30",
        "duration" => "1.2s",
        "error" | "err" | "reason" => "Invalid syntax",
        "location" | "loc" => "ui.mf2:12",
        "query" | "search" | "filter" => "hello",
        "default" => "*.mf2",
        "provider" => "OpenAI",
        "model" => "gpt-4o",
        _ => return (VariableKind::Text, format!("Sample {name}")),
    };
    (VariableKind::Text, text.to_string())
}

fn is_numeric_var_name(normalized: &str) -> bool {
    const EXACT: &[&str] = &[
        "n", "count", "num", "number", "total", "amount", "qty", "quantity", "size", "len",
        "length", "index", "idx", "page", "limit", "min", "max", "age", "score", "percent", "pct",
        "progress", "days", "hours", "minutes", "seconds", "items", "files", "errors", "warnings",
        "projects", "targets", "messages", "locales", "shown", "line", "column", "year",
    ];
    if EXACT.contains(&normalized) {
        return true;
    }
    normalized.ends_with("_count")
        || normalized.ends_with("_num")
        || normalized.ends_with("_total")
        || normalized.ends_with("_pct")
        || normalized.ends_with("_percent")
        || normalized.starts_with("num_")
}

/// Evaluates the message identified by `key` in `resource` with the provided variable `values`.
pub fn render_message_key(
    resource: &LocaleResource,
    key: &str,
    values: &BTreeMap<String, String>,
) -> Option<String> {
    let pattern = find_pattern_by_key(resource, key)?;
    let mut visited = HashSet::new();
    visited.insert(format!("msg:{key}"));
    let mut out = String::new();
    eval_pattern(pattern, resource, values, &mut visited, &mut out);
    Some(out)
}

fn eval_pattern(
    pattern: &Pattern,
    resource: &LocaleResource,
    values: &BTreeMap<String, String>,
    visited: &mut HashSet<String>,
    out: &mut String,
) {
    for el in &pattern.elements {
        eval_element(el, resource, values, visited, out);
    }
}

fn eval_element(
    el: &PatternElement,
    resource: &LocaleResource,
    values: &BTreeMap<String, String>,
    visited: &mut HashSet<String>,
    out: &mut String,
) {
    match el {
        PatternElement::Text(t) => out.push_str(t),
        PatternElement::Variable(name) => {
            if let Some(val) = values.get(name) {
                out.push_str(val);
            } else {
                out.push_str(&format!("{{${name}}}"));
            }
        }
        PatternElement::StringLiteral(s) | PatternElement::NumberLiteral(s) => out.push_str(s),
        PatternElement::FunctionCall {
            name, positional, ..
        } => {
            if let Some(first) = positional.first() {
                out.push_str(&eval_inline(first, resource, values, visited));
            } else {
                out.push_str(&format!("{{{name}()}}"));
            }
        }
        PatternElement::MessageRef { id, attribute } => {
            eval_message_ref(id, attribute.as_deref(), resource, values, visited, out);
        }
        PatternElement::TermRef {
            id,
            attribute,
            named_args,
        } => {
            eval_term_ref(
                id,
                attribute.as_deref(),
                named_args,
                resource,
                values,
                visited,
                out,
            );
        }
        PatternElement::Select { selector, variants } => {
            let sel_val = eval_inline(selector, resource, values, visited);
            let plural_cat = plural_category_for(&resource.locale, &sel_val);
            let matched = variants
                .iter()
                .find(|v| variant_key_matches(&v.key, &sel_val, plural_cat.as_deref()))
                .or_else(|| variants.iter().find(|v| v.is_default))
                .or_else(|| variants.first());
            if let Some(variant) = matched {
                eval_pattern(&variant.pattern, resource, values, visited, out);
            }
        }
        PatternElement::MultiSelect {
            selectors,
            variants,
        } => {
            let sel_vals: Vec<(String, Option<String>)> = selectors
                .iter()
                .map(|s| {
                    let v = eval_inline(s, resource, values, visited);
                    let cat = plural_category_for(&resource.locale, &v);
                    (v, cat)
                })
                .collect();
            let matched = variants
                .iter()
                .find(|v| {
                    v.keys.len() == sel_vals.len()
                        && v.keys.iter().zip(sel_vals.iter()).all(|(k, (val, cat))| {
                            k.as_str() == "*" || variant_key_matches(k, val, cat.as_deref())
                        })
                })
                .or_else(|| variants.iter().find(|v| v.is_default))
                .or_else(|| variants.first());
            if let Some(variant) = matched {
                eval_pattern(&variant.pattern, resource, values, visited, out);
            }
        }
        PatternElement::Markup { name, kind, .. } => match kind {
            MarkupKind::Open => out.push_str(&format!("<{name}>")),
            MarkupKind::Standalone => out.push_str(&format!("<{name}/>")),
            MarkupKind::Close => out.push_str(&format!("</{name}>")),
        },
    }
}

fn eval_inline(
    expr: &InlineExpr,
    resource: &LocaleResource,
    values: &BTreeMap<String, String>,
    visited: &mut HashSet<String>,
) -> String {
    match expr {
        InlineExpr::Variable(name) => values
            .get(name)
            .cloned()
            .unwrap_or_else(|| format!("{{${name}}}")),
        InlineExpr::StringLiteral(s) | InlineExpr::NumberLiteral(s) => s.clone(),
        InlineExpr::FunctionCall {
            name, positional, ..
        } => positional
            .first()
            .map(|first| eval_inline(first, resource, values, visited))
            .unwrap_or_else(|| format!("{{{name}()}}")),
        InlineExpr::MessageRef { id, attribute } => {
            let mut buf = String::new();
            eval_message_ref(
                id,
                attribute.as_deref(),
                resource,
                values,
                visited,
                &mut buf,
            );
            buf
        }
        InlineExpr::TermRef {
            id,
            attribute,
            named_args,
        } => {
            let mut buf = String::new();
            eval_term_ref(
                id,
                attribute.as_deref(),
                named_args,
                resource,
                values,
                visited,
                &mut buf,
            );
            buf
        }
    }
}

fn eval_message_ref(
    id: &str,
    attribute: Option<&str>,
    resource: &LocaleResource,
    values: &BTreeMap<String, String>,
    visited: &mut HashSet<String>,
    out: &mut String,
) {
    let visit_key = match attribute {
        Some(attr) => format!("msg:{id}.{attr}"),
        None => format!("msg:{id}"),
    };
    if !visited.insert(visit_key.clone()) {
        out.push_str(&format!("{{{id}}}"));
        return;
    }
    let pat = resource.messages.get(id).and_then(|m| match attribute {
        Some(attr) => m.attributes.get(attr),
        None => m.value.as_ref(),
    });
    if let Some(p) = pat {
        eval_pattern(p, resource, values, visited, out);
    } else {
        out.push_str(&format!("{{{id}}}"));
    }
    visited.remove(&visit_key);
}

fn eval_term_ref(
    id: &str,
    attribute: Option<&str>,
    named_args: &IndexMap<String, InlineExpr>,
    resource: &LocaleResource,
    values: &BTreeMap<String, String>,
    visited: &mut HashSet<String>,
    out: &mut String,
) {
    let visit_key = match attribute {
        Some(attr) => format!("term:{id}.{attr}"),
        None => format!("term:{id}"),
    };
    if !visited.insert(visit_key.clone()) {
        out.push_str(&format!("{{-{id}}}"));
        return;
    }
    let pat = resource.terms.get(id).and_then(|t| match attribute {
        Some(attr) => t.attributes.get(attr),
        None => Some(&t.value),
    });
    if let Some(p) = pat {
        if named_args.is_empty() {
            eval_pattern(p, resource, values, visited, out);
        } else {
            let mut merged = values.clone();
            for (k, expr) in named_args {
                merged.insert(k.clone(), eval_inline(expr, resource, values, visited));
            }
            eval_pattern(p, resource, &merged, visited, out);
        }
    } else {
        out.push_str(&format!("{{-{id}}}"));
    }
    visited.remove(&visit_key);
}

fn variant_key_matches(key: &VariantKey, value: &str, plural_cat: Option<&str>) -> bool {
    let trimmed = value.trim();
    match key {
        VariantKey::Number(num_str) => {
            if num_str == trimmed {
                return true;
            }
            match (num_str.parse::<f64>(), trimmed.parse::<f64>()) {
                (Ok(a), Ok(b)) => (a - b).abs() < f64::EPSILON,
                _ => false,
            }
        }
        VariantKey::Identifier(ident) => {
            if ident == trimmed {
                return true;
            }
            plural_cat.is_some_and(|cat| ident == cat)
        }
    }
}

/// Computes the CLDR cardinal plural category (`zero`, `one`, `two`, `few`, `many`, `other`)
/// for `locale` and numeric string `raw` using `fluent-bundle`.
fn plural_category_for(locale: &LanguageIdentifier, raw: &str) -> Option<String> {
    let number: f64 = raw.trim().parse().ok()?;
    let ftl = "p = { $n ->\n    [zero] zero\n    [one] one\n    [two] two\n    [few] few\n    [many] many\n   *[other] other\n}\n";
    let resource = FluentResource::try_new(ftl.to_string()).ok()?;
    let mut bundle = FluentBundle::new_concurrent(vec![locale.clone()]);
    bundle.set_use_isolating(false);
    bundle.add_resource(resource).ok()?;
    let msg = bundle.get_message("p")?;
    let pattern = msg.value()?;
    let mut args = FluentArgs::new();
    args.set("n", FluentValue::from(number));
    let mut errors = Vec::new();
    let out = bundle.format_pattern(pattern, Some(&args), &mut errors);
    Some(out.into_owned())
}
