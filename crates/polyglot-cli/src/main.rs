//! Polyglot main.

mod diagnostics_render;
mod i18n;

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
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliSourceFormat {
    IcuV2,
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliDuplicateStrategy {
    Deduplicate,
    Prefix,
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

#[derive(Debug, Parser)]
#[command(name = "polyglot", version, about = t(keys::CLI_ABOUT))]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    #[command(about = t(keys::CLI_INIT_ABOUT))]
    Init {
        #[arg(default_value = ".", help = t(keys::CLI_INIT_PATH_HELP))]
        path: PathBuf,
        #[arg(long, help = t(keys::CLI_INIT_NAME_HELP))]
        name: Option<String>,
        #[arg(
            long,
            value_enum,
            default_value_t = CliSourceFormat::IcuV2,
            help = t(keys::CLI_INIT_SOURCE_FORMAT_HELP)
        )]
        source_format: CliSourceFormat,
        #[arg(long, help = t(keys::CLI_INIT_FORCE_HELP))]
        force: bool,
    },
    #[command(about = t(keys::CLI_BUILD_ABOUT))]
    Build {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_BUILD_CONFIG_HELP))]
        config: PathBuf,
        #[arg(short, long, help = t(keys::CLI_BUILD_TARGET_HELP))]
        target: Option<String>,
        #[arg(long, help = t(keys::CLI_BUILD_STRICT_HELP))]
        strict: bool,
        #[arg(long, help = t(keys::CLI_BUILD_DRY_RUN_HELP))]
        dry_run: bool,
    },
    #[command(about = t(keys::CLI_CHECK_ABOUT))]
    Check {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_CHECK_CONFIG_HELP))]
        config: PathBuf,
        #[arg(short, long, help = t(keys::CLI_CHECK_TARGET_HELP))]
        target: Option<String>,
        #[arg(long, help = t(keys::CLI_CHECK_STRICT_HELP))]
        strict: bool,
    },
    #[command(about = t(keys::CLI_INSPECT_ABOUT))]
    Inspect {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_INSPECT_CONFIG_HELP))]
        config: PathBuf,
    },
    #[command(about = t(keys::CLI_WATCH_ABOUT))]
    Watch {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_WATCH_CONFIG_HELP))]
        config: PathBuf,
        #[arg(short, long, help = t(keys::CLI_WATCH_TARGET_HELP))]
        target: Option<String>,
        #[arg(long, help = t(keys::CLI_WATCH_STRICT_HELP))]
        strict: bool,
    },
    #[command(about = t(keys::CLI_IMPORT_ABOUT))]
    Import {
        #[arg(help = t(keys::CLI_IMPORT_SOURCE_HELP))]
        source: PathBuf,
        #[arg(short, long, help = t(keys::CLI_IMPORT_OUTPUT_HELP))]
        output: PathBuf,
        #[arg(long, help = t(keys::CLI_IMPORT_SOURCE_LOCALE_HELP))]
        source_locale: Option<String>,
        #[arg(
            long,
            value_enum,
            default_value_t = CliSourceFormat::IcuV2,
            help = t(keys::CLI_IMPORT_SOURCE_FORMAT_HELP)
        )]
        source_format: CliSourceFormat,
        #[arg(long, help = t(keys::CLI_IMPORT_NAME_HELP))]
        name: Option<String>,
        #[arg(long, help = t(keys::CLI_IMPORT_NO_COMMENTS_HELP))]
        no_comments: bool,
        #[arg(long, help = t(keys::CLI_IMPORT_NO_TARGETS_HELP))]
        no_targets: bool,
        #[arg(
            long,
            value_enum,
            default_value_t = CliDuplicateStrategy::Deduplicate,
            help = t(keys::CLI_IMPORT_ON_DUPLICATE_HELP)
        )]
        on_duplicate: CliDuplicateStrategy,
        #[arg(long, help = t(keys::CLI_IMPORT_FORCE_HELP))]
        force: bool,
    },
    #[command(about = t(keys::CLI_DB_ABOUT))]
    Db {
        #[command(subcommand)]
        command: DbCommands,
    },
    #[command(about = t(keys::CLI_GLOSSARY_ABOUT))]
    Glossary {
        #[command(subcommand)]
        command: GlossaryCommands,
    },
    #[command(about = t(keys::CLI_ARCHIVE_ABOUT))]
    Archive {
        #[command(subcommand)]
        command: ArchiveCommands,
    },
}

#[derive(Debug, Subcommand)]
enum ArchiveCommands {
    #[command(about = t(keys::CLI_ARCHIVE_EXPORT_ABOUT))]
    Export {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_ARCHIVE_CONFIG_HELP))]
        config: PathBuf,
        #[arg(short, long, help = t(keys::CLI_ARCHIVE_EXPORT_OUTPUT_HELP))]
        output: PathBuf,
    },
    #[command(about = t(keys::CLI_ARCHIVE_IMPORT_ABOUT))]
    Import {
        #[arg(help = t(keys::CLI_ARCHIVE_IMPORT_FILE_HELP))]
        archive: PathBuf,
        #[arg(short, long, help = t(keys::CLI_ARCHIVE_IMPORT_OUTPUT_HELP))]
        output: PathBuf,
        #[arg(long, help = t(keys::CLI_ARCHIVE_IMPORT_FORCE_HELP))]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
enum GlossaryCommands {
    #[command(about = t(keys::CLI_GLOSSARY_LIST_ABOUT))]
    List {
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
    },
    #[command(about = t(keys::CLI_GLOSSARY_IMPORT_ABOUT))]
    Import {
        file: PathBuf,
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        global: bool,
        #[arg(long)]
        workspace: bool,
    },
    #[command(about = t(keys::CLI_GLOSSARY_EXPORT_ABOUT))]
    Export {
        glossary_id: String,
        #[arg(short, long)]
        output: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum DbCommands {
    #[command(about = t(keys::CLI_DB_INIT_ABOUT))]
    Init {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
    },
    #[command(about = t(keys::CLI_DB_MATERIALIZE_ABOUT))]
    Materialize {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
        #[arg(short, long, help = t(keys::CLI_DB_LOCALE_HELP))]
        locale: Option<String>,
    },
    #[command(about = t(keys::CLI_DB_STATUS_ABOUT))]
    Status {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
    },
    #[command(about = t(keys::CLI_DB_HISTORY_ABOUT))]
    History {
        #[arg(short, long, default_value = "polyglot.toml", help = t(keys::CLI_DB_CONFIG_HELP))]
        config: PathBuf,
        #[arg(short, long, help = t(keys::CLI_DB_LOCALE_HELP))]
        locale: Option<String>,
        #[arg(long, default_value_t = 20, help = t(keys::CLI_DB_LIMIT_HELP))]
        limit: usize,
    },
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let result = run_cli(cli).await;
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            diagnostics_render::print_top_level_error(&err);
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run_cli(cli: Cli) -> Result<()> {
    match cli.command {
        Commands::Init {
            path,
            name,
            source_format,
            force,
        } => cmd_init(&path, name, source_format.into(), force).await,
        Commands::Build {
            config,
            target,
            strict,
            dry_run,
        } => cmd_build(&config, target.as_deref(), strict, dry_run).await,
        Commands::Check {
            config,
            target,
            strict,
        } => cmd_build(&config, target.as_deref(), strict, true).await,
        Commands::Inspect { config } => cmd_inspect(&config).await,
        Commands::Watch {
            config,
            target,
            strict,
        } => cmd_watch(&config, target.as_deref(), strict).await,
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
            )
            .await
        }
        Commands::Db { command } => cmd_db(command),
        Commands::Glossary { command } => cmd_glossary(command),
        Commands::Archive { command } => cmd_archive(command),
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
    println!(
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
    println!(
        "{}",
        tf(
            keys::INIT_SUCCESS,
            &[
                ("format", source_format_label(source_format).into()),
                ("dir", dir.display().to_string().into()),
            ],
        )
    );
    println!("  - {}", created_cfg.display());
    println!(
        "  - {}",
        dir.join(format!("locales/en/main.{ext}")).display()
    );
    println!(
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
) -> Result<()> {
    if let PolyglotManifest::Workspace(ws) = PolyglotManifest::load(config_input)? {
        println!(
            "Workspace: {} ({} members)",
            ws.name,
            ws.member_configs.len()
        );
        for member_cfg in &ws.member_configs {
            println!("==> {}", member_cfg.display());
            cmd_build_project(
                member_cfg,
                Some(ws.root_dir.as_path()),
                target_filter,
                strict_flag,
                dry_run,
            )
            .await?;
        }
        return Ok(());
    }
    cmd_build_project(config_input, None, target_filter, strict_flag, dry_run).await
}

async fn cmd_build_project(
    config_input: &Path,
    workspace_root: Option<&Path>,
    target_filter: Option<&str>,
    strict_flag: bool,
    dry_run: bool,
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
        let lock = ProjectBuildLock::acquire_async(resolved_root.clone(), move |_| {
            eprintln!(
                "{}",
                tf(
                    keys::BUILD_WAITING_LOCK,
                    &[("project", project_label.as_str().into())]
                )
            );
        })
        .await?;
        Some(lock)
    };

    let disk_config = PolyglotConfig::load(&resolved_config_path)?;
    let protected = load_protected_terms_from_disk(&resolved_root, &disk_config, workspace_root)?;
    let (project_root, config, report) =
        compile_project_async_with_protected(config_input, target_filter, &protected).await?;
    print_report(&report, Some(&project_root));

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
        println!(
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
    println!(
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
        println!("  {}", path.display());
    }
    Ok(())
}

async fn cmd_inspect(config_input: &Path) -> Result<()> {
    if let PolyglotManifest::Workspace(ws) = PolyglotManifest::load(config_input)? {
        println!(
            "Workspace: {} ({} members)",
            ws.name,
            ws.member_configs.len()
        );
        println!("Config: {}", ws.config_path.display());
        for member_cfg in &ws.member_configs {
            println!();
            cmd_inspect_project(member_cfg).await?;
        }
        return Ok(());
    }
    cmd_inspect_project(config_input).await
}

async fn cmd_inspect_project(config_input: &Path) -> Result<()> {
    let (project_root, config_path) = resolve_config_path(config_input);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let files = discover_source_files(&project_root, &config)?;
    let catalog = load_catalog_async(&project_root, &config).await?;

    println!(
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
    println!(
        "{}",
        tf(
            keys::INSPECT_CONFIG,
            &[("path", config_path.display().to_string().into())],
        )
    );
    println!("{}", t(keys::INSPECT_LOCALES_HEADING));
    for (loc, paths) in &files {
        let res = catalog.locales.get(loc);
        let msg_count = res.map(|r| r.messages.len()).unwrap_or(0);
        let term_count = res.map(|r| r.terms.len()).unwrap_or(0);
        println!(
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
            println!("      {}", p.display());
        }
    }
    println!("{}", t(keys::INSPECT_TARGETS_HEADING));
    for target in &config.targets {
        println!(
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

async fn cmd_watch(
    config_input: &Path,
    target_filter: Option<&str>,
    strict_flag: bool,
) -> Result<()> {
    let mut watch_files: Vec<PathBuf> = Vec::new();
    let mut watch_dirs: Vec<PathBuf> = Vec::new();

    match PolyglotManifest::load(config_input)? {
        PolyglotManifest::Workspace(ws) => {
            println!(
                "Workspace: {} ({} members)",
                ws.name,
                ws.member_configs.len()
            );
            watch_files.push(ws.config_path.clone());
            for member_cfg in &ws.member_configs {
                let (member_root, member_config_path) = resolve_config_path(member_cfg);
                let config = PolyglotConfig::load_async(&member_config_path).await?;
                let watch_dir = member_root.join(&config.project.source_dir);
                println!(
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
            println!(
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

    if let Err(err) = cmd_build(config_input, target_filter, strict_flag, false).await {
        eprintln!(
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

    while rx.recv().await.is_some() {
        // Debounce rapid editor saves.
        tokio::time::sleep(Duration::from_millis(200)).await;
        while rx.try_recv().is_ok() {}
        println!("\n{}", t(keys::WATCH_CHANGE_DETECTED));
        if let Err(err) = cmd_build(config_input, target_filter, strict_flag, false).await {
            eprintln!(
                "{}",
                tf(
                    keys::WATCH_REBUILD_FAILED,
                    &[("error", err.to_string().into())],
                )
            );
        }
    }

    Ok(())
}

fn print_report(report: &BuildReport, project_root: Option<&Path>) {
    diagnostics_render::print_build_report(report, project_root);
}

fn cmd_db(command: DbCommands) -> Result<()> {
    match command {
        DbCommands::Init { config } => cmd_db_init(&config),
        DbCommands::Materialize { config, locale } => {
            cmd_db_materialize(&config, locale.as_deref())
        }
        DbCommands::Status { config } => cmd_db_status(&config),
        DbCommands::History {
            config,
            locale,
            limit,
        } => cmd_db_history(&config, locale.as_deref(), limit),
    }
}

fn resolve_db_project_configs(config_input: &Path) -> Result<Vec<PathBuf>> {
    match PolyglotManifest::load(config_input)? {
        PolyglotManifest::Workspace(ws) => {
            println!(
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

fn cmd_db_init(config_input: &Path) -> Result<()> {
    let configs = resolve_db_project_configs(config_input)?;
    let mut store = TranslationStore::open_default()?;
    sync_workspace_glossaries_if_workspace(&mut store, config_input)?;
    let db_path = store
        .db_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| ":memory:".to_string());
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let report = store.init_project_from_disk(&project_root, &config)?;
        println!(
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

fn cmd_db_materialize(config_input: &Path, locale: Option<&str>) -> Result<()> {
    let configs = resolve_db_project_configs(config_input)?;
    let store = TranslationStore::open_default()?;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let report = store.materialize_project_to_disk(&project_root, &config, locale)?;
        println!(
            "Materialized {} file(s) for \"{}\":",
            report.files_written.len(),
            config.project.name
        );
        for path in report.files_written {
            println!("  {}", path.display());
        }
    }
    Ok(())
}

fn cmd_db_status(config_input: &Path) -> Result<()> {
    let configs = resolve_db_project_configs(config_input)?;
    let mut store = TranslationStore::open_default()?;
    sync_workspace_glossaries_if_workspace(&mut store, config_input)?;
    let mut printed_db = false;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        store.sync_project_from_disk(&project_root, &config)?;
        let status = store.db_project_status(&project_root, &config)?;
        if !printed_db {
            println!("Database: {}", status.db_path);
            printed_db = true;
        }
        println!();
        println!(
            "Project:  {} (id={}, source_locale={})",
            status.project.name, status.project.id, status.project.source_locale
        );
        println!("Locales:");
        for loc in status.locales {
            let role = if loc.is_source { "source" } else { "target" };
            println!(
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

fn cmd_db_history(config_input: &Path, locale: Option<&str>, limit: usize) -> Result<()> {
    let configs = resolve_db_project_configs(config_input)?;
    let mut store = TranslationStore::open_default()?;
    let multiple = configs.len() > 1;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let project = store.sync_project_config(&project_root, &config)?;
        if multiple {
            println!("\nProject: {}", project.name);
        }
        let history = store.list_history(project.id, locale, limit)?;
        if history.is_empty() {
            println!("No history recorded yet for \"{}\".", project.name);
            continue;
        }
        for item in history {
            let short_hash: String = item.change_hash_hex.chars().take(12).collect();
            let author = item.author_label.as_deref().unwrap_or("unknown");
            let msg = item.message.as_deref().unwrap_or("");
            println!(
                "{}  [{}]  {}  ({})  {}",
                short_hash, item.locale, item.created_at, author, msg
            );
        }
    }
    Ok(())
}

fn cmd_glossary(command: GlossaryCommands) -> Result<()> {
    match command {
        GlossaryCommands::List { config } => cmd_glossary_list(&config),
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
        ),
        GlossaryCommands::Export {
            glossary_id,
            output,
        } => cmd_glossary_export(&glossary_id, &output),
    }
}

fn cmd_glossary_list(config_input: &Path) -> Result<()> {
    let configs = resolve_db_project_configs(config_input)?;
    let mut store = TranslationStore::open_default()?;
    for cfg_path in configs {
        let (project_root, config_path) = resolve_config_path(&cfg_path);
        let config = PolyglotConfig::load(&config_path)?;
        let project = store.sync_project_config(&project_root, &config)?;
        let glossaries = store.list_glossaries_for_project(project.id)?;
        println!(
            "Project: {} ({} glossaries)",
            project.name,
            glossaries.len()
        );
        for g in glossaries {
            let scope = g.scope().as_str();
            println!(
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
) -> Result<()> {
    let (root_dir, config_path) = resolve_config_path(config_input);
    let mut store = TranslationStore::open_default()?;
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
    println!(
        "Imported glossary \"{}\" [{}] ({}) with {} term(s) (id={})",
        glossary.name,
        glossary.kind.as_str(),
        glossary.scope().as_str(),
        count,
        glossary.id
    );
    Ok(())
}

fn cmd_glossary_export(glossary_id: &str, output: &Path) -> Result<()> {
    let format = GlossaryExchangeFormat::from_path(output).ok_or_else(|| {
        anyhow::anyhow!(
            "unsupported export extension for {} (use .tbx, .csv, .tsv or .json)",
            output.display()
        )
    })?;
    let store = TranslationStore::open_default()?;
    let content = store.export_glossary(glossary_id, format)?;
    if let Some(parent) = output.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output, content)?;
    println!("Exported glossary {glossary_id} to {}", output.display());
    Ok(())
}

fn cmd_archive(command: ArchiveCommands) -> Result<()> {
    match command {
        ArchiveCommands::Export { config, output } => {
            let report = polyglot_lib::export_archive(&config, &output, |_| {})?;
            println!(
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
            println!(
                "Imported {} file(s) ({kind}) into {}",
                report.files_extracted,
                report.dest_dir.display()
            );
            Ok(())
        }
    }
}
