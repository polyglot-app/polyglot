use crate::i18n::{keys, t, tf};
use anyhow::{Context, Result, bail};
use polyglot_core::{
    BuildReport, CompiledFile, CompilerDiagnostic, PolyglotConfig, PolyglotConfigDraft,
    PolyglotManifest, ProjectBuildLock, ProjectConfig, ProjectStatusSummary, SourceFormat,
    TargetCompileResult, TargetFormat, TranslationStore, compile_project_async,
    discover_source_files, resolve_config_path, scaffold_empty_project, write_build_outputs_async,
};
#[cfg(test)]
use polyglot_core::{TargetConfig, scaffold_sample_project};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Toolbar and project compilation status indicator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompileStatus {
    #[default]
    NoProject,
    NeedsSetup,
    UpToDate,
    Dirty,
    Compiling,
    Warnings(usize),
    Errors(usize),
}

impl CompileStatus {
    pub fn label(self) -> String {
        match self {
            Self::NoProject => t(keys::STATUS_NO_PROJECT),
            Self::NeedsSetup => t(keys::STATUS_NEEDS_SETUP),
            Self::UpToDate => t(keys::STATUS_UP_TO_DATE),
            Self::Dirty => t(keys::STATUS_BUILDING),
            Self::Compiling => t(keys::STATUS_COMPILING),
            Self::Warnings(n) => tf(keys::STATUS_WARNINGS, &[("count", n.into())]),
            Self::Errors(n) => tf(keys::STATUS_ERRORS, &[("count", n.into())]),
        }
    }

    pub fn from_report(report: &BuildReport) -> Self {
        let errors = report.error_count();
        let warnings = report.warning_count();
        if errors > 0 {
            Self::Errors(errors)
        } else if warnings > 0 {
            Self::Warnings(warnings)
        } else {
            Self::UpToDate
        }
    }
}

/// Kind of node represented in the left-hand project tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeNodeKind {
    WorkspaceRoot {
        workspace_ix: usize,
    },
    ProjectRoot {
        project_ix: usize,
    },
    LocaleFolder {
        project_ix: usize,
        locale: String,
    },
    SourceFile {
        project_ix: usize,
        locale: String,
        path: PathBuf,
    },
    GlossariesRoot {
        project_ix: usize,
    },
    GlossaryItem {
        project_ix: usize,
        glossary_id: String,
    },
    WorkspaceGlossariesRoot {
        workspace_ix: usize,
    },
    WorkspaceGlossaryItem {
        workspace_ix: usize,
        glossary_id: String,
    },
    OutputRoot {
        project_ix: usize,
    },
    OutputGroup {
        project_ix: usize,
        group: String,
        target_ids: Vec<String>,
    },
    OutputFile {
        project_ix: usize,
        target_ix: usize,
        file_ix: usize,
    },
}

/// Active document currently displayed in the main editor pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveDocument {
    /// Project-wide translation status overview (shown on project open / project root selection).
    ProjectSummary,
    /// Editable source file (`.mf2`, `.ftl`) or `polyglot.toml`.
    Source {
        path: PathBuf,
        locale: Option<String>,
    },
    /// Read-only compiled output asset from the latest build report.
    Output { target_ix: usize, file_ix: usize },
    /// Interactive CAT glossary editor view.
    Glossary { glossary_id: String },
}

/// Groups target output formats under concise headings in the left Output tree.
pub fn output_group_name(format: TargetFormat) -> String {
    let key = match format {
        TargetFormat::AppleXcstrings
        | TargetFormat::AppleStrings
        | TargetFormat::AppleXcloc
        | TargetFormat::ApplePlist => keys::OUTPUT_GROUP_APPLE,
        TargetFormat::AndroidXml => keys::OUTPUT_GROUP_ANDROID,
        TargetFormat::FlutterArb => keys::OUTPUT_GROUP_FLUTTER,
        TargetFormat::Fluent => keys::OUTPUT_GROUP_FLUENT,
        TargetFormat::RustKeys => keys::OUTPUT_GROUP_RUST,
        TargetFormat::IcuV1 | TargetFormat::IcuV2 => keys::OUTPUT_GROUP_ICU,
        TargetFormat::I18next => keys::OUTPUT_GROUP_I18NEXT,
        TargetFormat::NextIntl => keys::OUTPUT_GROUP_NEXT_INTL,
        TargetFormat::Csv => keys::OUTPUT_GROUP_CSV,
        TargetFormat::Tsv => keys::OUTPUT_GROUP_TSV,
        TargetFormat::GettextPo | TargetFormat::GettextPot => keys::OUTPUT_GROUP_GETTEXT,
        TargetFormat::XliffV1
        | TargetFormat::XliffV2
        | TargetFormat::XliffV21
        | TargetFormat::XliffV22 => keys::OUTPUT_GROUP_XLIFF,
        TargetFormat::QtTsId | TargetFormat::QtTsContext => keys::OUTPUT_GROUP_QT,
        TargetFormat::WindowsResjson
        | TargetFormat::WindowsRc
        | TargetFormat::WixWxl
        | TargetFormat::WindowsResw => keys::OUTPUT_GROUP_WINDOWS,
        TargetFormat::WpfXaml | TargetFormat::DotnetResx => keys::OUTPUT_GROUP_DOTNET,
        TargetFormat::MozillaDtd => keys::OUTPUT_GROUP_MOZILLA,
        TargetFormat::GoI18nJson | TargetFormat::GoI18nToml => keys::OUTPUT_GROUP_GO,
        TargetFormat::ComposeResources => keys::OUTPUT_GROUP_KOTLIN,
        TargetFormat::VueI18nJson | TargetFormat::VueI18nYaml => keys::OUTPUT_GROUP_VUE,
        TargetFormat::JavaProperties => keys::OUTPUT_GROUP_JAVA,
        TargetFormat::Yaml => keys::OUTPUT_GROUP_YAML,
        TargetFormat::RubyI18n => keys::OUTPUT_GROUP_RUBY,
        TargetFormat::PhpArray => keys::OUTPUT_GROUP_PHP,
        TargetFormat::LaravelJson => keys::OUTPUT_GROUP_LARAVEL,
        TargetFormat::Toml => keys::OUTPUT_GROUP_TOML,
        TargetFormat::ChromeJson => keys::OUTPUT_GROUP_CHROME,
        TargetFormat::ReactIntlJson => keys::OUTPUT_GROUP_REACT,
        TargetFormat::AngularTranslateJson => keys::OUTPUT_GROUP_ANGULAR,
        TargetFormat::NetteNeon => keys::OUTPUT_GROUP_NETTE,
    };
    t(key)
}

/// Loaded localization project and its per-tab UI state.
#[derive(Debug, Clone)]
pub struct LoadedProject {
    pub root_dir: PathBuf,
    pub config_path: PathBuf,
    pub config: PolyglotConfig,
    pub draft: PolyglotConfigDraft,
    /// `true` once both `source_format` and `source_locale` are validly configured.
    pub is_configured: bool,
    /// `true` when the project directory or `polyglot.toml` can no longer be found on disk.
    pub is_missing: bool,
    /// Non-`None` when `polyglot.toml` exists on disk but failed to parse or validate.
    pub config_error: Option<String>,
    pub files_by_locale: Vec<(String, Vec<PathBuf>)>,
    pub report: Option<BuildReport>,
    pub status_summary: Option<ProjectStatusSummary>,
    pub active_doc: Option<ActiveDocument>,
    pub active_file: Option<PathBuf>,
    pub active_file_locale: Option<String>,
    pub selected_target_ix: usize,
    pub selected_output_file_ix: usize,
    pub status: CompileStatus,
    pub last_compile_error: Option<String>,
}

impl LoadedProject {
    /// Loads configuration and discovers source files for a directory or `polyglot.toml`.
    ///
    /// Supports both fully configured projects and freshly scaffolded projects whose
    /// `source_format` or `source_locale` has not been chosen yet.
    pub fn load(input_path: &Path) -> Result<Self> {
        let abs_input =
            std::path::absolute(input_path).unwrap_or_else(|_| input_path.to_path_buf());
        let (root_dir, config_path) = resolve_config_path(&abs_input);
        if !config_path.is_file() {
            bail!("failed to load {}", config_path.display());
        }
        let draft = match PolyglotConfigDraft::load(&config_path) {
            Ok(draft) => draft,
            Err(err) => {
                let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
                let name = extract_raw_name(&raw, &root_dir);
                let err_msg = err.to_string();
                let placeholder_draft = PolyglotConfigDraft::new_blank(name.clone());
                let placeholder_config = PolyglotConfig {
                    version: placeholder_draft.version,
                    project: ProjectConfig {
                        name,
                        source_format: SourceFormat::default(),
                        source_locale: String::new(),
                        locales: Vec::new(),
                        source_dir: placeholder_draft.project.source_dir.clone(),
                        include: placeholder_draft.project.include.clone(),
                        strict: placeholder_draft.project.strict,
                    },
                    targets: Vec::new(),
                };
                return Ok(Self {
                    root_dir,
                    config_path: config_path.clone(),
                    config: placeholder_config,
                    draft: placeholder_draft,
                    is_configured: false,
                    is_missing: false,
                    config_error: Some(err_msg.clone()),
                    files_by_locale: Vec::new(),
                    report: None,
                    status_summary: None,
                    active_doc: Some(ActiveDocument::Source {
                        path: config_path.clone(),
                        locale: None,
                    }),
                    active_file: Some(config_path),
                    active_file_locale: None,
                    selected_target_ix: 0,
                    selected_output_file_ix: 0,
                    status: CompileStatus::Errors(1),
                    last_compile_error: Some(err_msg),
                });
            }
        };

        let (config, is_configured, files_by_locale, status) = match draft.try_into_config() {
            Ok(config) => {
                let files_by_locale: Vec<(String, Vec<PathBuf>)> =
                    discover_source_files(&root_dir, &config)?
                        .into_iter()
                        .map(|(loc, files)| (loc.to_string(), files))
                        .collect();
                if let Ok(mut store) = TranslationStore::open_default() {
                    let _ = store.sync_project_from_disk(&root_dir, &config);
                }
                (config, true, files_by_locale, CompileStatus::Dirty)
            }
            Err(_) => {
                // Keep a placeholder PolyglotConfig for display metadata until setup completes.
                let placeholder = PolyglotConfig {
                    version: draft.version,
                    project: ProjectConfig {
                        name: if draft.project.name.trim().is_empty() {
                            root_dir
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("Untitled")
                                .to_string()
                        } else {
                            draft.project.name.clone()
                        },
                        source_format: draft.project.source_format.unwrap_or_default(),
                        source_locale: draft.project.source_locale.clone().unwrap_or_default(),
                        locales: draft.project.locales.clone(),
                        source_dir: draft.project.source_dir.clone(),
                        include: draft.project.include.clone(),
                        strict: draft.project.strict,
                    },
                    targets: draft.targets.clone(),
                };
                (placeholder, false, Vec::new(), CompileStatus::NeedsSetup)
            }
        };

        let mut project = Self {
            root_dir,
            config_path,
            config,
            draft,
            is_configured,
            is_missing: false,
            config_error: None,
            files_by_locale,
            report: None,
            status_summary: None,
            active_doc: None,
            active_file: None,
            active_file_locale: None,
            selected_target_ix: 0,
            selected_output_file_ix: 0,
            status,
            last_compile_error: None,
        };
        let has_sources_or_targets = !project.config.targets.is_empty()
            || project
                .files_by_locale
                .iter()
                .any(|(_, files)| !files.is_empty());
        if is_configured && has_sources_or_targets {
            project.active_doc = Some(ActiveDocument::ProjectSummary);
        } else {
            let cfg_file = project.config_path.clone();
            project.active_file = Some(cfg_file.clone());
            project.active_doc = Some(ActiveDocument::Source {
                path: cfg_file,
                locale: None,
            });
        }
        Ok(project)
    }

    pub fn set_active_project_summary(&mut self) {
        self.active_doc = Some(ActiveDocument::ProjectSummary);
    }

    pub fn set_active_source(&mut self, path: PathBuf, locale: Option<String>) {
        self.active_file = Some(path.clone());
        self.active_file_locale = locale.clone();
        self.active_doc = Some(ActiveDocument::Source { path, locale });
    }

    pub fn set_active_output(&mut self, target_ix: usize, file_ix: usize) {
        self.selected_target_ix = target_ix;
        self.selected_output_file_ix = file_ix;
        self.active_doc = Some(ActiveDocument::Output { target_ix, file_ix });
    }

    pub fn output_display_path(&self, target: &TargetCompileResult, file: &CompiledFile) -> String {
        if let Some(cfg_target) = self
            .config
            .targets
            .iter()
            .find(|t| t.id == target.target_id)
        {
            let single_file_format = matches!(
                cfg_target.format,
                TargetFormat::AppleXcstrings
                    | TargetFormat::Csv
                    | TargetFormat::Tsv
                    | TargetFormat::RustKeys
            );
            if single_file_format && cfg_target.output.extension().is_some() {
                return cfg_target.output.display().to_string();
            }
            return cfg_target
                .output
                .join(&file.relative_path)
                .display()
                .to_string();
        }
        file.relative_path.display().to_string()
    }

    /// Returns the first `.ftl` file in `source_locale`, or `polyglot.toml` as fallback.
    pub fn default_open_file(&self) -> PathBuf {
        if let Some((_, files)) = self
            .files_by_locale
            .iter()
            .find(|(loc, _)| loc == &self.config.project.source_locale)
            && let Some(first) = files.first()
        {
            return first.clone();
        }
        self.files_by_locale
            .iter()
            .flat_map(|(_, files)| files.iter())
            .next()
            .cloned()
            .unwrap_or_else(|| self.config_path.clone())
    }

    pub fn locale_for_file(&self, path: &Path) -> Option<String> {
        for (loc, files) in &self.files_by_locale {
            if files.iter().any(|f| f == path) {
                return Some(loc.clone());
            }
        }
        None
    }
}

/// Tree node descriptor used to synchronize the GPUI `TreeState`.
#[derive(Debug, Clone)]
pub struct TreeDescriptor {
    pub id: String,
    pub label: String,
    pub expanded: bool,
    pub children: Vec<TreeDescriptor>,
}

/// Loaded workspace grouping multiple sub-projects under a parent node in the tree view.
#[derive(Debug, Clone)]
pub struct LoadedWorkspace {
    pub name: String,
    pub root_dir: PathBuf,
    pub config_path: PathBuf,
    /// Canonicalized `polyglot.toml` paths of member projects in declaration order.
    pub member_config_paths: Vec<PathBuf>,
    /// Non-`None` when the workspace `polyglot.toml` exists but failed to parse or validate.
    pub config_error: Option<String>,
}

/// Result of opening a path (either a single project or a multi-project workspace).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenPathResult {
    Project(usize),
    Workspace {
        workspace_ix: usize,
        project_indices: Vec<usize>,
    },
}

/// Pure application state model backing `PolyglotStudio` with multi-project and workspace support.
#[derive(Debug, Default)]
pub struct WorkspaceModel {
    pub workspaces: Vec<LoadedWorkspace>,
    pub projects: Vec<LoadedProject>,
    pub active_project_ix: Option<usize>,
    /// When `Some(ws_ix)`, the center pane displays the cumulative overview for workspace `ws_ix`.
    pub active_workspace_summary_ix: Option<usize>,
    pub node_lookup: HashMap<String, TreeNodeKind>,
    /// In-memory per-project status cache keyed by canonical `polyglot.toml` path.
    pub status_cache: HashMap<PathBuf, ProjectStatusSummary>,
}

impl WorkspaceModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens either a single project or a workspace `polyglot.toml` (loading all member projects).
    ///
    /// If `polyglot.toml` exists on disk but has TOML parse or validation errors, the workspace
    /// or project is still opened in a degraded `config_error` state so the user can fix it in
    /// the editor.
    pub fn open_path(&mut self, input_path: &Path) -> Result<OpenPathResult> {
        let abs_input =
            std::path::absolute(input_path).unwrap_or_else(|_| input_path.to_path_buf());
        let (root_dir, config_path) = resolve_config_path(&abs_input);
        if !config_path.is_file() {
            bail!("failed to load {}", config_path.display());
        }
        match PolyglotManifest::load(&abs_input) {
            Ok(PolyglotManifest::Project(_)) => {
                let ix = self.open_project(&abs_input)?;
                Ok(OpenPathResult::Project(ix))
            }
            Ok(PolyglotManifest::Workspace(resolved)) => {
                let ws_canon = resolved
                    .config_path
                    .canonicalize()
                    .unwrap_or_else(|_| resolved.config_path.clone());
                let mut project_indices = Vec::with_capacity(resolved.member_configs.len());
                let mut member_canon_paths = Vec::with_capacity(resolved.member_configs.len());

                for member_cfg in &resolved.member_configs {
                    let ix = self.open_project(member_cfg)?;
                    project_indices.push(ix);
                    let canon = self.projects[ix]
                        .config_path
                        .canonicalize()
                        .unwrap_or_else(|_| self.projects[ix].config_path.clone());
                    member_canon_paths.push(canon);
                }

                let loaded_ws = LoadedWorkspace {
                    name: resolved.name,
                    root_dir: resolved.root_dir,
                    config_path: resolved.config_path,
                    member_config_paths: member_canon_paths,
                    config_error: None,
                };

                let workspace_ix = self.upsert_workspace(ws_canon, loaded_ws);
                if let Some(&first_ix) = project_indices.first() {
                    self.active_project_ix = Some(first_ix);
                }

                Ok(OpenPathResult::Workspace {
                    workspace_ix,
                    project_indices,
                })
            }
            Err(err) => {
                let raw = std::fs::read_to_string(&config_path).unwrap_or_default();
                if raw_toml_looks_like_workspace(&raw) {
                    let ws_canon = config_path
                        .canonicalize()
                        .unwrap_or_else(|_| config_path.clone());
                    let loaded_ws = LoadedWorkspace {
                        name: extract_raw_name(&raw, &root_dir),
                        root_dir,
                        config_path,
                        member_config_paths: Vec::new(),
                        config_error: Some(err.to_string()),
                    };
                    let workspace_ix = self.upsert_workspace(ws_canon, loaded_ws);
                    Ok(OpenPathResult::Workspace {
                        workspace_ix,
                        project_indices: Vec::new(),
                    })
                } else {
                    let ix = self.open_project(&abs_input)?;
                    Ok(OpenPathResult::Project(ix))
                }
            }
        }
    }

    fn upsert_workspace(&mut self, ws_canon: PathBuf, loaded_ws: LoadedWorkspace) -> usize {
        if let Some(existing_ix) = self.workspaces.iter().position(|w| {
            w.config_path
                .canonicalize()
                .unwrap_or_else(|_| w.config_path.clone())
                == ws_canon
        }) {
            self.workspaces[existing_ix] = loaded_ws;
            existing_ix
        } else {
            self.workspaces.push(loaded_ws);
            self.workspaces.len() - 1
        }
    }

    /// Returns the open project indices belonging to `workspace_ix` in workspace member order.
    pub fn workspace_member_project_indices(&self, workspace_ix: usize) -> Vec<usize> {
        let Some(ws) = self.workspaces.get(workspace_ix) else {
            return Vec::new();
        };
        let mut indices = Vec::new();
        for member_canon in &ws.member_config_paths {
            if let Some(proj_ix) = self.projects.iter().position(|p| {
                p.config_path
                    .canonicalize()
                    .unwrap_or_else(|_| p.config_path.clone())
                    == *member_canon
            }) && !indices.contains(&proj_ix)
            {
                indices.push(proj_ix);
            }
        }
        indices
    }

    /// Reloads a workspace's `polyglot.toml` after edits, opening any newly added members and
    /// closing members removed from this workspace (without deleting any files on disk).
    ///
    /// Returns the indices of newly added member projects in `self.projects`.
    pub fn reload_workspace(&mut self, workspace_ix: usize) -> Result<Vec<usize>> {
        let Some(ws) = self.workspaces.get(workspace_ix) else {
            bail!("workspace index out of range");
        };
        let config_path = ws.config_path.clone();
        let prev_members = ws.member_config_paths.clone();

        let resolved = match PolyglotManifest::load(&config_path) {
            Ok(PolyglotManifest::Workspace(resolved)) => resolved,
            Ok(PolyglotManifest::Project(_)) => {
                let msg = format!(
                    "{} is a project manifest, expected [workspace]",
                    config_path.display()
                );
                self.workspaces[workspace_ix].config_error = Some(msg.clone());
                bail!("{msg}");
            }
            Err(err) => {
                self.workspaces[workspace_ix].config_error = Some(err.to_string());
                return Err(err.into());
            }
        };

        let mut new_member_canon_paths = Vec::with_capacity(resolved.member_configs.len());
        let mut newly_added_canons = Vec::new();
        for member_cfg in &resolved.member_configs {
            let ix = self.open_project(member_cfg)?;
            let canon = self.projects[ix]
                .config_path
                .canonicalize()
                .unwrap_or_else(|_| self.projects[ix].config_path.clone());
            if !prev_members.contains(&canon) {
                newly_added_canons.push(canon.clone());
            }
            new_member_canon_paths.push(canon);
        }

        self.workspaces[workspace_ix] = LoadedWorkspace {
            name: resolved.name,
            root_dir: resolved.root_dir,
            config_path: resolved.config_path,
            member_config_paths: new_member_canon_paths.clone(),
            config_error: None,
        };

        // Close projects removed from this workspace unless another open workspace still owns them.
        for old_canon in prev_members {
            if new_member_canon_paths.contains(&old_canon) {
                continue;
            }
            let referenced_elsewhere = self.workspaces.iter().enumerate().any(|(ix, other)| {
                ix != workspace_ix && other.member_config_paths.contains(&old_canon)
            });
            if referenced_elsewhere {
                continue;
            }
            if let Some(proj_ix) = self.projects.iter().position(|p| {
                p.config_path
                    .canonicalize()
                    .unwrap_or_else(|_| p.config_path.clone())
                    == old_canon
            }) {
                self.close_project(proj_ix);
            }
        }

        let newly_added_indices = newly_added_canons
            .into_iter()
            .filter_map(|canon| {
                self.projects.iter().position(|p| {
                    p.config_path
                        .canonicalize()
                        .unwrap_or_else(|_| p.config_path.clone())
                        == canon
                })
            })
            .collect();

        Ok(newly_added_indices)
    }

    /// Closes a workspace and all of its open member projects, returning the next active project.
    pub fn close_workspace(&mut self, workspace_ix: usize) -> Option<usize> {
        if workspace_ix >= self.workspaces.len() {
            return self.active_project_ix;
        }
        let mut member_indices = self.workspace_member_project_indices(workspace_ix);
        self.workspaces.remove(workspace_ix);
        if let Some(active_ws) = self.active_workspace_summary_ix {
            if active_ws == workspace_ix {
                self.active_workspace_summary_ix = None;
            } else if active_ws > workspace_ix {
                self.active_workspace_summary_ix = Some(active_ws - 1);
            }
        }
        member_indices.sort_unstable_by(|a, b| b.cmp(a));
        for proj_ix in member_indices {
            self.close_project(proj_ix);
        }
        self.active_project_ix
    }

    /// Opens a project (or activates its existing tab) and returns its index.
    pub fn open_project(&mut self, input_path: &Path) -> Result<usize> {
        let project = LoadedProject::load(input_path)?;
        let canonical_cfg = project
            .config_path
            .canonicalize()
            .unwrap_or_else(|_| project.config_path.clone());

        let ix = if let Some(existing_ix) = self.projects.iter().position(|p| {
            p.config_path
                .canonicalize()
                .unwrap_or_else(|_| p.config_path.clone())
                == canonical_cfg
        }) {
            let prev_doc = self.projects[existing_ix].active_doc.clone();
            let prev_file = self.projects[existing_ix].active_file.clone();
            let prev_target = self.projects[existing_ix].selected_target_ix;
            let prev_out = self.projects[existing_ix].selected_output_file_ix;
            let prev_status = self.projects[existing_ix].status_summary.clone();
            self.projects[existing_ix] = project;
            self.projects[existing_ix].status_summary = prev_status;
            match prev_doc {
                Some(ActiveDocument::ProjectSummary) => {
                    self.projects[existing_ix].set_active_project_summary();
                    self.projects[existing_ix].selected_target_ix = prev_target;
                    self.projects[existing_ix].selected_output_file_ix = prev_out;
                }
                Some(ActiveDocument::Output { target_ix, file_ix }) => {
                    self.projects[existing_ix].set_active_output(target_ix, file_ix);
                }
                Some(ActiveDocument::Source { path, .. }) if path.exists() => {
                    let loc = self.projects[existing_ix].locale_for_file(&path);
                    self.projects[existing_ix].set_active_source(path, loc);
                    self.projects[existing_ix].selected_target_ix = prev_target;
                    self.projects[existing_ix].selected_output_file_ix = prev_out;
                }
                _ => {
                    if let Some(pf) = prev_file
                        && pf.exists()
                    {
                        let loc = self.projects[existing_ix].locale_for_file(&pf);
                        self.projects[existing_ix].set_active_source(pf, loc);
                    }
                    self.projects[existing_ix].selected_target_ix = prev_target;
                    self.projects[existing_ix].selected_output_file_ix = prev_out;
                }
            }
            existing_ix
        } else {
            self.projects.push(project);
            self.projects.len() - 1
        };

        self.active_project_ix = Some(ix);
        Ok(ix)
    }

    /// Switches to an open project tab.
    pub fn select_project(&mut self, ix: usize) -> Option<&LoadedProject> {
        if ix < self.projects.len() {
            self.active_project_ix = Some(ix);
            self.active_workspace_summary_ix = None;
            self.projects.get(ix)
        } else {
            None
        }
    }

    /// Closes an open project tab and adjusts `active_project_ix`.
    pub fn close_project(&mut self, ix: usize) -> Option<usize> {
        if ix >= self.projects.len() {
            return self.active_project_ix;
        }
        let removed_canon = self.projects[ix]
            .config_path
            .canonicalize()
            .unwrap_or_else(|_| self.projects[ix].config_path.clone());
        self.projects.remove(ix);
        self.status_cache.remove(&removed_canon);
        for ws in &mut self.workspaces {
            ws.member_config_paths.retain(|p| p != &removed_canon);
        }
        self.workspaces
            .retain(|ws| !ws.member_config_paths.is_empty() || ws.config_error.is_some());
        if self
            .active_workspace_summary_ix
            .is_some_and(|ws_ix| ws_ix >= self.workspaces.len())
        {
            self.active_workspace_summary_ix = None;
        }
        if self.projects.is_empty() {
            self.active_project_ix = None;
        } else if let Some(active) = self.active_project_ix {
            if active == ix {
                self.active_project_ix = Some(ix.min(self.projects.len() - 1));
            } else if active > ix {
                self.active_project_ix = Some(active - 1);
            }
        }
        self.active_project_ix
    }

    /// Closes all open workspaces and projects and resets active selection state.
    pub fn close_all(&mut self) {
        self.workspaces.clear();
        self.projects.clear();
        self.active_project_ix = None;
        self.active_workspace_summary_ix = None;
        self.node_lookup.clear();
        self.status_cache.clear();
    }

    pub fn active_project(&self) -> Option<&LoadedProject> {
        self.active_project_ix.and_then(|ix| self.projects.get(ix))
    }

    pub fn active_project_mut(&mut self) -> Option<&mut LoadedProject> {
        self.active_project_ix
            .and_then(|ix| self.projects.get_mut(ix))
    }

    pub fn active_doc(&self) -> Option<&ActiveDocument> {
        self.active_project()?.active_doc.as_ref()
    }

    pub fn is_viewing_workspace_summary(&self) -> bool {
        self.active_workspace_summary_ix
            .is_some_and(|ix| ix < self.workspaces.len())
    }

    pub fn set_active_workspace_summary(&mut self, workspace_ix: usize) {
        if workspace_ix < self.workspaces.len() {
            self.active_workspace_summary_ix = Some(workspace_ix);
        }
    }

    pub fn clear_workspace_summary(&mut self) {
        self.active_workspace_summary_ix = None;
    }

    pub fn is_viewing_project_summary(&self) -> bool {
        !self.is_viewing_workspace_summary()
            && matches!(self.active_doc(), Some(ActiveDocument::ProjectSummary))
    }

    pub fn is_viewing_output(&self) -> bool {
        !self.is_viewing_workspace_summary()
            && matches!(self.active_doc(), Some(ActiveDocument::Output { .. }))
    }

    pub fn status_summary_for_project(&self, proj_ix: usize) -> Option<&ProjectStatusSummary> {
        let proj = self.projects.get(proj_ix)?;
        proj.status_summary.as_ref().or_else(|| {
            let canon = proj
                .config_path
                .canonicalize()
                .unwrap_or_else(|_| proj.config_path.clone());
            self.status_cache.get(&canon)
        })
    }

    pub fn active_status_summary(&self) -> Option<&ProjectStatusSummary> {
        let ix = self.active_project_ix?;
        self.status_summary_for_project(ix)
    }

    pub fn active_file(&self) -> Option<&PathBuf> {
        match self.active_doc()? {
            ActiveDocument::Source { path, .. } => Some(path),
            ActiveDocument::ProjectSummary
            | ActiveDocument::Output { .. }
            | ActiveDocument::Glossary { .. } => None,
        }
    }

    pub fn active_file_locale(&self) -> Option<&str> {
        match self.active_doc()? {
            ActiveDocument::Source { locale, .. } => locale.as_deref(),
            ActiveDocument::ProjectSummary
            | ActiveDocument::Output { .. }
            | ActiveDocument::Glossary { .. } => None,
        }
    }

    pub fn active_output_file(&self) -> Option<(&TargetCompileResult, &CompiledFile)> {
        let proj = self.active_project()?;
        let Some(ActiveDocument::Output { target_ix, file_ix }) = proj.active_doc else {
            return None;
        };
        let target = proj.report.as_ref()?.targets.get(target_ix)?;
        let file = target.files.get(file_ix)?;
        Some((target, file))
    }

    pub fn status(&self) -> CompileStatus {
        self.active_project()
            .map(|p| p.status)
            .unwrap_or(CompileStatus::NoProject)
    }

    pub fn last_compile_error(&self) -> Option<&str> {
        self.active_project()?.last_compile_error.as_deref()
    }

    /// Removes one or more configured output targets from `polyglot.toml`, deletes their
    /// generated files on disk, and prunes empty directories created for those targets.
    ///
    /// Returns `(config_path, serialized_toml, removed_active_output)`.
    pub fn remove_output_targets(
        &mut self,
        project_ix: usize,
        target_ids: &[String],
    ) -> Result<(PathBuf, String, bool)> {
        let proj = self
            .projects
            .get(project_ix)
            .ok_or_else(|| anyhow::anyhow!("project index {project_ix} not found"))?;
        let id_set: std::collections::HashSet<&str> =
            target_ids.iter().map(String::as_str).collect();
        if id_set.is_empty() {
            bail!("no output targets specified for removal");
        }

        let root_dir = proj.root_dir.clone();
        let config_path = proj.config_path.clone();
        let mut draft = proj.draft.clone();

        let removed_configs: Vec<polyglot_core::TargetConfig> = draft
            .targets
            .iter()
            .filter(|t| id_set.contains(t.id.as_str()))
            .cloned()
            .collect();
        if removed_configs.is_empty() {
            bail!("target not found in polyglot.toml");
        }

        let removed_active_output = match proj.active_doc {
            Some(ActiveDocument::Output { target_ix, .. }) => proj
                .report
                .as_ref()
                .and_then(|r| r.targets.get(target_ix))
                .is_some_and(|t| id_set.contains(t.target_id.as_str())),
            _ => false,
        };

        // Collect all generated file paths belonging to the removed targets.
        let (files_to_delete, output_roots) =
            collect_removed_target_files(&root_dir, &removed_configs, proj.report.as_ref());

        // Delete generated files (ignoring files that were never written or already deleted).
        let canonical_root = root_dir.canonicalize().unwrap_or_else(|_| root_dir.clone());
        for file_path in &files_to_delete {
            match std::fs::remove_file(file_path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("failed to delete generated file {}", file_path.display())
                    });
                }
            }
            // Prune empty parent directories strictly inside the project root.
            prune_empty_ancestors(file_path.parent(), &root_dir, &canonical_root);
        }
        for dir_path in &output_roots {
            prune_empty_ancestors(Some(dir_path.as_path()), &root_dir, &canonical_root);
        }

        draft.targets.retain(|t| !id_set.contains(t.id.as_str()));
        let toml_text = draft
            .to_toml_string()
            .with_context(|| format!("failed to serialize {}", config_path.display()))?;
        self.save_file(&config_path, &toml_text)?;

        Ok((config_path, toml_text, removed_active_output))
    }

    /// Returns a list of formatted output paths belonging to `target_ids` for confirmation display.
    pub fn target_output_paths_preview(
        &self,
        project_ix: usize,
        target_ids: &[String],
    ) -> Vec<String> {
        let Some(proj) = self.projects.get(project_ix) else {
            return Vec::new();
        };
        let id_set: std::collections::HashSet<&str> =
            target_ids.iter().map(String::as_str).collect();
        proj.draft
            .targets
            .iter()
            .filter(|t| id_set.contains(t.id.as_str()))
            .map(|t| t.output.display().to_string())
            .collect()
    }

    /// Saves text to `path` immediately on edit and synchronizes the SQLite + Automerge
    /// translation store (`projects` table on `polyglot.toml` edits, or per-locale Automerge
    /// documents + read-model on `.mf2`/`.ftl` edits).
    pub fn save_file(&self, path: &Path, content: &str) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)
            .with_context(|| format!("failed to save {}", path.display()))?;
        self.sync_saved_path_to_store(path);
        Ok(())
    }

    fn sync_saved_path_to_store(&self, path: &Path) {
        let Some(proj) = self
            .projects
            .iter()
            .find(|p| p.is_configured && (p.config_path == path || path.starts_with(&p.root_dir)))
        else {
            return;
        };
        let Ok(mut store) = TranslationStore::open_default() else {
            return;
        };
        if path == proj.config_path {
            if let Ok(updated_cfg) = PolyglotConfig::load(&proj.config_path) {
                let _ = store.sync_project_config(&proj.root_dir, &updated_cfg);
            }
        } else {
            let _ = store.sync_project_from_disk(&proj.root_dir, &proj.config);
        }
    }

    /// Returns the primary source file extension (`"mf2"` or `"ftl"`) for `project_ix`.
    pub fn project_source_extension(&self, project_ix: usize) -> Option<&'static str> {
        self.projects
            .get(project_ix)
            .map(|p| source_file_extension(p.config.project.source_format))
    }

    /// Creates a new localization source file inside `<source_dir>/<locale>/` using the project's
    /// configured source format extension, reloads the project, and returns the new file path.
    pub fn create_locale_file(
        &mut self,
        project_ix: usize,
        locale: &str,
        raw_name: &str,
    ) -> Result<PathBuf> {
        let Some(proj) = self.projects.get(project_ix) else {
            bail!("project not found");
        };
        let ext = source_file_extension(proj.config.project.source_format);
        let file_name = normalize_locale_file_name(raw_name, ext)?;
        let locale_dir = proj
            .root_dir
            .join(&proj.config.project.source_dir)
            .join(locale);
        let target_path = locale_dir.join(&file_name);
        if target_path.exists() {
            bail!("file \"{file_name}\" already exists in language \"{locale}\"");
        }
        std::fs::create_dir_all(&locale_dir)
            .with_context(|| format!("failed to create {}", locale_dir.display()))?;
        std::fs::write(&target_path, "")
            .with_context(|| format!("failed to create {}", target_path.display()))?;
        self.reload_project(project_ix)?;
        Ok(target_path)
    }

    /// Renames a localization source file inside its locale folder while enforcing the project's
    /// source format extension, updates active document state if needed, and reloads the project.
    pub fn rename_locale_file(
        &mut self,
        project_ix: usize,
        locale: &str,
        old_path: &Path,
        new_raw_name: &str,
    ) -> Result<PathBuf> {
        let Some(proj) = self.projects.get(project_ix) else {
            bail!("project not found");
        };
        if !old_path.exists() {
            bail!("file no longer exists: {}", old_path.display());
        }
        let ext = source_file_extension(proj.config.project.source_format);
        let file_name = normalize_locale_file_name(new_raw_name, ext)?;

        let source_root = proj.root_dir.join(&proj.config.project.source_dir);
        let target_dir = if old_path.parent() == Some(source_root.as_path()) {
            // Flat `<source_dir>/<locale>.<ext>` file: move into `<source_dir>/<locale>/` so
            // polyglot-core still discovers the renamed file under this locale.
            let dir = source_root.join(locale);
            std::fs::create_dir_all(&dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
            dir
        } else {
            old_path
                .parent()
                .context("cannot determine parent folder")?
                .to_path_buf()
        };

        let new_path = target_dir.join(&file_name);
        if new_path == old_path {
            return Ok(new_path);
        }

        let is_case_only_rename = old_path.parent() == new_path.parent()
            && old_path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|old_name| old_name.eq_ignore_ascii_case(&file_name));
        if new_path.exists() && !is_case_only_rename {
            bail!("file \"{file_name}\" already exists");
        }

        std::fs::rename(old_path, &new_path).with_context(|| {
            format!(
                "failed to rename {} to {}",
                old_path.display(),
                new_path.display()
            )
        })?;

        if let Some(proj) = self.projects.get_mut(project_ix)
            && proj.active_file.as_deref() == Some(old_path)
        {
            proj.set_active_source(new_path.clone(), Some(locale.to_string()));
        }
        self.reload_project(project_ix)?;
        Ok(new_path)
    }

    /// Deletes a localization source file from disk, reloads the project, and returns a fallback
    /// active file path if the deleted file was currently open.
    pub fn delete_locale_file(
        &mut self,
        project_ix: usize,
        path: &Path,
    ) -> Result<Option<PathBuf>> {
        if self.projects.get(project_ix).is_none() {
            bail!("project not found");
        }
        std::fs::remove_file(path)
            .with_context(|| format!("failed to delete {}", path.display()))?;
        self.reload_project(project_ix)?;

        let mut replacement = None;
        if let Some(proj) = self.projects.get_mut(project_ix)
            && proj.active_file.as_deref() == Some(path)
        {
            let fallback = proj.default_open_file();
            let loc = proj.locale_for_file(&fallback);
            proj.set_active_source(fallback.clone(), loc);
            replacement = Some(fallback);
        }
        Ok(replacement)
    }

    /// Removes a non-source target locale from `polyglot.toml`, deletes its localization files
    /// from disk (`<source_dir>/<locale>/` directory and/or `<source_dir>/<locale>.<ext>` files),
    /// reloads the project, and returns a fallback active file path if the deleted locale was open.
    pub fn delete_target_locale(
        &mut self,
        project_ix: usize,
        locale: &str,
    ) -> Result<Option<PathBuf>> {
        let proj = self
            .projects
            .get(project_ix)
            .ok_or_else(|| anyhow::anyhow!("project index {project_ix} not found"))?;
        if proj
            .draft
            .project
            .source_locale
            .as_deref()
            .is_some_and(|src| src.eq_ignore_ascii_case(locale))
            || proj
                .config
                .project
                .source_locale
                .eq_ignore_ascii_case(locale)
        {
            bail!("cannot delete the source language '{locale}'");
        }

        let root_dir = proj.root_dir.clone();
        let config_path = proj.config_path.clone();
        let source_root = root_dir.join(&proj.config.project.source_dir);
        let source_exts: Vec<&'static str> =
            proj.config.project.source_format.extensions().to_vec();
        let was_viewing_deleted_locale = proj
            .active_file
            .as_deref()
            .and_then(|p| proj.locale_for_file(p))
            .is_some_and(|loc| loc.eq_ignore_ascii_case(locale));
        let mut draft = proj.draft.clone();

        // 1. Delete `<source_dir>/<locale>/` directory if it exists.
        let locale_dir = source_root.join(locale);
        if locale_dir.is_dir() {
            std::fs::remove_dir_all(&locale_dir)
                .with_context(|| format!("failed to delete {}", locale_dir.display()))?;
        }

        // 2. Delete any single-file `<source_dir>/<locale>.<ext>` files if they exist.
        for ext in &source_exts {
            let single_file = source_root.join(format!("{locale}.{ext}"));
            if single_file.is_file() {
                std::fs::remove_file(&single_file)
                    .with_context(|| format!("failed to delete {}", single_file.display()))?;
            }
        }

        // 3. Remove locale from `polyglot.toml` and write back to disk.
        draft
            .project
            .locales
            .retain(|l| !l.eq_ignore_ascii_case(locale));
        let toml_text = draft
            .to_toml_string()
            .context("failed to serialize updated polyglot.toml")?;
        std::fs::write(&config_path, &toml_text)
            .with_context(|| format!("failed to write {}", config_path.display()))?;

        self.reload_project(project_ix)?;

        let mut replacement = None;
        if was_viewing_deleted_locale && let Some(proj) = self.projects.get_mut(project_ix) {
            let fallback = proj.default_open_file();
            let loc = proj.locale_for_file(&fallback);
            proj.set_active_source(fallback.clone(), loc);
            replacement = Some(fallback);
        }
        Ok(replacement)
    }

    /// Marks a project as missing on disk, clearing its discovered files, compiled outputs,
    /// status summary, and active document. Returns `true` if its state changed.
    pub fn mark_project_missing(&mut self, project_ix: usize) -> bool {
        let Some(proj) = self.projects.get_mut(project_ix) else {
            return false;
        };
        if proj.is_missing {
            return false;
        }
        proj.is_missing = true;
        proj.files_by_locale.clear();
        proj.report = None;
        proj.status_summary = None;
        proj.active_doc = None;
        proj.active_file = None;
        proj.active_file_locale = None;
        proj.last_compile_error = None;
        proj.status = CompileStatus::Errors(1);
        let canon = proj
            .config_path
            .canonicalize()
            .unwrap_or_else(|_| proj.config_path.clone());
        self.status_cache.remove(&canon);
        true
    }

    /// Reloads a project's configuration and file list from disk, or marks it missing if its
    /// folder or `polyglot.toml` no longer exists.
    pub fn reload_project(&mut self, project_ix: usize) -> Result<()> {
        let Some(proj) = self.projects.get(project_ix) else {
            return Ok(());
        };
        if !proj.root_dir.exists() || !proj.config_path.is_file() {
            self.mark_project_missing(project_ix);
            return Ok(());
        }
        let config_path = proj.config_path.clone();
        let reloaded = LoadedProject::load(&config_path)?;
        let Some(proj) = self.projects.get_mut(project_ix) else {
            return Ok(());
        };
        proj.is_missing = false;
        proj.config_error = reloaded.config_error;
        proj.config = reloaded.config;
        proj.draft = reloaded.draft;
        proj.is_configured = reloaded.is_configured;
        proj.files_by_locale = reloaded.files_by_locale;
        if let Some(err) = proj.config_error.clone() {
            proj.status = CompileStatus::Errors(1);
            proj.report = None;
            proj.last_compile_error = Some(err);
            proj.active_doc = Some(ActiveDocument::Source {
                path: config_path.clone(),
                locale: None,
            });
            proj.active_file = Some(config_path);
            proj.active_file_locale = None;
        } else if !proj.is_configured {
            proj.status = CompileStatus::NeedsSetup;
            proj.report = None;
            proj.last_compile_error = None;
        } else {
            proj.last_compile_error = None;
            if let Ok(mut store) = TranslationStore::open_default() {
                let _ = store.sync_project_from_disk(&proj.root_dir, &proj.config);
            }
        }
        Ok(())
    }

    /// Applies the result of a background compilation run to the targeted project.
    pub fn apply_compile_result(
        &mut self,
        project_ix: usize,
        config: PolyglotConfig,
        report: BuildReport,
    ) {
        let Some(proj) = self.projects.get_mut(project_ix) else {
            return;
        };
        proj.draft = PolyglotConfigDraft::from(&config);
        proj.is_configured = true;
        proj.config = config;
        if let Ok(files) = discover_source_files(&proj.root_dir, &proj.config) {
            proj.files_by_locale = files
                .into_iter()
                .map(|(loc, f)| (loc.to_string(), f))
                .collect();
        }
        proj.status = CompileStatus::from_report(&report);
        proj.last_compile_error = None;

        let target_count = report.targets.len();
        if proj.selected_target_ix >= target_count {
            proj.selected_target_ix = 0;
        }
        let file_count = report
            .targets
            .get(proj.selected_target_ix)
            .map(|t| t.files.len())
            .unwrap_or(0);
        if proj.selected_output_file_ix >= file_count {
            proj.selected_output_file_ix = 0;
        }
        if let Some(ActiveDocument::Output { target_ix, file_ix }) = proj.active_doc {
            let still_valid = report
                .targets
                .get(target_ix)
                .and_then(|t| t.files.get(file_ix))
                .is_some();
            if !still_valid {
                if let Some(t) = report.targets.get(proj.selected_target_ix)
                    && !t.files.is_empty()
                {
                    proj.set_active_output(proj.selected_target_ix, proj.selected_output_file_ix);
                } else {
                    let fallback = proj.default_open_file();
                    let locale = proj.locale_for_file(&fallback);
                    proj.set_active_source(fallback, locale);
                }
            }
        }
        let canon_cfg = proj
            .config_path
            .canonicalize()
            .unwrap_or_else(|_| proj.config_path.clone());
        let status_snapshot = report.status.clone();
        proj.status_summary = Some(status_snapshot.clone());
        proj.report = Some(report);
        self.status_cache.insert(canon_cfg, status_snapshot);
    }

    pub fn active_diagnostics(&self) -> Vec<CompilerDiagnostic> {
        let Some(proj) = self.active_project() else {
            return Vec::new();
        };
        let Some(report) = &proj.report else {
            return Vec::new();
        };
        report.all_diagnostics().cloned().collect()
    }

    /// Builds hierarchical tree descriptors across open workspaces and standalone projects,
    /// refreshing `node_lookup`.
    pub fn build_tree_descriptors(&mut self) -> Vec<TreeDescriptor> {
        self.node_lookup.clear();
        let mut roots = Vec::new();
        let mut claimed_projects = HashSet::new();

        let ws_entries: Vec<(usize, String, PathBuf, Vec<usize>, bool)> = self
            .workspaces
            .iter()
            .enumerate()
            .map(|(ws_ix, ws)| {
                (
                    ws_ix,
                    ws.name.clone(),
                    ws.root_dir.clone(),
                    self.workspace_member_project_indices(ws_ix),
                    ws.config_error.is_some(),
                )
            })
            .collect();

        for (workspace_ix, ws_name, ws_root_dir, member_indices, has_config_error) in ws_entries {
            if has_config_error {
                // Claim known members and any project inside this workspace root so nothing is
                // hoisted out as a standalone top-level project while the workspace config is broken.
                claimed_projects.extend(member_indices);
                let canon_ws_root = ws_root_dir
                    .canonicalize()
                    .unwrap_or_else(|_| ws_root_dir.clone());
                claimed_projects.extend(
                    self.projects
                        .iter()
                        .enumerate()
                        .filter(|(_, proj)| {
                            proj.root_dir
                                .canonicalize()
                                .unwrap_or_else(|_| proj.root_dir.clone())
                                .starts_with(&canon_ws_root)
                        })
                        .map(|(proj_ix, _)| proj_ix),
                );
                let ws_id = format!("ws:{workspace_ix}");
                self.node_lookup
                    .insert(ws_id.clone(), TreeNodeKind::WorkspaceRoot { workspace_ix });
                roots.push(TreeDescriptor {
                    id: ws_id,
                    label: ws_name,
                    expanded: false,
                    children: Vec::new(),
                });
                continue;
            }

            let mut ws_children: Vec<TreeDescriptor> = member_indices
                .into_iter()
                .filter(|&proj_ix| claimed_projects.insert(proj_ix))
                .map(|proj_ix| self.build_project_tree_node(proj_ix, true))
                .collect();
            if ws_children.is_empty() {
                continue;
            }
            let ws_root_dir = self.workspaces[workspace_ix].root_dir.clone();
            if let Ok(store) = TranslationStore::open_default()
                && let Ok(ws_glossaries) = store.list_glossaries_for_workspace(&ws_root_dir)
                && !ws_glossaries.is_empty()
            {
                let mut ws_glossary_nodes = Vec::with_capacity(ws_glossaries.len());
                for g in ws_glossaries {
                    let g_node_id = format!("ws-glossary:{workspace_ix}:{}", g.id);
                    self.node_lookup.insert(
                        g_node_id.clone(),
                        TreeNodeKind::WorkspaceGlossaryItem {
                            workspace_ix,
                            glossary_id: g.id.clone(),
                        },
                    );
                    ws_glossary_nodes.push(TreeDescriptor {
                        id: g_node_id,
                        label: g.name,
                        expanded: false,
                        children: Vec::new(),
                    });
                }
                let ws_gloss_root_id = format!("ws-glossaries-root:{workspace_ix}");
                self.node_lookup.insert(
                    ws_gloss_root_id.clone(),
                    TreeNodeKind::WorkspaceGlossariesRoot { workspace_ix },
                );
                ws_children.push(TreeDescriptor {
                    id: ws_gloss_root_id,
                    label: t(keys::TREE_GLOSSARIES_ROOT),
                    expanded: true,
                    children: ws_glossary_nodes,
                });
            }
            let ws_id = format!("ws:{workspace_ix}");
            self.node_lookup
                .insert(ws_id.clone(), TreeNodeKind::WorkspaceRoot { workspace_ix });
            roots.push(TreeDescriptor {
                id: ws_id,
                label: ws_name,
                expanded: true,
                children: ws_children,
            });
        }

        for project_ix in 0..self.projects.len() {
            if !claimed_projects.contains(&project_ix) {
                roots.push(self.build_project_tree_node(project_ix, false));
            }
        }

        roots
    }

    fn build_project_tree_node(&mut self, project_ix: usize, in_workspace: bool) -> TreeDescriptor {
        let proj = &self.projects[project_ix];
        let is_active_proj = self.active_project_ix == Some(project_ix);
        let proj_id = format!("proj:{project_ix}");
        let proj_kind = TreeNodeKind::ProjectRoot { project_ix };
        self.node_lookup.insert(proj_id.clone(), proj_kind);

        if proj.is_missing || proj.config_error.is_some() {
            return TreeDescriptor {
                id: proj_id,
                label: proj.config.project.name.clone(),
                expanded: false,
                children: Vec::new(),
            };
        }

        let mut children = Vec::new();

        for (locale, files) in &proj.files_by_locale {
            let loc_str = locale.clone();
            let loc_id = format!("loc:{project_ix}:{loc_str}");
            let loc_kind = TreeNodeKind::LocaleFolder {
                project_ix,
                locale: loc_str.clone(),
            };
            self.node_lookup.insert(loc_id.clone(), loc_kind);

            let mut file_nodes = Vec::with_capacity(files.len());
            for (f_ix, file_path) in files.iter().enumerate() {
                let file_id = format!("ftl:{project_ix}:{loc_str}:{f_ix}");
                let rel = file_path
                    .strip_prefix(&proj.root_dir)
                    .unwrap_or(file_path)
                    .to_string_lossy()
                    .into_owned();
                let label = file_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or(rel);
                let f_kind = TreeNodeKind::SourceFile {
                    project_ix,
                    locale: loc_str.clone(),
                    path: file_path.clone(),
                };
                self.node_lookup.insert(file_id.clone(), f_kind);
                file_nodes.push(TreeDescriptor {
                    id: file_id,
                    label,
                    expanded: false,
                    children: Vec::new(),
                });
            }

            let is_source = *loc_str == proj.config.project.source_locale;
            let loc_label = if is_source {
                tf(keys::TREE_LOCALE_SOURCE, &[("locale", loc_str.into())])
            } else {
                loc_str
            };
            children.push(TreeDescriptor {
                id: loc_id,
                label: loc_label,
                expanded: true,
                children: file_nodes,
            });
        }

        let mut group_nodes = Vec::new();
        if let Some(report) = &proj.report {
            let mut grouped: Vec<(String, Vec<(usize, &TargetCompileResult)>)> = Vec::new();
            for (target_ix, target) in report.targets.iter().enumerate() {
                if target.files.is_empty() {
                    continue;
                }
                let group = output_group_name(target.format);
                if let Some((_, entries)) = grouped.iter_mut().find(|(g, _)| *g == group) {
                    entries.push((target_ix, target));
                } else {
                    grouped.push((group, vec![(target_ix, target)]));
                }
            }

            if !grouped.is_empty() {
                let active_out_target = match proj.active_doc {
                    Some(ActiveDocument::Output { target_ix, .. }) if is_active_proj => {
                        Some(target_ix)
                    }
                    _ => None,
                };

                group_nodes.reserve(grouped.len());
                for (group_name, group_targets) in grouped {
                    let group_id = format!("out-group:{project_ix}:{group_name}");
                    let target_ids: Vec<String> = group_targets
                        .iter()
                        .map(|(_, t)| t.target_id.clone())
                        .collect();
                    self.node_lookup.insert(
                        group_id.clone(),
                        TreeNodeKind::OutputGroup {
                            project_ix,
                            group: group_name.clone(),
                            target_ids,
                        },
                    );

                    let (out_file_nodes, group_has_active) = build_output_group_files(
                        project_ix,
                        &group_targets,
                        active_out_target,
                        &mut self.node_lookup,
                    );

                    group_nodes.push(TreeDescriptor {
                        id: group_id,
                        label: group_name,
                        expanded: group_has_active,
                        children: out_file_nodes,
                    });
                }
                group_nodes.sort_by(|a, b| {
                    a.label
                        .to_ascii_lowercase()
                        .cmp(&b.label.to_ascii_lowercase())
                        .then_with(|| a.label.cmp(&b.label))
                });
            }
        }

        if proj.is_configured {
            let mut glossary_nodes = Vec::new();
            if let Ok(store) = TranslationStore::open_default()
                && let Ok(Some(db_proj)) = store.get_project_by_root(&proj.root_dir)
                && let Ok(glossaries) = store.list_glossaries_for_project(db_proj.id)
            {
                for g in glossaries
                    .into_iter()
                    .filter(|g| !(in_workspace && g.workspace_root.is_some()))
                {
                    let g_node_id = format!("glossary:{project_ix}:{}", g.id);
                    self.node_lookup.insert(
                        g_node_id.clone(),
                        TreeNodeKind::GlossaryItem {
                            project_ix,
                            glossary_id: g.id.clone(),
                        },
                    );
                    glossary_nodes.push(TreeDescriptor {
                        id: g_node_id,
                        label: g.name,
                        expanded: false,
                        children: Vec::new(),
                    });
                }
            }
            let gloss_root_id = format!("glossaries-root:{project_ix}");
            self.node_lookup.insert(
                gloss_root_id.clone(),
                TreeNodeKind::GlossariesRoot { project_ix },
            );
            children.push(TreeDescriptor {
                id: gloss_root_id,
                label: t(keys::TREE_GLOSSARIES_ROOT),
                expanded: !glossary_nodes.is_empty(),
                children: glossary_nodes,
            });
        }

        if proj.is_configured || !group_nodes.is_empty() {
            let out_root_id = format!("out-root:{project_ix}");
            self.node_lookup
                .insert(out_root_id.clone(), TreeNodeKind::OutputRoot { project_ix });
            children.push(TreeDescriptor {
                id: out_root_id,
                label: t(keys::TREE_OUTPUT_HEADING),
                expanded: !group_nodes.is_empty(),
                children: group_nodes,
            });
        }

        TreeDescriptor {
            id: proj_id,
            label: proj.config.project.name.clone(),
            expanded: is_active_proj,
            children,
        }
    }
}

/// Heuristic to classify an unparseable `polyglot.toml` as a workspace manifest when it
/// contains a `[workspace]` table header.
fn raw_toml_looks_like_workspace(raw: &str) -> bool {
    raw.lines().any(|line| {
        let trimmed = line.trim();
        trimmed == "[workspace]"
            || trimmed.starts_with("[workspace ")
            || trimmed.starts_with("[workspace.")
            || trimmed.starts_with("[workspace]")
    })
}

/// Best-effort display name extraction from a raw (possibly invalid) `polyglot.toml`, falling
/// back to the parent directory name.
fn extract_raw_name(raw: &str, root_dir: &Path) -> String {
    for line in raw.lines() {
        let Some(rest) = line.trim().strip_prefix("name") else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=').map(str::trim) else {
            continue;
        };
        let inner = value
            .strip_prefix('"')
            .and_then(|s| s.split('"').next())
            .or_else(|| value.strip_prefix('\'').and_then(|s| s.split('\'').next()))
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(name) = inner {
            return name.to_string();
        }
    }
    root_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Untitled")
        .to_string()
}

/// Collects all generated output file paths and output root directories for removed targets.
fn collect_removed_target_files(
    root_dir: &Path,
    removed_configs: &[polyglot_core::TargetConfig],
    report: Option<&BuildReport>,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut files_to_delete = Vec::new();
    let mut output_roots = Vec::new();
    for target_cfg in removed_configs {
        let base_out = root_dir.join(&target_cfg.output);
        if base_out.is_file() {
            files_to_delete.push(base_out);
        } else {
            output_roots.push(base_out);
        }
        let Some(compiled) =
            report.and_then(|r| r.targets.iter().find(|t| t.target_id == target_cfg.id))
        else {
            continue;
        };
        for file in &compiled.files {
            let path = polyglot_core::resolve_output_file_path(root_dir, target_cfg, file);
            if !files_to_delete.contains(&path) {
                files_to_delete.push(path);
            }
        }
    }
    (files_to_delete, output_roots)
}

/// Builds alphabetically sorted output-file tree nodes for one output target group.
fn build_output_group_files(
    project_ix: usize,
    group_targets: &[(usize, &polyglot_core::TargetCompileResult)],
    active_out_target: Option<usize>,
    node_lookup: &mut HashMap<String, TreeNodeKind>,
) -> (Vec<TreeDescriptor>, bool) {
    let mut path_counts: HashMap<String, usize> = HashMap::new();
    for (_, target) in group_targets {
        for f in &target.files {
            *path_counts
                .entry(f.relative_path.display().to_string())
                .or_default() += 1;
        }
    }
    let disambiguate = group_targets.len() > 1 && path_counts.values().any(|&c| c > 1);

    let mut out_file_nodes = Vec::new();
    let mut group_has_active = false;
    for &(target_ix, target) in group_targets {
        if active_out_target == Some(target_ix) {
            group_has_active = true;
        }
        for (file_ix, file) in target.files.iter().enumerate() {
            let out_file_id = format!("out:{project_ix}:{target_ix}:{file_ix}");
            let rel_str = file.relative_path.display().to_string();
            let label = if disambiguate {
                format!("{}/{rel_str}", target.target_id)
            } else {
                rel_str
            };
            node_lookup.insert(
                out_file_id.clone(),
                TreeNodeKind::OutputFile {
                    project_ix,
                    target_ix,
                    file_ix,
                },
            );
            out_file_nodes.push(TreeDescriptor {
                id: out_file_id,
                label,
                expanded: false,
                children: Vec::new(),
            });
        }
    }

    out_file_nodes.sort_by(|a, b| {
        a.label
            .to_ascii_lowercase()
            .cmp(&b.label.to_ascii_lowercase())
            .then_with(|| a.label.cmp(&b.label))
    });
    (out_file_nodes, group_has_active)
}

/// Removes empty directories starting at `start`, stopping strictly inside `root_dir`.
fn prune_empty_ancestors(start: Option<&Path>, root_dir: &Path, canonical_root: &Path) {
    let mut cur = start.map(Path::to_path_buf);
    while let Some(dir) = cur {
        if dir == root_dir {
            break;
        }
        let canon = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if canon == canonical_root || !canon.starts_with(canonical_root) {
            break;
        }
        if std::fs::remove_dir(&dir).is_err() {
            break;
        }
        cur = dir.parent().map(Path::to_path_buf);
    }
}

/// Returns the canonical file extension (`"mf2"` or `"ftl"`) for a [`SourceFormat`].
pub fn source_file_extension(format: SourceFormat) -> &'static str {
    format.extensions().first().copied().unwrap_or("mf2")
}

/// Validates a user-entered file name for a locale folder and ensures it uses `.expected_ext`.
pub fn normalize_locale_file_name(raw: &str, expected_ext: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("file name cannot be empty");
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        bail!("file name cannot contain path separators");
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        bail!("invalid file name");
    }

    let suffix = format!(".{expected_ext}");
    let stem = if trimmed.to_ascii_lowercase().ends_with(&suffix) {
        &trimmed[..trimmed.len() - suffix.len()]
    } else if let Some(stripped) = trimmed
        .strip_suffix(".mf2")
        .or_else(|| trimmed.strip_suffix(".MF2"))
        .or_else(|| trimmed.strip_suffix(".ftl"))
        .or_else(|| trimmed.strip_suffix(".FTL"))
    {
        stripped
    } else {
        trimmed
    };

    let stem = stem.trim_end_matches('.');
    if stem.is_empty() || stem.starts_with('.') {
        bail!("file name must include a non-empty name before .{expected_ext}");
    }
    Ok(format!("{stem}.{expected_ext}"))
}

/// Runs async `polyglot-core` compilation and writes generated targets on a Tokio runtime.
///
/// When `write_to_disk` is `true`, acquires the cross-process [`ProjectBuildLock`] before
/// compiling and holds it until all output artifacts are atomically written.
pub async fn compile_and_write_async(
    config_path: PathBuf,
    write_to_disk: bool,
) -> Result<(PolyglotConfig, BuildReport)> {
    let _build_lock = if write_to_disk {
        let (lock_root, _) = resolve_config_path(&config_path);
        let lock = ProjectBuildLock::acquire_async(lock_root, move |lock_path| {
            tracing::info!(
                lock = %lock_path.display(),
                "waiting for project build lock held by another process"
            );
        })
        .await?;
        Some(lock)
    } else {
        None
    };

    compile_and_write_without_lock_async(config_path, write_to_disk).await
}

/// Runs async `polyglot-core` compilation and writes generated targets without acquiring
/// [`ProjectBuildLock`].
///
/// Only call this when the caller already holds [`ProjectBuildLock`] for `config_path` (for
/// example inside an active AI session guarded by `ProjectLockGuard`) to avoid self-deadlock.
pub async fn compile_and_write_without_lock_async(
    config_path: PathBuf,
    write_to_disk: bool,
) -> Result<(PolyglotConfig, BuildReport)> {
    let (project_root, config, report) = compile_project_async(&config_path, None).await?;
    if write_to_disk && report.error_count() == 0 {
        write_build_outputs_async(&project_root, &config, &report).await?;
    }
    Ok((config, report))
}

/// Scaffolds a starter `polyglot.toml` inside `dir` defaulting to ICU MessageFormat v2 (`.mf2`)
/// and the host OS's current locale, with no output targets pre-enabled.
pub fn create_empty_project(dir: &Path) -> Result<PathBuf> {
    Ok(scaffold_empty_project(dir, None)?)
}

/// Scaffolds a sample Polyglot project inside `dir` for unit tests.
#[cfg(test)]
pub fn create_sample_project_with_format(
    dir: &Path,
    source_format: SourceFormat,
) -> Result<PathBuf> {
    Ok(scaffold_sample_project(dir, None, source_format, false)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "polyglot-gui-{name}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[allow(clippy::cognitive_complexity)]
    fn creates_loads_edits_and_compiles_multiple_projects() {
        let tmp1 = TempTestDir::new("proj1");
        let tmp2 = TempTestDir::new("proj2");
        let cfg1 = create_sample_project_with_format(&tmp1.0, SourceFormat::IcuV2).unwrap();
        let cfg2 = create_sample_project_with_format(&tmp2.0, SourceFormat::Fluent).unwrap();

        let mut model = WorkspaceModel::new();
        let ix1 = model.open_project(&cfg1).unwrap();
        let ix2 = model.open_project(&cfg2).unwrap();
        assert_eq!(ix1, 0);
        assert_eq!(ix2, 1);
        assert_eq!(model.active_project_ix, Some(1));
        assert_eq!(model.projects.len(), 2);

        // Switch back to project 1 (MF2 default): configured projects open on Project Summary
        model.select_project(0);
        assert_eq!(model.active_project_ix, Some(0));
        assert!(model.is_viewing_project_summary());

        let default_file = model.active_project().unwrap().default_open_file();
        assert!(default_file.starts_with(&tmp1.0));
        assert_eq!(
            default_file.extension().and_then(|e| e.to_str()),
            Some("mf2")
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg1.clone(), true))
            .unwrap();
        assert!(
            report
                .targets
                .iter()
                .any(|t| t.format == polyglot_core::TargetFormat::FlutterArb)
        );
        assert!(
            report
                .targets
                .iter()
                .any(|t| t.format == polyglot_core::TargetFormat::Fluent)
        );
        assert!(tmp1.0.join("build/arb/app_en.arb").exists());
        assert!(tmp1.0.join("build/fluent/en.ftl").exists());
        model.apply_compile_result(0, cfg, report);
        assert!(matches!(model.status(), CompileStatus::Warnings(_)));
        let summary = model
            .active_status_summary()
            .expect("in-memory status summary cache populated on compile");
        assert!(summary.total_messages >= 2);
        assert_eq!(summary.total_missing_keys, 0);
        assert_eq!(model.status_cache.len(), 1);

        // Verify Targets heading and grouped target assets in the left tree
        let tree = model.build_tree_descriptors();
        let proj_node = &tree[0];
        let output_root = proj_node
            .children
            .iter()
            .find(|c| c.label == "Targets")
            .expect("Targets section missing from project tree");
        let group_labels: Vec<&str> = output_root
            .children
            .iter()
            .map(|g| g.label.as_str())
            .collect();
        assert!(group_labels.contains(&"Apple"));
        assert!(group_labels.contains(&"Android"));
        assert!(group_labels.contains(&"Flutter"));
        assert!(group_labels.contains(&"Fluent"));

        // Open an Apple output asset and verify read-only output document state
        let apple_group = output_root
            .children
            .iter()
            .find(|g| g.label == "Apple")
            .unwrap();
        let first_apple_id = &apple_group.children[0].id;
        match model.node_lookup.get(first_apple_id) {
            Some(TreeNodeKind::OutputFile {
                project_ix: 0,
                target_ix,
                file_ix,
            }) => {
                let (t_ix, f_ix) = (*target_ix, *file_ix);
                model
                    .active_project_mut()
                    .unwrap()
                    .set_active_output(t_ix, f_ix);
                assert!(model.is_viewing_output());
                assert!(model.active_file().is_none());
                let (target, file) = model.active_output_file().unwrap();
                assert_eq!(output_group_name(target.format), "Apple");
                assert!(file.content.contains("sourceLanguage"));
            }
            other => panic!("expected OutputFile node, got {other:?}"),
        }

        // Close project 0 and verify active project updates cleanly to remaining project
        model.close_project(0);
        assert_eq!(model.projects.len(), 1);
        assert_eq!(model.active_project_ix, Some(0));
        assert!(model.status_cache.is_empty());
        assert!(model.is_viewing_project_summary());
        assert!(
            model
                .active_project()
                .unwrap()
                .default_open_file()
                .starts_with(&tmp2.0)
        );
    }

    #[test]
    fn creates_empty_project_and_configures_via_draft() {
        let tmp = TempTestDir::new("empty-new");
        let cfg_path = create_empty_project(&tmp.0).unwrap();

        let mut model = WorkspaceModel::new();
        let ix = model.open_project(&tmp.0).unwrap();
        let proj = &model.projects[ix];
        let expected_locale = polyglot_core::detect_host_locale();
        assert!(proj.is_configured);
        assert_eq!(proj.status, CompileStatus::Dirty);
        assert_eq!(proj.draft.project.source_format, Some(SourceFormat::IcuV2));
        assert_eq!(
            proj.draft.project.source_locale.as_deref(),
            Some(expected_locale)
        );
        assert_eq!(
            proj.draft.project.locales,
            vec![expected_locale.to_string()]
        );
        assert!(proj.draft.targets.is_empty());
        assert_eq!(model.active_file(), Some(&cfg_path));

        // Configure metadata & targets through the draft (simulating the GUI config editor)
        let mut draft = proj.draft.clone();
        draft.project.name = "Fresh App".into();
        draft.project.source_format = Some(SourceFormat::IcuV2);
        draft.project.source_locale = Some("fr".into());
        draft.project.locales = vec!["fr".into(), "de".into()];
        draft.targets.push(TargetConfig {
            id: "flutter".into(),
            format: TargetFormat::FlutterArb,
            output: PathBuf::from("build/arb"),
            include_comments: true,
            plural_style: Default::default(),
        });
        assert!(draft.is_complete());

        let toml_text = draft.to_toml_string().unwrap();
        model.save_file(&cfg_path, &toml_text).unwrap();
        model.reload_project(ix).unwrap();

        let proj = &model.projects[ix];
        assert!(proj.is_configured);
        assert_eq!(proj.config.project.name, "Fresh App");
        assert_eq!(proj.config.project.source_format, SourceFormat::IcuV2);
        assert_eq!(proj.config.project.source_locale, "fr");
        assert_eq!(proj.config.targets.len(), 1);

        // Compile the freshly configured project (even before any .mf2 files exist)
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg_path, true))
            .unwrap();
        model.apply_compile_result(ix, cfg, report);
        assert_eq!(model.projects[ix].status, CompileStatus::UpToDate);

        // Even with zero targets configured, OutputRoot is still present so users can add targets from the tree.
        model.projects[ix].report = None;
        let tree = model.build_tree_descriptors();
        assert!(
            tree[0].children.iter().any(|node| matches!(
                model.node_lookup.get(&node.id),
                Some(TreeNodeKind::OutputRoot { project_ix: 0 })
            )),
            "Output root should appear for configured projects even before targets exist"
        );
    }

    #[test]
    fn creates_renames_and_deletes_locale_files_with_format_extension() {
        // Test both MF2 (.mf2) and Fluent (.ftl) projects
        for (format, expected_ext) in [(SourceFormat::IcuV2, "mf2"), (SourceFormat::Fluent, "ftl")]
        {
            let tmp = TempTestDir::new(&format!("file-ops-{expected_ext}"));
            let cfg_path = create_sample_project_with_format(&tmp.0, format).unwrap();
            let mut model = WorkspaceModel::new();
            let ix = model.open_project(&cfg_path).unwrap();
            assert_eq!(model.project_source_extension(ix), Some(expected_ext));

            // Creating without extension appends the project's format extension
            let created = model.create_locale_file(ix, "en", "errors").unwrap();
            assert_eq!(
                created.file_name().and_then(|n| n.to_str()),
                Some(format!("errors.{expected_ext}").as_str())
            );
            assert!(created.is_file());

            // Duplicate creation fails cleanly
            assert!(model.create_locale_file(ix, "en", "errors").is_err());

            // Path traversal and empty names are rejected
            assert!(model.create_locale_file(ix, "en", "").is_err());
            assert!(model.create_locale_file(ix, "en", "../escape").is_err());
            assert!(model.create_locale_file(ix, "en", "sub/dir").is_err());

            // Select created file, then rename it (even if user supplies wrong extension)
            model
                .projects
                .get_mut(ix)
                .unwrap()
                .set_active_source(created.clone(), Some("en".into()));
            let wrong_ext = if expected_ext == "mf2" { "ftl" } else { "mf2" };
            let renamed = model
                .rename_locale_file(ix, "en", &created, &format!("alerts.{wrong_ext}"))
                .unwrap();
            assert_eq!(
                renamed.file_name().and_then(|n| n.to_str()),
                Some(format!("alerts.{expected_ext}").as_str())
            );
            assert!(!created.exists());
            assert!(renamed.is_file());
            assert_eq!(model.active_file(), Some(&renamed));

            // Deleting the active file removes it and switches to a fallback file
            let fallback = model.delete_locale_file(ix, &renamed).unwrap();
            assert!(!renamed.exists());
            assert!(fallback.is_some());
            assert_ne!(model.active_file(), Some(&renamed));
        }
    }

    #[test]
    fn removes_output_target_and_deletes_generated_files() {
        let tmp = TempTestDir::new("remove-target");
        let cfg_path = create_sample_project_with_format(&tmp.0, SourceFormat::IcuV2).unwrap();
        let mut model = WorkspaceModel::new();
        let ix = model.open_project(&cfg_path).unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg_path.clone(), true))
            .unwrap();
        model.apply_compile_result(ix, cfg, report);

        // Verify gettext output exists on disk before removal, along with sibling android output.
        let po_en = tmp.0.join("build/po/en.po");
        let po_es = tmp.0.join("build/po/es.po");
        let android_en = tmp.0.join("build/android/res/values/strings.xml");
        assert!(po_en.is_file());
        assert!(po_es.is_file());
        assert!(android_en.is_file());

        let (saved_cfg, _toml, _removed_active) = model
            .remove_output_targets(ix, &["gettext".to_string()])
            .unwrap();
        assert_eq!(saved_cfg, cfg_path);
        assert!(!po_en.exists());
        assert!(!po_es.exists());
        assert!(!tmp.0.join("build/po").exists());
        // Sibling target files remain untouched.
        assert!(android_en.is_file());

        model.reload_project(ix).unwrap();
        assert!(
            !model.projects[ix]
                .draft
                .targets
                .iter()
                .any(|t| t.id == "gettext")
        );
    }

    #[test]
    fn opens_workspace_groups_tree_under_workspace_root_and_closes_cleanly() {
        let tmp = TempTestDir::new("workspace-tree");
        let ws_root = tmp.0.join("mono");
        let app_dir = ws_root.join("app");
        let web_dir = ws_root.join("web");
        let standalone_dir = tmp.0.join("standalone");
        scaffold_empty_project(&app_dir, Some("App")).unwrap();
        scaffold_empty_project(&web_dir, Some("Web")).unwrap();
        scaffold_empty_project(&standalone_dir, Some("Standalone")).unwrap();

        std::fs::write(
            ws_root.join("polyglot.toml"),
            r#"
version = 1

[workspace]
name = "Polyglot Mono"
members = ["app", "web"]
"#,
        )
        .unwrap();

        let mut model = WorkspaceModel::new();
        let res = model.open_path(&ws_root).unwrap();
        let OpenPathResult::Workspace {
            workspace_ix,
            project_indices,
        } = res
        else {
            panic!("expected OpenPathResult::Workspace");
        };
        assert_eq!(workspace_ix, 0);
        assert_eq!(project_indices, vec![0, 1]);
        assert_eq!(model.projects.len(), 2);
        assert_eq!(model.workspaces.len(), 1);
        assert_eq!(model.active_project_ix, Some(0));

        // Also open a standalone project alongside the workspace.
        let standalone_res = model.open_path(&standalone_dir).unwrap();
        assert_eq!(standalone_res, OpenPathResult::Project(2));

        let tree = model.build_tree_descriptors();
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].label, "Polyglot Mono");
        assert_eq!(
            model.node_lookup.get(&tree[0].id),
            Some(&TreeNodeKind::WorkspaceRoot { workspace_ix: 0 })
        );
        assert_eq!(tree[0].children.len(), 2);
        assert_eq!(tree[0].children[0].label, "App");
        assert_eq!(tree[0].children[1].label, "Web");
        assert_eq!(tree[1].label, "Standalone");
        assert_eq!(
            model.node_lookup.get(&tree[1].id),
            Some(&TreeNodeKind::ProjectRoot { project_ix: 2 })
        );

        // Closing the workspace closes its member projects but keeps standalone projects open.
        model.close_workspace(0);
        assert!(model.workspaces.is_empty());
        assert_eq!(model.projects.len(), 1);
        assert_eq!(model.projects[0].config.project.name, "Standalone");
        assert_eq!(model.active_project_ix, Some(0));
    }

    #[test]
    fn deletes_target_locale_and_files_while_protecting_source_locale() {
        let dir = TempTestDir::new("locale_del");
        let cfg_path = dir.0.join("polyglot.toml");
        std::fs::write(
            &cfg_path,
            r#"[project]
name = "LocaleDel"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "es"]
source_dir = "locales"
"#,
        )
        .unwrap();
        let en_dir = dir.0.join("locales/en");
        let es_dir = dir.0.join("locales/es");
        std::fs::create_dir_all(&en_dir).unwrap();
        std::fs::create_dir_all(&es_dir).unwrap();
        std::fs::write(en_dir.join("app.mf2"), "hello = Hello\n").unwrap();
        std::fs::write(es_dir.join("app.mf2"), "hello = Hola\n").unwrap();

        let mut model = WorkspaceModel::new();
        model.open_path(&cfg_path).unwrap();

        // Source locale must be protected.
        assert!(model.delete_target_locale(0, "en").is_err());
        assert!(en_dir.exists());

        // Deleting target locale removes its directory on disk and removes it from polyglot.toml.
        model.delete_target_locale(0, "es").unwrap();
        assert!(!es_dir.exists());
        assert_eq!(model.projects[0].config.project.locales, vec!["en"]);
        let saved_toml = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(!saved_toml.contains("\"es\""));
    }

    #[test]
    fn opens_and_recovers_workspace_and_project_with_toml_parse_errors() {
        let dir = TempTestDir::new("bad_toml");
        let ws_root = dir.0.join("ws");
        let app_dir = ws_root.join("app");
        std::fs::create_dir_all(app_dir.join("locales/en")).unwrap();
        std::fs::write(app_dir.join("locales/en/app.mf2"), "hello = Hello\n").unwrap();

        // Broken project polyglot.toml opens in config_error warn state.
        let app_toml = app_dir.join("polyglot.toml");
        std::fs::write(
            &app_toml,
            "[project]\nname = \"Broken App\"\nlocales = [\"en\" \"fr\"]\n",
        )
        .unwrap();

        let mut model = WorkspaceModel::new();
        let OpenPathResult::Project(proj_ix) = model.open_path(&app_dir).unwrap() else {
            panic!("expected project open result");
        };
        assert_eq!(model.projects[proj_ix].config.project.name, "Broken App");
        assert!(model.projects[proj_ix].config_error.is_some());
        assert_eq!(
            model.projects[proj_ix].active_file.as_deref(),
            Some(app_toml.as_path())
        );
        // Broken project hides all child nodes in the tree view.
        let broken_proj_tree = model.build_tree_descriptors();
        assert_eq!(broken_proj_tree.len(), 1);
        assert!(broken_proj_tree[0].children.is_empty());

        // Fix project TOML and reload -> config_error clears.
        std::fs::write(
            &app_toml,
            "[project]\nname = \"Fixed App\"\nsource_format = \"icu_v2\"\nsource_dir = \"locales\"\nsource_locale = \"en\"\nlocales = [\"en\"]\n",
        )
        .unwrap();
        model.reload_project(proj_ix).unwrap();
        assert!(model.projects[proj_ix].config_error.is_none());
        assert!(model.projects[proj_ix].is_configured);

        // Broken workspace polyglot.toml opens in config_error warn state and stays in tree.
        let ws_toml = ws_root.join("polyglot.toml");
        std::fs::write(
            &ws_toml,
            "version = 1\n\n[workspace]\nname = \"Broken Suite\"\nmembers = [\n  \"app\"\n  \"web\"\n]\n",
        )
        .unwrap();

        let OpenPathResult::Workspace {
            workspace_ix,
            project_indices,
        } = model.open_path(&ws_root).unwrap()
        else {
            panic!("expected workspace open result");
        };
        assert!(project_indices.is_empty());
        assert_eq!(model.workspaces[workspace_ix].name, "Broken Suite");
        assert!(model.workspaces[workspace_ix].config_error.is_some());
        let tree = model.build_tree_descriptors();
        // Broken workspace shows no children and does not hoist member project `app` to top level.
        assert_eq!(tree.len(), 1);
        assert_eq!(tree[0].label, "Broken Suite");
        assert!(tree[0].children.is_empty());

        // Fix workspace TOML and reload -> config_error clears and member is attached.
        std::fs::write(
            &ws_toml,
            "version = 1\n\n[workspace]\nname = \"Fixed Suite\"\nmembers = [\"app\"]\n",
        )
        .unwrap();
        model.reload_workspace(workspace_ix).unwrap();
        assert!(model.workspaces[workspace_ix].config_error.is_none());
        assert_eq!(model.workspaces[workspace_ix].name, "Fixed Suite");
        assert_eq!(
            model.workspace_member_project_indices(workspace_ix).len(),
            1
        );
        let recovered_tree = model.build_tree_descriptors();
        assert_eq!(recovered_tree.len(), 1);
        assert_eq!(recovered_tree[0].label, "Fixed Suite");
        assert_eq!(recovered_tree[0].children.len(), 1);
    }
}
