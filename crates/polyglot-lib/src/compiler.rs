use crate::config::{
    PlainTextFormat, PolyglotConfig, SourceFormat, TargetConfig, TargetFormat, parse_langid,
    resolve_config_path,
};
use crate::diagnostics::{CompilerDiagnostic, Severity, WarningCode};
use crate::emitters::common::{CompiledFile, TargetCompileResult};
use crate::emitters::compile_target;
use crate::error::PolyglotError;
use crate::ir::{DuplicateKeyOccurrence, LocaleDocument, LocaleResource, ProjectCatalog, SpanInfo};
use crate::parser::parser_for;
use crate::status::{
    ApprovedIdenticalMatcher, ProjectStatusSummary, ProtectedTermMatcher, StaleEntriesMatcher,
    TerminologyIdenticalMatcher, compute_documents_status, compute_project_status_with_matchers,
};
use globset::{Glob, GlobSet, GlobSetBuilder};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing::debug;
use unic_langid::LanguageIdentifier;
use walkdir::WalkDir;

/// Which compilation unit(s) to load and compile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompileScope {
    /// Compile both structured message targets and plain-text document targets.
    #[default]
    All,
    /// Compile only structured message catalogs (`.mf2`/`.ftl`) and message targets.
    Messages,
    /// Compile only localized plain-text documents (`.md`/`.mdx`/`.txt`/`.rst`/`.adoc`) and `documents` targets.
    Documents,
}

impl CompileScope {
    /// Parses a scope string (`"all"`, `"messages"`, `"documents"`), case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "messages" => Some(Self::Messages),
            "documents" => Some(Self::Documents),
            _ => None,
        }
    }

    /// Returns the canonical snake_case string for this scope.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Messages => "messages",
            Self::Documents => "documents",
        }
    }

    /// Returns `true` if this scope includes structured message catalogs.
    pub fn includes_messages(self) -> bool {
        matches!(self, Self::All | Self::Messages)
    }

    /// Returns `true` if this scope includes plain-text documents.
    pub fn includes_documents(self) -> bool {
        matches!(self, Self::All | Self::Documents)
    }

    /// Returns `true` if `format` belongs to this compilation unit.
    pub fn matches_target(self, format: TargetFormat) -> bool {
        match self {
            Self::All => true,
            Self::Messages => format != TargetFormat::Documents,
            Self::Documents => format == TargetFormat::Documents,
        }
    }
}

/// Full compilation report returned by [`compile_project`].
#[derive(Debug, Clone, Serialize)]
pub struct BuildReport {
    /// Configured project name.
    pub project_name: String,
    /// Primary source locale identifier.
    pub source_locale: String,
    /// All locales included in the build.
    pub locales: Vec<String>,
    /// Diagnostics emitted while loading and validating the source catalog.
    pub catalog_diagnostics: Vec<CompilerDiagnostic>,
    /// Compilation results for each selected target.
    pub targets: Vec<TargetCompileResult>,
    /// Per-locale translation coverage and status summary.
    pub status: ProjectStatusSummary,
}

impl BuildReport {
    /// Iterates over all diagnostics from parsing and target compilation.
    pub fn all_diagnostics(&self) -> impl Iterator<Item = &CompilerDiagnostic> {
        self.catalog_diagnostics
            .iter()
            .chain(self.targets.iter().flat_map(|t| t.diagnostics.iter()))
    }

    /// Total number of errors across parsing and target compilation.
    pub fn error_count(&self) -> usize {
        self.all_diagnostics()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    /// Total number of warnings across parsing and target compilation.
    pub fn warning_count(&self) -> usize {
        self.all_diagnostics()
            .filter(|d| d.severity == Severity::Warning)
            .count()
    }

    /// Returns true if compilation should fail given `strict` mode.
    pub fn is_failure(&self, strict: bool) -> bool {
        self.error_count() > 0 || (strict && self.warning_count() > 0)
    }
}

/// Discovers localization source files grouped by `LanguageIdentifier` based on `source_format`.
pub fn discover_source_files(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<IndexMap<LanguageIdentifier, Vec<PathBuf>>, PolyglotError> {
    let source_root = project_root.join(&config.project.source_dir);
    let includes = config.project.effective_include();
    let glob_set = build_glob_set(&includes)?;
    let exts = parser_for(config.project.source_format).extensions();

    let configured_locales = config.parsed_locales()?;
    let mut by_locale: IndexMap<LanguageIdentifier, Vec<PathBuf>> = IndexMap::new();
    for loc in &configured_locales {
        by_locale.insert(loc.clone(), Vec::new());
    }

    if !source_root.exists() {
        return Ok(by_locale);
    }
    let sandbox = crate::path_sandbox::PathSandbox::new(project_root).ok();

    // 1. Check `<source_dir>/<locale>.<ext>` files
    for loc in &configured_locales {
        for ext in exts {
            let single_file = source_root.join(format!("{loc}.{ext}"));
            if single_file.is_file()
                && sandbox.as_ref().is_none_or(|sb| {
                    sb.ensure_within_root(&single_file, crate::path_sandbox::SandboxMode::Read)
                        .is_ok()
                })
            {
                by_locale.entry(loc.clone()).or_default().push(single_file);
            }
        }
    }

    // 2. Check `<source_dir>/<locale>/**/*` directories
    for loc in &configured_locales {
        let loc_dir = source_root.join(loc.to_string());
        if !loc_dir.is_dir()
            || sandbox.as_ref().is_some_and(|sb| {
                sb.ensure_within_root(&loc_dir, crate::path_sandbox::SandboxMode::Read)
                    .is_err()
            })
        {
            continue;
        }
        let mut found = Vec::new();
        for entry in WalkDir::new(&loc_dir).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let rel = path.strip_prefix(&loc_dir).unwrap_or(path);
            let matches_ext = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| exts.contains(&e));
            if glob_set.is_match(rel) || matches_ext {
                found.push(path.to_path_buf());
            }
        }
        found.sort();
        by_locale.entry(loc.clone()).or_default().extend(found);
    }

    // Sort & deduplicate per locale
    for files in by_locale.values_mut() {
        files.sort();
        files.dedup();
    }

    Ok(by_locale)
}

/// Discovers plain-text localized documents (`.md`, `.mdx`, `.txt`, `.rst`, `.adoc`) grouped by
/// `LanguageIdentifier` under `<source_dir>/<locale>/**/*` and flat `<source_dir>/<locale>.<ext>`.
pub fn discover_plain_text_files(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<IndexMap<LanguageIdentifier, Vec<PathBuf>>, PolyglotError> {
    let source_root = project_root.join(&config.project.source_dir);
    let configured_locales = config.parsed_locales()?;
    let mut by_locale: IndexMap<LanguageIdentifier, Vec<PathBuf>> = IndexMap::new();
    for loc in &configured_locales {
        by_locale.insert(loc.clone(), Vec::new());
    }

    if !source_root.exists() {
        return Ok(by_locale);
    }
    let sandbox = crate::path_sandbox::PathSandbox::new(project_root).ok();

    for loc in &configured_locales {
        for ext in PlainTextFormat::ALL_EXTENSIONS {
            let single_file = source_root.join(format!("{loc}.{ext}"));
            if single_file.is_file()
                && sandbox.as_ref().is_none_or(|sb| {
                    sb.ensure_within_root(&single_file, crate::path_sandbox::SandboxMode::Read)
                        .is_ok()
                })
            {
                by_locale.entry(loc.clone()).or_default().push(single_file);
            }
        }
    }

    for loc in &configured_locales {
        let loc_dir = source_root.join(loc.to_string());
        if !loc_dir.is_dir()
            || sandbox.as_ref().is_some_and(|sb| {
                sb.ensure_within_root(&loc_dir, crate::path_sandbox::SandboxMode::Read)
                    .is_err()
            })
        {
            continue;
        }
        let mut found = Vec::new();
        for entry in WalkDir::new(&loc_dir).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if PlainTextFormat::is_plain_text_path(path) {
                found.push(path.to_path_buf());
            }
        }
        found.sort();
        by_locale.entry(loc.clone()).or_default().extend(found);
    }

    for files in by_locale.values_mut() {
        files.sort();
        files.dedup();
    }

    Ok(by_locale)
}

fn plain_text_relative_path(source_root: &Path, locale: &str, path: &Path) -> PathBuf {
    let loc_dir = source_root.join(locale);
    if let Ok(rel) = path.strip_prefix(&loc_dir) {
        return rel.to_path_buf();
    }
    path.file_name()
        .map(PathBuf::from)
        .unwrap_or_else(|| path.to_path_buf())
}

fn normalize_posix_path(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Loads and parses all configured source files in a project synchronously.
pub fn load_catalog(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<ProjectCatalog, PolyglotError> {
    load_catalog_for_scope(project_root, config, CompileScope::All)
}

/// Loads only the source unit(s) specified by `scope` synchronously.
pub fn load_catalog_for_scope(
    project_root: &Path,
    config: &PolyglotConfig,
    scope: CompileScope,
) -> Result<ProjectCatalog, PolyglotError> {
    load_catalog_for_scope_with_overrides(
        project_root,
        config,
        scope,
        &std::collections::HashMap::new(),
    )
}

/// Loads only the source unit(s) specified by `scope` synchronously, substituting any
/// in-memory unsaved file contents from `overrides` instead of reading those paths from disk.
pub fn load_catalog_for_scope_with_overrides(
    project_root: &Path,
    config: &PolyglotConfig,
    scope: CompileScope,
    overrides: &std::collections::HashMap<PathBuf, String>,
) -> Result<ProjectCatalog, PolyglotError> {
    let mut raw_by_locale: BTreeMap<String, Vec<(PathBuf, String)>> = BTreeMap::new();
    if scope.includes_messages() {
        let files_by_locale = discover_source_files(project_root, config)?;
        for (loc, paths) in &files_by_locale {
            let mut list = Vec::with_capacity(paths.len());
            for path in paths {
                let content = read_with_override(path, overrides)?;
                list.push((path.clone(), content));
            }
            raw_by_locale.insert(loc.to_string(), list);
        }
    }

    let mut catalog = build_catalog_from_sources(config, &raw_by_locale)?;
    if scope.includes_documents() {
        let plain_by_locale = discover_plain_text_files(project_root, config)?;
        let source_root = project_root.join(&config.project.source_dir);
        for (loc, paths) in &plain_by_locale {
            let loc_str = loc.to_string();
            let resource = catalog
                .locales
                .entry(loc.clone())
                .or_insert_with(|| LocaleResource::new(loc.clone(), config.project.source_format));
            for path in paths {
                let Some(format) = PlainTextFormat::from_path(path) else {
                    continue;
                };
                let content = read_with_override(path, overrides)?;
                let rel = plain_text_relative_path(&source_root, &loc_str, path);
                let rel_key = normalize_posix_path(&rel);
                resource.documents.insert(
                    rel_key,
                    LocaleDocument {
                        relative_path: rel,
                        format,
                        content,
                    },
                );
            }
        }
    }

    Ok(catalog)
}

fn read_with_override(
    path: &Path,
    overrides: &std::collections::HashMap<PathBuf, String>,
) -> Result<String, PolyglotError> {
    if let Some(in_mem) = overrides.get(path) {
        return Ok(in_mem.clone());
    }
    if !overrides.is_empty()
        && let Ok(canon) = std::fs::canonicalize(path)
        && let Some(in_mem) = overrides.get(&canon)
    {
        return Ok(in_mem.clone());
    }
    std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Loads and parses all configured source files in a project asynchronously using Tokio.
pub async fn load_catalog_async(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<ProjectCatalog, PolyglotError> {
    load_catalog_for_scope_async(project_root, config, CompileScope::All).await
}

/// Loads only the source unit(s) specified by `scope` asynchronously using Tokio.
pub async fn load_catalog_for_scope_async(
    project_root: &Path,
    config: &PolyglotConfig,
    scope: CompileScope,
) -> Result<ProjectCatalog, PolyglotError> {
    let mut raw_by_locale: BTreeMap<String, Vec<(PathBuf, String)>> = BTreeMap::new();
    if scope.includes_messages() {
        let files_by_locale = discover_source_files(project_root, config)?;
        for (loc, paths) in &files_by_locale {
            let mut list = Vec::with_capacity(paths.len());
            for path in paths {
                let content =
                    tokio::fs::read_to_string(path)
                        .await
                        .map_err(|source| PolyglotError::Io {
                            path: path.clone(),
                            source,
                        })?;
                list.push((path.clone(), content));
            }
            raw_by_locale.insert(loc.to_string(), list);
        }
    }

    let mut catalog = build_catalog_from_sources(config, &raw_by_locale)?;
    if scope.includes_documents() {
        let plain_by_locale = discover_plain_text_files(project_root, config)?;
        let source_root = project_root.join(&config.project.source_dir);
        for (loc, paths) in &plain_by_locale {
            let loc_str = loc.to_string();
            let resource = catalog
                .locales
                .entry(loc.clone())
                .or_insert_with(|| LocaleResource::new(loc.clone(), config.project.source_format));
            for path in paths {
                let Some(format) = PlainTextFormat::from_path(path) else {
                    continue;
                };
                let content =
                    tokio::fs::read_to_string(path)
                        .await
                        .map_err(|source| PolyglotError::Io {
                            path: path.clone(),
                            source,
                        })?;
                let rel = plain_text_relative_path(&source_root, &loc_str, path);
                let rel_key = normalize_posix_path(&rel);
                resource.documents.insert(
                    rel_key,
                    LocaleDocument {
                        relative_path: rel,
                        format,
                        content,
                    },
                );
            }
        }
    }

    Ok(catalog)
}

/// Parses in-memory source files into a [`ProjectCatalog`] using the configured [`crate::config::SourceFormat`].
pub fn build_catalog_from_sources(
    config: &PolyglotConfig,
    raw_by_locale: &BTreeMap<String, Vec<(PathBuf, String)>>,
) -> Result<ProjectCatalog, PolyglotError> {
    let source_format = config.project.source_format;
    let parser = parser_for(source_format);
    let source_locale = config.parsed_source_locale()?;
    let configured_locales = config.parsed_locales()?;
    let mut locales = IndexMap::new();
    let mut diagnostics = Vec::new();

    for loc in configured_locales {
        let loc_str = loc.to_string();
        let mut resource = LocaleResource::new(loc.clone(), source_format);

        if let Some(files) = raw_by_locale.get(&loc_str) {
            for (path, content) in files {
                debug!(locale = %loc_str, format = ?source_format, file = %path.display(), "parsing source");
                resource.files.push(path.clone());
                resource.raw_sources.push((path.clone(), content.clone()));

                let parsed = parser.parse_file(content, path, &loc_str);
                diagnostics.extend(parsed.diagnostics);
                resource.resource_comments.extend(parsed.resource_comments);
                for (id, first_span, duplicate_span) in parsed.duplicate_messages {
                    record_duplicate_key(
                        &mut resource,
                        &mut diagnostics,
                        &loc_str,
                        id,
                        first_span,
                        duplicate_span,
                    );
                }
                for (id, term) in parsed.terms {
                    resource.terms.insert(id, term);
                }
                merge_parsed_messages(&mut resource, &mut diagnostics, &loc_str, parsed.messages);
            }
        }

        diagnostics.extend(parser.validate_locale(&loc, &resource));
        locales.insert(loc, resource);
    }

    // Handle any extra locales passed in `raw_by_locale` if not already in `config.project.locales`.
    for (loc_str, files) in raw_by_locale {
        let loc = parse_langid(loc_str)?;
        if locales.contains_key(&loc) {
            continue;
        }
        let mut resource = LocaleResource::new(loc.clone(), source_format);
        for (path, content) in files {
            resource.files.push(path.clone());
            resource.raw_sources.push((path.clone(), content.clone()));
            let parsed = parser.parse_file(content, path, loc_str);
            diagnostics.extend(parsed.diagnostics);
            resource.resource_comments.extend(parsed.resource_comments);
            for (id, first_span, duplicate_span) in parsed.duplicate_messages {
                record_duplicate_key(
                    &mut resource,
                    &mut diagnostics,
                    loc_str,
                    id,
                    first_span,
                    duplicate_span,
                );
            }
            for (id, term) in parsed.terms {
                resource.terms.insert(id, term);
            }
            for (id, msg) in parsed.messages {
                if let Some(first_span) = resource
                    .messages
                    .get(&id)
                    .map(|existing| existing.span.clone())
                {
                    record_duplicate_key(
                        &mut resource,
                        &mut diagnostics,
                        loc_str,
                        id.clone(),
                        first_span,
                        msg.span.clone(),
                    );
                }
                resource.messages.insert(id, msg);
            }
        }
        diagnostics.extend(parser.validate_locale(&loc, &resource));
        locales.insert(loc, resource);
    }

    Ok(ProjectCatalog {
        source_format,
        source_locale,
        locales,
        diagnostics,
    })
}

fn merge_parsed_messages(
    resource: &mut LocaleResource,
    diagnostics: &mut Vec<CompilerDiagnostic>,
    loc_str: &str,
    messages: IndexMap<String, crate::ir::MessageEntry>,
) {
    for (id, msg) in messages {
        if let Some(existing) = resource.messages.get(&id) {
            let first_span = existing.span.clone();
            record_duplicate_key(
                resource,
                diagnostics,
                loc_str,
                id.clone(),
                first_span,
                msg.span.clone(),
            );
        }
        resource.messages.insert(id, msg);
    }
}

fn record_duplicate_key(
    resource: &mut LocaleResource,
    diagnostics: &mut Vec<CompilerDiagnostic>,
    locale: &str,
    key: String,
    first_span: SpanInfo,
    duplicate_span: SpanInfo,
) {
    diagnostics.push(
        CompilerDiagnostic::error(
            WarningCode::BundleValidation,
            format!("duplicate message key '{key}' in locale '{locale}'"),
        )
        .with_locale(locale)
        .with_message_id(&key)
        .with_span(&duplicate_span)
        .with_primary_label("duplicate key defined here")
        .with_related("first defined here", first_span.clone())
        .with_help("remove or rename one of the duplicate message definitions"),
    );
    resource.duplicate_keys.push(DuplicateKeyOccurrence {
        locale: locale.to_string(),
        key,
        first_span,
        duplicate_span,
    });
}

/// Compiles a parsed [`ProjectCatalog`] against configured targets.
pub fn compile_catalog(
    config: &PolyglotConfig,
    catalog: &ProjectCatalog,
    target_filter: Option<&str>,
) -> Result<BuildReport, PolyglotError> {
    compile_catalog_with_protected(
        config,
        catalog,
        target_filter,
        &ProtectedTermMatcher::default(),
    )
}

/// Compiles a parsed [`ProjectCatalog`] against configured targets, classifying exact
/// Protected Term matches as [`crate::status::LocaleItemState::Protected`].
pub fn compile_catalog_with_protected(
    config: &PolyglotConfig,
    catalog: &ProjectCatalog,
    target_filter: Option<&str>,
    protected: &ProtectedTermMatcher,
) -> Result<BuildReport, PolyglotError> {
    compile_catalog_for_scope(config, catalog, target_filter, CompileScope::All, protected)
}

/// Compiles a parsed [`ProjectCatalog`] restricted to the targets belonging to `scope`.
pub fn compile_catalog_for_scope(
    config: &PolyglotConfig,
    catalog: &ProjectCatalog,
    target_filter: Option<&str>,
    scope: CompileScope,
    protected: &ProtectedTermMatcher,
) -> Result<BuildReport, PolyglotError> {
    compile_catalog_for_scope_with_matchers(
        config,
        catalog,
        target_filter,
        scope,
        protected,
        &TerminologyIdenticalMatcher::default(),
        &ApprovedIdenticalMatcher::default(),
        &StaleEntriesMatcher::default(),
    )
}

/// Compiles a catalog for `scope` using Protected Term, per-locale Terminology identical
/// loan-word, per-entry approved-identical and stale matchers.
#[allow(clippy::too_many_arguments)]
pub fn compile_catalog_for_scope_with_matchers(
    config: &PolyglotConfig,
    catalog: &ProjectCatalog,
    target_filter: Option<&str>,
    scope: CompileScope,
    protected: &ProtectedTermMatcher,
    terminology_identical: &TerminologyIdenticalMatcher,
    approved_identical: &ApprovedIdenticalMatcher,
    stale_entries: &StaleEntriesMatcher,
) -> Result<BuildReport, PolyglotError> {
    let selected_targets: Vec<&TargetConfig> = match target_filter {
        Some(id) => {
            let t = config
                .targets
                .iter()
                .find(|t| t.id == id)
                .ok_or_else(|| PolyglotError::TargetNotFound(id.to_string()))?;
            if scope.matches_target(t.format) {
                vec![t]
            } else {
                Vec::new()
            }
        }
        None => config
            .targets
            .iter()
            .filter(|t| scope.matches_target(t.format))
            .collect(),
    };

    let mut catalog_diagnostics = catalog.diagnostics.clone();
    if scope.includes_messages() && !selected_targets.is_empty() {
        crate::emitters::common::warn_missing_locale_messages(catalog, &mut catalog_diagnostics);
    }

    let mut seen_resolver_warnings = std::collections::HashSet::new();
    let mut targets = Vec::with_capacity(selected_targets.len());
    for target in selected_targets {
        let mut target_res = compile_target(catalog, target)?;
        target_res.diagnostics.retain(|d| {
            if !matches!(
                d.code,
                WarningCode::UnresolvedTermReference
                    | WarningCode::ParameterizedTermReference
                    | WarningCode::UnresolvedMessageReference
                    | WarningCode::CyclicReference
            ) {
                return true;
            }
            seen_resolver_warnings.insert((
                d.code,
                d.locale.clone(),
                d.message_id.clone(),
                d.file.clone(),
                d.line,
                d.column,
                d.message.clone(),
            ))
        });
        targets.push(target_res);
    }
    let mut status = if scope.includes_messages() {
        compute_project_status_with_matchers(
            catalog,
            protected,
            terminology_identical,
            approved_identical,
            stale_entries,
        )
    } else {
        ProjectStatusSummary {
            source_locale: config.project.source_locale.clone(),
            ..ProjectStatusSummary::default()
        }
    };
    if scope.includes_documents() {
        status.documents = compute_documents_status(catalog);
    }

    Ok(BuildReport {
        project_name: config.project.name.clone(),
        source_locale: config.project.source_locale.clone(),
        locales: catalog.locales.keys().map(|l| l.to_string()).collect(),
        catalog_diagnostics,
        targets,
        status,
    })
}

/// Loads `polyglot.toml`, hydrates the catalog from the provided [`crate::storage::TranslationStore`]
/// (fast zero-parse `ir_postcard` cache when on-disk files are unchanged) and compiles targets.
pub fn compile_project_with_store(
    store: &mut crate::storage::TranslationStore,
    input_path: &Path,
    target_filter: Option<&str>,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load(&config_path)?;
    let catalog = store.load_catalog_from_store(&project_root, &config)?;
    let protected = store
        .protected_term_matcher_for_project(&project_root)
        .unwrap_or_default();
    let terminology_identical = store
        .terminology_identical_matcher_for_project(&project_root)
        .unwrap_or_default();
    let approved_identical = store
        .list_approved_identical(&project_root)
        .map(ApprovedIdenticalMatcher::from_map)
        .unwrap_or_default();
    let stale_entries = store
        .list_stale_entries(&project_root)
        .map(StaleEntriesMatcher::from_set)
        .unwrap_or_default();
    let report = compile_catalog_for_scope_with_matchers(
        &config,
        &catalog,
        target_filter,
        CompileScope::All,
        &protected,
        &terminology_identical,
        &approved_identical,
        &stale_entries,
    )?;
    Ok((project_root, config, report))
}

/// Loads `polyglot.toml`, discovers source files, and compiles targets synchronously.
pub fn compile_project(
    input_path: &Path,
    target_filter: Option<&str>,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    compile_project_with_protected(input_path, target_filter, &ProtectedTermMatcher::default())
}

/// Loads `polyglot.toml`, discovers source files, and compiles targets synchronously with an
/// explicit [`ProtectedTermMatcher`].
pub fn compile_project_with_protected(
    input_path: &Path,
    target_filter: Option<&str>,
    protected: &ProtectedTermMatcher,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    compile_project_for_scope(input_path, target_filter, CompileScope::All, protected)
}

/// Loads `polyglot.toml`, discovers only the source unit(s) for `scope`, and compiles matching
/// targets synchronously.
pub fn compile_project_for_scope(
    input_path: &Path,
    target_filter: Option<&str>,
    scope: CompileScope,
    protected: &ProtectedTermMatcher,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load(&config_path)?;
    let terminology_identical =
        crate::storage::load_terminology_identical_from_disk(&project_root, &config, None)
            .unwrap_or_default();
    compile_project_for_scope_with_matchers(
        input_path,
        target_filter,
        scope,
        protected,
        &terminology_identical,
        &ApprovedIdenticalMatcher::default(),
        &StaleEntriesMatcher::default(),
    )
}

/// Loads `polyglot.toml`, discovers only the source unit(s) for `scope`, and compiles matching
/// targets synchronously using Protected Term, per-locale Terminology loan-word, per-entry
/// approved-identical and stale matchers.
#[allow(clippy::too_many_arguments)]
pub fn compile_project_for_scope_with_matchers(
    input_path: &Path,
    target_filter: Option<&str>,
    scope: CompileScope,
    protected: &ProtectedTermMatcher,
    terminology_identical: &TerminologyIdenticalMatcher,
    approved_identical: &ApprovedIdenticalMatcher,
    stale_entries: &StaleEntriesMatcher,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load(&config_path)?;
    let catalog = load_catalog_for_scope(&project_root, &config, scope)?;
    let report = compile_catalog_for_scope_with_matchers(
        &config,
        &catalog,
        target_filter,
        scope,
        protected,
        terminology_identical,
        approved_identical,
        stale_entries,
    )?;
    Ok((project_root, config, report))
}

/// Loads `polyglot.toml`, discovers source files, and compiles targets asynchronously via Tokio.
pub async fn compile_project_async(
    input_path: &Path,
    target_filter: Option<&str>,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    compile_project_async_with_protected(
        input_path,
        target_filter,
        &ProtectedTermMatcher::default(),
    )
    .await
}

/// Loads `polyglot.toml`, discovers source files, and compiles targets asynchronously via Tokio
/// with an explicit [`ProtectedTermMatcher`].
pub async fn compile_project_async_with_protected(
    input_path: &Path,
    target_filter: Option<&str>,
    protected: &ProtectedTermMatcher,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    compile_project_for_scope_async(input_path, target_filter, CompileScope::All, protected).await
}

/// Loads `polyglot.toml`, discovers only the source unit(s) for `scope`, and compiles matching
/// targets asynchronously via Tokio.
pub async fn compile_project_for_scope_async(
    input_path: &Path,
    target_filter: Option<&str>,
    scope: CompileScope,
    protected: &ProtectedTermMatcher,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let terminology_identical =
        crate::storage::load_terminology_identical_from_disk(&project_root, &config, None)
            .unwrap_or_default();
    compile_project_for_scope_with_matchers_async(
        input_path,
        target_filter,
        scope,
        protected,
        &terminology_identical,
        &ApprovedIdenticalMatcher::default(),
        &StaleEntriesMatcher::default(),
    )
    .await
}

/// Loads `polyglot.toml`, discovers only the source unit(s) for `scope`, and compiles matching
/// targets asynchronously via Tokio using Protected Term, per-locale Terminology loan-word,
/// per-entry approved-identical and stale matchers.
#[allow(clippy::too_many_arguments)]
pub async fn compile_project_for_scope_with_matchers_async(
    input_path: &Path,
    target_filter: Option<&str>,
    scope: CompileScope,
    protected: &ProtectedTermMatcher,
    terminology_identical: &TerminologyIdenticalMatcher,
    approved_identical: &ApprovedIdenticalMatcher,
    stale_entries: &StaleEntriesMatcher,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let catalog = load_catalog_for_scope_async(&project_root, &config, scope).await?;
    let report = compile_catalog_for_scope_with_matchers(
        &config,
        &catalog,
        target_filter,
        scope,
        protected,
        terminology_identical,
        approved_identical,
        stale_entries,
    )?;
    Ok((project_root, config, report))
}

/// Writes compiled target artifacts to disk synchronously using atomic temp-file renames.
pub fn write_build_outputs(
    project_root: &Path,
    config: &PolyglotConfig,
    report: &BuildReport,
) -> Result<Vec<PathBuf>, PolyglotError> {
    let mut written = Vec::new();
    for target_res in &report.targets {
        let Some(target_cfg) = config.targets.iter().find(|t| t.id == target_res.target_id) else {
            continue;
        };
        for file in &target_res.files {
            let dest = resolve_output_file_path(project_root, target_cfg, file);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|source| PolyglotError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            atomic_write_sync(&dest, file.content.as_bytes())?;
            written.push(dest);
        }
    }
    Ok(written)
}

/// Writes compiled target artifacts to disk asynchronously via Tokio using atomic temp-file
/// renames.
pub async fn write_build_outputs_async(
    project_root: &Path,
    config: &PolyglotConfig,
    report: &BuildReport,
) -> Result<Vec<PathBuf>, PolyglotError> {
    let mut written = Vec::new();
    for target_res in &report.targets {
        let Some(target_cfg) = config.targets.iter().find(|t| t.id == target_res.target_id) else {
            continue;
        };
        for file in &target_res.files {
            let dest = resolve_output_file_path(project_root, target_cfg, file);
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|source| PolyglotError::Io {
                        path: parent.to_path_buf(),
                        source,
                    })?;
            }
            atomic_write_async(&dest, file.content.as_bytes()).await?;
            written.push(dest);
        }
    }
    Ok(written)
}

fn temp_output_path(dest: &Path) -> PathBuf {
    static NEXT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    dest.with_file_name(format!(".{file_name}.{pid}.{seq}.polyglot.tmp"))
}

fn atomic_write_sync(dest: &Path, bytes: &[u8]) -> Result<(), PolyglotError> {
    let tmp = temp_output_path(dest);
    if let Err(source) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(PolyglotError::Io { path: tmp, source });
    }
    if let Err(source) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(PolyglotError::Io {
            path: dest.to_path_buf(),
            source,
        });
    }
    Ok(())
}

async fn atomic_write_async(dest: &Path, bytes: &[u8]) -> Result<(), PolyglotError> {
    let tmp = temp_output_path(dest);
    if let Err(source) = tokio::fs::write(&tmp, bytes).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(PolyglotError::Io { path: tmp, source });
    }
    if let Err(source) = tokio::fs::rename(&tmp, dest).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(PolyglotError::Io {
            path: dest.to_path_buf(),
            source,
        });
    }
    Ok(())
}

/// Resolves the final output path for a compiled artifact relative to `project_root`.
pub fn resolve_output_file_path(
    project_root: &Path,
    target: &TargetConfig,
    file: &CompiledFile,
) -> PathBuf {
    let single_file_format = matches!(
        target.format,
        TargetFormat::AppleXcstrings
            | TargetFormat::Csv
            | TargetFormat::Tsv
            | TargetFormat::RustKeys
    );
    let base = project_root.join(&target.output);
    if single_file_format && target.output.extension().is_some() {
        base
    } else {
        base.join(&file.relative_path)
    }
}

/// Scaffolds a starter Polyglot project (`polyglot.toml` and starter locale files)
/// for the requested [`SourceFormat`].
pub fn scaffold_sample_project(
    dir: &Path,
    project_name: Option<&str>,
    source_format: SourceFormat,
    overwrite: bool,
) -> Result<PathBuf, PolyglotError> {
    std::fs::create_dir_all(dir).map_err(|source| PolyglotError::Io {
        path: dir.to_path_buf(),
        source,
    })?;

    let config_path = dir.join("polyglot.toml");
    if !config_path.exists() || overwrite {
        let name = project_name
            .map(str::to_owned)
            .or_else(|| {
                dir.canonicalize()
                    .ok()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| "MyApp".to_string());
        let cfg = PolyglotConfig::default_sample_with_format(name, source_format);
        std::fs::write(&config_path, cfg.to_toml_string()?).map_err(|source| {
            PolyglotError::Io {
                path: config_path.clone(),
                source,
            }
        })?;
    }

    let en_dir = dir.join("locales/en");
    let es_dir = dir.join("locales/es");
    std::fs::create_dir_all(&en_dir).map_err(|source| PolyglotError::Io {
        path: en_dir.clone(),
        source,
    })?;
    std::fs::create_dir_all(&es_dir).map_err(|source| PolyglotError::Io {
        path: es_dir.clone(),
        source,
    })?;

    let (ext, en_body, es_body) = match source_format {
        SourceFormat::IcuV2 => (
            "mf2",
            "### Sample Localization (ICU MessageFormat v2)\n\n\
             # Welcome message\n\
             welcome = Welcome to Polyglot, {$user}!\n\n\
             welcome.subtitle = Edit any .mf2 file to see live compilation.\n\n\
             items =\n\
             \x20   .input {$count :number}\n\
             \x20   .match $count\n\
             \x20   one {{{$count :number} item}}\n\
             \x20   *   {{{$count :number} items}}\n",
            "### Localización de ejemplo (ICU MessageFormat v2)\n\n\
             welcome = ¡Bienvenido a Polyglot, {$user}!\n\n\
             welcome.subtitle = Edita cualquier archivo .mf2 para ver la compilación en vivo.\n\n\
             items =\n\
             \x20   .input {$count :number}\n\
             \x20   .match $count\n\
             \x20   one {{{$count :number} elemento}}\n\
             \x20   *   {{{$count :number} elementos}}\n",
        ),
    };

    let en_file = en_dir.join(format!("main.{ext}"));
    let es_file = es_dir.join(format!("main.{ext}"));
    if !en_file.exists() || overwrite {
        std::fs::write(&en_file, en_body).map_err(|source| PolyglotError::Io {
            path: en_file,
            source,
        })?;
    }
    if !es_file.exists() || overwrite {
        std::fs::write(&es_file, es_body).map_err(|source| PolyglotError::Io {
            path: es_file,
            source,
        })?;
    }

    Ok(config_path)
}

/// Copies all source-locale files and messages into a newly added `target_locale` so every
/// message starts out present and marked as untranslated in the project status summary.
///
/// Existing files in `target_locale` are never overwritten. If the source locale has no files
/// yet, the empty `<source_dir>/<target_locale>` directory is created.
pub fn seed_target_locale_from_source(
    project_root: &Path,
    config: &PolyglotConfig,
    target_locale: &str,
) -> Result<Vec<PathBuf>, PolyglotError> {
    let target_trimmed = target_locale.trim();
    if target_trimmed.is_empty()
        || target_trimmed.eq_ignore_ascii_case(&config.project.source_locale)
    {
        return Ok(Vec::new());
    }

    let source_lang = config.parsed_source_locale()?;
    let files_by_locale = discover_source_files(project_root, config)?;
    let plain_by_locale = discover_plain_text_files(project_root, config)?;
    let mut source_files = files_by_locale
        .get(&source_lang)
        .cloned()
        .unwrap_or_default();
    if let Some(plain_files) = plain_by_locale.get(&source_lang) {
        source_files.extend(plain_files.iter().cloned());
    }

    let source_root = project_root.join(&config.project.source_dir);
    let src_locale_dir = source_root.join(source_lang.to_string());
    let trg_locale_dir = source_root.join(target_trimmed);

    if source_files.is_empty() {
        std::fs::create_dir_all(&trg_locale_dir).map_err(|source| PolyglotError::Io {
            path: trg_locale_dir.clone(),
            source,
        })?;
        return Ok(Vec::new());
    }

    let default_ext = config
        .project
        .source_format
        .extensions()
        .first()
        .copied()
        .unwrap_or("mf2");

    let mut created = Vec::new();
    for src_file in &source_files {
        let dest = if let Ok(rel) = src_file.strip_prefix(&src_locale_dir) {
            trg_locale_dir.join(rel)
        } else {
            let ext = src_file
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or(default_ext);
            source_root.join(format!("{target_trimmed}.{ext}"))
        };

        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|source| PolyglotError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        if dest.exists() {
            continue;
        }

        let content = std::fs::read_to_string(src_file).map_err(|source| PolyglotError::Io {
            path: src_file.clone(),
            source,
        })?;
        std::fs::write(&dest, content).map_err(|source| PolyglotError::Io {
            path: dest.clone(),
            source,
        })?;
        created.push(dest);
    }

    Ok(created)
}

fn build_glob_set(patterns: &[String]) -> Result<GlobSet, PolyglotError> {
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        let glob = Glob::new(pat).map_err(|source| PolyglotError::InvalidGlob {
            pattern: pat.clone(),
            source,
        })?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|source| PolyglotError::InvalidGlob {
            pattern: patterns.join(","),
            source,
        })
}
