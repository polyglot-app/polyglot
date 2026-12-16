use crate::config::SourceFormat;
use crate::diagnostics::CompilerDiagnostic;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

/// Source span metadata for diagnostics.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpanInfo {
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

/// Recorded duplicate key occurrence within a single locale (same file or across files).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DuplicateKeyOccurrence {
    pub locale: String,
    pub key: String,
    pub first_span: SpanInfo,
    pub duplicate_span: SpanInfo,
}

/// Complete parsed localization project across all discovered locales.
#[derive(Debug, Clone)]
pub struct ProjectCatalog {
    pub source_format: SourceFormat,
    pub source_locale: LanguageIdentifier,
    pub locales: IndexMap<LanguageIdentifier, LocaleResource>,
    pub diagnostics: Vec<CompilerDiagnostic>,
}

/// All source entries aggregated for a single locale.
#[derive(Debug, Clone)]
pub struct LocaleResource {
    pub locale: LanguageIdentifier,
    pub source_format: SourceFormat,
    pub files: Vec<PathBuf>,
    pub raw_sources: Vec<(PathBuf, String)>,
    pub messages: IndexMap<String, MessageEntry>,
    pub terms: IndexMap<String, TermEntry>,
    pub resource_comments: Vec<String>,
    pub duplicate_keys: Vec<DuplicateKeyOccurrence>,
}

impl LocaleResource {
    pub fn new(locale: LanguageIdentifier, source_format: SourceFormat) -> Self {
        Self {
            locale,
            source_format,
            files: Vec::new(),
            raw_sources: Vec::new(),
            messages: IndexMap::new(),
            terms: IndexMap::new(),
            resource_comments: Vec::new(),
            duplicate_keys: Vec::new(),
        }
    }
}

/// A parsed Fluent message (`id = ...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessageEntry {
    pub id: String,
    pub comment: Option<String>,
    pub value: Option<Pattern>,
    pub attributes: IndexMap<String, Pattern>,
    pub span: SpanInfo,
}

/// A parsed Fluent term (`-id = ...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TermEntry {
    pub id: String,
    pub comment: Option<String>,
    pub value: Pattern,
    pub attributes: IndexMap<String, Pattern>,
    pub span: SpanInfo,
}

/// Ordered sequence of Fluent pattern elements.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Pattern {
    pub elements: Vec<PatternElement>,
}

impl Pattern {
    /// Returns true if the pattern has no elements or only empty text.
    pub fn is_empty(&self) -> bool {
        self.elements.iter().all(|el| match el {
            PatternElement::Text(t) => t.is_empty(),
            _ => false,
        })
    }

    /// Returns true if any element inside the pattern contains a `Select` or `MultiSelect` expression.
    pub fn has_select(&self) -> bool {
        self.elements.iter().any(|el| {
            matches!(
                el,
                PatternElement::Select { .. } | PatternElement::MultiSelect { .. }
            )
        })
    }

    /// Returns true if the pattern contains explicit Unicode BiDi isolate characters.
    pub fn has_explicit_bidi_chars(&self) -> bool {
        self.elements.iter().any(|el| match el {
            PatternElement::Text(t) => t.chars().any(is_bidi_isolate_char),
            PatternElement::Select { variants, .. } => {
                variants.iter().any(|v| v.pattern.has_explicit_bidi_chars())
            }
            PatternElement::MultiSelect { variants, .. } => {
                variants.iter().any(|v| v.pattern.has_explicit_bidi_chars())
            }
            _ => false,
        })
    }
}

/// Returns true for Unicode BiDi isolate control characters (`FSI`, `PDI`, `LRI`, `RLI`).
pub fn is_bidi_isolate_char(ch: char) -> bool {
    matches!(ch, '\u{2066}' | '\u{2067}' | '\u{2068}' | '\u{2069}')
}

/// Removes Unicode BiDi isolate control characters from text.
pub fn strip_bidi_isolate_chars(input: &str) -> String {
    input
        .chars()
        .filter(|c| !is_bidi_isolate_char(*c))
        .collect()
}

/// A single element inside a Fluent [`Pattern`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PatternElement {
    Text(String),
    Variable(String),
    StringLiteral(String),
    NumberLiteral(String),
    FunctionCall {
        name: String,
        positional: Vec<InlineExpr>,
        named: IndexMap<String, InlineExpr>,
    },
    MessageRef {
        id: String,
        attribute: Option<String>,
    },
    TermRef {
        id: String,
        attribute: Option<String>,
        named_args: IndexMap<String, InlineExpr>,
    },
    Select {
        selector: InlineExpr,
        variants: Vec<SelectVariant>,
    },
    MultiSelect {
        selectors: Vec<InlineExpr>,
        variants: Vec<MatchVariant>,
    },
    Markup {
        name: String,
        kind: MarkupKind,
        options: IndexMap<String, InlineExpr>,
    },
}

/// Markup delimiter kind for MF2 `{#tag}`, `{#tag/}`, `{/tag}`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MarkupKind {
    Open,
    Standalone,
    Close,
}

/// Variant branch of a [`PatternElement::MultiSelect`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MatchVariant {
    pub keys: Vec<VariantKey>,
    pub is_default: bool,
    pub pattern: Pattern,
}

/// Normalizes built-in function names between Fluent (`NUMBER`, `DATETIME`)
/// and MF2 (`number`, `integer`, `datetime`, `date`, `time`).
pub fn canonical_function_name(raw: &str) -> String {
    let trimmed = raw.strip_prefix(':').unwrap_or(raw);
    match trimmed {
        "number" | "integer" | "NUMBER" => "NUMBER".to_string(),
        "datetime" | "date" | "time" | "DATETIME" => "DATETIME".to_string(),
        other => other.to_string(),
    }
}

/// Inline expression allowed as a selector or function/term argument.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum InlineExpr {
    Variable(String),
    StringLiteral(String),
    NumberLiteral(String),
    FunctionCall {
        name: String,
        positional: Vec<InlineExpr>,
        named: IndexMap<String, InlineExpr>,
    },
    MessageRef {
        id: String,
        attribute: Option<String>,
    },
    TermRef {
        id: String,
        attribute: Option<String>,
        named_args: IndexMap<String, InlineExpr>,
    },
}

impl InlineExpr {
    /// Extracts the primary variable name if this expression references or wraps a variable.
    pub fn primary_var_name(&self) -> Option<&str> {
        match self {
            Self::Variable(name) => Some(name.as_str()),
            Self::FunctionCall { positional, .. } => {
                positional.iter().find_map(|arg| arg.primary_var_name())
            }
            _ => None,
        }
    }
}

/// Variant branch of a [`PatternElement::Select`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SelectVariant {
    pub key: VariantKey,
    pub is_default: bool,
    pub pattern: Pattern,
}

/// Key of a [`SelectVariant`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum VariantKey {
    Identifier(String),
    Number(String),
}

impl VariantKey {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Identifier(s) | Self::Number(s) => s.as_str(),
        }
    }

    pub fn is_cldr_plural_keyword(&self) -> bool {
        matches!(
            self.as_str(),
            "zero" | "one" | "two" | "few" | "many" | "other"
        )
    }
}
