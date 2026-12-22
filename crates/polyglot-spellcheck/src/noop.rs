use std::ops::Range;

#[derive(Default)]
pub(crate) struct Backend;

impl Backend {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(crate) fn supports_locale(&self, _locale: &str) -> bool {
        false
    }

    pub(crate) fn check(&self, _text: &str, _locale: &str) -> Vec<Range<usize>> {
        Vec::new()
    }

    pub(crate) fn suggestions(&self, _word: &str, _locale: &str) -> Vec<String> {
        Vec::new()
    }

    pub(crate) fn learn(&self, _word: &str, _locale: &str) {}
}
