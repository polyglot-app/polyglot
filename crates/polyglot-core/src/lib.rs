//! Core parser, intermediate representation, diagnostics, and format emitters for Polyglot.

pub mod compiler;
pub mod config;
pub mod diagnostics;
pub mod emitters;
pub mod error;
pub mod ir;
pub mod parser;
pub mod resolver;
pub mod runtime;

pub use compiler::{
    BuildReport, build_catalog_from_sources, compile_catalog, compile_project,
    compile_project_async, discover_source_files, load_catalog, load_catalog_async,
    resolve_output_file_path, scaffold_sample_project, write_build_outputs,
    write_build_outputs_async,
};
pub use config::{
    AndroidPluralStyle, PolyglotConfig, ProjectConfig, SourceFormat, TargetConfig, TargetFormat,
    resolve_config_path,
};
pub use diagnostics::{CompilerDiagnostic, Severity, WarningCode};
pub use emitters::common::{CompiledFile, TargetCompileResult};
pub use error::PolyglotError;
pub use ir::{
    LocaleResource, MarkupKind, MatchVariant, MessageEntry, Pattern, PatternElement,
    ProjectCatalog, TermEntry,
};
pub use runtime::{FluentLocalizer, MessageArg};
