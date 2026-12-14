use anyhow::{Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use polyglot_core::{
    BuildReport, PolyglotConfig, Severity, SourceFormat, compile_project_async,
    discover_source_files, load_catalog_async, resolve_config_path, scaffold_sample_project,
    write_build_outputs_async,
};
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

#[derive(Debug, Parser)]
#[command(
    name = "polyglot",
    version,
    about = "Localization compiler for ICU MessageFormat v2 & Fluent targeting Rust, Apple, Android, Flutter, ICU, CSV/TSV, and gettext"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Scaffold a new polyglot.toml and starter localization files
    Init {
        /// Directory to initialize (defaults to current directory)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Project name
        #[arg(long)]
        name: Option<String>,
        /// Source catalog format (`icu-v2` by default, or `fluent`)
        #[arg(long, value_enum, default_value_t = CliSourceFormat::IcuV2)]
        source_format: CliSourceFormat,
        /// Overwrite existing polyglot.toml if present
        #[arg(long)]
        force: bool,
    },
    /// Compile source files into configured target formats
    Build {
        /// Path to polyglot.toml or project directory
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
        /// Compile only the target with this ID
        #[arg(short, long)]
        target: Option<String>,
        /// Fail build if any compiler warning is emitted
        #[arg(long)]
        strict: bool,
        /// Run compilation and report diagnostics without writing output files
        #[arg(long)]
        dry_run: bool,
    },
    /// Validate source files and target compatibility without writing outputs
    Check {
        /// Path to polyglot.toml or project directory
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
        /// Check only the target with this ID
        #[arg(short, long)]
        target: Option<String>,
        /// Fail check if any compiler warning is emitted
        #[arg(long)]
        strict: bool,
    },
    /// Inspect configured locales, source files, and targets
    Inspect {
        /// Path to polyglot.toml or project directory
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
    },
    /// Watch source files and polyglot.toml and rebuild automatically on changes
    Watch {
        /// Path to polyglot.toml or project directory
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
        /// Watch and compile only the target with this ID
        #[arg(short, long)]
        target: Option<String>,
        /// Fail rebuild if any compiler warning is emitted
        #[arg(long)]
        strict: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let cli = Cli::parse();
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
    }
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
            "{} already exists (pass --force to overwrite)",
            config_path.display()
        );
    }

    let created_cfg = scaffold_sample_project(dir, name.as_deref(), source_format, force)?;
    let ext = source_format.extensions()[0];
    println!(
        "Initialized Polyglot project ({}) at {}",
        source_format.display_name(),
        dir.display()
    );
    println!("  - {}", created_cfg.display());
    println!("  - {}", dir.join(format!("locales/en/main.{ext}")).display());
    println!("  - {}", dir.join(format!("locales/es/main.{ext}")).display());
    Ok(())
}

async fn cmd_build(
    config_input: &Path,
    target_filter: Option<&str>,
    strict_flag: bool,
    dry_run: bool,
) -> Result<()> {
    let (project_root, config, report) = compile_project_async(config_input, target_filter).await?;
    print_report(&report);

    let strict = strict_flag || config.project.strict;
    if report.is_failure(strict) {
        bail!(
            "compilation failed with {} error(s) and {} warning(s){}",
            report.error_count(),
            report.warning_count(),
            if strict { " (strict mode)" } else { "" }
        );
    }

    if dry_run {
        let file_count: usize = report.targets.iter().map(|t| t.files.len()).sum();
        println!(
            "Dry run complete: {} target(s), {} generated file(s), {} warning(s).",
            report.targets.len(),
            file_count,
            report.warning_count()
        );
        return Ok(());
    }

    let written = write_build_outputs_async(&project_root, &config, &report).await?;
    println!(
        "Built {} target(s) -> {} file(s) ({} warning(s)):",
        report.targets.len(),
        written.len(),
        report.warning_count()
    );
    for path in written {
        println!("  {}", path.display());
    }
    Ok(())
}

async fn cmd_inspect(config_input: &Path) -> Result<()> {
    let (project_root, config_path) = resolve_config_path(config_input);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let files = discover_source_files(&project_root, &config)?;
    let catalog = load_catalog_async(&project_root, &config).await?;

    println!(
        "Project: {} (format: {}, source: {})",
        config.project.name,
        config.project.source_format.display_name(),
        config.project.source_locale
    );
    println!("Config:  {}", config_path.display());
    println!("Locales:");
    for (loc, paths) in &files {
        let res = catalog.locales.get(loc);
        let msg_count = res.map(|r| r.messages.len()).unwrap_or(0);
        let term_count = res.map(|r| r.terms.len()).unwrap_or(0);
        println!(
            "  - {loc}: {msg_count} message(s), {term_count} term(s), {} file(s)",
            paths.len()
        );
        for p in paths {
            println!("      {}", p.display());
        }
    }
    println!("Targets:");
    for target in &config.targets {
        println!(
            "  - {} [{}] -> {}",
            target.id,
            target.format.display_name(),
            target.output.display()
        );
    }
    Ok(())
}

async fn cmd_watch(config_input: &Path, target_filter: Option<&str>, strict_flag: bool) -> Result<()> {
    let (project_root, config_path) = resolve_config_path(config_input);
    let config = PolyglotConfig::load_async(&config_path).await?;
    let watch_dir = project_root.join(&config.project.source_dir);

    println!(
        "Watching {} and {} (Ctrl+C to stop)...",
        config_path.display(),
        watch_dir.display()
    );

    if let Err(err) = cmd_build(config_input, target_filter, strict_flag, false).await {
        eprintln!("Initial build failed: {err}");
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

    if watch_dir.exists() {
        watcher.watch(&watch_dir, RecursiveMode::Recursive)?;
    }
    if config_path.exists() {
        watcher.watch(&config_path, RecursiveMode::NonRecursive)?;
    }

    while rx.recv().await.is_some() {
        // Debounce rapid editor saves.
        tokio::time::sleep(Duration::from_millis(200)).await;
        while rx.try_recv().is_ok() {}
        println!("\nChange detected, rebuilding...");
        if let Err(err) = cmd_build(config_input, target_filter, strict_flag, false).await {
            eprintln!("Rebuild failed: {err}");
        }
    }

    Ok(())
}

fn print_report(report: &BuildReport) {
    for diag in report.all_diagnostics() {
        match diag.severity {
            Severity::Warning | Severity::Error => eprintln!("{diag}"),
        }
    }
}
