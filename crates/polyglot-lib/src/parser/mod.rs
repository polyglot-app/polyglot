//! Source file parsers, formatters and deletion helpers for Fluent and ICU MessageFormat 2.

/// Helpers for deleting message definitions from source files.
pub mod delete;
/// Project Fluent (`.ftl`) source parser.
pub mod fluent;
/// Canonical source formatters for `.mf2` and `.ftl` files.
pub mod format;
/// ICU MessageFormat 2 (`.mf2`) source parser.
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
    /// Parsed message entries keyed by message identifier.
    pub messages: IndexMap<String, MessageEntry>,
    /// Parsed term entries keyed by term identifier.
    pub terms: IndexMap<String, TermEntry>,
    /// Top-level resource comments extracted from the file.
    pub resource_comments: Vec<String>,
    /// Intra-file duplicate message definitions: `(key, first_span, duplicate_span)`.
    pub duplicate_messages: Vec<(String, SpanInfo, SpanInfo)>,
    /// Parser diagnostics emitted while reading the file.
    pub diagnostics: Vec<CompilerDiagnostic>,
}

/// Pluggable frontend parser for a configured [`SourceFormat`].
pub trait SourceParser: Send + Sync {
    /// Returns the [`SourceFormat`] handled by this parser.
    fn format(&self) -> SourceFormat;
    /// Returns the lowercase file extensions (without leading dot) handled by this parser.
    fn extensions(&self) -> &'static [&'static str];
    /// Parses a single source file into messages, terms and diagnostics.
    fn parse_file(&self, source: &str, file: &Path, locale: &str) -> ParsedSourceFile;
    /// Validates a merged [`LocaleResource`] and returns any bundle-level diagnostics.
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
        .map(|s| s.strip_suffix('\r').unwrap_or(s).chars().count() + 1)
        .unwrap_or(1);
    (line, col)
}
