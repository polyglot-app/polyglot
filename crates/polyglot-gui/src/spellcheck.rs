//! Syntax-aware, Protected-Terms-aware spell checking for the Message Editor.
//!
//! Masks `.mf2` / `.ftl` syntax tokens (variables, functions, selectors, markup tags, inline code,
//! URLs and printf specifiers) with equal-length ASCII spaces before invoking
//! `polyglot-spellcheck`'s per-locale OS spell checker, then filters out active Protected Terms
//! and user-learned words.

#[cfg(feature = "spellcheck")]
use gpui_kit::component::input::SpellChecker as GuiSpellChecker;
#[cfg(feature = "spellcheck")]
use gpui_kit::{App, SharedString};
use polyglot_lib::SourceFormat;
#[cfg(feature = "spellcheck")]
use polyglot_spellcheck::OsSpellChecker;
use std::collections::HashSet;
use std::ops::Range;
#[cfg(feature = "spellcheck")]
use std::rc::Rc;
#[cfg(feature = "spellcheck")]
use std::sync::{Arc, RwLock};

/// Replaces syntax tokens in a message value with ASCII spaces of identical UTF-8 byte length so
/// any byte ranges returned by a spell checker map 1:1 back to `text`.
pub fn mask_message_syntax(text: &str, format: SourceFormat) -> String {
    let mut bytes = text.as_bytes().to_vec();
    match format {
        SourceFormat::IcuV2 => mask_mf2_syntax(&mut bytes),
        SourceFormat::Fluent => mask_fluent_syntax(&mut bytes),
    }
    mask_common_inline_tokens(&mut bytes);
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_string())
}

/// Filters misspelled `ranges` against active `protected_terms` and `learned_words` (both
/// case-insensitive). Multi-word protected terms suppress any flagged word overlapping them.
pub fn filter_ignored_ranges(
    text: &str,
    ranges: Vec<Range<usize>>,
    protected_terms: &[String],
    learned_words: &HashSet<String>,
) -> Vec<Range<usize>> {
    if ranges.is_empty() {
        return ranges;
    }
    let protected_spans = find_protected_term_spans(text, protected_terms);
    ranges
        .into_iter()
        .filter(|r| {
            let Some(word) = text.get(r.clone()) else {
                return false;
            };
            if learned_words.contains(&word.to_lowercase()) {
                return false;
            }
            !protected_spans
                .iter()
                .any(|span| r.start < span.end && span.start < r.end)
        })
        .collect()
}

/// Callback invoked whenever the user chooses "Learn Spelling" on a word.
#[cfg(feature = "spellcheck")]
pub type LearnWordCallback = Arc<dyn Fn(&str) + Send + Sync>;

/// GPUI Kit [`GuiSpellChecker`] implementation for Polyglot's Message Editor.
#[cfg(feature = "spellcheck")]
pub struct MessageSpellChecker {
    backend: Rc<OsSpellChecker>,
    locale: String,
    format: SourceFormat,
    protected_terms: Arc<Vec<String>>,
    learned_words: Arc<RwLock<HashSet<String>>>,
    on_learn: Option<LearnWordCallback>,
}

#[cfg(feature = "spellcheck")]
impl MessageSpellChecker {
    /// Creates a new syntax-aware, locale-scoped spell checker for a message editor `TextareaState`.
    pub fn new(
        backend: Rc<OsSpellChecker>,
        locale: impl Into<String>,
        format: SourceFormat,
        protected_terms: Arc<Vec<String>>,
        learned_words: Arc<RwLock<HashSet<String>>>,
        on_learn: Option<LearnWordCallback>,
    ) -> Self {
        Self {
            backend,
            locale: locale.into(),
            format,
            protected_terms,
            learned_words,
            on_learn,
        }
    }

    /// Returns the BCP 47 locale this checker is bound to.
    pub fn locale(&self) -> &str {
        &self.locale
    }
}

#[cfg(feature = "spellcheck")]
impl GuiSpellChecker for MessageSpellChecker {
    fn misspelled_words(&self, text: &str, _cx: &App) -> Vec<Range<usize>> {
        if text.trim().is_empty() {
            return Vec::new();
        }
        let masked = mask_message_syntax(text, self.format);
        let raw_ranges = self.backend.check(&masked, &self.locale);
        let learned = self.learned_words.read().unwrap_or_else(|e| e.into_inner());
        filter_ignored_ranges(text, raw_ranges, &self.protected_terms, &learned)
    }

    fn guesses(&self, word: &str, _cx: &App) -> Vec<SharedString> {
        self.backend
            .suggestions(word, &self.locale)
            .into_iter()
            .map(SharedString::from)
            .collect()
    }

    fn learn(&self, word: &str, _cx: &mut App) {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return;
        }
        self.learned_words
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(trimmed.to_lowercase());
        self.backend.learn(trimmed, &self.locale);
        if let Some(cb) = &self.on_learn {
            cb(trimmed);
        }
    }
}

fn mask_slice(buf: &mut [u8], start: usize, end: usize) {
    let end = end.min(buf.len());
    for byte in &mut buf[start..end] {
        if *byte != b'\n' && *byte != b'\r' {
            *byte = b' ';
        }
    }
}

fn mask_mf2_syntax(buf: &mut [u8]) {
    // 1. Mask declaration/selector lines (`.input`, `.local`, `.match`) and variant headers before `{{`.
    let mut line_start = 0;
    while line_start < buf.len() {
        let line_end = buf[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|rel| line_start + rel)
            .unwrap_or(buf.len());
        mask_mf2_line(buf, line_start, line_end);
        line_start = line_end.saturating_add(1);
    }

    // 2. Mask `{{` and `}}` variant delimiters and escaped `\{`, `\}`, `\|`.
    let mut i = 0;
    while i + 1 < buf.len() {
        let pair = (buf[i], buf[i + 1]);
        if matches!(
            pair,
            (b'{', b'{') | (b'}', b'}') | (b'\\', b'{') | (b'\\', b'}') | (b'\\', b'|')
        ) {
            buf[i] = b' ';
            buf[i + 1] = b' ';
            i += 2;
        } else {
            i += 1;
        }
    }

    // 3. Mask single-brace MF2 expressions: `{$var}`, `{$n :number}`, `{#tag}`, `{/tag}`.
    mask_brace_spans(buf, 0, buf.len());
}

fn mask_mf2_line(buf: &mut [u8], line_start: usize, line_end: usize) {
    let trimmed_start = buf[line_start..line_end]
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|rel| line_start + rel)
        .unwrap_or(line_end);
    let trimmed = &buf[trimmed_start..line_end];

    if trimmed.starts_with(b".input")
        || trimmed.starts_with(b".local")
        || trimmed.starts_with(b".match")
    {
        mask_slice(buf, line_start, line_end);
        return;
    }

    if let Some(rel) = find_subslice(&buf[line_start..line_end], b"{{") {
        mask_slice(buf, line_start, line_start + rel);
    }
}

fn mask_fluent_syntax(buf: &mut [u8]) {
    let mut i = 0;
    while i < buf.len() {
        if buf[i] != b'{' {
            i += 1;
            continue;
        }
        let Some(close) = find_matching_brace(buf, i) else {
            mask_slice(buf, i, buf.len());
            break;
        };
        if let Some(arrow_rel) = find_top_level_arrow(&buf[i + 1..close]) {
            let arrow_end = i + 1 + arrow_rel + 2;
            mask_slice(buf, i, arrow_end);
            buf[close] = b' ';
            mask_fluent_select_body(buf, arrow_end, close);
        } else {
            mask_slice(buf, i, close + 1);
        }
        i = close + 1;
    }
}

fn mask_fluent_select_body(buf: &mut [u8], start: usize, end: usize) {
    let mut i = start;
    while i < end {
        if buf[i] == b'*' && i + 1 < end && buf[i + 1] == b'[' {
            if let Some(rel) = buf[i + 1..end].iter().position(|&b| b == b']') {
                mask_slice(buf, i, i + 1 + rel + 1);
                i = i + 1 + rel + 1;
                continue;
            }
        } else if buf[i] == b'[' {
            if let Some(rel) = buf[i..end].iter().position(|&b| b == b']') {
                mask_slice(buf, i, i + rel + 1);
                i = i + rel + 1;
                continue;
            }
        } else if buf[i] == b'{' {
            let close = find_matching_brace(&buf[..end], i).unwrap_or(end.saturating_sub(1));
            mask_slice(buf, i, (close + 1).min(end));
            i = close + 1;
            continue;
        }
        i += 1;
    }
}

fn mask_brace_spans(buf: &mut [u8], start: usize, end: usize) {
    let mut i = start;
    while i < end {
        if buf[i] == b'{' {
            let close = find_matching_brace(&buf[..end], i).unwrap_or(end.saturating_sub(1));
            mask_slice(buf, i, (close + 1).min(end));
            i = close + 1;
        } else {
            i += 1;
        }
    }
}

fn find_matching_brace(buf: &[u8], open_ix: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, &b) in buf.iter().enumerate().skip(open_ix) {
        if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn find_top_level_arrow(slice: &[u8]) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = 0;
    while i + 1 < slice.len() {
        match slice[i] {
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            b'-' if depth == 0 && slice[i + 1] == b'>' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn mask_common_inline_tokens(buf: &mut [u8]) {
    mask_backtick_spans(buf);
    mask_html_tags(buf);
    mask_urls(buf);
    mask_printf_specifiers(buf);
}

fn mask_backtick_spans(buf: &mut [u8]) {
    let mut i = 0;
    while i < buf.len() {
        if buf[i] == b'`'
            && let Some(rel) = buf[i + 1..].iter().position(|&b| b == b'`')
        {
            mask_slice(buf, i, i + 1 + rel + 1);
            i = i + 1 + rel + 1;
            continue;
        }
        i += 1;
    }
}

fn mask_html_tags(buf: &mut [u8]) {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] == b'<'
            && (buf[i + 1].is_ascii_alphabetic() || buf[i + 1] == b'/' || buf[i + 1] == b'!')
            && let Some(rel) = buf[i + 1..].iter().position(|&b| b == b'>')
        {
            mask_slice(buf, i, i + 1 + rel + 1);
            i = i + 1 + rel + 1;
            continue;
        }
        i += 1;
    }
}

fn mask_urls(buf: &mut [u8]) {
    let mut i = 0;
    while i < buf.len() {
        if buf[i..].starts_with(b"http://") || buf[i..].starts_with(b"https://") {
            let end = buf[i..]
                .iter()
                .position(|b| b.is_ascii_whitespace() || matches!(b, b')' | b']' | b'"' | b'\''))
                .map(|rel| i + rel)
                .unwrap_or(buf.len());
            mask_slice(buf, i, end);
            i = end;
            continue;
        }
        i += 1;
    }
}

fn mask_printf_specifiers(buf: &mut [u8]) {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] != b'%' {
            i += 1;
            continue;
        }
        if let Some(end) = match_printf_end(buf, i) {
            mask_slice(buf, i, end);
            i = end;
            continue;
        }
        i += 1;
    }
}

fn match_printf_end(buf: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    if j >= buf.len() {
        return None;
    }
    if buf[j] == b'%' {
        return Some(j + 1);
    }
    // Optional Python-style named key: %(name)s
    if buf[j] == b'(' {
        let close = buf[j + 1..].iter().position(|&b| b == b')')?;
        j = j + 1 + close + 1;
    }
    // Optional positional index, flags, width and precision
    while j < buf.len()
        && (buf[j].is_ascii_digit() || matches!(buf[j], b'$' | b'+' | b'-' | b'#' | b'.'))
    {
        j += 1;
    }
    if j < buf.len()
        && matches!(
            buf[j],
            b's' | b'd' | b'i' | b'u' | b'f' | b'x' | b'X' | b'o' | b'c' | b'@'
        )
    {
        Some(j + 1)
    } else {
        None
    }
}

fn find_protected_term_spans(text: &str, protected_terms: &[String]) -> Vec<Range<usize>> {
    if protected_terms.is_empty() {
        return Vec::new();
    }
    let lower_text = text.to_lowercase();
    let byte_aligned = lower_text.len() == text.len();
    let mut spans = Vec::new();

    for term in protected_terms {
        let trimmed = term.trim();
        if trimmed.is_empty() {
            continue;
        }
        let needle = trimmed.to_lowercase();
        let search_haystack = if byte_aligned { &lower_text } else { text };
        let search_needle = if byte_aligned {
            needle.as_str()
        } else {
            trimmed
        };
        if search_needle.is_empty() {
            continue;
        }

        let mut offset = 0;
        while let Some(rel) = search_haystack[offset..].find(search_needle) {
            let start = offset + rel;
            let end = start + search_needle.len();
            if is_word_boundary(text, start, end) {
                spans.push(start..end);
            }
            offset = end;
        }
    }
    spans
}

fn is_word_boundary(text: &str, start: usize, end: usize) -> bool {
    let before_ok = text
        .get(..start)
        .and_then(|s| s.chars().next_back())
        .is_none_or(|c| !c.is_alphanumeric());
    let after_ok = text
        .get(end..)
        .and_then(|s| s.chars().next())
        .is_none_or(|c| !c.is_alphanumeric());
    before_ok && after_ok
}
