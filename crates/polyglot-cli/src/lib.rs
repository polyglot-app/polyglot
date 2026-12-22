//! Library entrypoint and command implementations for `polyglot-cli`.

/// Terminal rendering for compiler diagnostics and configuration parse errors.
pub mod diagnostics_render;
/// Localized CLI strings compiled from `locales/*/cli.mf2`.
pub mod i18n;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use i18n::{count, keys, source_format_label, t, target_format_label, tf};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use polyglot_lib::{
    BuildReport, DuplicateKeyStrategy, GlossaryExchangeFormat, GlossaryKind, ImportOptions,
    ImportSelection, PolyglotConfig, PolyglotManifest, ProjectBuildLock, SourceFormat,
    TranslationStore, compile_project_async_with_protected, discover_source_files, import_sources,
    load_catalog_async, load_protected_terms_from_disk, resolve_config_path,
    scaffold_sample_project, scan_directory_for_imports, write_build_outputs_async,
    write_imported_project,
};
use std::collections::HashSet;
use std::ffi::OsString;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

/// Execution context for CLI commands with injectable output streams and optional DB path.
pub struct CliContext<'a> {
    /// Destination stream for standard output.
    pub stdout: &'a mut dyn Write,
    /// Destination stream for standard error and diagnostics.
    pub stderr: &'a mut dyn Write,
    /// Optional SQLite database path override (used in parallel in-process tests).
    pub db_path: Option<PathBuf>,
    /// Whether ANSI styling is enabled when rendering diagnostic snippets.
    pub styled_diagnostics: bool,
    /// Debounce duration applied by `watch` before triggering a rebuild.
    pub watch_debounce: Duration,
}

impl<'a> CliContext<'a> {
    /// Creates a [`CliContext`] writing to `stdout` and `stderr` with default database resolution.
    pub fn new(stdout: &'a mut dyn Write, stderr: &'a mut dyn Write) -> Self {
        Self {
            stdout,
            stderr,
            db_path: None,
            styled_diagnostics: false,
            watch_debounce: Duration::from_millis(200),
        }
    }

    fn open_store(&self) -> Result<TranslationStore> {
        match &self.db_path {
            Some(path) => Ok(TranslationStore::open_at(path)?),
            None => Ok(TranslationStore::open_default()?),
        }
    }
}

/// Source format argument accepted by `init` and `import`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliSourceFormat {
    /// ICU MessageFormat v2 (`.mf2`).
    IcuV2,
    /// Project Fluent (`.ftl`).
    Fluent,
}

impl From<CliSourceFormat> for SourceFormat {
    fn from(value: CliSourceFormat) -> Self {
        match value {
            CliSourceFormat::IcuV2 => SourceFormat::IcuV2,
            CliSourceFormat::Fluent => SourceFormat::Fluent,
        }
    }
}

/// Duplicate key resolution strategy accepted by `import`.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliDuplicateStrategy {
    /// Keep the first occurrence and drop duplicates.
    Deduplicate,
    /// Prefix colliding keys with the source file stem.
    Prefix,
    /// Retain all colliding keys.
    Keep,
}

impl From<CliDuplicateStrategy> for DuplicateKeyStrategy {
    fn from(value: CliDuplicateStrategy) -> Self {
        match value {
            CliDuplicateStrategy::Deduplicate => DuplicateKeyStrategy::Deduplicate,
            CliDuplicateStrategy::Prefix => DuplicateKeyStrategy::PrefixWithStem,
            CliDuplicateStrategy::Keep => DuplicateKeyStrategy::KeepAll,
        }
    }
}

/// Top-level `polyglot` CLI arguments.
#[derive(Debug, Parser)]
#[command(name = "polyglot", version, about = t(keys::CLI_ABOUT))]
pub struct Cli {
    /// Selected subcommand.
    #[command(subcommand)]
    pub command: Commands,
}

/// Top-level `polyglot` subcommands.
#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Scaffold a new `polyglot.toml` and starter localization files.
    #[command(about = t(keys::CLI_INIT_ABOUT))]
    Init {
        /// Target directory to initialize.
        #[arg(default_value = ".", help = t(keys::CLI_INIT_PATH_HELP))]
        path: PathBuf,
        /// Optional project display name.
        #[arg(long, help = t(keys::CLI_INIT_NAME_HELP))]
        name: Option<String>,
        /// Source catalog format (`icu-v2` or `fluent`).
        #[arg(
            long,
            value_enum,
            default_value_t = CliSourceFormat::IcuV2,
            help = t(keys::CLI_INIT_SOURCE_FORMAT_HELP)
        )]
        source_format: CliSourceFormat,
        /// Overwrite an existing `polyglot.toml` if present.
        #[arg(long, help = t(keys::CLI_INIT_FORCE_HELP))]
        force: bool,
    },
    /// Compile all configured targets and write output artifacts.
    #[command(about = t(keys::CLI_BUILD_ABOUT))]
    Build {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_BUILD_CONFIG_HELP))]
        config: PathBuf,
        /// Optional single target ID to compile.
        #[arg(short, long, help = t(keys::CLI_BUILD_TARGET_HELP))]
        target: Option<String>,
        /// Treat compiler warnings as errors.
        #[arg(long, help = t(keys::CLI_BUILD_STRICT_HELP))]
        strict: bool,
        /// Compile without writing output files.
        #[arg(long, help = t(keys::CLI_BUILD_DRY_RUN_HELP))]
        dry_run: bool,
    },
    /// Validate and dry-run compile without writing output files.
    #[command(about = t(keys::CLI_CHECK_ABOUT))]
    Check {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_CHECK_CONFIG_HELP))]
        config: PathBuf,
        /// Optional single target ID to check.
        #[arg(short, long, help = t(keys::CLI_CHECK_TARGET_HELP))]
        target: Option<String>,
        /// Treat compiler warnings as errors.
        #[arg(long, help = t(keys::CLI_CHECK_STRICT_HELP))]
        strict: bool,
    },
    /// Print project or workspace configuration, locales and targets.
    #[command(about = t(keys::CLI_INSPECT_ABOUT))]
    Inspect {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_INSPECT_CONFIG_HELP))]
        config: PathBuf,
    },
    /// Watch source files and manifests and rebuild automatically on change.
    #[command(about = t(keys::CLI_WATCH_ABOUT))]
    Watch {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_WATCH_CONFIG_HELP))]
        config: PathBuf,
        /// Optional single target ID to build on change.
        #[arg(short, long, help = t(keys::CLI_WATCH_TARGET_HELP))]
        target: Option<String>,
        /// Treat compiler warnings as errors.
        #[arg(long, help = t(keys::CLI_WATCH_STRICT_HELP))]
        strict: bool,
    },
    /// Import external localization files into a new Polyglot project.
    #[command(about = t(keys::CLI_IMPORT_ABOUT))]
    Import {
        /// Directory containing external localization files to import.
        #[arg(help = t(keys::CLI_IMPORT_SOURCE_HELP))]
        source: PathBuf,
        /// Destination directory for the new Polyglot project.
        #[arg(short, long, help = t(keys::CLI_IMPORT_OUTPUT_HELP))]
        output: PathBuf,
        /// Optional explicit source locale BCP 47 tag.
        #[arg(long, help = t(keys::CLI_IMPORT_SOURCE_LOCALE_HELP))]
        source_locale: Option<String>,
        /// Source format to emit (`icu-v2` or `fluent`).
        #[arg(
            long,
            value_enum,
            default_value_t = CliSourceFormat::IcuV2,
            help = t(keys::CLI_IMPORT_SOURCE_FORMAT_HELP)
        )]
        source_format: CliSourceFormat,
        /// Optional project display name.
        #[arg(long, help = t(keys::CLI_IMPORT_NAME_HELP))]
        name: Option<String>,
        /// Omit comments extracted from imported files.
        #[arg(long, help = t(keys::CLI_IMPORT_NO_COMMENTS_HELP))]
        no_comments: bool,
        /// Do not auto-add detected targets to `polyglot.toml`.
        #[arg(long, help = t(keys::CLI_IMPORT_NO_TARGETS_HELP))]
        no_targets: bool,
        /// Strategy for resolving duplicate message keys.
        #[arg(
            long,
            value_enum,
            default_value_t = CliDuplicateStrategy::Deduplicate,
            help = t(keys::CLI_IMPORT_ON_DUPLICATE_HELP)
        )]
        on_duplicate: CliDuplicateStrategy,
        /// Overwrite an existing `polyglot.toml` if present.
        #[arg(long, help = t(keys::CLI_IMPORT_FORCE_HELP))]
        force: bool,
    },
    /// Manage the SQLite + Automerge translation database.
    #[command(about = t(keys::CLI_DB_ABOUT))]
    Db {
        /// Database subcommand.
        #[command(subcommand)]
        command: DbCommands,
    },
    /// Manage CAT glossaries (Protected Terms, Terminology and Forbidden Terms).
    #[command(about = t(keys::CLI_GLOSSARY_ABOUT))]
    Glossary {
        /// Glossary subcommand.
        #[command(subcommand)]
        command: GlossaryCommands,
    },
    /// Export or import source-only Polyglot ZIP archives.
    #[command(about = t(keys::CLI_ARCHIVE_ABOUT))]
    Archive {
        /// Archive subcommand.
        #[command(subcommand)]
        command: ArchiveCommands,
    },
}

/// Subcommands under `polyglot archive`.
#[derive(Debug, Subcommand)]
pub enum ArchiveCommands {
    /// Export manifests, source messages, documents and glossaries to a ZIP archive.
    #[command(about = t(keys::CLI_ARCHIVE_EXPORT_ABOUT))]
    Export {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_ARCHIVE_CONFIG_HELP))]
        config: PathBuf,
        /// Output `.zip` archive path.
        #[arg(short, long, help = t(keys::CLI_ARCHIVE_EXPORT_OUTPUT_HELP))]
        output: PathBuf,
    },
    /// Import and extract a Polyglot ZIP archive into a directory.
    #[command(about = t(keys::CLI_ARCHIVE_IMPORT_ABOUT))]
    Import {
        /// Path to the `.zip` archive to import.
        #[arg(help = t(keys::CLI_ARCHIVE_IMPORT_FILE_HELP))]
        archive: PathBuf,
        /// Destination directory to extract into.
        #[arg(short, long, help = t(keys::CLI_ARCHIVE_IMPORT_OUTPUT_HELP))]
        output: PathBuf,
        /// Overwrite destination directory if non-empty.
        #[arg(long, help = t(keys::CLI_ARCHIVE_IMPORT_FORCE_HELP))]
        force: bool,
    },
}

/// Subcommands under `polyglot glossary`.
#[derive(Debug, Subcommand)]
pub enum GlossaryCommands {
    /// List active glossaries for a project or workspace.
    #[command(about = t(keys::CLI_GLOSSARY_LIST_ABOUT))]
    List {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
    },
    /// Import a glossary from TBX, CSV, TSV or JSON.
    #[command(about = t(keys::CLI_GLOSSARY_IMPORT_ABOUT))]
    Import {
        /// Glossary file to import.
        file: PathBuf,
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
        /// Optional glossary display name override.
        #[arg(long)]
        name: Option<String>,
        /// Optional glossary kind (`protected`, `terminology` or `forbidden`).
        #[arg(long)]
        kind: Option<String>,
        /// Store as a global glossary.
        #[arg(long)]
        global: bool,
        /// Store as a workspace-scoped glossary.
        #[arg(long)]
        workspace: bool,
    },
    /// Export a glossary by ID to TBX, CSV, TSV or JSON.
    #[command(about = t(keys::CLI_GLOSSARY_EXPORT_ABOUT))]
    Export {
        /// Glossary UUID to export.
        glossary_id: String,
        /// Destination file path.
        #[arg(short, long)]
        output: PathBuf,
    },
}

/// Subcommands under `polyglot db`.
#[derive(Debug, Subcommand)]
pub enum DbCommands {
    /// Initialize or sync the translation database from disk files.
    #[command(about = t(keys::CLI_DB_INIT_ABOUT))]
    Init {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
    },
    /// Materialize source files on disk from the translation database.
    #[command(about = t(keys::CLI_DB_MATERIALIZE_ABOUT))]
    Materialize {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
        /// Optional BCP 47 locale filter.
        #[arg(short, long, help = t(keys::CLI_DB_LOCALE_HELP))]
        locale: Option<String>,
    },
    /// Print database path, per-locale counts and staleness metrics.
    #[command(about = t(keys::CLI_DB_STATUS_ABOUT))]
    Status {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
    },
    /// Print Automerge change history for a project or workspace.
    #[command(about = t(keys::CLI_DB_HISTORY_ABOUT))]
    History {
        /// Path to `polyglot.toml` or project/workspace directory.
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
        /// Optional BCP 47 locale filter.
        #[arg(short, long, help = t(keys::CLI_DB_LOCALE_HELP))]
        locale: Option<String>,
        /// Maximum number of history entries to print.
        #[arg(long, default_value_t = 20, help = t(keys::CLI_DB_LIMIT_HELP))]
        limit: usize,
    },
}

/// Executes a parsed [`Cli`] command and maps the result to a process [`std::process::ExitCode`],
/// writing any top-level error to `ctx.stderr`.
pub async fn run_cli_to_exit_code(cli: Cli, ctx: &mut CliContext<'_>) -> std::process::ExitCode {
    match run_cli(cli, ctx).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            diagnostics_render::write_top_level_error(ctx.stderr, &err, ctx.styled_diagnostics);
            std::process::ExitCode::FAILURE
        }
    }
}

/// Initializes process-wide CLI tracing subscriber (idempotent across repeated calls).
pub fn init_tracing() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_target(false)
        .try_init();
}

/// Parses `args` and executes the CLI writing directly to standard output/error.
pub async fn run_from_iter<I, S>(args: I) -> std::process::ExitCode
where
    I: IntoIterator<Item = S>,
    S: Into<OsString> + Clone,
{
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(err) => {
            let _ = err.print();
            return if err.use_stderr() {
                std::process::ExitCode::FAILURE
            } else {
                std::process::ExitCode::SUCCESS
            };
        }
    };
    let mut stdout = std::io::stdout();
    let mut stderr = anstream::stderr();
    let mut ctx = CliContext {
        stdout: &mut stdout,
        stderr: &mut stderr,
        db_path: None,
        styled_diagnostics: true,
        watch_debounce: Duration::from_millis(200),
    };
    run_cli_to_exit_code(cli, &mut ctx).await
}

/// Parses `args` with `clap` and executes the resulting CLI command using `ctx`.
pub async fn run_args<I, S>(args: I, ctx: &mut CliContext<'_>) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString> + Clone,
{
    let cli = Cli::try_parse_from(args)?;
    run_cli(cli, ctx).await
}

/// Dispatches a parsed [`Cli`] command using `ctx`.
pub async fn run_cli(cli: Cli, ctx: &mut CliContext<'_>) -> Result<()> {
    match cli.command {
        Commands::Init {
            path,
            name,
            source_format,
            force,
        } => cmd_init(&path, name, source_format.into(), force, ctx).await,
        Commands::Build {
            config,
            target,
            strict,
            dry_run,
        } => cmd_build(&config, target.as_deref(), strict, dry_run, ctx).await,
        Commands::Check {
            config,
            target,
            strict,
        } => cmd_build(&config, target.as_deref(), strict, true, ctx).await,
        Commands::Inspect { config } => cmd_inspect(&config, ctx).await,
        Commands::Watch {
            config,
            target,
            strict,
        } => {
            cmd_watch_with_shutdown(
                &config,
                target.as_deref(),
                strict,
                ctx,
                std::future::pending(),
            )
            .await
        }
        Commands::Import {
            source,
            output,
            source_locale,
            source_format,
            name,
            no_comments,
            no_targets,
            on_duplicate,
            force,
        } => {
            cmd_import(
                &source,
                &output,
                source_locale,
                source_format.into(),
                name,
                !no_comments,
                !no_targets,
                on_duplicate.into(),
                force,
                ctx,
            )
            .await
        }
        Commands::Db { command } => cmd_db(command, ctx),
        Commands::Glossary { command } => cmd_glossary(command, ctx),
        Commands::Archive { command } => cmd_archive(command, ctx),
    }
}

#[allow(clippy::too_many_arguments)]
async fn cmd_import(
    source_dir: &Path,
    dest_dir: &Path,
    source_locale: Option<String>,
    output_format: SourceFormat,
    name: Option<String>,
    include_comments: bool,
    add_imported_targets: bool,
    duplicate_strategy: DuplicateKeyStrategy,
    force: bool,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    let config_path = dest_dir.join("polyglot.toml");
    if config_path.exists() && !force {
        bail!(
            "{}",
            tf(
                keys::INIT_ALREADY_EXISTS,
                &[("path", config_path.display().to_string().into())],
            )
        );
    }

    let scan = scan_directory_for_imports(source_dir)?;
    if scan.files.is_empty() {
        bail!(
            "{}",
            tf(
                keys::IMPORT_NO_FILES,
                &[("path", source_dir.display().to_string().into())],
            )
        );
    }

    let resolved_source_locale = source_locale
        .or(scan.suggested_source_locale)
        .ok_or_else(|| anyhow::anyhow!("{}", t(keys::IMPORT_NO_SOURCE_LOCALE)))?;

    let project_name = name.unwrap_or_else(|| {
        dest_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Imported Project")
            .to_string()
    });

    let selections: Vec<ImportSelection> = scan
        .files
        .into_iter()
        .map(|f| ImportSelection {
            path: f.path,
            format: f.format,
            logical_stem: Some(f.logical_stem),
            locale_override: None,
        })
        .collect();

    let result = import_sources(&ImportOptions {
        project_name,
        source_locale: resolved_source_locale.clone(),
        output_format,
        include_comments,
        add_imported_targets,
        selected_files: selections,
        duplicate_strategy,
        key_resolutions: Default::default(),
    })?;

    let written_cfg = write_imported_project(dest_dir, &result)?;
    let files_str = count(keys::COUNT_GENERATED_FILES, result.files.len());
    let _ = writeln!(
        ctx.stdout,
        "{}",
        tf(
            keys::IMPORT_COMPLETE,
            &[
                ("files", files_str.as_str().into()),
                ("path", written_cfg.display().to_string().into()),
                ("format", source_format_label(output_format).into()),
                ("source", resolved_source_locale.as_str().into()),
            ],
        )
    );
    Ok(())
}

async fn cmd_init(
    dir: &Path,
    name: Option<String>,
    source_format: SourceFormat,
    force: bool,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    let config_path = dir.join("polyglot.toml");
    if config_path.exists() && !force {
        bail!(
            "{}",
            tf(
                keys::INIT_ALREADY_EXISTS,
                &[("path", config_path.display().to_string().into())],
            )
        );
    }

    let created_cfg = scaffold_sample_project(dir, name.as_deref(), source_format, force)?;
    let ext = source_format.extensions()[0];
    let _ = writeln!(
        ctx.stdout,
        "{}",
        tf(
            keys::INIT_SUCCESS,
            &[
                ("format", source_format_label(source_format).into()),
                ("dir", dir.display().to_string().into()),
            ],
        )
    );
    let _ = writeln!(ctx.stdout, "  - {}", created_cfg.display());
    let _ = writeln!(
        ctx.stdout,
        "  - {}",
        dir.join(format!("locales/en/main.{ext}")).display()
    );
    let _ = writeln!(
        ctx.stdout,
        "  - {}",
        dir.join(format!("locales/es/main.{ext}")).display()
    );
    Ok(())
}

async fn cmd_build(
    config_input: &Path,
    target_filter: Option<&str>,
    strict_flag: bool,
    dry_run: bool,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    if let PolyglotManifest::Workspace(ws) = PolyglotManifest::load(config_input)? {
        let _ = writeln!(
            ctx.stdout,
            "Workspace: {} ({} members)",
            ws.name,
            ws.member_configs.len()
        );
        for member_cfg in &ws.member_configs {
            let _ = writeln!(ctx.stdout, "==> {}", member_cfg.display());
            cmd_build_project(
                member_cfg,
                Some(ws.root_dir.as_path()),
                target_filter,
                strict_flag,
                dry_run,
                ctx,
            )
            .await?;
        }
        return Ok(());
    }
    cmd_build_project(config_input, None, target_filter, strict_flag, dry_run, ctx).await
}

async fn cmd_build_project(
    config_input: &Path,
    workspace_root: Option<&Path>,
    target_filter: Option<&str>,
    strict_flag: bool,
    dry_run: bool,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    let (resolved_root, resolved_config_path) = resolve_config_path(config_input);
    let _build_lock = if dry_run {
        None
    } else {
        let project_label = resolved_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project")
            .to_string();
        let wait_msg = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let wait_msg_cb = wait_msg.clone();
        let lock = ProjectBuildLock::acquire_async(resolved_root.clone(), move |_| {
            let line = tf(
                keys::BUILD_WAITING_LOCK,
                &[("project", project_label.as_str().into())],
            );
            if let Ok(mut guard) = wait_msg_cb.lock() {
                guard.push(line);
            }
        })
        .await?;
        if let Ok(lines) = wait_msg.lock() {
            for line in lines.iter() {
                let _ = writeln!(ctx.stderr, "{line}");
            }
        }
        Some(lock)
    };

    let disk_config = PolyglotConfig::load(&resolved_config_path)?;
    let protected = load_protected_terms_from_disk(&resolved_root, &disk_config, workspace_root)?;
    let (project_root, config, report) =
        compile_project_async_with_protected(config_input, target_filter, &protected).await?;
    print_report(&report, Some(&project_root), ctx);

    let strict = strict_flag || config.project.strict;
    if report.is_failure(strict) {
        let key = if strict {
            keys::BUILD_FAILED_STRICT
        } else {
            keys::BUILD_FAILED
        };
        bail!(
            "{}",
            tf(
                key,
                &[
                    (
                        "errors",
                        count(keys::COUNT_ERRORS, report.error_count()).into()
                    ),
                    (
                        "warnings",
                        count(keys::COUNT_WARNINGS, report.warning_count()).into(),
                    ),
                ],
            )
        );
    }

    if dry_run {
        let file_count: usize = report.targets.iter().map(|t| t.files.len()).sum();
        let _ = writeln!(
            ctx.stdout,
            "{}",
            tf(
                keys::BUILD_DRY_RUN_COMPLETE,
                &[
                    (
                        "targets",
                        count(keys::COUNT_TARGETS, report.targets.len()).into(),
                    ),
                    (
                        "files",
                        count(keys::COUNT_GENERATED_FILES, file_count).into(),
                    ),
                    (
                        "warnings",
                        count(keys::COUNT_WARNINGS, report.warning_count()).into(),
                    ),
                ],
            )
        );
        return Ok(());
    }

    let written = write_build_outputs_async(&project_root, &config, &report).await?;
    let _ = writeln!(
        ctx.stdout,
        "{}",
        tf(
            keys::BUILD_COMPLETE,
            &[
                (
                    "targets",
                    count(keys::COUNT_TARGETS, report.targets.len()).into(),
                ),
                ("files", count(keys::COUNT_FILES, written.len()).into()),
                (
                    "warnings",
                    count(keys::COUNT_WARNINGS, report.warning_count()).into(),
                ),
            ],
        )
    );
    for path in written {
        let _ = writeln!(ctx.stdout, "  {}", path.display());
    }
    Ok(())
}

async fn cmd_inspect(config_input: &Path, ctx: &mut CliContext<'_>) -> Result<()> {
    if let PolyglotManifest::Workspace(ws) = PolyglotManifest::load(config_input)? {
        let _ = writeln!(
            ctx.stdout,
            "Workspace: {} ({} members)",
            ws.name,
            ws.member_configs.len()
        );
        let _ = writeln!(ctx.stdout, "Config: {}", ws.config_path.display());
        for member_cfg in &ws.member_configs {
            let _ = writeln!(ctx.stdout);
            cmd_inspect_project(member_cfg, ctx).await?;
        }
        return Ok(());
    }
    cmd_inspect_project(config_input, ctx).await
}

async fn cmd_inspect_project(config_input: &Path, ctx: &mut CliContext<'_>) -> Result<()> {
    let (project_root, config_path) = resolve_config_path(config_input);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let files = discover_source_files(&project_root, &config)?;
    let catalog = load_catalog_async(&project_root, &config).await?;

    let _ = writeln!(
        ctx.stdout,
        "{}",
        tf(
            keys::INSPECT_PROJECT,
            &[
                ("name", config.project.name.as_str().into()),
                (
                    "format",
                    source_format_label(config.project.source_format).into(),
                ),
                ("source", config.project.source_locale.as_str().into()),
            ],
        )
    );
    let _ = writeln!(
        ctx.stdout,
        "{}",
        tf(
            keys::INSPECT_CONFIG,
            &[("path", config_path.display().to_string().into())],
        )
    );
    let _ = writeln!(ctx.stdout, "{}", t(keys::INSPECT_LOCALES_HEADING));
    for (loc, paths) in &files {
        let res = catalog.locales.get(loc);
        let msg_count = res.map(|r| r.messages.len()).unwrap_or(0);
        let term_count = res.map(|r| r.terms.len()).unwrap_or(0);
        let _ = writeln!(
            ctx.stdout,
            "{}",
            tf(
                keys::INSPECT_LOCALE_SUMMARY,
                &[
                    ("locale", loc.to_string().into()),
                    ("messages", count(keys::COUNT_MESSAGES, msg_count).into()),
                    ("terms", count(keys::COUNT_TERMS, term_count).into()),
                    ("files", count(keys::COUNT_FILES, paths.len()).into()),
                ],
            )
        );
        for p in paths {
            let _ = writeln!(ctx.stdout, "      {}", p.display());
        }
    }
    let _ = writeln!(ctx.stdout, "{}", t(keys::INSPECT_TARGETS_HEADING));
    for target in &config.targets {
        let _ = writeln!(
            ctx.stdout,
            "{}",
            tf(
                keys::INSPECT_TARGET_SUMMARY,
                &[
                    ("id", target.id.as_str().into()),
                    ("format", target_format_label(target.format).into()),
                    ("output", target.output.display().to_string().into()),
                ],
            )
        );
    }
    Ok(())
}

/// Runs the file-watcher build loop until `shutdown` resolves.
pub async fn cmd_watch_with_shutdown(
    config_input: &Path,
    target_filter: Option<&str>,
    strict_flag: bool,
    ctx: &mut CliContext<'_>,
    shutdown: impl Future<Output = ()>,
) -> Result<()> {
    let mut watch_files: Vec<PathBuf> = Vec::new();
    let mut watch_dirs: Vec<PathBuf> = Vec::new();

    match PolyglotManifest::load(config_input)? {
        PolyglotManifest::Workspace(ws) => {
            let _ = writeln!(
                ctx.stdout,
                "Workspace: {} ({} members)",
                ws.name,
                ws.member_configs.len()
            );
            watch_files.push(ws.config_path.clone());
            for member_cfg in &ws.member_configs {
                let (member_root, member_config_path) = resolve_config_path(member_cfg);
                let config = PolyglotConfig::load_async(&member_config_path).await?;
                let watch_dir = member_root.join(&config.project.source_dir);
                let _ = writeln!(
                    ctx.stdout,
                    "{}",
                    tf(
                        keys::WATCH_STARTING,
                        &[
                            ("config", member_config_path.display().to_string().into()),
                            ("dir", watch_dir.display().to_string().into()),
                        ],
                    )
                );
                watch_files.push(member_config_path);
                watch_dirs.push(watch_dir);
            }
        }
        PolyglotManifest::Project(_) => {
            let (project_root, config_path) = resolve_config_path(config_input);
            let config = PolyglotConfig::load_async(&config_path).await?;
            let watch_dir = project_root.join(&config.project.source_dir);
            let _ = writeln!(
                ctx.stdout,
                "{}",
                tf(
                    keys::WATCH_STARTING,
                    &[
                        ("config", config_path.display().to_string().into()),
                        ("dir", watch_dir.display().to_string().into()),
                    ],
                )
            );
            watch_files.push(config_path);
            watch_dirs.push(watch_dir);
        }
    }

    if let Err(err) = cmd_build(config_input, target_filter, strict_flag, false, ctx).await {
        let _ = writeln!(
            ctx.stderr,
            "{}",
            tf(
                keys::WATCH_INITIAL_BUILD_FAILED,
                &[("error", err.to_string().into())],
            )
        );
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<()>();
    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res
                && !event.kind.is_access()
            {
                let _ = tx.send(());
            }
        })?;

    let mut seen_dirs = HashSet::new();
    for dir in watch_dirs {
        if dir.exists() && seen_dirs.insert(dir.clone()) {
            watcher.watch(&dir, RecursiveMode::Recursive)?;
        }
    }
    let mut seen_files = HashSet::new();
    for file in watch_files {
        if file.exists() && seen_files.insert(file.clone()) {
            watcher.watch(&file, RecursiveMode::NonRecursive)?;
        }
    }

    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            msg = rx.recv() => {
                if msg.is_none() {
                    break;
                }
                tokio::time::sleep(ctx.watch_debounce).await;
                while rx.try_recv().is_ok() {}
                let _ = writeln!(ctx.stdout, "\n{}", t(keys::WATCH_CHANGE_DETECTED));
                if let Err(err) = cmd_build(config_input, target_filter, strict_flag, false, ctx).await {
                    let _ = writeln!(
                        ctx.stderr,
                        "{}",
                        tf(
                            keys::WATCH_REBUILD_FAILED,
                            &[("error", err.to_string().into())],
                        )
                    );
                }
            }
        }
    }

    Ok(())
}

fn print_report(report: &BuildReport, project_root: Option<&Path>, ctx: &mut CliContext<'_>) {
    diagnostics_render::write_build_report(
        ctx.stderr,
        report,
        project_root,
        ctx.styled_diagnostics,
    );
}

fn cmd_db(command: DbCommands, ctx: &mut CliContext<'_>) -> Result<()> {
    match command {
        DbCommands::Init { config } => cmd_db_init(&config, ctx),
        DbCommands::Materialize { config, locale } => {
            cmd_db_materialize(&config, locale.as_deref(), ctx)
        }
        DbCommands::Status { config } => cmd_db_status(&config, ctx),
        DbCommands::History {
            config,
            locale,
            limit,
        } => cmd_db_history(&config, locale.as_deref(), limit, ctx),
    }
}

fn resolve_db_project_configs(
    config_input: &Path,
    ctx: &mut CliContext<'_>,
) -> Result<Vec<PathBuf>> {
    match PolyglotManifest::load(config_input)? {
        PolyglotManifest::Workspace(ws) => {
            let _ = writeln!(
                ctx.stdout,
                "Workspace: {} ({} members)",
                ws.name,
                ws.member_configs.len()
            );
            Ok(ws.member_configs)
        }
        PolyglotManifest::Project(_) => Ok(vec![config_input.to_path_buf()]),
    }
}

fn sync_workspace_glossaries_if_workspace(
    store: &mut TranslationStore,
    config_input: &Path,
) -> Result<()> {
    if let PolyglotManifest::Workspace(ws) = PolyglotManifest::load(config_input)? {
        let glossaries_dir = ws.config.workspace.effective_glossaries_dir();
        let _ = store.sync_workspace_glossaries_from_disk(&ws.root_dir, &glossaries_dir)?;
    }
    Ok(())
}

fn cmd_db_init(config_input: &Path, ctx: &mut CliContext<'_>) -> Result<()> {
    let configs = resolve_db_project_configs(config_input, ctx)?;
    let mut store = ctx.open_store()?;
    sync_workspace_glossaries_if_workspace(&mut store, config_input)?;
    let db_path = store
        .db_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| ":memory:".to_string());
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let report = store.init_project_from_disk(&project_root, &config)?;
        let _ = writeln!(
            ctx.stdout,
            "Initialized database for \"{}\" at {db_path} ({} files checked, {} ingested, {} entries upserted, {} stale)",
            config.project.name,
            report.files_checked,
            report.files_ingested,
            report.entries_upserted,
            report.entries_marked_stale,
        );
    }
    Ok(())
}

fn cmd_db_materialize(
    config_input: &Path,
    locale: Option<&str>,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    let configs = resolve_db_project_configs(config_input, ctx)?;
    let store = ctx.open_store()?;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let report = store.materialize_project_to_disk(&project_root, &config, locale)?;
        let _ = writeln!(
            ctx.stdout,
            "Materialized {} file(s) for \"{}\":",
            report.files_written.len(),
            config.project.name
        );
        for path in report.files_written {
            let _ = writeln!(ctx.stdout, "  {}", path.display());
        }
    }
    Ok(())
}

fn cmd_db_status(config_input: &Path, ctx: &mut CliContext<'_>) -> Result<()> {
    let configs = resolve_db_project_configs(config_input, ctx)?;
    let mut store = ctx.open_store()?;
    sync_workspace_glossaries_if_workspace(&mut store, config_input)?;
    let mut printed_db = false;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        store.sync_project_from_disk(&project_root, &config)?;
        let status = store.db_project_status(&project_root, &config)?;
        if !printed_db {
            let _ = writeln!(ctx.stdout, "Database: {}", status.db_path);
            printed_db = true;
        }
        let _ = writeln!(ctx.stdout);
        let _ = writeln!(
            ctx.stdout,
            "Project:  {} (id={}, source_locale={})",
            status.project.name, status.project.id, status.project.source_locale
        );
        let _ = writeln!(ctx.stdout, "Locales:");
        for loc in status.locales {
            let role = if loc.is_source { "source" } else { "target" };
            let _ = writeln!(
                ctx.stdout,
                "  - {} ({role}): {} entries, {} changes, {} translated, {} untranslated, {} stale, {} missing",
                loc.locale,
                loc.entry_count,
                loc.change_count,
                loc.translated_count,
                loc.untranslated_count,
                loc.stale_count,
                loc.missing_count,
            );
        }
    }
    Ok(())
}

fn cmd_db_history(
    config_input: &Path,
    locale: Option<&str>,
    limit: usize,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    let configs = resolve_db_project_configs(config_input, ctx)?;
    let mut store = ctx.open_store()?;
    let multiple = configs.len() > 1;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let project = store.sync_project_config(&project_root, &config)?;
        if multiple {
            let _ = writeln!(ctx.stdout, "\nProject: {}", project.name);
        }
        let history = store.list_history(project.id, locale, limit)?;
        if history.is_empty() {
            let _ = writeln!(
                ctx.stdout,
                "No history recorded yet for \"{}\".",
                project.name
            );
            continue;
        }
        for item in history {
            let short_hash: String = item.change_hash_hex.chars().take(12).collect();
            let author = item.author_label.as_deref().unwrap_or("unknown");
            let msg = item.message.as_deref().unwrap_or("");
            let _ = writeln!(
                ctx.stdout,
                "{}  [{}]  {}  ({})  {}",
                short_hash, item.locale, item.created_at, author, msg
            );
        }
    }
    Ok(())
}

fn cmd_glossary(command: GlossaryCommands, ctx: &mut CliContext<'_>) -> Result<()> {
    match command {
        GlossaryCommands::List { config } => cmd_glossary_list(&config, ctx),
        GlossaryCommands::Import {
            file,
            config,
            name,
            kind,
            global,
            workspace,
        } => cmd_glossary_import(
            &file,
            &config,
            name.as_deref(),
            kind.as_deref(),
            global,
            workspace,
            ctx,
        ),
        GlossaryCommands::Export {
            glossary_id,
            output,
        } => cmd_glossary_export(&glossary_id, &output, ctx),
    }
}

fn cmd_glossary_list(config_input: &Path, ctx: &mut CliContext<'_>) -> Result<()> {
    let configs = resolve_db_project_configs(config_input, ctx)?;
    let mut store = ctx.open_store()?;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let project = store.sync_project_config(&project_root, &config)?;
        let glossaries = store.list_glossaries_for_project(project.id)?;
        let _ = writeln!(
            ctx.stdout,
            "Project: {} ({} glossaries)",
            project.name,
            glossaries.len()
        );
        for g in glossaries {
            let scope = g.scope().as_str();
            let _ = writeln!(
                ctx.stdout,
                "  - {} [{}] ({scope}, {} terms)  id={}",
                g.name,
                g.kind.as_str(),
                g.term_count,
                g.id
            );
        }
    }
    Ok(())
}

fn cmd_glossary_import(
    file: &Path,
    config_input: &Path,
    name: Option<&str>,
    kind_raw: Option<&str>,
    global: bool,
    workspace: bool,
    ctx: &mut CliContext<'_>,
) -> Result<()> {
    let (root_dir, config_path) = resolve_config_path(config_input);
    let mut store = ctx.open_store()?;
    let kind_override = match kind_raw {
        Some(raw) => Some(GlossaryKind::parse(raw).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown glossary kind '{raw}' (use protected, terminology or forbidden)"
            )
        })?),
        None => None,
    };

    let (project_id, source_locale, ws_root) = match PolyglotManifest::load(&config_path)? {
        PolyglotManifest::Workspace(ws) => {
            let source_locale = ws
                .member_configs
                .first()
                .and_then(|cfg| PolyglotConfig::load(cfg).ok())
                .map(|cfg| cfg.project.source_locale)
                .unwrap_or_else(|| "en".to_string());
            (None, source_locale, (!global).then_some(ws.root_dir))
        }
        PolyglotManifest::Project(_) => {
            let config = PolyglotConfig::load(&config_path)?;
            let project = store.sync_project_config(&root_dir, &config)?;
            let ws = if workspace && !global {
                Some(root_dir)
            } else {
                None
            };
            (
                ws.is_none().then_some(project.id),
                config.project.source_locale,
                ws,
            )
        }
    };

    let (mut glossary, count) = store.import_glossary_file(
        file,
        project_id,
        &source_locale,
        kind_override,
        name,
        global,
    )?;
    if let Some(ws) = ws_root {
        glossary = store.set_glossary_scope(
            &glossary.id,
            polyglot_lib::GlossaryScope::Workspace,
            None,
            Some(&ws),
        )?;
    }
    let _ = writeln!(
        ctx.stdout,
        "Imported glossary \"{}\" [{}] ({}) with {} term(s) (id={})",
        glossary.name,
        glossary.kind.as_str(),
        glossary.scope().as_str(),
        count,
        glossary.id
    );
    Ok(())
}

fn cmd_glossary_export(glossary_id: &str, output: &Path, ctx: &mut CliContext<'_>) -> Result<()> {
    let format = GlossaryExchangeFormat::from_path(output).ok_or_else(|| {
        anyhow::anyhow!(
            "unsupported export extension for {} (use .tbx, .csv, .tsv or .json)",
            output.display()
        )
    })?;
    let store = ctx.open_store()?;
    let content = store.export_glossary(glossary_id, format)?;
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, content)?;
    let _ = writeln!(
        ctx.stdout,
        "Exported glossary {glossary_id} to {}",
        output.display()
    );
    Ok(())
}

fn cmd_archive(command: ArchiveCommands, ctx: &mut CliContext<'_>) -> Result<()> {
    match command {
        ArchiveCommands::Export { config, output } => {
            let report = polyglot_lib::export_archive(&config, &output, |_| {})?;
            let _ = writeln!(
                ctx.stdout,
                "Exported {} file(s) across {} project(s) to {} ({} bytes)",
                report.files_exported,
                report.projects_included,
                report.output_path.display(),
                report.bytes_written
            );
            Ok(())
        }
        ArchiveCommands::Import {
            archive,
            output,
            force,
        } => {
            let report = polyglot_lib::import_archive_from_path(&archive, &output, force, |_| {})?;
            let kind = if report.is_workspace {
                "workspace"
            } else {
                "project"
            };
            let _ = writeln!(
                ctx.stdout,
                "Imported {} file(s) ({kind}) into {}",
                report.files_extracted,
                report.dest_dir.display()
            );
            Ok(())
        }
    }
}
