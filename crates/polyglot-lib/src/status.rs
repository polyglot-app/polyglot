//! Project-wide localization status summary with deterministic canonical value hashing.
//!
//! Computed during compilation directly from the parsed [`ProjectCatalog`] so both the CLI
//! and GUI have an always-up-to-date summary of translated, untranslated (source-identical or
//! empty), missing, duplicate, and extraneous target-only keys along with source/target spans.

use crate::config::PlainTextFormat;
use crate::ir::{
    DuplicateKeyOccurrence, InlineExpr, LocaleResource, MarkupKind, MatchVariant, Pattern,
    PatternElement, ProjectCatalog, SelectVariant, SpanInfo,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Fast in-memory exact matcher for active Protected Terms (Do-Not-Translate).
///
/// Built once from a project's active `GlossaryKind::Protected` glossaries and queried in `O(1)`
/// per source message during status calculation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProtectedTermMatcher {
    exact_sensitive: HashSet<String>,
    exact_insensitive: HashSet<String>,
}

impl ProtectedTermMatcher {
    /// Creates an empty [`ProtectedTermMatcher`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a protected term into the matcher, honoring its `case_sensitive` flag.
    pub fn insert(&mut self, term: &str, case_sensitive: bool) {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            return;
        }
        if case_sensitive {
            self.exact_sensitive.insert(trimmed.to_string());
        } else {
            self.exact_insensitive.insert(trimmed.to_lowercase());
        }
    }

    /// Returns `true` if no protected terms have been registered.
    pub fn is_empty(&self) -> bool {
        self.exact_sensitive.is_empty() && self.exact_insensitive.is_empty()
    }

    /// Returns all registered protected terms (both case-sensitive and case-insensitive).
    pub fn all_terms(&self) -> Vec<String> {
        let mut terms =
            Vec::with_capacity(self.exact_sensitive.len() + self.exact_insensitive.len());
        terms.extend(self.exact_sensitive.iter().cloned());
        terms.extend(self.exact_insensitive.iter().cloned());
        terms
    }

    /// Returns `true` if `text` (after trimming outer whitespace) exactly matches any protected term.
    pub fn is_exact_match(&self, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return false;
        }
        if self.exact_sensitive.contains(trimmed) {
            return true;
        }
        !self.exact_insensitive.is_empty()
            && self.exact_insensitive.contains(&trimmed.to_lowercase())
    }
}

/// Fast in-memory exact matcher for per-locale identical Terminology glossary entries
/// (e.g. loan words/cognates like English `"Services"` → French `"Services"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminologyIdenticalMatcher {
    exact_sensitive: HashSet<(String, String)>,
    exact_insensitive: HashSet<(String, String)>,
}

impl TerminologyIdenticalMatcher {
    /// Creates an empty [`TerminologyIdenticalMatcher`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a source term that is approved to remain identical in `locale`.
    pub fn insert(&mut self, locale: &str, term: &str, case_sensitive: bool) {
        let loc = locale.trim().to_ascii_lowercase();
        let trimmed = term.trim();
        if loc.is_empty() || trimmed.is_empty() {
            return;
        }
        if case_sensitive {
            self.exact_sensitive.insert((loc, trimmed.to_string()));
        } else {
            self.exact_insensitive.insert((loc, trimmed.to_lowercase()));
        }
    }

    /// Returns `true` if no identical terminology entries have been registered.
    pub fn is_empty(&self) -> bool {
        self.exact_sensitive.is_empty() && self.exact_insensitive.is_empty()
    }

    /// Merges all entries from `other` into `self`.
    pub fn extend(&mut self, other: Self) {
        self.exact_sensitive.extend(other.exact_sensitive);
        self.exact_insensitive.extend(other.exact_insensitive);
    }

    /// Returns `true` if `text` is approved to remain identical to source in `locale`.
    pub fn is_exact_match(&self, locale: &str, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() || self.is_empty() {
            return false;
        }
        let loc = locale.trim().to_ascii_lowercase();
        if self
            .exact_sensitive
            .contains(&(loc.clone(), trimmed.to_string()))
        {
            return true;
        }
        !self.exact_insensitive.is_empty()
            && self
                .exact_insensitive
                .contains(&(loc, trimmed.to_lowercase()))
    }
}

/// Fast in-memory matcher for per-entry, per-locale approved-identical translations
/// bound to the source entry's canonical semantic hash.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovedIdenticalMatcher {
    entries: HashMap<(String, String), u64>,
}

impl ApprovedIdenticalMatcher {
    /// Creates an empty [`ApprovedIdenticalMatcher`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Wraps a `(locale_lowercase, entry_key) -> source_hash` map loaded from storage.
    pub fn from_map(entries: HashMap<(String, String), u64>) -> Self {
        Self { entries }
    }

    /// Registers an approved-identical entry for `(locale, key)` bound to `source_hash`.
    pub fn insert(&mut self, locale: &str, key: &str, source_hash: u64) {
        self.entries.insert(
            (locale.trim().to_ascii_lowercase(), key.to_string()),
            source_hash,
        );
    }

    /// Returns `true` if no approved-identical entries have been registered.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if `(locale, key)` is approved-identical for `source_hash`.
    pub fn matches(&self, locale: &str, key: &str, source_hash: u64) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let loc = locale.trim().to_ascii_lowercase();
        if self.entries.get(&(loc.clone(), key.to_string())) == Some(&source_hash) {
            return true;
        }
        if let Some((base_key, _)) = key.split_once('.') {
            return self.entries.get(&(loc, base_key.to_string())) == Some(&source_hash);
        }
        false
    }
}

/// Fast in-memory `O(1)` matcher for target entries currently marked `'stale'` in SQLite
/// `translation_state` because the source message changed after translation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaleEntriesMatcher {
    entries: HashSet<(String, String)>,
}

impl StaleEntriesMatcher {
    /// Creates an empty [`StaleEntriesMatcher`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Wraps a `(locale_lowercase, entry_key)` set loaded from SQLite `translation_state`.
    pub fn from_set(entries: HashSet<(String, String)>) -> Self {
        Self { entries }
    }

    /// Registers `(locale, key)` as stale (needs update).
    pub fn insert(&mut self, locale: &str, key: &str) {
        self.entries
            .insert((locale.trim().to_ascii_lowercase(), key.to_string()));
    }

    /// Returns `true` if no stale entries have been registered.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if `(locale, key)` is marked stale (needs update).
    pub fn contains(&self, locale: &str, key: &str) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let loc = locale.trim().to_ascii_lowercase();
        if self.entries.contains(&(loc.clone(), key.to_string())) {
            return true;
        }
        if let Some((base_key, _)) = key.split_once('.') {
            return self.entries.contains(&(loc, base_key.to_string()));
        }
        false
    }
}

/// Translation state for a single source key within one target locale.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LocaleItemState {
    /// Key exists in target locale with a non-empty translated value (or an explicitly approved
    /// identical loan word / cognate).
    Translated {
        /// Canonical 64-bit hash of the target pattern.
        hash: u64,
        /// Source span of the target entry.
        span: SpanInfo,
        /// `true` when the target text intentionally matches the source text (approved identical
        /// or matched by an active per-locale Terminology glossary entry).
        #[serde(default)]
        identical: bool,
    },
    /// Key's source value exactly matches an active Protected Term and the target keeps it verbatim.
    Protected {
        /// Canonical 64-bit hash of the target pattern.
        hash: u64,
        /// Source span of the target entry.
        span: SpanInfo,
    },
    /// Key exists in target locale, but the source message changed since it was last translated.
    Stale {
        /// Canonical 64-bit hash of the target pattern.
        hash: u64,
        /// Source span of the target entry.
        span: SpanInfo,
    },
    /// Key exists in target locale, but its value is empty or hashes equal to the source value.
    Untranslated {
        /// Canonical 64-bit hash of the target pattern.
        hash: u64,
        /// Source span of the target entry.
        span: SpanInfo,
    },
    /// Key exists in source locale but is absent in this target locale.
    Missing,
}

impl LocaleItemState {
    /// Returns the target locale source span if this key exists in the target locale.
    pub fn span(&self) -> Option<&SpanInfo> {
        match self {
            Self::Translated { span, .. }
            | Self::Protected { span, .. }
            | Self::Stale { span, .. }
            | Self::Untranslated { span, .. } => Some(span),
            Self::Missing => None,
        }
    }

    /// Returns `true` if this state is [`LocaleItemState::Translated`].
    pub fn is_translated(&self) -> bool {
        matches!(self, Self::Translated { .. })
    }

    /// Returns `true` if this state is an approved-identical [`LocaleItemState::Translated`].
    pub fn is_identical(&self) -> bool {
        matches!(
            self,
            Self::Translated {
                identical: true,
                ..
            }
        )
    }

    /// Returns `true` if this state is [`LocaleItemState::Protected`].
    pub fn is_protected(&self) -> bool {
        matches!(self, Self::Protected { .. })
    }

    /// Returns `true` if this state is [`LocaleItemState::Stale`].
    pub fn is_stale(&self) -> bool {
        matches!(self, Self::Stale { .. })
    }

    /// Returns `true` if this state is [`LocaleItemState::Untranslated`].
    pub fn is_untranslated(&self) -> bool {
        matches!(self, Self::Untranslated { .. })
    }

    /// Returns `true` if this state is [`LocaleItemState::Missing`].
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }
}

/// Per-locale status for one source message key, including any duplicate occurrences in that locale.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocaleItemStatus {
    /// Translation state for this key in the locale.
    pub state: LocaleItemState,
    /// Single-line preview of the target locale value, if present in that locale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// Additional duplicate spans recorded for this key in this locale (empty when unique).
    pub duplicates: Vec<SpanInfo>,
}

/// Status entry for a single translatable key defined in the source locale.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MessageStatusEntry {
    /// Flattened message key (`msg` or `msg.attr`).
    pub key: String,
    /// Single-line preview of the source locale value.
    pub source_preview: String,
    /// Canonical 64-bit hash of the source locale pattern.
    pub source_hash: u64,
    /// Source span where the key is defined in the source locale.
    pub source_span: SpanInfo,
    /// True when the source message's literal text exactly matches an active Protected Term.
    #[serde(default)]
    pub is_protected: bool,
    /// Additional duplicate spans recorded for this key in the source locale (empty when unique).
    pub source_duplicates: Vec<SpanInfo>,
    /// Per-target-locale status in configured project locale order.
    pub locales: IndexMap<String, LocaleItemStatus>,
}

impl MessageStatusEntry {
    /// Returns the number of target locales missing this key.
    pub fn missing_count(&self) -> usize {
        self.locales
            .values()
            .filter(|s| s.state.is_missing())
            .count()
    }

    /// Returns the number of target locales where this key is untranslated.
    pub fn untranslated_count(&self) -> usize {
        self.locales
            .values()
            .filter(|s| s.state.is_untranslated())
            .count()
    }

    /// Returns the number of target locales where this key is marked stale (needs update).
    pub fn stale_count(&self) -> usize {
        self.locales.values().filter(|s| s.state.is_stale()).count()
    }

    /// Returns the number of target locales where this key is marked protected.
    pub fn protected_count(&self) -> usize {
        self.locales
            .values()
            .filter(|s| s.state.is_protected())
            .count()
    }

    /// Returns the total number of duplicate occurrences across source and target locales.
    pub fn duplicate_count(&self) -> usize {
        self.source_duplicates.len()
            + self
                .locales
                .values()
                .map(|s| s.duplicates.len())
                .sum::<usize>()
    }

    /// Returns `true` if this key has any missing, untranslated, stale or duplicate occurrences.
    pub fn has_issues(&self) -> bool {
        self.missing_count() > 0
            || self.untranslated_count() > 0
            || self.stale_count() > 0
            || self.duplicate_count() > 0
    }
}

/// Extraneous key present in a target locale but missing from the source locale.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtraKeyEntry {
    /// Flattened message key (`msg` or `msg.attr`).
    pub key: String,
    /// Target locale tag containing the extra key.
    pub locale: String,
    /// Single-line preview of the extraneous entry's value.
    pub preview: String,
    /// Canonical 64-bit hash of the extraneous entry's pattern.
    pub hash: u64,
    /// Source span of the extraneous entry.
    pub span: SpanInfo,
}

/// Aggregated statistics and issue lists for one locale in the project.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocaleStatusSummary {
    /// BCP 47 locale tag.
    pub locale: String,
    /// Whether this locale is the project's source locale.
    pub is_source: bool,
    /// Total number of translatable keys in the source locale.
    pub total_source_keys: usize,
    /// Number of source keys translated in this locale.
    pub translated_count: usize,
    /// Number of source keys kept verbatim as protected terms in this locale.
    #[serde(default)]
    pub protected_count: usize,
    /// Number of source keys present but untranslated in this locale.
    pub untranslated_count: usize,
    /// Number of source keys whose source text changed since translation (needs update).
    #[serde(default)]
    pub stale_count: usize,
    /// Number of source keys missing from this locale.
    pub missing_count: usize,
    /// Number of duplicate key occurrences in this locale.
    pub duplicate_count: usize,
    /// Number of extraneous target-only keys in this locale.
    pub extra_count: usize,
    /// Keys missing from this locale.
    pub missing_keys: Vec<String>,
    /// Keys present in this locale that are empty or identical to the source.
    pub untranslated_keys: Vec<String>,
    /// Keys whose source text changed since translation (needs update).
    #[serde(default)]
    pub stale_keys: Vec<String>,
    /// Duplicate key occurrences recorded in this locale.
    pub duplicate_keys: Vec<DuplicateKeyOccurrence>,
    /// Extraneous target-only keys present in this locale.
    pub extra_keys: Vec<ExtraKeyEntry>,
}

impl LocaleStatusSummary {
    /// Percentage of source keys translated (or kept verbatim as protected terms) in this locale (`0..=100`).
    pub fn completion_percent(&self) -> u8 {
        if self.total_source_keys == 0 {
            return 100;
        }
        (((self.translated_count + self.protected_count) * 100) / self.total_source_keys).min(100)
            as u8
    }
}

/// Complete, serializable project-wide translation status snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectStatusSummary {
    /// BCP 47 tag of the project's source locale.
    pub source_locale: String,
    /// Configured target locale tags in project order.
    pub target_locales: Vec<String>,
    /// Total number of translatable keys in the source locale.
    pub total_messages: usize,
    /// Total translated entries across all target locales.
    pub total_translated: usize,
    /// Total protected-term entries across all target locales.
    #[serde(default)]
    pub total_protected: usize,
    /// Total missing key entries across all target locales.
    pub total_missing_keys: usize,
    /// Total untranslated entries across all target locales.
    pub total_untranslated: usize,
    /// Total stale (needs update) entries across all target locales.
    #[serde(default)]
    pub total_stale: usize,
    /// Total duplicate key occurrences across all locales.
    pub total_duplicate_keys: usize,
    /// Total extraneous target-only keys across all target locales.
    pub total_extra_keys: usize,
    /// Per-locale status summaries with the source locale first.
    pub locales: Vec<LocaleStatusSummary>,
    /// Per-key status rows in source catalog order.
    pub items: Vec<MessageStatusEntry>,
    /// All extraneous target-only keys across all target locales.
    pub extra_items: Vec<ExtraKeyEntry>,
    /// All duplicate key occurrences across source and target locales.
    pub duplicates: Vec<DuplicateKeyOccurrence>,
    /// Separate translation status summary for localized plain-text documents.
    #[serde(default)]
    pub documents: ProjectDocumentsStatusSummary,
}

/// Translation state for a single plain-text document within a locale.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DocumentItemState {
    /// Document exists in target locale and differs from the source-locale document.
    Translated,
    /// Document exists in target locale but is empty or identical to the source-locale document.
    Untranslated,
    /// Document was previously translated, but the source-locale document changed since then.
    Stale,
    /// Document exists in source locale but is missing from this target locale.
    Missing,
    /// Document exists in this target locale but not in the source locale.
    Extra,
}

/// Persisted per-document translation tracking row loaded from SQLite `document_state`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredDocumentState {
    /// Persisted state (`"untranslated"`, `"draft"`, `"translated"`, `"stale"`, `"needs_review"`, `"approved"`).
    pub state: String,
    /// Origin of the last translation update (`human`, `ai`, `import`, `seed`).
    pub origin: crate::storage::TranslationOrigin,
    /// LF-normalized FNV-1a hash of the source-locale document when last translated.
    pub source_hash_at_translation: Option<i64>,
    /// LF-normalized FNV-1a hash of the target-locale document at the last recorded update.
    pub target_hash: Option<i64>,
    /// Unix epoch milliseconds when this target document was last translated or updated.
    pub updated_at: i64,
}

/// Per-document status entry inside a [`LocaleDocumentStatusSummary`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentItemStatus {
    /// Forward-slash relative path inside the locale directory (e.g. `"prompts/system.md"`).
    pub rel_path: String,
    /// Plain-text format of the document.
    pub format: PlainTextFormat,
    /// Translation state relative to the source locale.
    pub state: DocumentItemState,
    /// Unix epoch milliseconds when this document was last translated or updated, if tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<i64>,
    /// Origin of the last translation update (`human`, `ai`, `import`, `seed`), if tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<crate::storage::TranslationOrigin>,
}

/// Per-locale plain-text document translation statistics.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocaleDocumentStatusSummary {
    /// BCP 47 locale tag.
    pub locale: String,
    /// Whether this locale is the project's source locale.
    pub is_source: bool,
    /// Number of source documents in the project.
    pub total_source_documents: usize,
    /// Number of source documents translated in this locale.
    pub translated_count: usize,
    /// Number of source documents present but untranslated in this locale.
    pub untranslated_count: usize,
    /// Number of source documents whose source changed since the last translation.
    #[serde(default)]
    pub stale_count: usize,
    /// Number of source documents missing from this locale.
    pub missing_count: usize,
    /// Number of extraneous target-only documents in this locale.
    pub extra_count: usize,
    /// Per-document status entries in deterministic path order.
    pub items: Vec<DocumentItemStatus>,
}

impl LocaleDocumentStatusSummary {
    /// Percentage of source documents translated in this locale (`0..=100`).
    pub fn completion_percent(&self) -> u8 {
        if self.total_source_documents == 0 {
            return 100;
        }
        ((self.translated_count * 100) / self.total_source_documents).min(100) as u8
    }
}

/// Project-wide translation status summary for localized plain-text documents.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectDocumentsStatusSummary {
    /// BCP 47 tag of the project's source locale.
    pub source_locale: String,
    /// Total number of plain-text documents in the source locale.
    pub total_source_documents: usize,
    /// Per-locale document status summaries with the source locale first.
    pub locales: Vec<LocaleDocumentStatusSummary>,
}

fn classify_target_document_state(
    target_content: Option<&str>,
    src_hash: Option<u64>,
    stored: Option<&StoredDocumentState>,
) -> DocumentItemState {
    let Some(content) = target_content else {
        return DocumentItemState::Missing;
    };
    let norm = content.replace("\r\n", "\n");
    let trimmed = norm.trim();
    let tgt_hash = fnv1a_hash_str(trimmed);
    if trimmed.is_empty() || Some(tgt_hash) == src_hash {
        return DocumentItemState::Untranslated;
    }
    if let Some(st) = stored {
        let src_i64 = src_hash.map(|h| h as i64);
        let tgt_i64 = Some(tgt_hash as i64);
        if st.state == "stale"
            || (st.target_hash == tgt_i64 && st.source_hash_at_translation != src_i64)
        {
            return DocumentItemState::Stale;
        }
    }
    DocumentItemState::Translated
}

/// Computes per-locale translation status for plain-text documents in `catalog`.
pub fn compute_documents_status(catalog: &ProjectCatalog) -> ProjectDocumentsStatusSummary {
    compute_documents_status_with_states(catalog, &HashMap::new())
}

/// Computes per-locale translation status for plain-text documents in `catalog`, overlaying
/// persisted [`StoredDocumentState`] rows keyed by `(locale, rel_path)` to surface `Stale`
/// documents, `updated_at` timestamps and `origin` provenance.
pub fn compute_documents_status_with_states(
    catalog: &ProjectCatalog,
    stored_states: &HashMap<(String, String), StoredDocumentState>,
) -> ProjectDocumentsStatusSummary {
    let source_locale_str = catalog.source_locale.to_string();
    let source_docs = catalog
        .locales
        .get(&catalog.source_locale)
        .map(|r| &r.documents);
    let total_source_documents = source_docs.map_or(0, IndexMap::len);

    let mut source_hashes: HashMap<&str, (u64, PlainTextFormat)> = HashMap::new();
    if let Some(docs) = source_docs {
        for (rel, doc) in docs {
            let norm = doc.content.replace("\r\n", "\n");
            source_hashes.insert(rel.as_str(), (fnv1a_hash_str(norm.trim()), doc.format));
        }
    }

    let mut locales = Vec::with_capacity(catalog.locales.len());
    for (loc, res) in &catalog.locales {
        let loc_str = loc.to_string();
        let is_source = loc == &catalog.source_locale;
        let mut translated_count = 0usize;
        let mut untranslated_count = 0usize;
        let mut stale_count = 0usize;
        let mut missing_count = 0usize;
        let mut extra_count = 0usize;
        let mut items = Vec::new();

        if is_source {
            for (rel, doc) in &res.documents {
                translated_count += 1;
                let stored = stored_states.get(&(loc_str.clone(), rel.clone()));
                items.push(DocumentItemStatus {
                    rel_path: rel.clone(),
                    format: doc.format,
                    state: DocumentItemState::Translated,
                    updated_at: stored.map(|s| s.updated_at),
                    origin: stored.map(|s| s.origin),
                });
            }
        } else {
            for (rel, src_doc) in source_docs.into_iter().flatten() {
                let src_hash = source_hashes.get(rel.as_str()).map(|(h, _)| *h);
                let stored = stored_states.get(&(loc_str.clone(), rel.clone()));
                let state = classify_target_document_state(
                    res.documents.get(rel).map(|d| d.content.as_str()),
                    src_hash,
                    stored,
                );
                match state {
                    DocumentItemState::Missing => missing_count += 1,
                    DocumentItemState::Untranslated => untranslated_count += 1,
                    DocumentItemState::Stale => stale_count += 1,
                    DocumentItemState::Translated => translated_count += 1,
                    DocumentItemState::Extra => extra_count += 1,
                }
                items.push(DocumentItemStatus {
                    rel_path: rel.clone(),
                    format: src_doc.format,
                    state,
                    updated_at: stored.map(|s| s.updated_at),
                    origin: stored.map(|s| s.origin),
                });
            }
            for (rel, doc) in &res.documents {
                if !source_hashes.contains_key(rel.as_str()) {
                    extra_count += 1;
                    let stored = stored_states.get(&(loc_str.clone(), rel.clone()));
                    items.push(DocumentItemStatus {
                        rel_path: rel.clone(),
                        format: doc.format,
                        state: DocumentItemState::Extra,
                        updated_at: stored.map(|s| s.updated_at),
                        origin: stored.map(|s| s.origin),
                    });
                }
            }
        }

        locales.push(LocaleDocumentStatusSummary {
            locale: loc_str,
            is_source,
            total_source_documents,
            translated_count,
            untranslated_count,
            stale_count,
            missing_count,
            extra_count,
            items,
        });
    }

    locales.sort_by_key(|l| !l.is_source);
    ProjectDocumentsStatusSummary {
        source_locale: source_locale_str,
        total_source_documents,
        locales,
    }
}

fn fnv1a_hash_str(s: &str) -> u64 {
    let mut hash = FNV1A_OFFSET_BASIS;
    for b in s.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(FNV1A_PRIME);
    }
    hash
}

/// Counts existing target locale entries for exact-match protected messages that currently differ
/// from the source text (excluding `Missing` and already-`Protected` entries).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EnforceableProtectedStats {
    /// Number of target locale translations that differ from their protected source text.
    pub translations: usize,
    /// Number of distinct protected messages with at least one differing translation.
    pub messages: usize,
    /// Number of distinct target locales containing differing protected translations.
    pub locales: usize,
}

impl EnforceableProtectedStats {
    /// Returns `true` if there are no differing protected translations.
    pub fn is_empty(self) -> bool {
        self.translations == 0
    }
}

/// Aggregates [`EnforceableProtectedStats`] across one or more [`ProjectStatusSummary`] values,
/// deduplicating locale tags across projects.
pub fn enforceable_protected_stats_for_summaries<'a>(
    summaries: impl IntoIterator<Item = &'a ProjectStatusSummary>,
) -> EnforceableProtectedStats {
    let mut translations = 0usize;
    let mut messages = 0usize;
    let mut locales: HashSet<&'a str> = HashSet::new();

    for summary in summaries {
        for item in &summary.items {
            if !item.is_protected {
                continue;
            }
            let mut msg_has_enforceable = false;
            for (loc, status) in &item.locales {
                if !status.state.is_missing() && !status.state.is_protected() {
                    translations += 1;
                    msg_has_enforceable = true;
                    locales.insert(loc.as_str());
                }
            }
            if msg_has_enforceable {
                messages += 1;
            }
        }
    }

    EnforceableProtectedStats {
        translations,
        messages,
        locales: locales.len(),
    }
}

/// Counts how many target locale keys are missing from or extraneous relative to the source locale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncKeysStats {
    /// Total number of missing target locale keys.
    pub missing_keys: usize,
    /// Total number of extraneous target-only keys.
    pub extra_keys: usize,
    /// Number of distinct target locales with missing or extra keys.
    pub locales: usize,
}

impl SyncKeysStats {
    /// Returns the total number of missing and extra keys.
    pub fn total_changes(self) -> usize {
        self.missing_keys + self.extra_keys
    }

    /// Returns `true` if there are no missing or extra keys.
    pub fn is_empty(self) -> bool {
        self.missing_keys == 0 && self.extra_keys == 0
    }
}

/// Aggregates [`SyncKeysStats`] across one or more [`ProjectStatusSummary`] values,
/// deduplicating locale tags across projects.
pub fn sync_keys_stats_for_summaries<'a>(
    summaries: impl IntoIterator<Item = &'a ProjectStatusSummary>,
) -> SyncKeysStats {
    let mut missing_keys = 0usize;
    let mut extra_keys = 0usize;
    let mut locales: HashSet<&'a str> = HashSet::new();

    for summary in summaries {
        for loc in &summary.locales {
            if loc.is_source {
                continue;
            }
            if loc.missing_count > 0 || loc.extra_count > 0 {
                missing_keys += loc.missing_count;
                extra_keys += loc.extra_count;
                locales.insert(loc.locale.as_str());
            }
        }
    }

    SyncKeysStats {
        missing_keys,
        extra_keys,
        locales: locales.len(),
    }
}

/// Counts stale (target-only) keys that do not exist in the source locale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StaleKeysStats {
    /// Total number of stale target-only keys.
    pub stale_keys: usize,
    /// Number of distinct target locales containing stale keys.
    pub locales: usize,
}

impl StaleKeysStats {
    /// Returns `true` if there are no stale keys.
    pub fn is_empty(self) -> bool {
        self.stale_keys == 0
    }
}

/// Aggregates [`StaleKeysStats`] across one or more [`ProjectStatusSummary`] values,
/// deduplicating locale tags across projects.
pub fn stale_keys_stats_for_summaries<'a>(
    summaries: impl IntoIterator<Item = &'a ProjectStatusSummary>,
) -> StaleKeysStats {
    let mut stale_keys = 0usize;
    let mut locales: HashSet<&'a str> = HashSet::new();

    for summary in summaries {
        for loc in &summary.locales {
            if loc.is_source {
                continue;
            }
            if loc.extra_count > 0 {
                stale_keys += loc.extra_count;
                locales.insert(loc.locale.as_str());
            }
        }
    }

    StaleKeysStats {
        stale_keys,
        locales: locales.len(),
    }
}

impl ProjectStatusSummary {
    /// Overall translation completion percentage across all target locales (`None` if no target locales or no source keys).
    pub fn overall_completion_percent(&self) -> Option<u8> {
        let total_slots = self.total_messages * self.target_locales.len();
        if total_slots == 0 {
            return None;
        }
        Some((((self.total_translated + self.total_protected) * 100) / total_slots).min(100) as u8)
    }

    /// Counts existing target locale entries for exact-match protected messages that currently
    /// differ from the source text (excluding `Missing` and already-`Protected` entries).
    pub fn enforceable_protected_stats(&self) -> EnforceableProtectedStats {
        enforceable_protected_stats_for_summaries(std::iter::once(self))
    }

    /// Counts missing and stale target locale keys relative to the source locale.
    pub fn sync_keys_stats(&self) -> SyncKeysStats {
        sync_keys_stats_for_summaries(std::iter::once(self))
    }

    /// Counts stale (target-only) keys that do not exist in the source locale.
    pub fn stale_keys_stats(&self) -> StaleKeysStats {
        stale_keys_stats_for_summaries(std::iter::once(self))
    }
}

struct FlattenedSourceItem {
    key: String,
    preview: String,
    exact_text: Option<String>,
    hash: u64,
    is_empty: bool,
    span: SpanInfo,
}

/// Extracts the exact plain-text body of a [`Pattern`] when it contains only literal text
/// elements (no variables, selectors or markup).
pub fn exact_plain_text(pattern: &Pattern) -> Option<String> {
    if pattern.elements.is_empty() {
        return None;
    }
    let mut buf = String::new();
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => buf.push_str(t),
            _ => return None,
        }
    }
    let trimmed = buf.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn flatten_locale_items(resource: &LocaleResource) -> IndexMap<String, FlattenedSourceItem> {
    let mut items = IndexMap::new();
    for msg in resource.messages.values() {
        if let Some(val) = &msg.value {
            items.insert(
                msg.id.clone(),
                FlattenedSourceItem {
                    key: msg.id.clone(),
                    preview: preview_pattern(val, 120),
                    exact_text: exact_plain_text(val),
                    hash: hash_pattern(val),
                    is_empty: is_pattern_effectively_empty(val),
                    span: msg.span.clone(),
                },
            );
        }
        for (attr_name, attr_pat) in &msg.attributes {
            let flat_key = format!("{}.{attr_name}", msg.id);
            items.insert(
                flat_key.clone(),
                FlattenedSourceItem {
                    key: flat_key,
                    preview: preview_pattern(attr_pat, 120),
                    exact_text: exact_plain_text(attr_pat),
                    hash: hash_pattern(attr_pat),
                    is_empty: is_pattern_effectively_empty(attr_pat),
                    span: msg.span.clone(),
                },
            );
        }
    }
    items
}

/// Canonical target-locale classification shared by [`compute_project_status_with_matchers`]
/// and [`crate::preview::build_message_preview_with_matchers`] so Summary and Message Editor
/// statuses never drift.
///
/// Returns `(status, is_approved_identical)`.
pub(crate) fn classify_target_status(
    is_empty: bool,
    matches_source: bool,
    is_protected: bool,
    is_approved_identical: bool,
    is_stale: bool,
) -> (crate::preview::PreviewLocaleStatus, bool) {
    use crate::preview::PreviewLocaleStatus;
    if is_empty {
        return (PreviewLocaleStatus::Untranslated, false);
    }
    if matches_source {
        return if is_protected {
            (PreviewLocaleStatus::Protected, false)
        } else if is_approved_identical {
            (PreviewLocaleStatus::Translated, true)
        } else {
            (PreviewLocaleStatus::Untranslated, false)
        };
    }
    if is_stale {
        (PreviewLocaleStatus::Stale, false)
    } else {
        (PreviewLocaleStatus::Translated, false)
    }
}

fn classify_target_item(
    src_item: &FlattenedSourceItem,
    trg_item: Option<&FlattenedSourceItem>,
    is_protected: bool,
    is_approved_identical: bool,
    is_stale: bool,
) -> LocaleItemState {
    let Some(trg_item) = trg_item else {
        return LocaleItemState::Missing;
    };
    let (status, identical) = classify_target_status(
        trg_item.is_empty,
        trg_item.hash == src_item.hash,
        is_protected,
        is_approved_identical,
        is_stale,
    );
    match status {
        crate::preview::PreviewLocaleStatus::Translated => LocaleItemState::Translated {
            hash: trg_item.hash,
            span: trg_item.span.clone(),
            identical,
        },
        crate::preview::PreviewLocaleStatus::Protected => LocaleItemState::Protected {
            hash: trg_item.hash,
            span: trg_item.span.clone(),
        },
        crate::preview::PreviewLocaleStatus::Stale => LocaleItemState::Stale {
            hash: trg_item.hash,
            span: trg_item.span.clone(),
        },
        crate::preview::PreviewLocaleStatus::Untranslated
        | crate::preview::PreviewLocaleStatus::Source => LocaleItemState::Untranslated {
            hash: trg_item.hash,
            span: trg_item.span.clone(),
        },
        crate::preview::PreviewLocaleStatus::Missing => LocaleItemState::Missing,
    }
}

fn duplicates_by_key(dups: &[DuplicateKeyOccurrence]) -> HashMap<&str, Vec<SpanInfo>> {
    let mut map: HashMap<&str, Vec<SpanInfo>> = HashMap::new();
    for dup in dups {
        map.entry(dup.key.as_str())
            .or_default()
            .push(dup.duplicate_span.clone());
    }
    map
}

/// Computes a fresh [`ProjectStatusSummary`] from a parsed [`ProjectCatalog`].
/// Computes the project-wide translation status summary from a parsed [`ProjectCatalog`].
pub fn compute_project_status(catalog: &ProjectCatalog) -> ProjectStatusSummary {
    compute_project_status_with_protected(catalog, &ProtectedTermMatcher::default())
}

/// Computes the project-wide translation status summary, classifying source messages that exactly
/// match an active Protected Term as [`LocaleItemState::Protected`] instead of
/// [`LocaleItemState::Untranslated`] when target locales keep the source text verbatim.
pub fn compute_project_status_with_protected(
    catalog: &ProjectCatalog,
    protected: &ProtectedTermMatcher,
) -> ProjectStatusSummary {
    compute_project_status_with_matchers(
        catalog,
        protected,
        &TerminologyIdenticalMatcher::default(),
        &ApprovedIdenticalMatcher::default(),
        &StaleEntriesMatcher::default(),
    )
}

/// Computes the project-wide translation status summary using Protected Term, per-locale
/// Terminology identical loan-word, per-entry approved-identical and stale matchers.
pub fn compute_project_status_with_matchers(
    catalog: &ProjectCatalog,
    protected: &ProtectedTermMatcher,
    terminology_identical: &TerminologyIdenticalMatcher,
    approved_identical: &ApprovedIdenticalMatcher,
    stale_entries: &StaleEntriesMatcher,
) -> ProjectStatusSummary {
    let source_locale_str = catalog.source_locale.to_string();
    let source_res = catalog.locales.get(&catalog.source_locale);

    let source_items: IndexMap<String, FlattenedSourceItem> =
        source_res.map(flatten_locale_items).unwrap_or_default();
    let source_keys_set: HashSet<&str> = source_items.keys().map(String::as_str).collect();
    let protected_keys: HashSet<&str> = if protected.is_empty() {
        HashSet::new()
    } else {
        source_items
            .iter()
            .filter_map(|(k, item)| {
                item.exact_text
                    .as_deref()
                    .is_some_and(|t| protected.is_exact_match(t))
                    .then_some(k.as_str())
            })
            .collect()
    };
    let total_messages = source_items.len();

    let source_dups_list = source_res
        .map(|r| r.duplicate_keys.clone())
        .unwrap_or_default();
    let source_dups_map = duplicates_by_key(&source_dups_list);

    let mut target_locales = Vec::new();
    let mut target_items_by_locale: IndexMap<String, IndexMap<String, FlattenedSourceItem>> =
        IndexMap::new();
    let mut target_dups_by_locale: HashMap<String, Vec<DuplicateKeyOccurrence>> = HashMap::new();

    for (loc, res) in &catalog.locales {
        if loc == &catalog.source_locale {
            continue;
        }
        let loc_str = loc.to_string();
        target_locales.push(loc_str.clone());
        target_items_by_locale.insert(loc_str.clone(), flatten_locale_items(res));
        target_dups_by_locale.insert(loc_str, res.duplicate_keys.clone());
    }

    let mut all_duplicates = Vec::new();
    all_duplicates.extend(source_dups_list.clone());
    for loc_str in &target_locales {
        if let Some(dups) = target_dups_by_locale.get(loc_str) {
            all_duplicates.extend(dups.clone());
        }
    }

    // Build per-locale summaries (source locale first, then configured target locales).
    let mut locales = Vec::with_capacity(1 + target_locales.len());
    locales.push(LocaleStatusSummary {
        locale: source_locale_str.clone(),
        is_source: true,
        total_source_keys: total_messages,
        translated_count: total_messages,
        protected_count: protected_keys.len(),
        untranslated_count: 0,
        stale_count: 0,
        missing_count: 0,
        duplicate_count: source_dups_list.len(),
        extra_count: 0,
        missing_keys: Vec::new(),
        untranslated_keys: Vec::new(),
        stale_keys: Vec::new(),
        duplicate_keys: source_dups_list.clone(),
        extra_keys: Vec::new(),
    });

    let mut total_translated = 0usize;
    let mut total_protected = 0usize;
    let mut total_missing_keys = 0usize;
    let mut total_untranslated = 0usize;
    let mut total_stale = 0usize;
    let mut total_extra_keys = 0usize;
    let mut all_extra_items = Vec::new();

    for loc_str in &target_locales {
        let Some(loc_items) = target_items_by_locale.get(loc_str) else {
            continue;
        };
        let loc_dups = target_dups_by_locale
            .get(loc_str)
            .cloned()
            .unwrap_or_default();

        let mut translated_count = 0usize;
        let mut protected_count = 0usize;
        let mut missing_keys = Vec::new();
        let mut untranslated_keys = Vec::new();
        let mut stale_keys = Vec::new();

        for (key, src_item) in &source_items {
            let is_protected = protected_keys.contains(key.as_str());
            let is_approved_identical = approved_identical.matches(loc_str, key, src_item.hash)
                || src_item
                    .exact_text
                    .as_deref()
                    .is_some_and(|t| terminology_identical.is_exact_match(loc_str, t));
            let is_stale = stale_entries.contains(loc_str, key);
            match classify_target_item(
                src_item,
                loc_items.get(key),
                is_protected,
                is_approved_identical,
                is_stale,
            ) {
                LocaleItemState::Missing => missing_keys.push(key.clone()),
                LocaleItemState::Untranslated { .. } => untranslated_keys.push(key.clone()),
                LocaleItemState::Stale { .. } => stale_keys.push(key.clone()),
                LocaleItemState::Protected { .. } => protected_count += 1,
                LocaleItemState::Translated { .. } => translated_count += 1,
            }
        }

        let mut extra_keys = Vec::new();
        for (key, trg_item) in loc_items {
            if !source_keys_set.contains(key.as_str()) {
                let extra = ExtraKeyEntry {
                    key: trg_item.key.clone(),
                    locale: loc_str.clone(),
                    preview: trg_item.preview.clone(),
                    hash: trg_item.hash,
                    span: trg_item.span.clone(),
                };
                all_extra_items.push(extra.clone());
                extra_keys.push(extra);
            }
        }

        let missing_count = missing_keys.len();
        let untranslated_count = untranslated_keys.len();
        let stale_count = stale_keys.len();
        let duplicate_count = loc_dups.len();
        let extra_count = extra_keys.len();

        total_translated += translated_count;
        total_protected += protected_count;
        total_missing_keys += missing_count;
        total_untranslated += untranslated_count;
        total_stale += stale_count;
        total_extra_keys += extra_count;

        locales.push(LocaleStatusSummary {
            locale: loc_str.clone(),
            is_source: false,
            total_source_keys: total_messages,
            translated_count,
            protected_count,
            untranslated_count,
            stale_count,
            missing_count,
            duplicate_count,
            extra_count,
            missing_keys,
            untranslated_keys,
            stale_keys,
            duplicate_keys: loc_dups,
            extra_keys,
        });
    }

    // Build per-key item rows in source catalog order.
    let mut items = Vec::with_capacity(total_messages);
    for (key, src_item) in &source_items {
        let is_protected = protected_keys.contains(key.as_str());
        let mut per_locale = IndexMap::with_capacity(target_locales.len());
        for loc_str in &target_locales {
            let loc_items = &target_items_by_locale[loc_str];
            let target_item = loc_items.get(key);
            let is_approved_identical = approved_identical.matches(loc_str, key, src_item.hash)
                || src_item
                    .exact_text
                    .as_deref()
                    .is_some_and(|t| terminology_identical.is_exact_match(loc_str, t));
            let is_stale = stale_entries.contains(loc_str, key);
            let state = classify_target_item(
                src_item,
                target_item,
                is_protected,
                is_approved_identical,
                is_stale,
            );
            let preview = target_item.map(|item| item.preview.clone());

            let dup_spans = target_dups_by_locale
                .get(loc_str)
                .map(|list| {
                    list.iter()
                        .filter(|d| d.key == *key)
                        .map(|d| d.duplicate_span.clone())
                        .collect()
                })
                .unwrap_or_default();

            per_locale.insert(
                loc_str.clone(),
                LocaleItemStatus {
                    state,
                    preview,
                    duplicates: dup_spans,
                },
            );
        }

        let src_dup_spans = source_dups_map
            .get(key.as_str())
            .cloned()
            .unwrap_or_default();

        items.push(MessageStatusEntry {
            key: key.clone(),
            source_preview: src_item.preview.clone(),
            source_hash: src_item.hash,
            source_span: src_item.span.clone(),
            is_protected,
            source_duplicates: src_dup_spans,
            locales: per_locale,
        });
    }

    let total_duplicate_keys = all_duplicates.len();

    ProjectStatusSummary {
        source_locale: source_locale_str,
        target_locales,
        total_messages,
        total_translated,
        total_protected,
        total_missing_keys,
        total_untranslated,
        total_stale,
        total_duplicate_keys,
        total_extra_keys,
        locales,
        items,
        extra_items: all_extra_items,
        duplicates: all_duplicates,
        documents: compute_documents_status(catalog),
    }
}

pub(crate) fn is_pattern_effectively_empty(pattern: &Pattern) -> bool {
    pattern.elements.iter().all(|el| match el {
        PatternElement::Text(t) => t.trim().is_empty(),
        _ => false,
    })
}

/// Deterministic 64-bit FNV-1a hasher (no external crate dependencies, stable across runs).
struct Fnv64(u64);

impl Fnv64 {
    fn new() -> Self {
        Self(FNV1A_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(FNV1A_PRIME);
        }
    }

    fn write_tag(&mut self, tag: u8) {
        self.write_bytes(&[tag]);
    }

    fn write_str(&mut self, s: &str) {
        self.write_bytes(&(s.len() as u64).to_le_bytes());
        self.write_bytes(s.as_bytes());
    }

    fn finish(self) -> u64 {
        self.0
    }
}

/// Computes a deterministic canonical 64-bit hash of a [`Pattern`].
///
/// Leading/trailing whitespace on the outer boundary of a pattern is trimmed so cosmetic
/// indentation differences do not defeat untranslated detection, while all inner text,
/// placeholders, functions, markup, and selector branches are hashed structurally.
pub fn hash_pattern(pattern: &Pattern) -> u64 {
    let mut h = Fnv64::new();
    hash_pattern_into(pattern, &mut h);
    h.finish()
}

fn hash_pattern_into(pattern: &Pattern, h: &mut Fnv64) {
    h.write_tag(0x01);
    let len = pattern.elements.len();
    for (ix, el) in pattern.elements.iter().enumerate() {
        let is_first = ix == 0;
        let is_last = ix + 1 == len;
        match el {
            PatternElement::Text(t) => {
                let mut slice = t.as_str();
                if is_first {
                    slice = slice.trim_start();
                }
                if is_last {
                    slice = slice.trim_end();
                }
                if !slice.is_empty() {
                    h.write_tag(0x10);
                    h.write_str(slice);
                }
            }
            PatternElement::Variable(name) => {
                h.write_tag(0x11);
                h.write_str(name);
            }
            PatternElement::StringLiteral(s) => {
                h.write_tag(0x12);
                h.write_str(s);
            }
            PatternElement::NumberLiteral(n) => {
                h.write_tag(0x13);
                h.write_str(n);
            }
            PatternElement::FunctionCall {
                name,
                positional,
                named,
            } => {
                h.write_tag(0x14);
                h.write_str(name);
                h.write_bytes(&(positional.len() as u64).to_le_bytes());
                for arg in positional {
                    hash_inline_expr(arg, h);
                }
                hash_sorted_named_exprs(named, h);
            }
            PatternElement::MessageRef { id, attribute } => {
                h.write_tag(0x15);
                h.write_str(id);
                if let Some(attr) = attribute {
                    h.write_tag(1);
                    h.write_str(attr);
                } else {
                    h.write_tag(0);
                }
            }
            PatternElement::TermRef {
                id,
                attribute,
                named_args,
            } => {
                h.write_tag(0x16);
                h.write_str(id);
                if let Some(attr) = attribute {
                    h.write_tag(1);
                    h.write_str(attr);
                } else {
                    h.write_tag(0);
                }
                hash_sorted_named_exprs(named_args, h);
            }
            PatternElement::Select { selector, variants } => {
                h.write_tag(0x17);
                hash_inline_expr(selector, h);
                let mut sorted: Vec<&SelectVariant> = variants.iter().collect();
                sorted.sort_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
                h.write_bytes(&(sorted.len() as u64).to_le_bytes());
                for v in sorted {
                    h.write_str(v.key.as_str());
                    h.write_tag(u8::from(v.is_default));
                    hash_pattern_into(&v.pattern, h);
                }
            }
            PatternElement::MultiSelect {
                selectors,
                variants,
            } => {
                h.write_tag(0x18);
                h.write_bytes(&(selectors.len() as u64).to_le_bytes());
                for sel in selectors {
                    hash_inline_expr(sel, h);
                }
                let mut sorted: Vec<&MatchVariant> = variants.iter().collect();
                sorted.sort_by(|a, b| {
                    let ka: Vec<&str> = a.keys.iter().map(|k| k.as_str()).collect();
                    let kb: Vec<&str> = b.keys.iter().map(|k| k.as_str()).collect();
                    ka.cmp(&kb)
                });
                h.write_bytes(&(sorted.len() as u64).to_le_bytes());
                for v in sorted {
                    h.write_bytes(&(v.keys.len() as u64).to_le_bytes());
                    for k in &v.keys {
                        h.write_str(k.as_str());
                    }
                    h.write_tag(u8::from(v.is_default));
                    hash_pattern_into(&v.pattern, h);
                }
            }
            PatternElement::Markup {
                name,
                kind,
                options,
            } => {
                h.write_tag(0x19);
                h.write_str(name);
                h.write_tag(match kind {
                    MarkupKind::Open => 1,
                    MarkupKind::Standalone => 2,
                    MarkupKind::Close => 3,
                });
                hash_sorted_named_exprs(options, h);
            }
        }
    }
    h.write_tag(0x02);
}

fn hash_inline_expr(expr: &InlineExpr, h: &mut Fnv64) {
    match expr {
        InlineExpr::Variable(v) => {
            h.write_tag(0x20);
            h.write_str(v);
        }
        InlineExpr::StringLiteral(s) => {
            h.write_tag(0x21);
            h.write_str(s);
        }
        InlineExpr::NumberLiteral(n) => {
            h.write_tag(0x22);
            h.write_str(n);
        }
        InlineExpr::FunctionCall {
            name,
            positional,
            named,
        } => {
            h.write_tag(0x23);
            h.write_str(name);
            h.write_bytes(&(positional.len() as u64).to_le_bytes());
            for arg in positional {
                hash_inline_expr(arg, h);
            }
            hash_sorted_named_exprs(named, h);
        }
        InlineExpr::MessageRef { id, attribute } => {
            h.write_tag(0x24);
            h.write_str(id);
            if let Some(attr) = attribute {
                h.write_tag(1);
                h.write_str(attr);
            } else {
                h.write_tag(0);
            }
        }
        InlineExpr::TermRef {
            id,
            attribute,
            named_args,
        } => {
            h.write_tag(0x25);
            h.write_str(id);
            if let Some(attr) = attribute {
                h.write_tag(1);
                h.write_str(attr);
            } else {
                h.write_tag(0);
            }
            hash_sorted_named_exprs(named_args, h);
        }
    }
}

fn hash_sorted_named_exprs(map: &IndexMap<String, InlineExpr>, h: &mut Fnv64) {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort();
    h.write_bytes(&(keys.len() as u64).to_le_bytes());
    for k in keys {
        h.write_str(k);
        hash_inline_expr(&map[k], h);
    }
}

/// Renders a concise single-line preview of a [`Pattern`] for summary tables.
pub fn preview_pattern(pattern: &Pattern, max_chars: usize) -> String {
    let mut raw = String::new();
    render_preview_into(pattern, &mut raw);
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}…")
    } else {
        taken
    }
}

fn render_preview_into(pattern: &Pattern, out: &mut String) {
    for el in &pattern.elements {
        match el {
            PatternElement::Text(t) => out.push_str(t),
            PatternElement::Variable(name) => {
                out.push_str("{$");
                out.push_str(name);
                out.push('}');
            }
            PatternElement::StringLiteral(s) | PatternElement::NumberLiteral(s) => {
                out.push_str(s);
            }
            PatternElement::FunctionCall {
                name, positional, ..
            } => {
                if let Some(var) = positional.first().and_then(|a| a.primary_var_name()) {
                    out.push_str("{$");
                    out.push_str(var);
                    out.push('}');
                } else {
                    out.push('{');
                    out.push_str(name);
                    out.push_str("()}");
                }
            }
            PatternElement::MessageRef { id, attribute } => {
                out.push('{');
                out.push_str(id);
                if let Some(attr) = attribute {
                    out.push('.');
                    out.push_str(attr);
                }
                out.push('}');
            }
            PatternElement::TermRef { id, attribute, .. } => {
                out.push_str("{-");
                out.push_str(id);
                if let Some(attr) = attribute {
                    out.push('.');
                    out.push_str(attr);
                }
                out.push('}');
            }
            PatternElement::Select { variants, .. } => {
                let mut parts = Vec::new();
                for v in variants.iter().take(3) {
                    let mut sub = String::new();
                    render_preview_into(&v.pattern, &mut sub);
                    parts.push(format!("[{}] {}", v.key.as_str(), sub.trim()));
                }
                if variants.len() > 3 {
                    parts.push("…".to_string());
                }
                out.push_str(&parts.join(" · "));
            }
            PatternElement::MultiSelect { variants, .. } => {
                let mut parts = Vec::new();
                for v in variants.iter().take(2) {
                    let key_label: Vec<&str> = v.keys.iter().map(|k| k.as_str()).collect();
                    let mut sub = String::new();
                    render_preview_into(&v.pattern, &mut sub);
                    parts.push(format!("[{}] {}", key_label.join(" "), sub.trim()));
                }
                if variants.len() > 2 {
                    parts.push("…".to_string());
                }
                out.push_str(&parts.join(" · "));
            }
            PatternElement::Markup { name, kind, .. } => match kind {
                MarkupKind::Open => {
                    out.push('<');
                    out.push_str(name);
                    out.push('>');
                }
                MarkupKind::Standalone => {
                    out.push('<');
                    out.push_str(name);
                    out.push_str("/>");
                }
                MarkupKind::Close => {
                    out.push_str("</");
                    out.push_str(name);
                    out.push('>');
                }
            },
        }
    }
}
