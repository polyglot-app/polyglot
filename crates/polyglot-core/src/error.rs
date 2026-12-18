use std::path::PathBuf;
use thiserror::Error;

/// Top-level error type for `polyglot-core`.
#[derive(Debug, Error)]
pub enum PolyglotError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse configuration {path}: {source}")]
    ConfigParse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },

    #[error("failed to serialize configuration: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),

    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("invalid locale identifier '{0}': {1}")]
    InvalidLocale(String, String),

    #[error("failed to parse glob pattern '{pattern}': {source}")]
    InvalidGlob {
        pattern: String,
        #[source]
        source: globset::Error,
    },

    #[error("target '{0}' not found in configuration")]
    TargetNotFound(String),

    #[error("XML serialization error: {0}")]
    Xml(String),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("CSV serialization error: {0}")]
    Csv(#[from] csv::Error),

    #[error("plist serialization error: {0}")]
    Plist(#[from] plist::Error),

    #[error("compilation failed with {errors} error(s) and {warnings} warning(s)")]
    CompilationFailed { errors: usize, warnings: usize },

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("storage error: {0}")]
    Storage(String),
}
