//! Polyglot cli_tests.

use assert_cmd::Command;
use predicates::prelude::*;
use std::fs;
use tempfile::TempDir;

#[test]
fn cli_init_inspect_check_and_build_workflow() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();

    // 1. polyglot init
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["init", dir.to_str().unwrap(), "--name", "SampleApp"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized Polyglot project"));

    assert!(dir.join("polyglot.toml").exists());
    assert!(dir.join("locales/en/main.mf2").exists());
    assert!(dir.join("locales/es/main.mf2").exists());

    // 2. Second init without --force fails
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["init", dir.to_str().unwrap()])
        .assert()
        .failure();

    // 3. polyglot inspect
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["inspect", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Project: SampleApp"))
        .stdout(predicate::str::contains("ICU MessageFormat v2"))
        .stdout(
            predicate::str::contains("apple_xcstrings")
                .or(predicate::str::contains("Apple String Catalog")),
        );

    // 4. polyglot check (dry run; does not create build/)
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stderr(predicate::str::contains("warning[W007]"));
    assert!(!dir.join("build").exists());

    // 5. polyglot build --strict fails due to target compatibility warnings
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["build", "--config", dir.to_str().unwrap(), "--strict"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("strict mode"));

    // 6. polyglot build writes all 7 targets (including fluent from .mf2)
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["build", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Built 7 targets"));

    // 7. polyglot --help renders descriptions sourced from generated Fluent bundle
    Command::cargo_bin("polyglot")
        .unwrap()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Localization compiler for ICU MessageFormat v2 & Fluent",
        ))
        .stdout(predicate::str::contains(
            "Scaffold a new polyglot.toml and starter localization files",
        ));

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

#[test]
fn cli_init_fluent_and_strict_term_warning() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["init", dir.to_str().unwrap(), "--source-format", "fluent"])
        .assert()
        .success();

    assert!(dir.join("locales/en/main.ftl").exists());

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stderr(predicate::str::contains("warning[W001]"));

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["build", "--config", dir.to_str().unwrap(), "--strict"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("strict mode"));
}

#[test]
fn cli_import_mixed_codec_fixture_to_mf2_and_fluent() {
    let fixture = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/codec/mixed")
        .canonicalize()
        .unwrap();

    // Default output format: ICU MF2
    let mf2_dest = TempDir::new().unwrap();
    Command::cargo_bin("polyglot")
        .unwrap()
        .args([
            "import",
            fixture.to_str().unwrap(),
            "--output",
            mf2_dest.path().to_str().unwrap(),
            "--name",
            "ImportedMixed",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Imported"));

    assert!(mf2_dest.path().join("polyglot.toml").exists());
    assert!(mf2_dest.path().join("locales/en/strings.mf2").exists());
    assert!(mf2_dest.path().join("locales/fr/strings.mf2").exists());
    assert!(mf2_dest.path().join("locales/en/localizable.mf2").exists());
    assert!(mf2_dest.path().join("locales/en/app.mf2").exists());
    assert!(mf2_dest.path().join("locales/en/messages.mf2").exists());

    // Verify imported project passes `polyglot check`
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", mf2_dest.path().to_str().unwrap()])
        .assert()
        .success();

    // Fluent output format
    let ftl_dest = TempDir::new().unwrap();
    Command::cargo_bin("polyglot")
        .unwrap()
        .args([
            "import",
            fixture.to_str().unwrap(),
            "--output",
            ftl_dest.path().to_str().unwrap(),
            "--source-format",
            "fluent",
        ])
        .assert()
        .success();

    assert!(ftl_dest.path().join("locales/en/strings.ftl").exists());
    assert!(ftl_dest.path().join("locales/fr/strings.ftl").exists());
}

#[test]
fn cli_build_fails_on_fluent_syntax_error() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["init", dir.to_str().unwrap(), "--source-format", "fluent"])
        .assert()
        .success();

    fs::write(
        dir.join("locales/en/main.ftl"),
        "broken-entry = { $unclosed\n",
    )
    .unwrap();

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", dir.to_str().unwrap()])
        .assert()
        .failure()
        .stderr(predicate::str::contains("error[E001]"));
}

#[test]
fn cli_build_waits_for_held_project_lock_and_completes_on_release() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["init", dir.to_str().unwrap()])
        .assert()
        .success();

    // Hold the cross-process project build lock in the test process before spawning `polyglot build`.
    let lock = polyglot_lib::ProjectBuildLock::try_acquire(dir)
        .unwrap()
        .expect("test process should acquire initial lock");

    let bin = assert_cmd::cargo::cargo_bin("polyglot");
    let mut child = std::process::Command::new(bin)
        .args(["build", "--config", dir.to_str().unwrap()])
        .env("LANG", "en_US.UTF-8")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn polyglot build");

    // Child should still be blocked waiting on the kernel file lock after 150ms.
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(
        child.try_wait().unwrap().is_none(),
        "child build process must block while parent holds ProjectBuildLock"
    );

    // Release the lock; child should proceed and exit cleanly.
    drop(lock);
    let output = child
        .wait_with_output()
        .expect("child process should finish");
    assert!(
        output.status.success(),
        "child build failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Waiting for build lock"),
        "expected waiting message on stderr, got: {stderr:?}"
    );
}

#[test]
fn cli_db_init_status_history_and_materialize_workflow() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("proj");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    // 1. Scaffold a sample project
    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["init", dir.to_str().unwrap(), "--name", "DbApp"])
        .assert()
        .success();

    // 2. polyglot db init
    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "init", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Initialized database for \"DbApp\"",
        ));

    assert!(data_dir.join("polyglot.db").exists());

    // 3. polyglot db status
    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "status", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Project:  DbApp"));

    // 4. polyglot db history
    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "history", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("disk-sync"));

    // 5. Delete on-disk source file and materialize from DB
    let en_file = dir.join("locales/en/main.mf2");
    fs::remove_file(&en_file).unwrap();
    assert!(!en_file.exists());

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "materialize", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Materialized"));

    assert!(en_file.exists());
}

#[test]
fn cli_db_supports_workspace_manifest() {
    let tmp = TempDir::new().unwrap();
    let ws_dir = tmp.path().join("ws");
    let app_dir = ws_dir.join("app");
    let web_dir = ws_dir.join("web");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&web_dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["init", app_dir.to_str().unwrap(), "--name", "AppMember"])
        .assert()
        .success();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["init", web_dir.to_str().unwrap(), "--name", "WebMember"])
        .assert()
        .success();

    fs::write(
        ws_dir.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Demo Workspace\"\nmembers = [\"app\", \"web\"]\n",
    )
    .unwrap();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "status", "--config", ws_dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Workspace: Demo Workspace"))
        .stdout(predicate::str::contains("Project:  AppMember"))
        .stdout(predicate::str::contains("Project:  WebMember"));
}

#[test]
fn cli_glossary_import_list_and_export_workflow() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("proj");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["init", dir.to_str().unwrap(), "--name", "GlossaryCliApp"])
        .assert()
        .success();

    let csv_in = tmp.path().join("brands.csv");
    fs::write(
        &csv_in,
        "term,definition\nPolyglot,Brand name\nCLI,Command line\n",
    )
    .unwrap();

    let import_out = Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args([
            "glossary",
            "import",
            csv_in.to_str().unwrap(),
            "--config",
            dir.to_str().unwrap(),
            "--kind",
            "protected",
            "--name",
            "Brand Terms",
        ])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let import_str = String::from_utf8_lossy(&import_out);
    assert!(
        import_str
            .contains("Imported glossary \"Brand Terms\" [protected] (project) with 2 term(s)")
    );
    let glossary_id = import_str
        .split("id=")
        .nth(1)
        .unwrap()
        .trim()
        .trim_end_matches(')');

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["glossary", "list", "--config", dir.to_str().unwrap()])
        .assert()
        .success()
        .stdout(predicate::str::contains("Brand Terms [protected]"));

    let tbx_out = tmp.path().join("exported.tbx");
    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args([
            "glossary",
            "export",
            glossary_id,
            "--output",
            tbx_out.to_str().unwrap(),
        ])
        .assert()
        .success();
    let tbx_text = fs::read_to_string(&tbx_out).unwrap();
    assert!(tbx_text.contains("<tbx"));
    assert!(tbx_text.contains("Polyglot"));
}

#[test]
fn cli_all_commands_support_workspace_manifest() {
    let tmp = TempDir::new().unwrap();
    let ws_dir = tmp.path().join("ws");
    let app_dir = ws_dir.join("app");
    let web_dir = ws_dir.join("web");
    let data_dir = tmp.path().join("data");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&web_dir).unwrap();
    fs::create_dir_all(&data_dir).unwrap();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["init", app_dir.to_str().unwrap(), "--name", "AppMember"])
        .assert()
        .success();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["init", web_dir.to_str().unwrap(), "--name", "WebMember"])
        .assert()
        .success();

    fs::write(
        ws_dir.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"All Commands Workspace\"\nmembers = [\"app\", \"web\"]\n",
    )
    .unwrap();

    let ws_arg = ws_dir.to_str().unwrap();

    // 1. build, check, inspect
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["build", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Workspace: All Commands Workspace",
        ));

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Workspace: All Commands Workspace",
        ));

    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["inspect", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Workspace: All Commands Workspace",
        ))
        .stdout(predicate::str::contains("AppMember"))
        .stdout(predicate::str::contains("WebMember"));

    // 2. db init, status, history, materialize
    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "init", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains("AppMember"))
        .stdout(predicate::str::contains("WebMember"));

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "history", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains("Project: AppMember"))
        .stdout(predicate::str::contains("Project: WebMember"));

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["db", "materialize", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains("AppMember"))
        .stdout(predicate::str::contains("WebMember"));

    // 3. glossary import & list
    let csv_in = tmp.path().join("ws_terms.csv");
    fs::write(&csv_in, "term,definition\nPolyglot,Brand name\n").unwrap();

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args([
            "glossary",
            "import",
            csv_in.to_str().unwrap(),
            "--config",
            ws_arg,
            "--kind",
            "protected",
            "--name",
            "Workspace Brand",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Imported glossary \"Workspace Brand\" [protected] (workspace)",
        ));

    Command::cargo_bin("polyglot")
        .unwrap()
        .env("POLYGLOT_DATA_DIR", &data_dir)
        .args(["glossary", "list", "--config", ws_arg])
        .assert()
        .success()
        .stdout(predicate::str::contains("Workspace Brand [protected]"));

    // 4. watch: starts cleanly, performs initial build, and rebuilds on member file change
    let bin = assert_cmd::cargo::cargo_bin("polyglot");
    let mut child = std::process::Command::new(bin)
        .args(["watch", "--config", ws_arg])
        .env("LANG", "en_US.UTF-8")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn polyglot watch");

    // Allow watch to start and run the initial build.
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "polyglot watch should stay running for a workspace manifest"
    );

    // Trigger a change in a member's source file and verify watch stays healthy and rebuilds.
    let app_en = app_dir.join("locales/en/main.mf2");
    let mut content = fs::read_to_string(&app_en).unwrap();
    content.push_str("\nwatch-probe = Rebuilt!\n");
    fs::write(&app_en, content).unwrap();

    std::thread::sleep(std::time::Duration::from_millis(600));
    let _ = child.kill();
    let output = child
        .wait_with_output()
        .expect("collect polyglot watch output");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.contains("Workspace: All Commands Workspace"),
        "expected workspace banner in watch stdout, got stdout={stdout:?}, stderr={stderr:?}"
    );
    assert!(
        stdout.contains("Change detected, rebuilding..."),
        "expected rebuild after member file change, got stdout={stdout:?}, stderr={stderr:?}"
    );
}

#[test]
fn cli_renders_pretty_snippets_for_compiler_errors_and_warnings_fixtures() {
    let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");

    // 1. compiler-errors fixture renders Unicode snippets, secondary spans and help lines.
    let errors_cfg = repo_root.join("fixtures/compiler-errors/polyglot.toml");
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", errors_cfg.to_str().unwrap()])
        .env("NO_COLOR", "1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("error[E001]"))
        .stderr(predicate::str::contains("error[E002]"))
        .stderr(predicate::str::contains("error[W017]"))
        .stderr(predicate::str::contains("first defined here"))
        .stderr(predicate::str::contains("duplicate key defined here"))
        .stderr(predicate::str::contains("locales/en/extra.mf2"))
        .stderr(predicate::str::contains("help:"));

    // 2. compiler-warnings fixture succeeds in normal mode and renders rich warnings.
    let warnings_cfg = repo_root.join("fixtures/compiler-warnings/polyglot.toml");
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", warnings_cfg.to_str().unwrap()])
        .env("NO_COLOR", "1")
        .assert()
        .success()
        .stderr(predicate::str::contains("warning[W001]"))
        .stderr(predicate::str::contains("warning[W013]"))
        .stderr(predicate::str::contains("warning[W014]"))
        .stderr(predicate::str::contains(
            "defined in source locale 'en' here",
        ))
        .stderr(predicate::str::contains("conflicts with"));

    // 3. Invalid polyglot.toml renders an E000 snippet pointing at the offending TOML token.
    let tmp = tempfile::tempdir().unwrap();
    let bad_cfg = tmp.path().join("polyglot.toml");
    fs::write(&bad_cfg, "version = 1\n\n[[targets]]\nid = \"bad\"\n").unwrap();
    Command::cargo_bin("polyglot")
        .unwrap()
        .args(["check", "--config", bad_cfg.to_str().unwrap()])
        .env("NO_COLOR", "1")
        .assert()
        .failure()
        .stderr(predicate::str::contains("error[E000]"))
        .stderr(predicate::str::contains("[[targets]]"));
}

#[test]
fn cli_archive_export_and_import_workflow() {
    let tmp = tempfile::tempdir().unwrap();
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
    Command::cargo_bin("polyglot")
        .unwrap()
        .args([
            "archive",
            "export",
            "--config",
            proj.to_str().unwrap(),
            "--output",
            archive_zip.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Exported 3 file(s) across 1 project(s)",
        ));

    let imported = tmp.path().join("restored");
    Command::cargo_bin("polyglot")
        .unwrap()
        .args([
            "archive",
            "import",
            archive_zip.to_str().unwrap(),
            "--output",
            imported.to_str().unwrap(),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Imported 3 file(s) (project)"));

    assert!(imported.join("polyglot.toml").is_file());
    assert!(imported.join("locales/en/app.mf2").is_file());
    assert!(imported.join("locales/en/readme.md").is_file());
    assert!(!imported.join("build").exists());

    // Refuses without --force on non-empty destination, succeeds with --force.
    Command::cargo_bin("polyglot")
        .unwrap()
        .args([
            "archive",
            "import",
            archive_zip.to_str().unwrap(),
            "--output",
            imported.to_str().unwrap(),
        ])
        .assert()
        .failure()
        .stderr(predicate::str::contains("not empty"));

    Command::cargo_bin("polyglot")
        .unwrap()
        .args([
            "archive",
            "import",
            archive_zip.to_str().unwrap(),
            "--output",
            imported.to_str().unwrap(),
            "--force",
        ])
        .assert()
        .success();
}
