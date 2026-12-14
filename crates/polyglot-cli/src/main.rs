use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use polyglot_core::{
    BuildReport, PolyglotConfig, Severity, compile_project_async, discover_ftl_files, load_catalog_async,
    resolve_config_path, write_build_outputs_async,
};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "polyglot",
    version,
    about = "Fluent-first localization compiler for Rust, Apple, Android, ICU, CSV/TSV, and gettext"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Scaffold a new polyglot.toml and sample Fluent (.ftl) files
    Init {
        /// Directory to initialize (defaults to current directory)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Project name
        #[arg(long)]
        name: Option<String>,
        /// Overwrite existing polyglot.toml if present
        #[arg(long)]
        force: bool,
    },
    /// Compile Fluent sources into configured target formats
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
    /// Validate Fluent files and target compatibility without writing outputs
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
    /// Inspect configured locales, Fluent files, and targets
    Inspect {
        /// Path to polyglot.toml or project directory
        #[arg(short, long, default_value = "polyglot.toml")]
        config: PathBuf,
    },
    /// Watch Fluent files and polyglot.toml and rebuild automatically on changes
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
        Commands::Init { path, name, force } => cmd_init(&path, name, force).await,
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

async fn cmd_init(dir: &Path, name: Option<String>, force: bool) -> Result<()> {
    tokio::fs::create_dir_all(dir)
        .await
        .with_context(|| format!("failed to create directory {}", dir.display()))?;

    let config_path = dir.join("polyglot.toml");
    if config_path.exists() && !force {
        bail!(
            "{} already exists (pass --force to overwrite)",
            config_path.display()
        );
    }

    let project_name = name.unwrap_or_else(|| {
        dir.canonicalize()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "MyApp".to_string())
    });

    let cfg = PolyglotConfig::default_sample(project_name);
    let toml_text = cfg.to_toml_string()?;
    tokio::fs::write(&config_path, toml_text)
        .await
        .with_context(|| format!("failed to write {}", config_path.display()))?;

    let en_dir = dir.join("locales/en");
    let es_dir = dir.join("locales/es");
    tokio::fs::create_dir_all(&en_dir).await?;
    tokio::fs::create_dir_all(&es_dir).await?;

    let en_ftl = "\
### Main application strings

-brand-name = Polyglot

# Greeting shown on the home screen
greeting = Welcome to { -brand-name }, { $user }!

items-count = { $count ->
    [one] You have { NUMBER($count) } item.
   *[other] You have { NUMBER($count) } items.
}
";
    let es_ftl = "\
### Cadenas principales de la aplicacion

-brand-name = Polyglot

greeting = ¡Bienvenido a { -brand-name }, { $user }!

items-count = { $count ->
    [one] Tienes { NUMBER($count) } elemento.
   *[other] Tienes { NUMBER($count) } elementos.
}
";

    let en_path = en_dir.join("main.ftl");
    let es_path = es_dir.join("main.ftl");
    if !en_path.exists() || force {
        tokio::fs::write(&en_path, en_ftl).await?;
    }
    if !es_path.exists() || force {
        tokio::fs::write(&es_path, es_ftl).await?;
    }

    println!("Initialized Polyglot project at {}", dir.display());
    println!("  - {}", config_path.display());
    println!("  - {}", en_path.display());
    println!("  - {}", es_path.display());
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
    let files = discover_ftl_files(&project_root, &config)?;
    let catalog = load_catalog_async(&project_root, &config).await?;

    println!("Project: {} (source: {})", config.project.name, config.project.source_locale);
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
    let watch_dir = project_root.join(&config.project.fluent_dir);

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
