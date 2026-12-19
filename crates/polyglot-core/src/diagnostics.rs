//! Compiler diagnostic types, severity levels and machine-readable warning codes.

use crate::config::TargetFormat;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// Diagnostic severity level.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Non-fatal diagnostic indicating a lossy conversion or potential issue.
    Warning,
    /// Fatal diagnostic that prevents successful compilation.
    Error,
}

/// Machine-readable diagnostic codes for parser errors and lossy target conversions.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum WarningCode {
    /// Fluent syntax error or `Entry::Junk` encountered during `.ftl` parsing.
    SyntaxError,
    /// Fluent bundle validation error (e.g. duplicate message IDs).
    BundleValidation,
    /// Target format does not support standalone `-term` definitions.
    UnsupportedTermDefinition,
    /// Referenced `-term` or `-term.attribute` does not exist in the locale.
    UnresolvedTermReference,
    /// Parameterized term reference `-term(arg: ...)` cannot be evaluated dynamically in target.
    ParameterizedTermReference,
    /// Referenced message or message attribute does not exist in the locale.
    UnresolvedMessageReference,
    /// Cyclic reference detected while inlining message or term references.
    CyclicReference,
    /// Fluent attribute `.attr` was flattened into a separate key or `msgctxt`.
    FlattenedAttribute,
    /// Non-plural selector or complex select expression is unsupported in target format.
    UnsupportedSelector,
    /// Exact numeric variant key (e.g. `[0]`) cannot be represented natively in target format.
    UnsupportedExactNumericSelector,
    /// Nested select expressions cannot be represented natively in target format.
    NestedSelector,
    /// Fluent function call (`NUMBER`, `DATETIME`, or custom) lost options or fell back to placeholder.
    LossyFunctionCall,
    /// Explicit Unicode BiDi isolation marks (`\u{2068}` / `\u{2069}`) are unsupported in target format.
    UnsupportedBidiIsolation,
    /// Fluent comments are omitted or only partially preserved in target format.
    UnsupportedComment,
    /// Message exists in source locale but is missing in a target locale.
    MissingLocaleMessage,
    /// Multiple Fluent keys normalized to the same Rust constant identifier.
    DuplicateRustIdentifier,
    /// Multi-selector MF2 `.match` expression cannot be represented natively in target format.
    UnsupportedMultiSelector,
    /// Inline MF2 markup (`{#tag}...{/tag}`) is omitted or flattened cleanly in target format.
    UnsupportedMarkup,
    /// Invalid or incomplete MF2 data model declaration (e.g. missing `*` fallback or duplicate declaration).
    InvalidDeclaration,
}

impl WarningCode {
    /// Short stable diagnostic code string (e.g., `W001`, `E001`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SyntaxError => "E001",
            Self::BundleValidation => "E002",
            Self::UnsupportedTermDefinition => "W001",
            Self::UnresolvedTermReference => "W002",
            Self::ParameterizedTermReference => "W003",
            Self::UnresolvedMessageReference => "W004",
            Self::CyclicReference => "W005",
            Self::FlattenedAttribute => "W006",
            Self::UnsupportedSelector => "W007",
            Self::UnsupportedExactNumericSelector => "W008",
            Self::NestedSelector => "W009",
            Self::LossyFunctionCall => "W010",
            Self::UnsupportedBidiIsolation => "W011",
            Self::UnsupportedComment => "W012",
            Self::MissingLocaleMessage => "W013",
            Self::DuplicateRustIdentifier => "W014",
            Self::UnsupportedMultiSelector => "W015",
            Self::UnsupportedMarkup => "W016",
            Self::InvalidDeclaration => "W017",
        }
    }
}

/// Structured compiler warning or error emitted during parsing or target compilation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompilerDiagnostic {
    /// Diagnostic severity level.
    pub severity: Severity,
    /// Machine-readable diagnostic code.
    pub code: WarningCode,
    /// Identifier of the target being compiled, if applicable.
    pub target_id: Option<String>,
    /// Output format of the target being compiled, if applicable.
    pub target_format: Option<TargetFormat>,
    /// Locale tag associated with this diagnostic, if applicable.
    pub locale: Option<String>,
    /// Message or term identifier associated with this diagnostic, if applicable.
    pub message_id: Option<String>,
    /// Source file path where the issue occurred, if known.
    pub file: Option<PathBuf>,
    /// 1-based line number in the source file, if known.
    pub line: Option<usize>,
    /// 1-based column number in the source file, if known.
    pub column: Option<usize>,
    /// Human-readable diagnostic description.
    pub message: String,
}

impl CompilerDiagnostic {
    /// Creates a warning diagnostic.
    pub fn warning(code: WarningCode, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            code,
            target_id: None,
            target_format: None,
            locale: None,
            message_id: None,
            file: None,
            line: None,
            column: None,
            message: message.into(),
        }
    }

    /// Creates an error diagnostic.
    pub fn error(code: WarningCode, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code,
            target_id: None,
            target_format: None,
            locale: None,
            message_id: None,
            file: None,
            line: None,
            column: None,
            message: message.into(),
        }
    }

    /// Attaches a target identifier and format to this diagnostic.
    pub fn with_target(mut self, target_id: impl Into<String>, format: TargetFormat) -> Self {
        self.target_id = Some(target_id.into());
        self.target_format = Some(format);
        self
    }

    /// Attaches a locale tag to this diagnostic.
    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    /// Attaches a message identifier to this diagnostic.
    pub fn with_message_id(mut self, message_id: impl Into<String>) -> Self {
        self.message_id = Some(message_id.into());
        self
    }

    /// Attaches a source file path, line and column to this diagnostic.
    pub fn with_location(
        mut self,
        file: Option<PathBuf>,
        line: Option<usize>,
        column: Option<usize>,
    ) -> Self {
        self.file = file;
        self.line = line;
        self.column = column;
        self
    }
}

impl fmt::Display for CompilerDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = match self.severity {
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        write!(f, "{level}[{}]", self.code.as_str())?;
        if let Some(target_id) = &self.target_id {
            write!(f, "[target:{target_id}]")?;
        }
        if let Some(locale) = &self.locale {
            write!(f, "[{locale}]")?;
        }
        if let Some(msg_id) = &self.message_id {
            write!(f, " ({msg_id})")?;
        }
        write!(f, ": {}", self.message)?;
        if let Some(file) = &self.file {
            write!(f, " at {}", file.display())?;
            if let Some(line) = self.line {
                write!(f, ":{line}")?;
                if let Some(col) = self.column {
                    write!(f, ":{col}")?;
                }
            }
        }
        Ok(())
    }
}
