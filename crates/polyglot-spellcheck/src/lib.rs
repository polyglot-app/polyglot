//! Per-locale native operating system spell checking for Polyglot.
//!
//! - **macOS**: Uses AppKit's `NSSpellChecker` with explicit language tags resolved against
//!   `availableLanguages()`.
//! - **Windows**: Uses Win32 `ISpellCheckerFactory` / `ISpellChecker` with explicit BCP 47
//!   language tags.
//! - **Linux / other platforms**: Zero-dependency no-op backend returning empty results.

use std::ops::Range;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", windows)))]
mod noop;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(not(any(target_os = "macos", windows)))]
use noop as backend;
#[cfg(windows)]
use windows as backend;

/// Handle to the host operating system's native spell-checking service.
///
/// Always succeeds to construct; on unsupported platforms or when a requested locale has no
/// installed OS dictionary, methods degrade cleanly to empty results.
#[derive(Default)]
pub struct OsSpellChecker {
    inner: backend::Backend,
}

impl OsSpellChecker {
    /// Connects to the host operating system's spell checker.
    pub fn new() -> Self {
        Self {
            inner: backend::Backend::new(),
        }
    }

    /// Returns `true` if the host OS provides a spell-checking dictionary matching `locale`.
    pub fn supports_locale(&self, locale: &str) -> bool {
        self.inner.supports_locale(locale)
    }

    /// Returns UTF-8 byte ranges of misspelled words in `text` checked against `locale`.
    ///
    /// Call on the main thread on macOS (AppKit requirement).
    pub fn check(&self, text: &str, locale: &str) -> Vec<Range<usize>> {
        if text.is_empty() || locale.trim().is_empty() {
            return Vec::new();
        }
        self.inner.check(text, locale)
    }

    /// Lazily returns suggested replacements for a single misspelled `word` in `locale`,
    /// ordered best-first.
    ///
    /// Call on the main thread on macOS (AppKit requirement).
    pub fn suggestions(&self, word: &str, locale: &str) -> Vec<String> {
        if word.trim().is_empty() || locale.trim().is_empty() {
            return Vec::new();
        }
        self.inner.suggestions(word, locale)
    }

    /// Adds `word` to the host OS user dictionary so it is accepted going forward.
    pub fn learn(&self, word: &str, locale: &str) {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return;
        }
        self.inner.learn(trimmed, locale);
    }
}

/// Builds a lookup table mapping UTF-16 code-unit offsets into UTF-8 byte offsets for `text`.
///
/// `map[u]` is the UTF-8 byte offset of the character containing UTF-16 code unit `u`, and
/// `map[text.encode_utf16().count()] == text.len()`.
pub fn utf16_to_utf8_map(text: &str) -> Vec<usize> {
    let mut map = Vec::with_capacity(text.len() + 1);
    for (byte_ix, ch) in text.char_indices() {
        for _ in 0..ch.len_utf16() {
            map.push(byte_ix);
        }
    }
    map.push(text.len());
    map
}

/// Converts a UTF-16 `(start, len)` span into a valid UTF-8 byte `Range<usize>` using `map`.
pub fn utf16_span_to_utf8_range(
    map: &[usize],
    start_u16: usize,
    len_u16: usize,
) -> Option<Range<usize>> {
    if len_u16 == 0 {
        return None;
    }
    let end_u16 = start_u16.checked_add(len_u16)?;
    let start_byte = *map.get(start_u16)?;
    let end_byte = *map.get(end_u16)?;
    if start_byte < end_byte {
        Some(start_byte..end_byte)
    } else {
        None
    }
}

/// Resolves a BCP 47 locale tag (e.g. `"es-MX"`, `"fr"`, `"en-GB"`) against a list of
/// OS-installed language identifiers (which may use `-` or `_` separators such as `"es_MX"`).
///
/// Resolution order:
/// 1. Exact normalized match (case-insensitive, `-` and `_` treated equivalently).
/// 2. Primary language subtag match (e.g. `"es-MX"` -> `"es"`).
/// 3. Regional variant of the same primary language (e.g. `"en"` -> `"en_US"` / `"en_GB"`).
pub fn resolve_locale_tag(requested: &str, available: &[String]) -> Option<String> {
    let norm_req = normalize_tag(requested);
    if norm_req.is_empty() {
        return None;
    }

    // 1. Exact normalized match
    if let Some(found) = available
        .iter()
        .find(|cand| normalize_tag(cand) == norm_req)
    {
        return Some(found.clone());
    }

    let primary = primary_subtag(&norm_req);

    // 2. Exact match on primary language subtag (e.g. "es-MX" -> "es")
    if let Some(found) = available.iter().find(|cand| normalize_tag(cand) == primary) {
        return Some(found.clone());
    }

    // 3. First available regional variant sharing the primary subtag (e.g. "en" -> "en_US")
    available
        .iter()
        .find(|cand| primary_subtag(&normalize_tag(cand)) == primary)
        .cloned()
}

fn normalize_tag(tag: &str) -> String {
    tag.trim().replace('_', "-").to_ascii_lowercase()
}

fn primary_subtag(norm_tag: &str) -> &str {
    norm_tag.split('-').next().unwrap_or(norm_tag)
}
