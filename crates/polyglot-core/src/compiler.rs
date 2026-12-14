use crate::config::{PolyglotConfig, TargetConfig, TargetFormat, parse_langid, resolve_config_path};
use crate::diagnostics::{CompilerDiagnostic, Severity};
use crate::emitters::common::{CompiledFile, TargetCompileResult};
use crate::emitters::compile_target;
use crate::error::PolyglotError;
use crate::ir::{LocaleResource, ProjectCatalog};
use crate::parser::{parse_ftl, validate_locale_bundle};
use globset::{Glob, GlobSet, GlobSetBuilder};
use indexmap::IndexMap;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing::debug;
use unic_langid::LanguageIdentifier;
use walkdir::WalkDir;

/// Full compilation report returned by [`compile_project`].
#[derive(Debug, Clone, Serialize)]
pub struct BuildReport {
    pub project_name: String,
    pub source_locale: String,
    pub locales: Vec<String>,
    pub catalog_diagnostics: Vec<CompilerDiagnostic>,
    pub targets: Vec<TargetCompileResult>,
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

/// Discovers `.ftl` source files grouped by `LanguageIdentifier`.
pub fn discover_ftl_files(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<IndexMap<LanguageIdentifier, Vec<PathBuf>>, PolyglotError> {
    let fluent_root = project_root.join(&config.project.fluent_dir);
    let glob_set = build_glob_set(&config.project.include)?;

    let configured_locales = config.parsed_locales()?;
    let mut by_locale: IndexMap<LanguageIdentifier, Vec<PathBuf>> = IndexMap::new();
    for loc in &configured_locales {
        by_locale.insert(loc.clone(), Vec::new());
    }

    if !fluent_root.exists() {
        return Ok(by_locale);
    }

    // 1. Check `<fluent_dir>/<locale>.ftl` files
    for loc in &configured_locales {
        let single_file = fluent_root.join(format!("{loc}.ftl"));
        if single_file.is_file() {
            by_locale.entry(loc.clone()).or_default().push(single_file);
        }
    }

    // 2. Check `<fluent_dir>/<locale>/**/*.ftl` directories
    for loc in &configured_locales {
        let loc_dir = fluent_root.join(loc.to_string());
        if !loc_dir.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        for entry in WalkDir::new(&loc_dir).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let rel = path.strip_prefix(&loc_dir).unwrap_or(path);
            if glob_set.is_match(rel) || path.extension().is_some_and(|e| e == "ftl") {
                found.push(path.to_path_buf());
            }
        }
        found.sort();
        by_locale.entry(loc.clone()).or_default().extend(found);
    }

    // Also sort & deduplicate per locale
    for files in by_locale.values_mut() {
        files.sort();
        files.dedup();
    }

    Ok(by_locale)
}

/// Loads and parses all Fluent files in a project synchronously.
pub fn load_catalog(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<ProjectCatalog, PolyglotError> {
    let files_by_locale = discover_ftl_files(project_root, config)?;
    let mut raw_by_locale: BTreeMap<String, Vec<(PathBuf, String)>> = BTreeMap::new();

    for (loc, paths) in &files_by_locale {
        let mut list = Vec::with_capacity(paths.len());
        for path in paths {
            let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
                path: path.clone(),
                source,
            })?;
            list.push((path.clone(), content));
        }
        raw_by_locale.insert(loc.to_string(), list);
    }

    build_catalog_from_sources(config, &raw_by_locale)
}

/// Loads and parses all Fluent files in a project asynchronously using Tokio.
pub async fn load_catalog_async(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<ProjectCatalog, PolyglotError> {
    let files_by_locale = discover_ftl_files(project_root, config)?;
    let mut raw_by_locale: BTreeMap<String, Vec<(PathBuf, String)>> = BTreeMap::new();

    for (loc, paths) in &files_by_locale {
        let mut list = Vec::with_capacity(paths.len());
        for path in paths {
            let content = tokio::fs::read_to_string(path)
                .await
                .map_err(|source| PolyglotError::Io {
                    path: path.clone(),
                    source,
                })?;
            list.push((path.clone(), content));
        }
        raw_by_locale.insert(loc.to_string(), list);
    }

    build_catalog_from_sources(config, &raw_by_locale)
}

/// Parses in-memory `.ftl` sources into a [`ProjectCatalog`].
pub fn build_catalog_from_sources(
    config: &PolyglotConfig,
    raw_by_locale: &BTreeMap<String, Vec<(PathBuf, String)>>,
) -> Result<ProjectCatalog, PolyglotError> {
    let source_locale = config.parsed_source_locale()?;
    let configured_locales = config.parsed_locales()?;
    let mut locales = IndexMap::new();
    let mut diagnostics = Vec::new();

    for loc in configured_locales {
        let loc_str = loc.to_string();
        let mut resource = LocaleResource::new(loc.clone());

        if let Some(files) = raw_by_locale.get(&loc_str) {
            for (path, content) in files {
                debug!(locale = %loc_str, file = %path.display(), "parsing Fluent source");
                resource.files.push(path.clone());
                resource.raw_sources.push((path.clone(), content.clone()));

                let parsed = parse_ftl(content, path, &loc_str);
                diagnostics.extend(parsed.diagnostics);
                resource.resource_comments.extend(parsed.resource_comments);
                for (id, term) in parsed.terms {
                    resource.terms.insert(id, term);
                }
                for (id, msg) in parsed.messages {
                    resource.messages.insert(id, msg);
                }
            }
        }

        diagnostics.extend(validate_locale_bundle(&loc, &resource));
        locales.insert(loc, resource);
    }

    // Handle any extra locales passed in `raw_by_locale` if not already in `config.project.locales`.
    for (loc_str, files) in raw_by_locale {
        let loc = parse_langid(loc_str)?;
        if locales.contains_key(&loc) {
            continue;
        }
        let mut resource = LocaleResource::new(loc.clone());
        for (path, content) in files {
            resource.files.push(path.clone());
            resource.raw_sources.push((path.clone(), content.clone()));
            let parsed = parse_ftl(content, path, loc_str);
            diagnostics.extend(parsed.diagnostics);
            resource.resource_comments.extend(parsed.resource_comments);
            for (id, term) in parsed.terms {
                resource.terms.insert(id, term);
            }
            for (id, msg) in parsed.messages {
                resource.messages.insert(id, msg);
            }
        }
        diagnostics.extend(validate_locale_bundle(&loc, &resource));
        locales.insert(loc, resource);
    }

    Ok(ProjectCatalog {
        source_locale,
        locales,
        diagnostics,
    })
}

/// Compiles a parsed [`ProjectCatalog`] against configured targets.
pub fn compile_catalog(
    config: &PolyglotConfig,
    catalog: &ProjectCatalog,
    target_filter: Option<&str>,
) -> Result<BuildReport, PolyglotError> {
    let selected_targets: Vec<&TargetConfig> = match target_filter {
        Some(id) => {
            let t = config
                .targets
                .iter()
                .find(|t| t.id == id)
                .ok_or_else(|| PolyglotError::TargetNotFound(id.to_string()))?;
            vec![t]
        }
        None => config.targets.iter().collect(),
    };

    let mut targets = Vec::with_capacity(selected_targets.len());
    for target in selected_targets {
        targets.push(compile_target(catalog, target)?);
    }

    Ok(BuildReport {
        project_name: config.project.name.clone(),
        source_locale: config.project.source_locale.clone(),
        locales: catalog.locales.keys().map(|l| l.to_string()).collect(),
        catalog_diagnostics: catalog.diagnostics.clone(),
        targets,
    })
}

/// Loads `polyglot.toml`, discovers `.ftl` files, and compiles targets synchronously.
pub fn compile_project(
    input_path: &Path,
    target_filter: Option<&str>,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load(&config_path)?;
    let catalog = load_catalog(&project_root, &config)?;
    let report = compile_catalog(&config, &catalog, target_filter)?;
    Ok((project_root, config, report))
}

/// Loads `polyglot.toml`, discovers `.ftl` files, and compiles targets asynchronously via Tokio.
pub async fn compile_project_async(
    input_path: &Path,
    target_filter: Option<&str>,
) -> Result<(PathBuf, PolyglotConfig, BuildReport), PolyglotError> {
    let (project_root, config_path) = resolve_config_path(input_path);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let catalog = load_catalog_async(&project_root, &config).await?;
    let report = compile_catalog(&config, &catalog, target_filter)?;
    Ok((project_root, config, report))
}

/// Writes compiled target artifacts to disk synchronously.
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
            std::fs::write(&dest, &file.content).map_err(|source| PolyglotError::Io {
                path: dest.clone(),
                source,
            })?;
            written.push(dest);
        }
    }
    Ok(written)
}

/// Writes compiled target artifacts to disk asynchronously via Tokio.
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
            tokio::fs::write(&dest, &file.content)
                .await
                .map_err(|source| PolyglotError::Io {
                    path: dest.clone(),
                    source,
                })?;
            written.push(dest);
        }
    }
    Ok(written)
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
