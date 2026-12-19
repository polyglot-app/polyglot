//! Message variable inspection, sensible default inference, and live preview formatting
//! across all locales in a [`ProjectCatalog`].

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
    /// Target locale has a non-empty translation that differs from the source.
    Translated,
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
    /// Parsed [`LocaleResource`] used to evaluate the message.
    pub resource: LocaleResource,
}

/// Complete preview context for a single message key across a project's locales.
#[derive(Debug, Clone)]
pub struct MessagePreviewSnapshot {
    /// Flattened message key (`msg` or `msg.attr`) being previewed.
    pub key: String,
    /// BCP 47 tag of the project's source locale.
    pub source_locale: String,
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
    let source_res = catalog.locales.get(&catalog.source_locale)?;
    let source_pattern = find_pattern_by_key(source_res, key)?;
    let source_hash = crate::status::hash_pattern(source_pattern);
    let variables = inspect_pattern_variables(source_pattern, source_res);

    let mut locales = Vec::with_capacity(catalog.locales.len());
    locales.push(PreviewLocaleEntry {
        locale: catalog.source_locale.to_string(),
        is_source: true,
        status: PreviewLocaleStatus::Source,
        resource: source_res.clone(),
    });

    for (loc, res) in &catalog.locales {
        if loc == &catalog.source_locale {
            continue;
        }
        let status = match find_pattern_by_key(res, key) {
            None => PreviewLocaleStatus::Missing,
            Some(pat) => {
                let is_empty = pat.elements.iter().all(|el| match el {
                    PatternElement::Text(t) => t.trim().is_empty(),
                    _ => false,
                });
                if is_empty || crate::status::hash_pattern(pat) == source_hash {
                    PreviewLocaleStatus::Untranslated
                } else {
                    PreviewLocaleStatus::Translated
                }
            }
        };
        locales.push(PreviewLocaleEntry {
            locale: loc.to_string(),
            is_source: false,
            status,
            resource: res.clone(),
        });
    }

    Some(MessagePreviewSnapshot {
        key: key.to_string(),
        source_locale: catalog.source_locale.to_string(),
        variables,
        locales,
    })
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
}

/// Inspects `pattern` (and any referenced messages/terms in `resource`) and returns all
/// discovered variables in appearance order along with inferred types and sensible defaults.
pub fn inspect_pattern_variables(
    pattern: &Pattern,
    resource: &LocaleResource,
) -> Vec<MessageVariableSpec> {
    let mut collector = VariableCollector::default();
    collector.visit_pattern(pattern, resource);

    collector
        .seen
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::build_catalog_from_sources;
    use crate::config::{PolyglotConfig, ProjectConfig, SourceFormat};
    use std::path::PathBuf;

    fn test_config(format: SourceFormat) -> PolyglotConfig {
        PolyglotConfig {
            version: 1,
            project: ProjectConfig {
                name: "preview-test".to_string(),
                source_format: format,
                source_locale: "en".to_string(),
                locales: vec!["en".to_string(), "fr".to_string(), "de".to_string()],
                source_dir: PathBuf::from("locales"),
                glossaries_dir: None,
                include: Vec::new(),
                strict: false,
            },
            targets: Vec::new(),
        }
    }

    #[test]
    fn inspects_mf2_plural_and_text_variables_with_sensible_defaults() {
        let cfg = test_config(SourceFormat::IcuV2);
        let mut raw = BTreeMap::new();
        raw.insert(
            "en".to_string(),
            vec![(
                PathBuf::from("en/ui.mf2"),
                r#"
greeting = Hello, {$user}!
warnings =
    .input {$count :number}
    .match $count
    one {{{$count :number} warning for {$project}}}
    *   {{{$count :number} warnings for {$project}}}
"#
                .to_string(),
            )],
        );
        raw.insert(
            "fr".to_string(),
            vec![(
                PathBuf::from("fr/ui.mf2"),
                r#"
greeting = Bonjour, {$user} !
warnings =
    .input {$count :number}
    .match $count
    one {{{$count :number} avertissement pour {$project}}}
    *   {{{$count :number} avertissements pour {$project}}}
"#
                .to_string(),
            )],
        );
        let catalog = build_catalog_from_sources(&cfg, &raw).ok();
        assert!(catalog.is_some());
        let Some(catalog) = catalog else { return };

        let preview = build_message_preview(&catalog, "warnings");
        assert!(preview.is_some());
        let Some(preview) = preview else { return };

        assert_eq!(preview.variables.len(), 2);
        assert_eq!(preview.variables[0].name, "count");
        assert_eq!(preview.variables[0].kind, VariableKind::Number);
        assert_eq!(preview.variables[0].default_value, "3");
        assert_eq!(preview.variables[1].name, "project");
        assert_eq!(preview.variables[1].kind, VariableKind::Text);
        assert_eq!(preview.variables[1].default_value, "Polyglot");

        let defaults = preview.default_values();
        let rendered = preview.render_all(&defaults);
        assert_eq!(rendered.len(), 3);
        assert_eq!(rendered[0].as_deref(), Some("3 warnings for Polyglot"));
        assert_eq!(
            rendered[1].as_deref(),
            Some("3 avertissements pour Polyglot")
        );
        assert_eq!(rendered[2], None); // missing in de

        // Switch count to 1 and verify singular plural branch triggers.
        let mut singular = defaults;
        singular.insert("count".to_string(), "1".to_string());
        let rendered_one = preview.render_all(&singular);
        assert_eq!(rendered_one[0].as_deref(), Some("1 warning for Polyglot"));
        assert_eq!(
            rendered_one[1].as_deref(),
            Some("1 avertissement pour Polyglot")
        );
    }

    #[test]
    fn inspects_fluent_select_variant_hints_and_attributes() {
        let cfg = test_config(SourceFormat::Fluent);
        let mut raw = BTreeMap::new();
        raw.insert(
            "en".to_string(),
            vec![(
                PathBuf::from("en/app.ftl"),
                r#"
-brand = Polyglot
welcome = { $role ->
    [admin] Welcome administrator { $name } to { -brand }
   *[member] Welcome { $name } to { -brand }
}
    .tooltip = Open { -brand } as { $name }
"#
                .to_string(),
            )],
        );
        let catalog = build_catalog_from_sources(&cfg, &raw).ok();
        assert!(catalog.is_some());
        let Some(catalog) = catalog else { return };

        let preview = build_message_preview(&catalog, "welcome");
        assert!(preview.is_some());
        let Some(preview) = preview else { return };

        assert_eq!(preview.variables.len(), 2);
        assert_eq!(preview.variables[0].name, "role");
        assert_eq!(preview.variables[0].default_value, "admin");
        assert_eq!(preview.variables[0].variant_hints, vec!["admin", "member"]);
        assert_eq!(preview.variables[1].name, "name");
        assert_eq!(preview.variables[1].default_value, "Alex");

        let defaults = preview.default_values();
        let rendered = preview.render_all(&defaults);
        assert_eq!(
            rendered[0].as_deref(),
            Some("Welcome administrator Alex to Polyglot")
        );

        let attr_preview = build_message_preview(&catalog, "welcome.tooltip");
        assert!(attr_preview.is_some());
        let Some(attr_preview) = attr_preview else {
            return;
        };
        let attr_rendered = attr_preview.render_all(&attr_preview.default_values());
        assert_eq!(attr_rendered[0].as_deref(), Some("Open Polyglot as Alex"));
    }
}
