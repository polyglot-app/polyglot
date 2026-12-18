//! Heuristic candidate extractor for Protected Terms glossaries.
//!
//! Scans source-locale entries in SQLite and scores non-translatable candidates (Fluent terms,
//! PascalCase/CamelCase brand names, acronyms, technical/code tokens and repeated mid-sentence
//! proper nouns) while ignoring MF2/Fluent placeholder syntax.

use crate::error::PolyglotError;
use crate::storage::TranslationStore;
use crate::storage::glossary::GlossaryKind;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Classification of a suggested protected term candidate.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CandidateCategory {
    FluentTerm,
    BrandOrIdentifier,
    Acronym,
    TechnicalToken,
    ProperNoun,
}

impl CandidateCategory {
    pub fn weight(self) -> u32 {
        match self {
            Self::FluentTerm => 100,
            Self::BrandOrIdentifier => 85,
            Self::Acronym => 75,
            Self::TechnicalToken => 70,
            Self::ProperNoun => 45,
        }
    }
}

/// Candidate non-translatable term suggested from source messages.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProtectedTermCandidate {
    pub term: String,
    pub category: CandidateCategory,
    pub occurrences: usize,
    pub sample_keys: Vec<String>,
    pub sample_snippet: String,
    pub already_protected: bool,
}

struct CandidateAccumulator {
    category: CandidateCategory,
    occurrences: usize,
    sample_keys: Vec<String>,
    sample_snippet: String,
}

impl TranslationStore {
    /// Scans source-locale messages and Fluent terms for `project_id` and returns ranked
    /// candidates suitable for a Protected Terms glossary.
    pub fn suggest_protected_terms(
        &self,
        project_id: i64,
        limit: usize,
    ) -> Result<Vec<ProtectedTermCandidate>, PolyglotError> {
        let source_locale: String = self.conn.query_row(
            "SELECT source_locale FROM projects WHERE id = ?1",
            params![project_id],
            |row| row.get(0),
        )?;

        let mut existing_protected = HashSet::new();
        for g in self.list_glossaries_for_project(project_id)? {
            if g.kind == GlossaryKind::Protected {
                for t in self.list_glossary_terms(&g.id, None)? {
                    existing_protected.insert(t.term.to_ascii_lowercase());
                }
            }
        }

        let mut stmt = self.conn.prepare(
            "SELECT entry_kind, entry_key, raw_body, preview
             FROM entries
             WHERE project_id = ?1 AND locale = ?2
             ORDER BY id ASC",
        )?;
        let rows: Vec<(String, String, String, String)> = stmt
            .query_map(params![project_id, source_locale], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;

        let mut acc: HashMap<String, CandidateAccumulator> = HashMap::new();
        for (kind, key, raw_body, preview) in &rows {
            if kind == "term" {
                let val = raw_body.trim();
                if !val.is_empty() && val.len() <= 64 && !val.contains('\n') {
                    record_candidate(&mut acc, val, CandidateCategory::FluentTerm, key, preview);
                }
                continue;
            }
            let cleaned = strip_placeholders(raw_body);
            extract_backtick_tokens(&cleaned, key, preview, &mut acc);
            extract_word_candidates(&cleaned, key, preview, &mut acc);
        }

        let mut results: Vec<ProtectedTermCandidate> = acc
            .into_iter()
            .filter(|(_, v)| v.category != CandidateCategory::ProperNoun || v.occurrences >= 2)
            .map(|(term, v)| {
                let already = existing_protected.contains(&term.to_ascii_lowercase());
                ProtectedTermCandidate {
                    term,
                    category: v.category,
                    occurrences: v.occurrences,
                    sample_keys: v.sample_keys,
                    sample_snippet: v.sample_snippet,
                    already_protected: already,
                }
            })
            .collect();

        results.sort_by(|a, b| {
            let score_a = a.category.weight() + (a.occurrences.min(50) as u32 * 3);
            let score_b = b.category.weight() + (b.occurrences.min(50) as u32 * 3);
            a.already_protected
                .cmp(&b.already_protected)
                .then_with(|| score_b.cmp(&score_a))
                .then_with(|| b.occurrences.cmp(&a.occurrences))
                .then_with(|| a.term.cmp(&b.term))
        });
        results.truncate(limit.max(1));
        Ok(results)
    }
}

fn record_candidate(
    acc: &mut HashMap<String, CandidateAccumulator>,
    term: &str,
    category: CandidateCategory,
    key: &str,
    snippet: &str,
) {
    let entry = acc
        .entry(term.to_string())
        .or_insert_with(|| CandidateAccumulator {
            category,
            occurrences: 0,
            sample_keys: Vec::new(),
            sample_snippet: snippet.chars().take(100).collect(),
        });
    entry.occurrences += 1;
    if category.weight() > entry.category.weight() {
        entry.category = category;
    }
    if entry.sample_keys.len() < 4 && !entry.sample_keys.iter().any(|k| k == key) {
        entry.sample_keys.push(key.to_string());
    }
}

/// Removes `{...}` placeholders and MF2 declaration directives so variable names are not
/// misclassified as protected terms.
fn strip_placeholders(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with(".input")
            || trimmed.starts_with(".local")
            || trimmed.starts_with(".match")
        {
            continue;
        }
        for ch in line.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                _ if depth == 0 => out.push(ch),
                _ => {}
            }
        }
        out.push(' ');
    }
    out
}

fn extract_backtick_tokens(
    text: &str,
    key: &str,
    snippet: &str,
    acc: &mut HashMap<String, CandidateAccumulator>,
) {
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        let token = after[..end].trim();
        if !token.is_empty() && token.len() <= 48 && !token.contains(' ') {
            record_candidate(acc, token, CandidateCategory::TechnicalToken, key, snippet);
        }
        rest = &after[end + 1..];
    }
}

fn extract_word_candidates(
    text: &str,
    key: &str,
    snippet: &str,
    acc: &mut HashMap<String, CandidateAccumulator>,
) {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    for (ix, raw_tok) in tokens.iter().enumerate() {
        let tok = raw_tok.trim_matches(|c: char| {
            matches!(
                c,
                ',' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '"' | '\'' | '`'
            )
        });
        let tok = tok.trim_end_matches('.');
        if tok.len() < 2 || tok.len() > 48 {
            continue;
        }
        if is_technical_token(tok) {
            record_candidate(acc, tok, CandidateCategory::TechnicalToken, key, snippet);
            continue;
        }
        if is_acronym(tok) {
            record_candidate(acc, tok, CandidateCategory::Acronym, key, snippet);
            continue;
        }
        if is_brand_or_camel(tok) {
            record_candidate(acc, tok, CandidateCategory::BrandOrIdentifier, key, snippet);
            continue;
        }
        let prev_ends_sentence = ix == 0
            || tokens
                .get(ix - 1)
                .is_some_and(|p| p.ends_with('.') || p.ends_with('!') || p.ends_with('?'));
        if !prev_ends_sentence && is_proper_noun(tok) {
            record_candidate(acc, tok, CandidateCategory::ProperNoun, key, snippet);
        }
    }
}

fn is_technical_token(tok: &str) -> bool {
    tok.starts_with("--")
        || tok.starts_with("http://")
        || tok.starts_with("https://")
        || (tok.starts_with('.')
            && tok.len() <= 10
            && tok[1..].chars().all(|c| c.is_ascii_alphanumeric()))
        || (tok.contains('.')
            && !tok.starts_with('.')
            && tok
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            && tok.split('.').next_back().is_some_and(|ext| {
                matches!(
                    ext,
                    "toml"
                        | "mf2"
                        | "ftl"
                        | "json"
                        | "xml"
                        | "tbx"
                        | "csv"
                        | "db"
                        | "app"
                        | "io"
                        | "dev"
                )
            }))
}

fn is_acronym(tok: &str) -> bool {
    let len = tok.chars().count();
    if !(2..=6).contains(&len) {
        return false;
    }
    let upper_count = tok.chars().filter(|c| c.is_ascii_uppercase()).count();
    let valid_chars = tok
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-');
    valid_chars
        && upper_count >= 2
        && !matches!(tok, "OK" | "NO" | "OR" | "IN" | "TO" | "ON" | "AT" | "BY")
}

fn is_brand_or_camel(tok: &str) -> bool {
    if !tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return false;
    }
    let has_lower = tok.chars().any(|c| c.is_ascii_lowercase());
    let has_internal_upper = tok.chars().skip(1).any(|c| c.is_ascii_uppercase());
    has_lower && has_internal_upper
}

fn is_proper_noun(tok: &str) -> bool {
    let mut chars = tok.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    let rest_lower = chars.all(|c| c.is_lowercase() || c == '-');
    rest_lower
        && !matches!(
            tok,
            "The"
                | "This"
                | "That"
                | "These"
                | "Those"
                | "Monday"
                | "Tuesday"
                | "Wednesday"
                | "Thursday"
                | "Friday"
                | "Saturday"
                | "Sunday"
        )
}
