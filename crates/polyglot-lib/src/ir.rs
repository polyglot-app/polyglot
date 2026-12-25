use crate::config::{PlainTextFormat, SourceFormat};
use crate::diagnostics::CompilerDiagnostic;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use unic_langid::LanguageIdentifier;

/// Source span metadata for diagnostics.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpanInfo {
    /// Source file path when known.
    pub file: Option<PathBuf>,
    /// One-based line number when known.
    pub line: Option<usize>,
    /// One-based column number when known.
    pub column: Option<usize>,
    /// UTF-8 byte range (`start..end`) in the normalized source file when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_range: Option<std::ops::Range<usize>>,
}

/// Recorded duplicate key occurrence within a single locale (same file or across files).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DuplicateKeyOccurrence {
    /// Locale identifier where the duplicate key occurred.
    pub locale: String,
    /// Duplicated message key.
    pub key: String,
    /// Source span of the first definition.
    pub first_span: SpanInfo,
    /// Source span of the subsequent duplicate definition.
    pub duplicate_span: SpanInfo,
}

/// Complete parsed localization project across all discovered locales.
#[derive(Debug, Clone)]
pub struct ProjectCatalog {
    /// Source localization format parsed into this catalog.
    pub source_format: SourceFormat,
    /// Primary source locale identifier.
    pub source_locale: LanguageIdentifier,
    /// Parsed resources indexed by locale.
    pub locales: IndexMap<LanguageIdentifier, LocaleResource>,
    /// Diagnostics collected while loading and validating the catalog.
    pub diagnostics: Vec<CompilerDiagnostic>,
}

/// A localized plain-text source document (`.md`, `.mdx`, `.txt`, `.rst`, `.adoc`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocaleDocument {
    /// Path relative to the locale directory (or flat filename), using forward slashes when serialized.
    pub relative_path: PathBuf,
    /// Detected plain-text format of the document.
    pub format: PlainTextFormat,
    /// Raw UTF-8 document text.
    pub content: String,
}

/// All source entries aggregated for a single locale.
#[derive(Debug, Clone)]
pub struct LocaleResource {
    /// Locale identifier for this resource.
    pub locale: LanguageIdentifier,
    /// Source localization format of the files in this resource.
    pub source_format: SourceFormat,
    /// Source file paths loaded for this locale.
    pub files: Vec<PathBuf>,
    /// Raw source file paths paired with their original text.
    pub raw_sources: Vec<(PathBuf, String)>,
    /// Parsed messages keyed by message identifier.
    pub messages: IndexMap<String, MessageEntry>,
    /// Parsed terms keyed by term identifier.
    pub terms: IndexMap<String, TermEntry>,
    /// Localized plain-text documents keyed by POSIX-normalized relative path (e.g. `"prompts/system.md"`).
    pub documents: IndexMap<String, LocaleDocument>,
    /// Top-level resource comments collected from source files.
    pub resource_comments: Vec<String>,
    /// Duplicate message keys detected within this locale.
    pub duplicate_keys: Vec<DuplicateKeyOccurrence>,
}

impl LocaleResource {
    /// Creates an empty resource for the given locale and source format.
    pub fn new(locale: LanguageIdentifier, source_format: SourceFormat) -> Self {
        Self {
            locale,
            source_format,
            files: Vec::new(),
            raw_sources: Vec::new(),
            messages: IndexMap::new(),
            terms: IndexMap::new(),
            documents: IndexMap::new(),
            resource_comments: Vec::new(),
            duplicate_keys: Vec::new(),
        }
    }
}

/// A parsed localization message (`id = ...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessageEntry {
    /// Message identifier.
    pub id: String,
    /// Optional translator comment attached to the message.
    pub comment: Option<String>,
    /// Optional primary message pattern.
    pub value: Option<Pattern>,
    /// Named message attributes mapped to their patterns.
    pub attributes: IndexMap<String, Pattern>,
    /// Source location where the message was defined.
    pub span: SpanInfo,
}

/// A parsed localization term (`-id = ...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TermEntry {
    /// Term identifier without the leading hyphen.
    pub id: String,
    /// Optional comment attached to the term.
    pub comment: Option<String>,
    /// Primary term pattern.
    pub value: Pattern,
    /// Named term attributes mapped to their patterns.
    pub attributes: IndexMap<String, Pattern>,
    /// Source location where the term was defined.
    pub span: SpanInfo,
}

/// Ordered sequence of localization pattern elements.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Pattern {
    /// Ordered pattern elements.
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

/// A single element inside a [`Pattern`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum PatternElement {
    /// Literal text segment.
    Text(String),
    /// Variable reference by name.
    Variable(String),
    /// Quoted string literal expression.
    StringLiteral(String),
    /// Numeric literal expression.
    NumberLiteral(String),
    /// Function invocation with positional and named arguments.
    FunctionCall {
        /// Function name.
        name: String,
        /// Positional arguments passed to the function.
        positional: Vec<InlineExpr>,
        /// Named options passed to the function.
        named: IndexMap<String, InlineExpr>,
    },
    /// Reference to another message or one of its attributes.
    MessageRef {
        /// Target message identifier.
        id: String,
        /// Optional attribute name on the referenced message.
        attribute: Option<String>,
    },
    /// Reference to a term or one of its attributes.
    TermRef {
        /// Target term identifier.
        id: String,
        /// Optional attribute name on the referenced term.
        attribute: Option<String>,
        /// Named arguments passed to the term.
        named_args: IndexMap<String, InlineExpr>,
    },
    /// Single-selector branching expression.
    Select {
        /// Expression evaluated to choose a variant.
        selector: InlineExpr,
        /// Candidate variants for the selector.
        variants: Vec<SelectVariant>,
    },
    /// Multi-selector matching expression (ICU MessageFormat v2).
    MultiSelect {
        /// Expressions evaluated in order to match variant keys.
        selectors: Vec<InlineExpr>,
        /// Candidate multi-key match variants.
        variants: Vec<MatchVariant>,
    },
    /// Inline markup tag (ICU MessageFormat v2).
    Markup {
        /// Markup tag name.
        name: String,
        /// Delimiter kind (open, standalone or close).
        kind: MarkupKind,
        /// Optional key-value options on the markup tag.
        options: IndexMap<String, InlineExpr>,
    },
}

/// Markup delimiter kind for MF2 `{#tag}`, `{#tag/}`, `{/tag}`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MarkupKind {
    /// Opening markup tag (`{#tag}`).
    Open,
    /// Self-closing standalone markup tag (`{#tag/}`).
    Standalone,
    /// Closing markup tag (`{/tag}`).
    Close,
}

/// Variant branch of a [`PatternElement::MultiSelect`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MatchVariant {
    /// Variant keys aligned positionally with each selector.
    pub keys: Vec<VariantKey>,
    /// Whether this variant is the wildcard fallback branch.
    pub is_default: bool,
    /// Pattern rendered when this variant matches.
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
    /// Variable reference by name.
    Variable(String),
    /// Quoted string literal.
    StringLiteral(String),
    /// Numeric literal.
    NumberLiteral(String),
    /// Function invocation.
    FunctionCall {
        /// Function name.
        name: String,
        /// Positional arguments.
        positional: Vec<InlineExpr>,
        /// Named options.
        named: IndexMap<String, InlineExpr>,
    },
    /// Reference to a message or attribute.
    MessageRef {
        /// Target message identifier.
        id: String,
        /// Optional attribute name.
        attribute: Option<String>,
    },
    /// Reference to a term or attribute.
    TermRef {
        /// Target term identifier.
        id: String,
        /// Optional attribute name.
        attribute: Option<String>,
        /// Named arguments passed to the term.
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
    /// Variant matching key.
    pub key: VariantKey,
    /// Whether this variant is the default fallback branch.
    pub is_default: bool,
    /// Pattern rendered when this variant is selected.
    pub pattern: Pattern,
}

/// Key of a [`SelectVariant`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum VariantKey {
    /// Named identifier key (such as a CLDR plural keyword or wildcard).
    Identifier(String),
    /// Exact numeric key.
    Number(String),
}

impl VariantKey {
    /// Returns the raw string representation of this key.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Identifier(s) | Self::Number(s) => s.as_str(),
        }
    }

    /// Returns true if this key is a standard CLDR plural category keyword.
    pub fn is_cldr_plural_keyword(&self) -> bool {
        matches!(
            self.as_str(),
            "zero" | "one" | "two" | "few" | "many" | "other"
        )
    }
}
