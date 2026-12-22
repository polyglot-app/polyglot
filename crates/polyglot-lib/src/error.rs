//! Error types for `polyglot-lib`.

use std::path::PathBuf;
use thiserror::Error;

/// Top-level error type for `polyglot-lib`.
#[derive(Debug, Error)]
pub enum PolyglotError {
    /// Filesystem I/O failure.
    #[error("I/O error at {path}: {source}")]
    Io {
        /// Path involved in the I/O operation.
        path: PathBuf,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Failed to parse a `polyglot.toml` configuration file.
    #[error("failed to parse configuration {path}: {source}")]
    ConfigParse {
        /// Path to the configuration file.
        path: PathBuf,
        /// Underlying TOML deserialization error.
        #[source]
        source: toml::de::Error,
    },

    /// Failed to serialize configuration to TOML.
    #[error("failed to serialize configuration: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),

    /// Configuration failed semantic validation.
    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    /// Locale identifier could not be parsed.
    #[error("invalid locale identifier '{0}': {1}")]
    InvalidLocale(String, String),

    /// Failed to compile a file glob pattern.
    #[error("failed to parse glob pattern '{pattern}': {source}")]
    InvalidGlob {
        /// Invalid glob pattern string.
        pattern: String,
        /// Underlying globset parse error.
        #[source]
        source: globset::Error,
    },

    /// Requested target ID does not exist in the project configuration.
    #[error("target '{0}' not found in configuration")]
    TargetNotFound(String),

    /// XML serialization failure.
    #[error("XML serialization error: {0}")]
    Xml(String),

    /// JSON serialization or deserialization failure.
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    /// CSV serialization or deserialization failure.
    #[error("CSV serialization error: {0}")]
    Csv(#[from] csv::Error),

    /// Property list serialization or deserialization failure.
    #[error("plist serialization error: {0}")]
    Plist(#[from] plist::Error),

    /// Compilation terminated with one or more errors.
    #[error("compilation failed with {errors} error(s) and {warnings} warning(s)")]
    CompilationFailed {
        /// Number of compiler errors encountered.
        errors: usize,
        /// Number of compiler warnings encountered.
        warnings: usize,
    },

    /// SQLite database error.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// Storage backend error.
    #[error("storage error: {0}")]
    Storage(String),

    /// Archive export or import error.
    #[error("archive error: {0}")]
    Archive(String),
}
