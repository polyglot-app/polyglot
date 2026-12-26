//! Core parser, intermediate representation, diagnostics, and format emitters for Polyglot.

/// Source-only ZIP archive export and import for projects and workspaces.
pub mod archive;
/// Project discovery, catalog loading and target compilation.
pub mod compiler;
/// Configuration types and manifest loading for `polyglot.toml`.
pub mod config;
/// Compiler diagnostic severity, warning codes and reporting types.
pub mod diagnostics;
/// Target format emitters for compiled localization artifacts.
pub mod emitters;
/// Error types returned by core Polyglot operations.
pub mod error;
pub mod importers;
/// Language-neutral intermediate representation for localization catalogs.
pub mod ir;
pub mod locales;
pub mod lock;
/// Source parser and formatter for MF2 files (plus `.ftl` parser for the Fluent importer).
pub mod parser;
/// Strict filesystem path containment for project-scoped operations.
pub mod path_sandbox;
pub mod preview;
/// Cross-reference resolution for message and term graphs.
pub mod resolver;
/// Runtime localization helpers for evaluating compiled Fluent bundles.
pub mod runtime;
pub mod status;
pub mod storage;

pub use archive::{
    ArchiveExportReport, ArchiveImportReport, ArchiveProgress, collect_archive_entries,
    export_archive, import_archive_from_bytes, import_archive_from_path,
};
pub use compiler::{
    BuildReport, CompileScope, build_catalog_from_sources, compile_catalog,
    compile_catalog_for_scope, compile_catalog_for_scope_with_matchers,
    compile_catalog_with_protected, compile_project, compile_project_async,
    compile_project_async_with_protected, compile_project_for_scope,
    compile_project_for_scope_async, compile_project_for_scope_with_matchers,
    compile_project_for_scope_with_matchers_async, compile_project_with_protected,
    compile_project_with_store, discover_plain_text_files, discover_source_files, load_catalog,
    load_catalog_async, load_catalog_for_scope, load_catalog_for_scope_async,
    load_catalog_for_scope_with_overrides, resolve_output_file_path, scaffold_sample_project,
    seed_target_locale_from_source, write_build_outputs, write_build_outputs_async,
};
pub use config::{
    AndroidPluralStyle, DEFAULT_GLOSSARIES_DIR, PlainTextFormat, PolyglotConfig,
    PolyglotConfigDraft, PolyglotManifest, ProjectConfig, ProjectConfigDraft, ResolvedWorkspace,
    SourceFormat, TargetConfig, TargetFormat, WorkspaceConfig, WorkspaceTable, resolve_config_path,
    scaffold_empty_project,
};
pub use diagnostics::{CompilerDiagnostic, RelatedLocation, Severity, WarningCode};
pub use emitters::common::{CompiledFile, TargetCompileResult};
pub use emitters::mf2_source::{
    emit_source_catalog, serialize_locale_mf2, serialize_locale_source,
};
pub use error::PolyglotError;
pub use importers::{
    DiscoveredImportFile, DuplicateKeyCandidate, DuplicateKeyReport, DuplicateKeyStrategy,
    ImportDuplicateAnalysis, ImportOptions, ImportResult, ImportSelection, KeyConflictResolution,
    ScanResult, analyze_import_duplicates, import_sources, scan_directory_for_imports,
    write_imported_project,
};
pub use ir::{
    DuplicateKeyOccurrence, LocaleDocument, LocaleResource, MarkupKind, MatchVariant, MessageEntry,
    Pattern, PatternElement, ProjectCatalog, SpanInfo, TermEntry,
};
pub use locales::{
    SUPPORTED_LOCALES, SupportedLocale, detect_host_locale, detect_os_locale,
    find_supported_locale, match_supported_locale, parse_and_canonicalize_bcp47,
    search_supported_locales,
};
pub use lock::ProjectBuildLock;
pub use parser::{
    FormatFilesReport, delete_message_from_project_files, delete_message_from_source,
    format_mf2_source, format_project_files, format_source_str,
};
pub use path_sandbox::{PathSandbox, SandboxMode, validate_locale_segment, validate_relative_path};
pub use preview::{
    MessagePreviewSnapshot, MessageVariableSpec, PreviewLocaleEntry, PreviewLocaleStatus,
    PreviewMessageDiagnostic, SingleMessageCheckResult, VariableKind, build_message_preview,
    build_message_preview_with_matchers, check_single_message_for_preview, find_pattern_by_key,
    inspect_pattern_variables, next_message_key, ordered_message_keys,
    parse_single_message_for_preview, previous_message_key, render_message_key,
};
pub use runtime::{FluentLocalizer, MessageArg};
pub use status::{
    ApprovedIdenticalMatcher, DocumentItemState, DocumentItemStatus, EnforceableProtectedStats,
    ExtraKeyEntry, LocaleDocumentStatusSummary, LocaleItemState, LocaleItemStatus,
    LocaleStatusSummary, MessageStatusEntry, ProjectDocumentsStatusSummary, ProjectStatusSummary,
    ProtectedTermMatcher, StaleEntriesMatcher, StaleKeysStats, StoredDocumentState, SyncKeysStats,
    TerminologyIdenticalMatcher, compute_documents_status, compute_documents_status_with_states,
    compute_project_status, compute_project_status_with_matchers,
    compute_project_status_with_protected, enforceable_protected_stats_for_summaries, hash_pattern,
    preview_pattern, stale_keys_stats_for_summaries, sync_keys_stats_for_summaries,
};
pub use storage::{
    ChangeSummary, DATA_DIR_ENV, DbLocaleSummary, DbProjectStatus, DeleteWorkspaceDataReport,
    DiffLine, DiffLineKind, DocumentDocValue, DocumentNoteDocValue, EnforceProtectedReport,
    EntryDocValue, EntryUpsert, FileDocMeta, GlossaryDoc, GlossaryExchangeFormat,
    GlossaryHistoryItem, GlossaryHistoryPage, GlossaryImportPreview, GlossaryKind,
    GlossaryPromptSummary, GlossaryRecord, GlossaryScope, GlossarySyncReport, GlossaryTermRecord,
    GlossaryTermSnapshot, GlossaryTermUpsert, GlossaryTranslationRecord, HistoryChangeAction,
    HistoryItemKind, HistoryPageCursor, LocaleDoc, LocaleHistoryItem, LocaleHistoryPage,
    LocaleHistoryQuery, LocaleNoteRecord, MaterializeReport, MessageNoteDocValue, NoteTargetKind,
    PERSON_DOC_SCHEMA_VERSION, PersonDoc, PersonProfileSnapshot, PersonRecord, ProjectRecord,
    REVIEW_DOC_SCHEMA_VERSION, RemoveStaleKeysReport, RevertResult, ReviewDoc, ReviewEntryState,
    SearchDocType, SearchHit, SemanticDiffItem, SemanticDiffReport, SyncReport,
    SyncTargetKeysReport, TeamMemberRecord, TeamRecord, TeamRole, TmSuggestion, TranslationOrigin,
    TranslationStateKind, TranslationStore, WorkspaceHistoryItemRecord, WorkspaceHistoryPage,
    canonicalize_project_root, compute_line_diff, default_db_path, detect_os_display_name,
    export_glossary_to_string, format_history_preview, format_history_timestamp,
    load_protected_terms_from_disk, load_terminology_identical_from_disk, new_uuid_v4,
    parse_glossary_file, parse_glossary_str, resolve_storage_dir, storage_app_identifier,
    utc_date_days_ago, utc_now_rfc3339, utc_today_date_string,
};
