use crate::{resolve_locale_tag, utf16_span_to_utf8_range, utf16_to_utf8_map};
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::{NSRange, NSString};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

pub(crate) struct Backend {
    available_languages: RefCell<Option<Vec<String>>>,
    resolved_cache: RefCell<HashMap<String, Option<String>>>,
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend {
    pub(crate) fn new() -> Self {
        Self {
            available_languages: RefCell::new(None),
            resolved_cache: RefCell::new(HashMap::new()),
        }
    }

    fn resolve_language(&self, locale: &str) -> Option<String> {
        let key = locale.trim().to_ascii_lowercase();
        if let Some(cached) = self.resolved_cache.borrow().get(&key) {
            return cached.clone();
        }

        let available = self.load_available_languages();
        let resolved = resolve_locale_tag(locale, &available);
        self.resolved_cache
            .borrow_mut()
            .insert(key, resolved.clone());
        resolved
    }

    fn load_available_languages(&self) -> Vec<String> {
        if let Some(cached) = self.available_languages.borrow().as_ref() {
            return cached.clone();
        }
        let checker = NSSpellChecker::sharedSpellChecker();
        let langs_array = checker.availableLanguages();
        let langs: Vec<String> = (0..langs_array.count())
            .map(|i| langs_array.objectAtIndex(i).to_string())
            .collect();
        *self.available_languages.borrow_mut() = Some(langs.clone());
        langs
    }

    pub(crate) fn supports_locale(&self, locale: &str) -> bool {
        self.resolve_language(locale).is_some()
    }

    pub(crate) fn check(&self, text: &str, locale: &str) -> Vec<Range<usize>> {
        let Some(lang) = self.resolve_language(locale) else {
            return Vec::new();
        };

        let checker = NSSpellChecker::sharedSpellChecker();
        let ns_text = NSString::from_str(text);
        let ns_lang = NSString::from_str(&lang);
        let utf16_map = utf16_to_utf8_map(text);
        let total_u16 = utf16_map.len().saturating_sub(1);

        let mut results = Vec::new();
        let mut offset_u16: usize = 0;

        while offset_u16 < total_u16 {
            let Ok(start_isize) = isize::try_from(offset_u16) else {
                break;
            };
            let range = unsafe {
                checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
                    &ns_text,
                    start_isize,
                    Some(&ns_lang),
                    false,
                    0,
                    std::ptr::null_mut(),
                )
            };

            if range.location >= total_u16 || range.length == 0 {
                break;
            }
            if range.location < offset_u16 {
                break;
            }

            if let Some(byte_range) =
                utf16_span_to_utf8_range(&utf16_map, range.location, range.length)
            {
                results.push(byte_range);
            }

            let next_offset = range.location.saturating_add(range.length);
            if next_offset <= offset_u16 {
                break;
            }
            offset_u16 = next_offset;
        }

        results
    }

    pub(crate) fn suggestions(&self, word: &str, locale: &str) -> Vec<String> {
        let Some(lang) = self.resolve_language(locale) else {
            return Vec::new();
        };

        let checker = NSSpellChecker::sharedSpellChecker();
        let ns_word = NSString::from_str(word);
        let ns_lang = NSString::from_str(&lang);
        let word_len_u16 = word.encode_utf16().count();
        let range = NSRange::new(0, word_len_u16);

        let Some(guesses) = checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(
            range,
            &ns_word,
            Some(&ns_lang),
            0,
        ) else {
            return Vec::new();
        };

        (0..guesses.count())
            .map(|i| guesses.objectAtIndex(i).to_string())
            .collect()
    }

    pub(crate) fn learn(&self, word: &str, _locale: &str) {
        let checker = NSSpellChecker::sharedSpellChecker();
        let ns_word = NSString::from_str(word);
        checker.learnWord(&ns_word);
    }
}
