use anyhow::{Context, Result};
use polyglot_core::{
    BuildReport, CompilerDiagnostic, PolyglotConfig, TargetCompileResult, compile_project_async,
    discover_ftl_files, resolve_config_path, write_build_outputs_async,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Toolbar and project compilation status indicator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompileStatus {
    #[default]
    NoProject,
    UpToDate,
    Dirty,
    Compiling,
    Warnings(usize),
    Errors(usize),
}

impl CompileStatus {
    pub fn label(self) -> String {
        match self {
            Self::NoProject => "No project".to_string(),
            Self::UpToDate => "Up to date".to_string(),
            Self::Dirty => "Dirty (pending compile)".to_string(),
            Self::Compiling => "Compiling...".to_string(),
            Self::Warnings(n) => format!("{n} warning(s)"),
            Self::Errors(n) => format!("{n} error(s)"),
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
    ProjectRoot {
        project_ix: usize,
    },
    ConfigFile {
        project_ix: usize,
        path: PathBuf,
    },
    LocaleFolder {
        project_ix: usize,
        locale: String,
    },
    FtlFile {
        project_ix: usize,
        locale: String,
        path: PathBuf,
    },
}

/// Loaded localization project tracked by the GUI workspace.
#[derive(Debug, Clone)]
pub struct LoadedProject {
    pub root_dir: PathBuf,
    pub config_path: PathBuf,
    pub config: PolyglotConfig,
    pub files_by_locale: Vec<(String, Vec<PathBuf>)>,
    pub report: Option<BuildReport>,
}

impl LoadedProject {
    /// Loads configuration and discovers `.ftl` files for a directory or `polyglot.toml`.
    pub fn load(input_path: &Path) -> Result<Self> {
        let (root_dir, config_path) = resolve_config_path(input_path);
        let config = PolyglotConfig::load(&config_path)
            .with_context(|| format!("failed to load {}", config_path.display()))?;
        let files_by_locale = discover_ftl_files(&root_dir, &config)?
            .into_iter()
            .map(|(loc, files)| (loc.to_string(), files))
            .collect();
        Ok(Self {
            root_dir,
            config_path,
            config,
            files_by_locale,
            report: None,
        })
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
}

/// Tree node descriptor used to synchronize the GPUI `TreeState`.
#[derive(Debug, Clone)]
pub struct TreeDescriptor {
    pub id: String,
    pub label: String,
    pub expanded: bool,
    pub children: Vec<TreeDescriptor>,
}

/// Pure application state model backing `PolyglotStudio`.
#[derive(Debug, Default)]
pub struct WorkspaceModel {
    pub projects: Vec<LoadedProject>,
    pub active_project_ix: Option<usize>,
    pub active_file: Option<PathBuf>,
    pub active_file_locale: Option<String>,
    pub selected_target_ix: usize,
    pub selected_output_file_ix: usize,
    pub status: CompileStatus,
    pub last_compile_error: Option<String>,
    pub node_lookup: HashMap<String, TreeNodeKind>,
}

impl WorkspaceModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens or refreshes a project in the workspace and selects it.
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
            self.projects[existing_ix] = project;
            existing_ix
        } else {
            self.projects.push(project);
            self.projects.len() - 1
        };

        self.active_project_ix = Some(ix);
        if self.active_file.is_none() {
            self.active_file = Some(self.projects[ix].default_open_file());
            self.active_file_locale = self.locale_for_file(ix, self.active_file.as_deref());
        }
        self.selected_target_ix = 0;
        self.selected_output_file_ix = 0;
        self.status = CompileStatus::Dirty;
        self.last_compile_error = None;
        Ok(ix)
    }

    pub fn active_project(&self) -> Option<&LoadedProject> {
        self.active_project_ix.and_then(|ix| self.projects.get(ix))
    }

    /// Saves text to `path` immediately on edit.
    pub fn save_file(&self, path: &Path, content: &str) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)
            .with_context(|| format!("failed to save {}", path.display()))?;
        Ok(())
    }

    /// Reloads project configuration and file list from disk (e.g., after editing `polyglot.toml`).
    pub fn reload_active_project(&mut self) -> Result<()> {
        let Some(ix) = self.active_project_ix else {
            return Ok(());
        };
        let cfg_path = self.projects[ix].config_path.clone();
        let reloaded = LoadedProject::load(&cfg_path)?;
        self.projects[ix].config = reloaded.config;
        self.projects[ix].files_by_locale = reloaded.files_by_locale;
        Ok(())
    }

    /// Applies the result of a background compilation run to the active project.
    pub fn apply_compile_result(
        &mut self,
        project_ix: usize,
        config: PolyglotConfig,
        report: BuildReport,
    ) {
        if let Some(proj) = self.projects.get_mut(project_ix) {
            proj.config = config;
            if let Ok(files) = discover_ftl_files(&proj.root_dir, &proj.config) {
                proj.files_by_locale = files
                    .into_iter()
                    .map(|(loc, f)| (loc.to_string(), f))
                    .collect();
            }
            self.status = CompileStatus::from_report(&report);
            proj.report = Some(report);
            self.last_compile_error = None;

            // Clamp target/file selection indices
            let target_count = proj
                .report
                .as_ref()
                .map(|r| r.targets.len())
                .unwrap_or(0);
            if self.selected_target_ix >= target_count {
                self.selected_target_ix = 0;
            }
            let file_count = self
                .selected_target_result()
                .map(|t| t.files.len())
                .unwrap_or(0);
            if self.selected_output_file_ix >= file_count {
                self.selected_output_file_ix = 0;
            }
        }
    }

    pub fn selected_target_result(&self) -> Option<&TargetCompileResult> {
        let proj = self.active_project()?;
        let report = proj.report.as_ref()?;
        report.targets.get(self.selected_target_ix)
    }

    pub fn selected_output_text(&self) -> String {
        let Some(target) = self.selected_target_result() else {
            return String::from("// No compiled output yet.");
        };
        if let Some(file) = target.files.get(self.selected_output_file_ix) {
            file.content.clone()
        } else {
            String::from("// Target produced no output files.")
        }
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

    /// Builds hierarchical tree descriptors and refreshes `node_lookup`.
    pub fn build_tree_descriptors(&mut self) -> Vec<TreeDescriptor> {
        self.node_lookup.clear();
        let mut roots = Vec::with_capacity(self.projects.len());

        for (project_ix, proj) in self.projects.iter().enumerate() {
            let proj_id = format!("proj:{project_ix}");
            let proj_kind = TreeNodeKind::ProjectRoot { project_ix };
            self.node_lookup.insert(proj_id.clone(), proj_kind.clone());

            let cfg_id = format!("cfg:{project_ix}");
            let cfg_kind = TreeNodeKind::ConfigFile {
                project_ix,
                path: proj.config_path.clone(),
            };
            self.node_lookup.insert(cfg_id.clone(), cfg_kind.clone());

            let mut children = vec![TreeDescriptor {
                id: cfg_id,
                label: "polyglot.toml".to_string(),
                expanded: false,
                children: Vec::new(),
            }];

            for (locale, files) in &proj.files_by_locale {
                let loc_str = locale.to_string();
                let loc_id = format!("loc:{project_ix}:{loc_str}");
                let loc_kind = TreeNodeKind::LocaleFolder {
                    project_ix,
                    locale: loc_str.clone(),
                };
                self.node_lookup.insert(loc_id.clone(), loc_kind.clone());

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
                    let f_kind = TreeNodeKind::FtlFile {
                        project_ix,
                        locale: loc_str.clone(),
                        path: file_path.clone(),
                    };
                    self.node_lookup.insert(file_id.clone(), f_kind.clone());
                    file_nodes.push(TreeDescriptor {
                        id: file_id,
                        label,
                        expanded: false,
                        children: Vec::new(),
                    });
                }

                let is_source = *loc_str == proj.config.project.source_locale;
                let loc_label = if is_source {
                    format!("{loc_str} (source)")
                } else {
                    loc_str.clone()
                };
                children.push(TreeDescriptor {
                    id: loc_id,
                    label: loc_label,
                    expanded: true,
                    children: file_nodes,
                });
            }

            roots.push(TreeDescriptor {
                id: proj_id,
                label: proj.config.project.name.clone(),
                expanded: true,
                children,
            });
        }

        roots
    }

    pub fn locale_for_file(&self, project_ix: usize, path: Option<&Path>) -> Option<String> {
        let path = path?;
        let proj = self.projects.get(project_ix)?;
        for (loc, files) in &proj.files_by_locale {
            if files.iter().any(|f| f == path) {
                return Some(loc.to_string());
            }
        }
        None
    }
}

/// Runs async `polyglot-core` compilation and writes generated targets on a Tokio runtime.
pub async fn compile_and_write_async(
    config_path: PathBuf,
    write_to_disk: bool,
) -> Result<(PolyglotConfig, BuildReport)> {
    let (project_root, config, report) = compile_project_async(&config_path, None).await?;
    if write_to_disk && report.error_count() == 0 {
        write_build_outputs_async(&project_root, &config, &report).await?;
    }
    Ok((config, report))
}

/// Scaffolds a starter Polyglot project inside `dir` if `polyglot.toml` does not exist yet.
pub fn create_sample_project_at(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let config_path = dir.join("polyglot.toml");
    if !config_path.exists() {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "SampleApp".to_string());
        let cfg = PolyglotConfig::default_sample(name);
        std::fs::write(&config_path, cfg.to_toml_string()?)?;
    }

    let en_dir = dir.join("locales/en");
    let es_dir = dir.join("locales/es");
    std::fs::create_dir_all(&en_dir)?;
    std::fs::create_dir_all(&es_dir)?;

    let en_ftl = en_dir.join("main.ftl");
    if !en_ftl.exists() {
        std::fs::write(
            &en_ftl,
            "### Sample Localization\n\n\
             -brand = Polyglot\n\n\
             # Welcome message\n\
             welcome = Welcome to { -brand }, { $user }!\n\
             \x20   .subtitle = Edit any .ftl file to see live compilation.\n\n\
             items = { $count ->\n\
             \x20   [one] { NUMBER($count) } item\n\
             \x20  *[other] { NUMBER($count) } items\n\
             }\n",
        )?;
    }

    let es_ftl = es_dir.join("main.ftl");
    if !es_ftl.exists() {
        std::fs::write(
            &es_ftl,
            "### Localizacion de ejemplo\n\n\
             -brand = Polyglot\n\n\
             welcome = ¡Bienvenido a { -brand }, { $user }!\n\
             \x20   .subtitle = Edita cualquier archivo .ftl para ver la compilación en vivo.\n\n\
             items = { $count ->\n\
             \x20   [one] { NUMBER($count) } elemento\n\
             \x20  *[other] { NUMBER($count) } elementos\n\
             }\n",
        )?;
    }

    Ok(config_path)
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
    fn creates_loads_edits_and_compiles_workspace_model() {
        let tmp = TempTestDir::new("model");
        let cfg_path = create_sample_project_at(&tmp.0).unwrap();

        let mut model = WorkspaceModel::new();
        let ix = model.open_project(&cfg_path).unwrap();
        assert_eq!(ix, 0);
        assert_eq!(model.status, CompileStatus::Dirty);

        let tree = model.build_tree_descriptors();
        assert_eq!(tree.len(), 1);
        assert!(tree[0].children.len() >= 3); // polyglot.toml + en + es

        let active_file = model.active_file.clone().unwrap();
        assert!(active_file.ends_with("locales/en/main.ftl"));

        let rt = tokio::runtime::Runtime::new().unwrap();
        let (cfg, report) = rt
            .block_on(compile_and_write_async(cfg_path.clone(), true))
            .unwrap();
        model.apply_compile_result(ix, cfg, report);

        assert!(matches!(model.status, CompileStatus::Warnings(_)));
        assert!(model.selected_output_text().contains("sourceLanguage"));
        assert!(tmp.0.join("build/apple/Localizable.xcstrings").exists());

        // Edit file via auto-save and verify recompile reflects edit
        let mut content = std::fs::read_to_string(&active_file).unwrap();
        content.push_str("\nnew-key = Live Reload Works!\n");
        model.save_file(&active_file, &content).unwrap();

        let (cfg2, report2) = rt.block_on(compile_and_write_async(cfg_path, true)).unwrap();
        model.apply_compile_result(ix, cfg2, report2);
        assert!(model.selected_output_text().contains("new-key"));
    }
}
