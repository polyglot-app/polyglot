use crate::{utf16_span_to_utf8_range, utf16_to_utf8_map};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use windows::Win32::Globalization::{ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::{HSTRING, PWSTR};

pub(crate) struct Backend {
    factory: Option<ISpellCheckerFactory>,
    checkers: RefCell<HashMap<String, Option<ISpellChecker>>>,
}

impl Default for Backend {
    fn default() -> Self {
        Self::new()
    }
}

impl Backend {
    pub(crate) fn new() -> Self {
        let factory = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()
        };
        Self {
            factory,
            checkers: RefCell::new(HashMap::new()),
        }
    }

    fn checker_for_locale(&self, locale: &str) -> Option<ISpellChecker> {
        let key = locale.trim().to_ascii_lowercase();
        if let Some(cached) = self.checkers.borrow().get(&key) {
            return cached.clone();
        }

        let factory = self.factory.as_ref()?;
        let normalized = locale.trim().replace('_', "-");
        let primary = normalized.split('-').next().unwrap_or(&normalized);

        let mut candidates = vec![normalized.clone()];
        if primary != normalized {
            candidates.push(primary.to_string());
        }

        let mut resolved = None;
        for cand in candidates {
            let tag = HSTRING::from(&cand);
            let supported = unsafe { factory.IsSupported(&tag) }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            if supported && let Ok(checker) = unsafe { factory.CreateSpellChecker(&tag) } {
                resolved = Some(checker);
                break;
            }
        }

        self.checkers.borrow_mut().insert(key, resolved.clone());
        resolved
    }

    pub(crate) fn supports_locale(&self, locale: &str) -> bool {
        self.checker_for_locale(locale).is_some()
    }

    pub(crate) fn check(&self, text: &str, locale: &str) -> Vec<Range<usize>> {
        let Some(checker) = self.checker_for_locale(locale) else {
            return Vec::new();
        };
        let wide = HSTRING::from(text);
        let Ok(errors) = (unsafe { checker.Check(&wide) }) else {
            return Vec::new();
        };

        let utf16_map = utf16_to_utf8_map(text);
        let mut results = Vec::new();
        loop {
            let mut next = None;
            let hr = unsafe { errors.Next(&mut next) };
            if hr.is_err() {
                break;
            }
            let Some(err) = next else {
                break;
            };
            let start = unsafe { err.StartIndex() }.unwrap_or(0) as usize;
            let len = unsafe { err.Length() }.unwrap_or(0) as usize;
            if let Some(range) = utf16_span_to_utf8_range(&utf16_map, start, len) {
                results.push(range);
            }
        }
        results
    }

    pub(crate) fn suggestions(&self, word: &str, locale: &str) -> Vec<String> {
        let Some(checker) = self.checker_for_locale(locale) else {
            return Vec::new();
        };
        let wide = HSTRING::from(word);
        let Ok(enum_str) = (unsafe { checker.Suggest(&wide) }) else {
            return Vec::new();
        };

        let mut results = Vec::new();
        let mut buf = [PWSTR::null(); 1];
        let mut fetched = 0u32;
        while unsafe { enum_str.Next(&mut buf, Some(&mut fetched)) }.is_ok() && fetched > 0 {
            let ptr = buf[0];
            if !ptr.is_null() {
                if let Ok(text) = unsafe { ptr.to_string() }
                    && !text.is_empty()
                {
                    results.push(text);
                }
                unsafe { CoTaskMemFree(Some(ptr.0 as *const std::ffi::c_void)) };
            }
            buf[0] = PWSTR::null();
            fetched = 0;
        }
        results
    }

    pub(crate) fn learn(&self, word: &str, locale: &str) {
        if let Some(checker) = self.checker_for_locale(locale) {
            let wide = HSTRING::from(word);
            let _ = unsafe { checker.Add(&wide) };
        }
    }
}
