//! In-process integration and coverage tests for `polyglot-cli` (no subprocess spawning).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use clap::Parser as _;
use polyglot_cli::diagnostics_render::{
    render_build_report, render_config_error, render_diagnostic, write_build_report,
    write_top_level_error,
};
use polyglot_cli::i18n::{
    EN_FTL, GENERATED_KEYS_RS, count, keys, source_format_label, target_format_label,
};
use polyglot_cli::{Cli, CliContext, cmd_watch_with_shutdown, run_args};
use polyglot_lib::{
    BuildReport, CompilerDiagnostic, PolyglotError, ProjectBuildLock, SourceFormat, SpanInfo,
    TargetFormat, WarningCode,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

struct CliRunOutput {
    result: anyhow::Result<()>,
    stdout: String,
    stderr: String,
}

impl CliRunOutput {
    fn assert_ok(&self) {
        assert!(
            self.result.is_ok(),
            "expected CLI success, got err={:?}\nstdout:\n{}\nstderr:\n{}",
            self.result,
            self.stdout,
            self.stderr
        );
    }

    fn assert_err(&self) {
        assert!(
            self.result.is_err(),
            "expected CLI error, but succeeded\nstdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
    }

    fn err_text(&self) -> String {
        let mut s = self.stderr.clone();
        if let Err(err) = &self.result {
            s.push_str(&format!("{err:#}"));
        }
        s
    }
}

async fn run_cli(args: &[&str], db_path: Option<PathBuf>) -> CliRunOutput {
    let mut full_args = Vec::with_capacity(args.len() + 1);
    full_args.push("polyglot");
    full_args.extend_from_slice(args);

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    let result = {
        let mut ctx = CliContext::new(&mut stdout_buf, &mut stderr_buf);
        ctx.db_path = db_path;
        ctx.styled_diagnostics = false;
        ctx.watch_debounce = Duration::from_millis(40);
        let res = run_args(full_args, &mut ctx).await;
        if let Err(ref err) = res {
            write_top_level_error(ctx.stderr, err, false);
        }
        res
    };
    CliRunOutput {
        result,
        stdout: String::from_utf8_lossy(&stdout_buf).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_buf).into_owned(),
    }
}

#[tokio::test]
async fn cli_init_inspect_check_and_build_workflow() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    let dir_s = dir.to_str().unwrap();

    // 1. polyglot init
    let out = run_cli(&["init", dir_s, "--name", "SampleApp"], None).await;
    out.assert_ok();
    assert!(out.stdout.contains("Initialized Polyglot project"));
    assert!(dir.join("polyglot.toml").exists());
    assert!(dir.join("locales/en/main.mf2").exists());
    assert!(dir.join("locales/es/main.mf2").exists());

    // 2. Second init without --force fails
    let out = run_cli(&["init", dir_s], None).await;
    out.assert_err();

    // 3. Second init with --force succeeds
    let out = run_cli(&["init", dir_s, "--name", "SampleApp", "--force"], None).await;
    out.assert_ok();

    // 4. polyglot inspect
    let out = run_cli(&["inspect", "--config", dir_s], None).await;
    out.assert_ok();
    assert!(out.stdout.contains("Project: SampleApp"));
    assert!(out.stdout.contains("ICU MessageFormat v2"));
    assert!(out.stdout.contains("apple_xcstrings") || out.stdout.contains("Apple String Catalog"));

    // 5. polyglot check (dry run; does not create build/)
    let out = run_cli(&["check", "--config", dir_s], None).await;
    out.assert_ok();
    assert!(out.stderr.contains("warning[W007]"));
    assert!(!dir.join("build").exists());

    // 6. polyglot build --strict fails due to target compatibility warnings
    let out = run_cli(&["build", "--config", dir_s, "--strict"], None).await;
    out.assert_err();
    assert!(out.err_text().contains("strict mode"));

    // 7. polyglot build writes all 7 targets
    let out = run_cli(&["build", "--config", dir_s], None).await;
    out.assert_ok();
    assert!(out.stdout.contains("Built 7 targets"));

    // 8. polyglot --help renders descriptions sourced from generated Fluent bundle
    let help_err = Cli::try_parse_from(["polyglot", "--help"]).unwrap_err();
    let help_text = help_err.to_string();
    assert!(help_text.contains("Localization compiler for ICU MessageFormat v2 & Fluent"));
    assert!(help_text.contains("Scaffold a new polyglot.toml and starter localization files"));

    assert!(dir.join("build/apple/Localizable.xcstrings").exists());
    assert!(dir.join("build/android/res/values/strings.xml").exists());
    assert!(dir.join("build/android/res/values-es/strings.xml").exists());
    assert!(dir.join("build/arb/app_en.arb").exists());
    assert!(dir.join("build/arb/app_es.arb").exists());
    assert!(dir.join("build/export/strings.csv").exists());
    assert!(dir.join("build/icu2/en.json").exists());
    assert!(dir.join("build/po/en.po").exists());
    assert!(dir.join("build/fluent/en.ftl").exists());
    assert!(dir.join("build/fluent/es.ftl").exists());
}

#[tokio::test]
async fn cli_init_fluent_and_strict_term_warning() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    let dir_s = dir.to_str().unwrap();

    // `fluent` is no longer accepted as a source format
    let bad = run_cli(
        &[
            "init",
            dir_s,
            "--name",
            "FluentApp",
            "--source-format",
            "fluent",
        ],
        None,
    )
    .await;
    bad.assert_err();

    let out = run_cli(
        &[
            "init",
            dir_s,
            "--name",
            "StrictApp",
            "--source-format",
            "icu-v2",
        ],
        None,
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("ICU MessageFormat v2"));
    assert!(dir.join("locales/en/main.mf2").exists());
    assert!(dir.join("locales/es/main.mf2").exists());

    let out = run_cli(&["build", "--config", dir_s, "--strict"], None).await;
    out.assert_err();
    assert!(out.stderr.contains("warning[W"));
}

#[tokio::test]
async fn cli_build_fails_on_mf2_syntax_error() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("locales/en")).unwrap();
    fs::write(
        dir.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Broken"
source_locale = "en"
locales = ["en"]
source_dir = "locales"
source_format = "icu_v2"

[[targets]]
id = "csv"
format = "csv"
output = "build/strings.csv"
"#,
    )
    .unwrap();
    fs::write(dir.join("locales/en/main.mf2"), "broken = {{{\n").unwrap();

    let out = run_cli(&["build", "--config", dir.to_str().unwrap()], None).await;
    out.assert_err();
    assert!(out.stderr.contains("error[E001]"));
}

#[tokio::test]
async fn cli_build_waits_for_held_project_lock_and_completes_on_release() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    let dir_s = dir.to_str().unwrap();

    run_cli(&["init", dir_s, "--name", "LockedApp"], None)
        .await
        .assert_ok();

    let held = ProjectBuildLock::try_acquire(dir)
        .expect("acquire lock")
        .expect("lock should be free");

    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        drop(held);
    });

    let out = run_cli(&["build", "--config", dir_s, "--target", "csv"], None).await;
    releaser.join().unwrap();
    out.assert_ok();
    assert!(out.stderr.contains("Waiting for build lock on"));
    assert!(out.stdout.contains("Built 1 target"));
}

#[tokio::test]
async fn cli_import_mixed_codec_fixture_and_error_paths() {
    let tmp = TempDir::new().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures/codec/conflicts");

    let empty_src = tmp.path().join("empty-src");
    fs::create_dir_all(&empty_src).unwrap();
    let err_empty = run_cli(
        &[
            "import",
            empty_src.to_str().unwrap(),
            "--output",
            tmp.path().join("unused").to_str().unwrap(),
        ],
        None,
    )
    .await;
    err_empty.assert_err();

    let mf2_out = tmp.path().join("imported-mf2");
    let out = run_cli(
        &[
            "import",
            fixture.to_str().unwrap(),
            "--output",
            mf2_out.to_str().unwrap(),
            "--name",
            "MixedMF2",
            "--source-locale",
            "en",
            "--on-duplicate",
            "prefix",
        ],
        None,
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("ICU MessageFormat v2"));
    assert!(mf2_out.join("polyglot.toml").exists());

    // Refuses overwrite without --force
    let err_dup = run_cli(
        &[
            "import",
            fixture.to_str().unwrap(),
            "--output",
            mf2_out.to_str().unwrap(),
        ],
        None,
    )
    .await;
    err_dup.assert_err();

    // --force + icu-v2 + keep + --no-comments + --no-targets
    let keep_out = tmp.path().join("imported-keep");
    let out = run_cli(
        &[
            "import",
            fixture.to_str().unwrap(),
            "--output",
            keep_out.to_str().unwrap(),
            "--source-format",
            "icu-v2",
            "--on-duplicate",
            "keep",
            "--no-comments",
            "--no-targets",
            "--force",
        ],
        None,
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("ICU MessageFormat v2"));
    assert!(keep_out.join("polyglot.toml").exists());
}

#[tokio::test]
async fn cli_db_init_status_history_and_materialize_workflow() {
    let tmp = TempDir::new().unwrap();
    let proj_dir = tmp.path().join("project");
    let db_path = tmp.path().join("data/polyglot.db");
    fs::create_dir_all(&proj_dir).unwrap();
    let proj_s = proj_dir.to_str().unwrap();

    run_cli(
        &["init", proj_s, "--name", "DbCliApp"],
        Some(db_path.clone()),
    )
    .await
    .assert_ok();

    // History before init -> empty history message
    let out = run_cli(
        &["db", "history", "--config", proj_s],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(
        out.stdout
            .contains("No history recorded yet for \"DbCliApp\"")
    );

    // db init
    let out = run_cli(&["db", "init", "--config", proj_s], Some(db_path.clone())).await;
    out.assert_ok();
    assert!(out.stdout.contains("Initialized database for \"DbCliApp\""));
    assert!(db_path.exists());

    // db status
    let out = run_cli(&["db", "status", "--config", proj_s], Some(db_path.clone())).await;
    out.assert_ok();
    assert!(out.stdout.contains("Project:  DbCliApp"));
    assert!(out.stdout.contains("- en (source):"));
    assert!(out.stdout.contains("- es (target):"));

    // db history with --locale and --limit
    let out = run_cli(
        &[
            "db", "history", "--config", proj_s, "--locale", "en", "--limit", "5",
        ],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("[en]"));

    // Delete locales/en/main.mf2 and restore via db materialize
    let en_file = proj_dir.join("locales/en/main.mf2");
    fs::remove_file(&en_file).unwrap();
    assert!(!en_file.exists());

    let out = run_cli(
        &["db", "materialize", "--config", proj_s, "--locale", "en"],
        Some(db_path),
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("Materialized 1 file(s)"));
    assert!(en_file.exists());
}

#[tokio::test]
async fn cli_db_supports_workspace_manifest() {
    let tmp = TempDir::new().unwrap();
    let ws_dir = tmp.path().join("ws");
    let app_dir = ws_dir.join("app");
    let web_dir = ws_dir.join("web");
    let db_path = tmp.path().join("data/polyglot.db");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&web_dir).unwrap();

    run_cli(&["init", app_dir.to_str().unwrap(), "--name", "App"], None)
        .await
        .assert_ok();
    run_cli(&["init", web_dir.to_str().unwrap(), "--name", "Web"], None)
        .await
        .assert_ok();
    fs::create_dir_all(ws_dir.join("glossaries")).unwrap();
    fs::write(
        ws_dir.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Mono Workspace\"\nmembers = [\"app\", \"web\"]\n",
    )
    .unwrap();
    let ws_s = ws_dir.to_str().unwrap();

    let out = run_cli(&["db", "init", "--config", ws_s], Some(db_path.clone())).await;
    out.assert_ok();
    assert!(out.stdout.contains("Workspace: Mono Workspace (2 members)"));
    assert!(out.stdout.contains("Initialized database for \"App\""));
    assert!(out.stdout.contains("Initialized database for \"Web\""));

    let out = run_cli(&["db", "status", "--config", ws_s], Some(db_path.clone())).await;
    out.assert_ok();
    assert!(out.stdout.contains("Project:  App"));
    assert!(out.stdout.contains("Project:  Web"));

    let out = run_cli(
        &["db", "history", "--config", ws_s, "--limit", "3"],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("Project: App"));
    assert!(out.stdout.contains("Project: Web"));

    let out = run_cli(
        &["db", "materialize", "--config", ws_s, "--locale", "en"],
        Some(db_path),
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("Materialized 1 file(s) for \"App\""));
    assert!(out.stdout.contains("Materialized 1 file(s) for \"Web\""));
}

#[tokio::test]
async fn cli_glossary_import_list_export_and_error_paths() {
    let tmp = TempDir::new().unwrap();
    let proj_dir = tmp.path().join("project");
    let db_path = tmp.path().join("data/polyglot.db");
    fs::create_dir_all(&proj_dir).unwrap();
    let proj_s = proj_dir.to_str().unwrap();

    run_cli(&["init", proj_s, "--name", "GlossaryApp"], None)
        .await
        .assert_ok();

    let csv_path = tmp.path().join("brand.csv");
    fs::write(
        &csv_path,
        "term,definition,notes\nPolyglot,Brand name,Keep untranslated\nFluent,Localization syntax,\n",
    )
    .unwrap();

    // Invalid kind rejected
    let bad_kind = run_cli(
        &[
            "glossary",
            "import",
            csv_path.to_str().unwrap(),
            "--config",
            proj_s,
            "--kind",
            "invalid",
        ],
        Some(db_path.clone()),
    )
    .await;
    bad_kind.assert_err();
    assert!(bad_kind.err_text().contains("unknown glossary kind"));

    // Import project-scoped glossary
    let out = run_cli(
        &[
            "glossary",
            "import",
            csv_path.to_str().unwrap(),
            "--config",
            proj_s,
            "--kind",
            "protected",
            "--name",
            "Brand Terms",
        ],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(
        out.stdout
            .contains("Imported glossary \"Brand Terms\" [protected] (project)")
    );
    let id = out
        .stdout
        .split("id=")
        .nth(1)
        .unwrap()
        .trim()
        .trim_end_matches(')')
        .to_string();

    // Import workspace-scoped and global glossaries on a project manifest
    run_cli(
        &[
            "glossary",
            "import",
            csv_path.to_str().unwrap(),
            "--config",
            proj_s,
            "--workspace",
            "--name",
            "WS Terms",
        ],
        Some(db_path.clone()),
    )
    .await
    .assert_ok();
    run_cli(
        &[
            "glossary",
            "import",
            csv_path.to_str().unwrap(),
            "--config",
            proj_s,
            "--global",
            "--name",
            "Global Terms",
        ],
        Some(db_path.clone()),
    )
    .await
    .assert_ok();

    // List glossaries
    let out = run_cli(
        &["glossary", "list", "--config", proj_s],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("Brand Terms [protected]"));

    // Unsupported export extension rejected
    let bad_ext = run_cli(
        &[
            "glossary",
            "export",
            &id,
            "--output",
            tmp.path().join("out.xyz").to_str().unwrap(),
        ],
        Some(db_path.clone()),
    )
    .await;
    bad_ext.assert_err();
    assert!(bad_ext.err_text().contains("unsupported export extension"));

    // Export glossary to TBX
    let tbx_out = tmp.path().join("exports/brand.tbx");
    let out = run_cli(
        &[
            "glossary",
            "export",
            &id,
            "--output",
            tbx_out.to_str().unwrap(),
        ],
        Some(db_path),
    )
    .await;
    out.assert_ok();
    assert!(tbx_out.exists());
    let tbx = fs::read_to_string(&tbx_out).unwrap();
    assert!(tbx.contains("<tbx"));
    assert!(tbx.contains("Polyglot"));
}

#[tokio::test]
async fn cli_workspace_inspect_check_build_glossary_and_watch() {
    let tmp = TempDir::new().unwrap();
    let ws_dir = tmp.path().join("ws");
    let app_dir = ws_dir.join("app");
    let web_dir = ws_dir.join("web");
    let db_path = tmp.path().join("data/polyglot.db");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&web_dir).unwrap();

    run_cli(&["init", app_dir.to_str().unwrap(), "--name", "App"], None)
        .await
        .assert_ok();
    run_cli(&["init", web_dir.to_str().unwrap(), "--name", "Web"], None)
        .await
        .assert_ok();
    fs::write(
        ws_dir.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"All Commands Workspace\"\nmembers = [\"app\", \"web\"]\n",
    )
    .unwrap();
    let ws_s = ws_dir.to_str().unwrap();

    // inspect, check, build
    let out = run_cli(&["inspect", "--config", ws_s], None).await;
    out.assert_ok();
    assert!(
        out.stdout
            .contains("Workspace: All Commands Workspace (2 members)")
    );
    assert!(out.stdout.contains("Project: App"));
    assert!(out.stdout.contains("Project: Web"));

    let out = run_cli(&["check", "--config", ws_s, "--target", "csv"], None).await;
    out.assert_ok();
    assert!(!app_dir.join("build").exists());

    let out = run_cli(&["build", "--config", ws_s, "--target", "csv"], None).await;
    out.assert_ok();
    assert!(app_dir.join("build/export/strings.csv").is_file());
    assert!(web_dir.join("build/export/strings.csv").is_file());

    // workspace glossary import + list
    let csv_path = tmp.path().join("ws-brand.csv");
    fs::write(&csv_path, "term,definition\nPolyglot,Brand name\n").unwrap();
    let out = run_cli(
        &[
            "glossary",
            "import",
            csv_path.to_str().unwrap(),
            "--config",
            ws_s,
            "--kind",
            "protected",
            "--name",
            "Workspace Brand",
        ],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(
        out.stdout
            .contains("Imported glossary \"Workspace Brand\" [protected] (workspace)")
    );

    let out = run_cli(
        &["glossary", "list", "--config", ws_s],
        Some(db_path.clone()),
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("Workspace Brand [protected]"));

    run_cli(
        &[
            "glossary",
            "import",
            csv_path.to_str().unwrap(),
            "--config",
            ws_s,
            "--global",
            "--name",
            "WS Global Brand",
        ],
        Some(db_path),
    )
    .await
    .assert_ok();

    // In-process watch on workspace with deterministic shutdown (no sleep+kill!)
    let (tx_stop, rx_stop) = tokio::sync::oneshot::channel::<()>();
    let app_en = app_dir.join("locales/en/main.mf2");
    let modifier = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        let mut content = fs::read_to_string(&app_en).unwrap();
        content.push_str("\nwatch-probe = Rebuilt!\n");
        fs::write(&app_en, content).unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        let _ = tx_stop.send(());
    });

    let mut stdout_buf = Vec::new();
    let mut stderr_buf = Vec::new();
    {
        let mut ctx = CliContext::new(&mut stdout_buf, &mut stderr_buf);
        ctx.watch_debounce = Duration::from_millis(30);
        cmd_watch_with_shutdown(&ws_dir, Some("csv"), false, &mut ctx, async {
            let _ = rx_stop.await;
        })
        .await
        .unwrap();
    }
    modifier.await.unwrap();
    let watch_stdout = String::from_utf8_lossy(&stdout_buf);
    assert!(watch_stdout.contains("Workspace: All Commands Workspace"));
    assert!(watch_stdout.contains("Change detected, rebuilding..."));

    // Also cover single-project watch with failing initial & rebuild (strict mode)
    let (tx_stop2, rx_stop2) = tokio::sync::oneshot::channel::<()>();
    let app_en2 = app_dir.join("locales/en/main.mf2");
    let modifier2 = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut content = fs::read_to_string(&app_en2).unwrap();
        content.push_str("\nwatch-probe2 = Strict!\n");
        fs::write(&app_en2, content).unwrap();
        tokio::time::sleep(Duration::from_millis(450)).await;
        let _ = tx_stop2.send(());
    });
    let mut stdout_buf2 = Vec::new();
    let mut stderr_buf2 = Vec::new();
    {
        let mut ctx = CliContext::new(&mut stdout_buf2, &mut stderr_buf2);
        ctx.watch_debounce = Duration::from_millis(30);
        cmd_watch_with_shutdown(&app_dir, None, true, &mut ctx, async {
            let _ = rx_stop2.await;
        })
        .await
        .unwrap();
    }
    modifier2.await.unwrap();
    let watch_stderr2 = String::from_utf8_lossy(&stderr_buf2);
    assert!(watch_stderr2.contains("Initial build failed"));
    assert!(watch_stderr2.contains("Rebuild failed"));
}

#[tokio::test]
async fn cli_archive_export_and_import_workflow() {
    let tmp = TempDir::new().unwrap();
    let proj = tmp.path().join("src-proj");
    let en_dir = proj.join("locales/en");
    let build_dir = proj.join("build/web");
    fs::create_dir_all(&en_dir).unwrap();
    fs::create_dir_all(&build_dir).unwrap();
    fs::write(
        proj.join("polyglot.toml"),
        r#"version = 1

[project]
name = "ArchiveCliTest"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
source_format = "icu_v2"

[[targets]]
id = "web"
format = "i18next"
output = "build/web"
"#,
    )
    .unwrap();
    fs::write(en_dir.join("app.mf2"), "hello = Hello\n").unwrap();
    fs::write(en_dir.join("readme.md"), "# Hello\n").unwrap();
    fs::write(build_dir.join("compiled.json"), "{}").unwrap();

    let archive_zip = tmp.path().join("archive.zip");
    let out = run_cli(
        &[
            "archive",
            "export",
            "--config",
            proj.to_str().unwrap(),
            "--output",
            archive_zip.to_str().unwrap(),
        ],
        None,
    )
    .await;
    out.assert_ok();
    assert!(
        out.stdout
            .contains("Exported 3 file(s) across 1 project(s)")
    );

    let imported = tmp.path().join("restored");
    let out = run_cli(
        &[
            "archive",
            "import",
            archive_zip.to_str().unwrap(),
            "--output",
            imported.to_str().unwrap(),
        ],
        None,
    )
    .await;
    out.assert_ok();
    assert!(out.stdout.contains("Imported 3 file(s) (project)"));
    assert!(imported.join("polyglot.toml").is_file());
    assert!(!imported.join("build").exists());

    // Refuses without --force, succeeds with --force
    let out = run_cli(
        &[
            "archive",
            "import",
            archive_zip.to_str().unwrap(),
            "--output",
            imported.to_str().unwrap(),
        ],
        None,
    )
    .await;
    out.assert_err();
    assert!(out.err_text().contains("not empty"));

    let out = run_cli(
        &[
            "archive",
            "import",
            archive_zip.to_str().unwrap(),
            "--output",
            imported.to_str().unwrap(),
            "--force",
        ],
        None,
    )
    .await;
    out.assert_ok();
}

#[tokio::test]
async fn cli_renders_pretty_snippets_and_diagnostics_render_edge_cases() {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

    let errors_fixture = repo_root.join("fixtures/compiler-errors");
    let out = run_cli(
        &["check", "--config", errors_fixture.to_str().unwrap()],
        None,
    )
    .await;
    out.assert_err();
    assert!(out.stderr.contains("error[E001]"));
    assert!(out.stderr.contains("error[E002]"));
    assert!(out.stderr.contains("first defined here"));

    let warnings_fixture = repo_root.join("fixtures/compiler-warnings");
    let out = run_cli(
        &["check", "--config", warnings_fixture.to_str().unwrap()],
        None,
    )
    .await;
    out.assert_ok();
    assert!(out.stderr.contains("warning[W011]"));
    assert!(out.stderr.contains("warning[W014]"));
    assert!(out.stderr.contains("defined in source locale 'en' here"));

    // Invalid polyglot.toml renders E000 snippet
    let tmp = TempDir::new().unwrap();
    let bad_cfg = tmp.path().join("polyglot.toml");
    fs::write(
        &bad_cfg,
        "version = 1\r\n\r\n[[targets]]\r\nid = \"bad\"\r\n",
    )
    .unwrap();
    let out = run_cli(&["check", "--config", bad_cfg.to_str().unwrap()], None).await;
    out.assert_err();
    assert!(out.stderr.contains("error[E000]"));
    assert!(out.stderr.contains("[[targets]]"));

    // Direct diagnostics_render coverage: styled + unstyled, cross-file related, line/col clamping,
    // missing files, non-ConfigParse error
    let file_a = tmp.path().join("a.ftl");
    let file_b = tmp.path().join("b.ftl");
    fs::write(&file_a, "é = café\r\nsecond = value\r\n").unwrap();
    fs::write(&file_b, "other = bar\n").unwrap();

    let diag =
        CompilerDiagnostic::warning(WarningCode::UnsupportedTermDefinition, "Cross-file test")
            .with_target("web", TargetFormat::I18next)
            .with_locale("fr")
            .with_message_id("greeting")
            .with_primary_label("primary label")
            .with_help("try fixing this")
            .with_span(&SpanInfo {
                file: Some(file_a.clone()),
                line: Some(1),
                column: Some(1),
                byte_range: Some(1..1), // triggers char-boundary + zero-width expansion
            })
            .with_related(
                "same-file context",
                SpanInfo {
                    file: Some(file_a.clone()),
                    line: Some(2),
                    column: Some(1),
                    byte_range: None, // exercises line_col_to_byte_range
                },
            )
            .with_related(
                "cross-file context",
                SpanInfo {
                    file: Some(file_b.clone()),
                    line: Some(1),
                    column: Some(1),
                    byte_range: None,
                },
            )
            .with_related(
                "missing file",
                SpanInfo {
                    file: Some(tmp.path().join("missing.ftl")),
                    line: Some(99),
                    column: None,
                    byte_range: None,
                },
            );

    let mut cache = HashMap::new();
    let styled = render_diagnostic(&diag, Some(tmp.path()), &mut cache, true);
    assert!(styled.contains("Cross-file test"));
    assert!(styled.contains("try fixing this"));
    assert!(styled.contains("same-file context"));
    assert!(styled.contains("cross-file context"));

    let report = BuildReport {
        project_name: "Test".to_string(),
        source_locale: "en".to_string(),
        locales: vec!["en".to_string()],
        catalog_diagnostics: vec![diag],
        targets: Vec::new(),
        status: polyglot_lib::ProjectStatusSummary::default(),
    };
    let mut buf = Vec::new();
    write_build_report(&mut buf, &report, Some(tmp.path()), false);
    assert!(!render_build_report(&report, None, false).is_empty());
    assert!(!buf.is_empty());

    assert!(render_config_error(&PolyglotError::InvalidConfig("x".into()), false).is_none());
    let mut err_buf = Vec::new();
    write_top_level_error(&mut err_buf, &anyhow::anyhow!("plain failure"), false);
    assert!(String::from_utf8_lossy(&err_buf).contains("error: plain failure"));

    // Additional diagnostics_render edge cases: no prefix title, only message_id title,
    // end < start inverted range, multibyte boundary clamp, line 0 / out-of-range line,
    // related location without file, empty build report
    let edge_file = tmp.path().join("edge.ftl");
    fs::write(&edge_file, "é = 1\n").unwrap();
    let plain_diag =
        CompilerDiagnostic::warning(WarningCode::UnsupportedTermDefinition, "No prefix title")
            .with_span(&SpanInfo {
                file: Some(edge_file.clone()),
                line: Some(0),
                column: None,
                byte_range: Some(std::ops::Range { start: 3, end: 1 }), // inverted range + non-boundary
            })
            .with_related(
                "no-file related",
                SpanInfo {
                    file: None,
                    line: None,
                    column: None,
                    byte_range: None,
                },
            );
    let msg_only_diag =
        CompilerDiagnostic::warning(WarningCode::UnsupportedTermDefinition, "Message-id only")
            .with_message_id("only-msg")
            .with_span(&SpanInfo {
                file: Some(edge_file.clone()),
                line: Some(1),
                column: Some(99), // past end of line
                byte_range: None,
            });
    let oob_diag =
        CompilerDiagnostic::warning(WarningCode::UnsupportedTermDefinition, "Out of bounds line")
            .with_span(&SpanInfo {
                file: Some(edge_file),
                line: Some(999),
                column: Some(1),
                byte_range: None,
            });
    let empty_file = tmp.path().join("empty.ftl");
    fs::write(&empty_file, "").unwrap();
    let empty_file_diag =
        CompilerDiagnostic::warning(WarningCode::UnsupportedTermDefinition, "Empty source file")
            .with_span(&SpanInfo {
                file: Some(empty_file.clone()),
                line: Some(1),
                column: Some(1),
                byte_range: None,
            })
            .with_related(
                "empty-file related",
                SpanInfo {
                    file: Some(empty_file),
                    line: None,
                    column: None,
                    byte_range: None,
                },
            );
    let mut edge_cache = HashMap::new();
    assert!(render_diagnostic(&plain_diag, None, &mut edge_cache, false).contains("No prefix"));
    assert!(render_diagnostic(&msg_only_diag, None, &mut edge_cache, false).contains("(only-msg)"));
    assert!(render_diagnostic(&oob_diag, None, &mut edge_cache, false).contains("Out of bounds"));
    assert!(render_diagnostic(&empty_file_diag, None, &mut edge_cache, false).contains("Empty"));

    let multi_report = BuildReport {
        project_name: "Multi".to_string(),
        source_locale: "en".to_string(),
        locales: vec![],
        catalog_diagnostics: vec![plain_diag, msg_only_diag, empty_file_diag],
        targets: vec![],
        status: polyglot_lib::ProjectStatusSummary::default(),
    };
    assert!(render_build_report(&multi_report, None, false).contains("(only-msg)"));

    let empty_report = BuildReport {
        project_name: "Empty".to_string(),
        source_locale: "en".to_string(),
        locales: vec![],
        catalog_diagnostics: vec![],
        targets: vec![],
        status: polyglot_lib::ProjectStatusSummary::default(),
    };
    let mut empty_buf = Vec::new();
    write_build_report(&mut empty_buf, &empty_report, None, false);
    assert!(empty_buf.is_empty());
}

#[tokio::test]
async fn cli_exit_code_watch_dispatch_deduplicate_and_workspace_archive() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("proj");
    fs::create_dir_all(&dir).unwrap();

    // Exercise init_tracing and run_from_iter (help, error and valid command)
    polyglot_cli::init_tracing();
    assert_eq!(
        polyglot_cli::run_from_iter(["polyglot", "--version"]).await,
        std::process::ExitCode::SUCCESS
    );
    assert_eq!(
        polyglot_cli::run_from_iter(["polyglot", "--not-a-flag"]).await,
        std::process::ExitCode::FAILURE
    );
    assert_eq!(
        polyglot_cli::run_from_iter(["polyglot", "init", dir.to_str().unwrap()]).await,
        std::process::ExitCode::SUCCESS
    );
    // Exercise default store resolution (db_path = None) via POLYGLOT_DATA_DIR
    run_cli(&["db", "status", "--config", dir.to_str().unwrap()], None)
        .await
        .assert_ok();

    // run_cli_to_exit_code: success (--force) and failure
    let cli_ok =
        Cli::try_parse_from(["polyglot", "init", dir.to_str().unwrap(), "--force"]).unwrap();
    assert!(!format!("{cli_ok:?}").is_empty());
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut ctx = CliContext::new(&mut out, &mut err);
    assert_eq!(
        polyglot_cli::run_cli_to_exit_code(cli_ok, &mut ctx).await,
        std::process::ExitCode::SUCCESS
    );

    // Exercise Debug impls on subcommand enums
    for sample in [
        &["polyglot", "db", "status"][..],
        &["polyglot", "glossary", "list"][..],
        &["polyglot", "archive", "export", "--output", "x.zip"][..],
    ] {
        let parsed = Cli::try_parse_from(sample).unwrap();
        assert!(!format!("{parsed:?}").is_empty());
    }
    assert!(!format!("{:?}", polyglot_cli::CliSourceFormat::IcuV2).is_empty());
    assert!(!format!("{:?}", polyglot_cli::CliDuplicateStrategy::Keep).is_empty());

    let cli_err = Cli::try_parse_from(["polyglot", "init", dir.to_str().unwrap()]).unwrap();
    assert_eq!(
        polyglot_cli::run_cli_to_exit_code(cli_err, &mut ctx).await,
        std::process::ExitCode::FAILURE
    );

    // Commands::Watch arm via timeout
    let watch_cli = Cli::try_parse_from([
        "polyglot",
        "watch",
        "--config",
        dir.to_str().unwrap(),
        "--target",
        "csv",
    ])
    .unwrap();
    let _ = tokio::time::timeout(
        Duration::from_millis(80),
        polyglot_cli::run_cli(watch_cli, &mut ctx),
    )
    .await;

    // Import with default CliDuplicateStrategy::Deduplicate
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures/codec/conflicts");
    let dedup_out = tmp.path().join("dedup");
    run_cli(
        &[
            "import",
            fixture.to_str().unwrap(),
            "--output",
            dedup_out.to_str().unwrap(),
            "--source-locale",
            "en",
        ],
        None,
    )
    .await
    .assert_ok();

    // Workspace archive export + import ("workspace" label branch)
    let ws = tmp.path().join("ws");
    let m1 = ws.join("m1");
    fs::create_dir_all(&m1).unwrap();
    run_cli(&["init", m1.to_str().unwrap(), "--name", "M1"], None)
        .await
        .assert_ok();
    fs::write(
        ws.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"WS\"\nmembers = [\"m1\"]\n",
    )
    .unwrap();
    let ws_zip = tmp.path().join("ws.zip");
    run_cli(
        &[
            "archive",
            "export",
            "--config",
            ws.to_str().unwrap(),
            "--output",
            ws_zip.to_str().unwrap(),
        ],
        None,
    )
    .await
    .assert_ok();
    let ws_restored = tmp.path().join("ws-restored");
    let res = run_cli(
        &[
            "archive",
            "import",
            ws_zip.to_str().unwrap(),
            "--output",
            ws_restored.to_str().unwrap(),
        ],
        None,
    )
    .await;
    res.assert_ok();
    assert!(res.stdout.contains("(workspace)"));
}

#[test]
fn i18n_generated_fluent_and_all_format_labels() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config_path = manifest_dir.join("polyglot.toml");
    let (_, _, report) = polyglot_lib::compile_project(&config_path, None)
        .expect("polyglot-cli polyglot.toml must compile cleanly");
    assert_eq!(report.error_count(), 0);
    assert_eq!(report.warning_count(), 0);

    let strip_ts = |src: &str| -> String {
        const PREFIX: &str = "generated by polyglot on ";
        const SUFFIX: &str = ", auto-generated - DO NOT EDIT";
        if let Some(start) = src.find(PREFIX) {
            let ts_start = start + PREFIX.len();
            if let Some(rel_end) = src[ts_start..].find(SUFFIX) {
                let mut out = String::with_capacity(src.len());
                out.push_str(&src[..ts_start]);
                out.push_str("<RFC3339>");
                out.push_str(&src[ts_start + rel_end..]);
                return out;
            }
        }
        src.to_string()
    };

    let fluent_target = report
        .targets
        .iter()
        .find(|t| t.format == TargetFormat::Fluent)
        .expect("fluent target configured");
    assert_eq!(strip_ts(&fluent_target.files[0].content), strip_ts(EN_FTL));

    let keys_target = report
        .targets
        .iter()
        .find(|t| t.format == TargetFormat::RustKeys)
        .expect("rust_keys target configured");
    assert_eq!(
        strip_ts(&keys_target.files[0].content),
        strip_ts(GENERATED_KEYS_RS)
    );

    assert_eq!(count(keys::COUNT_TARGETS, 1), "1 target");
    assert_eq!(count(keys::COUNT_TARGETS, 7), "7 targets");
    assert_eq!(count(keys::COUNT_WARNINGS, 0), "0 warnings");
    assert_eq!(count(keys::COUNT_WARNINGS, 1), "1 warning");

    // Cover SourceFormat and TargetFormat label arms
    assert!(!source_format_label(SourceFormat::IcuV2).is_empty());
    let all_targets = [
        TargetFormat::Fluent,
        TargetFormat::RustKeys,
        TargetFormat::AppleXcstrings,
        TargetFormat::AppleStrings,
        TargetFormat::AppleXcloc,
        TargetFormat::ApplePlist,
        TargetFormat::AndroidXml,
        TargetFormat::FlutterArb,
        TargetFormat::Csv,
        TargetFormat::Tsv,
        TargetFormat::IcuV1,
        TargetFormat::IcuV2,
        TargetFormat::I18next,
        TargetFormat::NextIntl,
        TargetFormat::GettextPo,
        TargetFormat::GettextPot,
        TargetFormat::XliffV1,
        TargetFormat::XliffV2,
        TargetFormat::XliffV21,
        TargetFormat::XliffV22,
        TargetFormat::QtTsId,
        TargetFormat::QtTsContext,
        TargetFormat::WindowsResjson,
        TargetFormat::WindowsRc,
        TargetFormat::WixWxl,
        TargetFormat::WpfXaml,
        TargetFormat::DotnetResx,
        TargetFormat::WindowsResw,
        TargetFormat::MozillaDtd,
        TargetFormat::GoI18nJson,
        TargetFormat::GoI18nToml,
        TargetFormat::ComposeResources,
        TargetFormat::VueI18nJson,
        TargetFormat::VueI18nYaml,
        TargetFormat::JavaProperties,
        TargetFormat::Yaml,
        TargetFormat::RubyI18n,
        TargetFormat::PhpArray,
        TargetFormat::LaravelJson,
        TargetFormat::Toml,
        TargetFormat::ChromeJson,
        TargetFormat::ReactIntlJson,
        TargetFormat::AngularTranslateJson,
        TargetFormat::NetteNeon,
        TargetFormat::Documents,
    ];
    for tf_fmt in all_targets {
        assert!(!target_format_label(tf_fmt).is_empty());
    }
}
