pub mod delete;
pub mod fluent;
pub mod format;
pub mod icu_mf2;

pub use delete::{delete_message_from_project_files, delete_message_from_source};
pub use fluent::parse_ftl;
pub use format::{
    FormatFilesReport, format_fluent_source, format_mf2_source, format_project_files,
    format_source_str,
};

use crate::config::SourceFormat;
use crate::diagnostics::CompilerDiagnostic;
use crate::ir::{LocaleResource, MessageEntry, SpanInfo, TermEntry};
use fluent::FluentSourceParser;
use icu_mf2::IcuMf2SourceParser;
use indexmap::IndexMap;
use std::path::Path;
use unic_langid::LanguageIdentifier;

/// Parsed result for a single localization source file (`.mf2` or `.ftl`).
#[derive(Debug, Clone)]
pub struct ParsedSourceFile {
    pub messages: IndexMap<String, MessageEntry>,
    pub terms: IndexMap<String, TermEntry>,
    pub resource_comments: Vec<String>,
    /// Intra-file duplicate message definitions: `(key, first_span, duplicate_span)`.
    pub duplicate_messages: Vec<(String, SpanInfo, SpanInfo)>,
    pub diagnostics: Vec<CompilerDiagnostic>,
}

/// Pluggable frontend parser for a configured [`SourceFormat`].
pub trait SourceParser: Send + Sync {
    fn format(&self) -> SourceFormat;
    fn extensions(&self) -> &'static [&'static str];
    fn parse_file(&self, source: &str, file: &Path, locale: &str) -> ParsedSourceFile;
    fn validate_locale(
        &self,
        locale: &LanguageIdentifier,
        resource: &LocaleResource,
    ) -> Vec<CompilerDiagnostic>;
}

/// Returns the [`SourceParser`] implementation for `format`.
pub fn parser_for(format: SourceFormat) -> Box<dyn SourceParser> {
    match format {
        SourceFormat::IcuV2 => Box::new(IcuMf2SourceParser),
        SourceFormat::Fluent => Box::new(FluentSourceParser),
    }
}

pub(crate) fn byte_offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let clamped = offset.min(source.len());
    let mut boundary = clamped;
    while boundary > 0 && !source.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let prefix = &source[..boundary];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = prefix
        .rsplit('\n')
        .next()
        .map(|s| s.chars().count() + 1)
        .unwrap_or(1);
    (line, col)
}
