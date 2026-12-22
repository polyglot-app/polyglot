//! Integration tests for source-only ZIP archive export and import in `polyglot-lib`.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use polyglot_lib::{
    ArchiveProgress, collect_archive_entries, export_archive, import_archive_from_bytes,
    import_archive_from_path,
};
use std::fs;
use std::io::Write as _;
use zip::write::SimpleFileOptions;

fn write_sample_project(root: &std::path::Path, name: &str, output_inside_source: bool) {
    let en_dir = root.join("locales/en");
    let fr_dir = root.join("locales/fr");
    let gloss_dir = root.join("glossaries");
    fs::create_dir_all(&en_dir).unwrap();
    fs::create_dir_all(&fr_dir).unwrap();
    fs::create_dir_all(&gloss_dir).unwrap();

    let output_dir = if output_inside_source {
        "locales/en/generated"
    } else {
        "build/web"
    };
    let abs_out = root.join(output_dir);
    fs::create_dir_all(&abs_out).unwrap();
    fs::write(abs_out.join("compiled.json"), r#"{"hello":"Hello"}"#).unwrap();
    fs::write(abs_out.join("generated.md"), "# Should never be archived\n").unwrap();

    fs::write(
        root.join("polyglot.toml"),
        format!(
            r#"version = 1

[project]
name = "{name}"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
source_format = "icu_v2"

[[targets]]
id = "web"
format = "i18next"
output = "{output_dir}"
"#
        ),
    )
    .unwrap();
    fs::write(en_dir.join("ui.mf2"), "hello = Hello\n").unwrap();
    fs::write(fr_dir.join("ui.mf2"), "hello = Bonjour\n").unwrap();
    fs::write(en_dir.join("guide.md"), "# Guide\n").unwrap();
    fs::write(fr_dir.join("guide.md"), "# Guide FR\n").unwrap();
    fs::write(gloss_dir.join("brand.json"), r#"{"name":"Brand"}"#).unwrap();
    fs::write(gloss_dir.join("ignore.txt"), "not json").unwrap();
    fs::write(root.join("README.md"), "unrelated root file").unwrap();
}

#[test]
fn single_project_export_import_roundtrip_excludes_target_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("proj");
    write_sample_project(&proj, "Demo", true);

    let (entries, proj_count) = collect_archive_entries(&proj).unwrap();
    assert_eq!(proj_count, 1);
    let paths: Vec<&str> = entries.iter().map(|(p, _)| p.as_str()).collect();
    assert!(paths.contains(&"polyglot.toml"));
    assert!(paths.contains(&"locales/en/ui.mf2"));
    assert!(paths.contains(&"locales/fr/ui.mf2"));
    assert!(paths.contains(&"locales/en/guide.md"));
    assert!(paths.contains(&"locales/fr/guide.md"));
    assert!(paths.contains(&"glossaries/brand.json"));
    assert!(!paths.iter().any(|p| p.contains("generated")));
    assert!(!paths.iter().any(|p| p.contains("compiled.json")));
    assert!(!paths.contains(&"glossaries/ignore.txt"));
    assert!(!paths.contains(&"README.md"));

    let zip_path = tmp.path().join("out/demo.zip");
    let mut progress_events: Vec<ArchiveProgress> = Vec::new();
    let report = export_archive(&proj, &zip_path, |p| progress_events.push(p)).unwrap();
    assert_eq!(report.files_exported, entries.len());
    assert_eq!(report.projects_included, 1);
    assert!(report.bytes_written > 0);
    assert_eq!(progress_events.last().unwrap().current, entries.len());

    let import_dest = tmp.path().join("imported");
    let import_report = import_archive_from_path(&zip_path, &import_dest, false, |_| {}).unwrap();
    assert!(!import_report.is_workspace);
    assert_eq!(import_report.files_extracted, entries.len());
    assert_eq!(
        import_report.manifest_path,
        import_dest.join("polyglot.toml")
    );
    assert!(import_dest.join("locales/en/ui.mf2").is_file());
    assert!(import_dest.join("locales/fr/guide.md").is_file());
    assert!(import_dest.join("glossaries/brand.json").is_file());
    assert!(!import_dest.join("locales/en/generated").exists());

    // Refuses to overwrite non-empty directory unless overwrite = true.
    let err = import_archive_from_path(&zip_path, &import_dest, false, |_| {}).unwrap_err();
    assert!(err.to_string().contains("not empty"));

    let overwrite_report = import_archive_from_path(&zip_path, &import_dest, true, |_| {}).unwrap();
    assert_eq!(overwrite_report.files_extracted, entries.len());
}

#[test]
fn workspace_export_and_bytes_import_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let member_a = ws.join("apps/web");
    let member_b = ws.join("apps/cli");
    write_sample_project(&member_a, "Web", false);
    write_sample_project(&member_b, "Cli", false);
    fs::create_dir_all(ws.join("glossaries")).unwrap();
    fs::write(ws.join("glossaries/ws.json"), r#"{"name":"Workspace"}"#).unwrap();
    fs::write(
        ws.join("polyglot.toml"),
        r#"version = 1

[workspace]
name = "MyWorkspace"
members = ["apps/web", "apps/cli"]
"#,
    )
    .unwrap();

    let zip_path = tmp.path().join("ws.zip");
    let export_report = export_archive(&ws.join("polyglot.toml"), &zip_path, |_| {}).unwrap();
    assert_eq!(export_report.projects_included, 2);

    let bytes = fs::read(&zip_path).unwrap();
    let dest = tmp.path().join("ws-restored");
    let import_report = import_archive_from_bytes(&bytes, &dest, false, |_| {}).unwrap();
    assert!(import_report.is_workspace);
    assert!(dest.join("polyglot.toml").is_file());
    assert!(dest.join("glossaries/ws.json").is_file());
    assert!(dest.join("apps/web/locales/en/ui.mf2").is_file());
    assert!(dest.join("apps/cli/locales/fr/guide.md").is_file());
    assert!(!dest.join("apps/web/build").exists());
    assert!(!dest.join("apps/cli/build").exists());
}

#[test]
fn import_rejects_path_traversal_and_missing_manifest() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Zip Slip archive
    let mut bad_buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut bad_buf);
        zip.start_file("../escape.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"evil").unwrap();
        zip.finish().unwrap();
    }
    let err = import_archive_from_bytes(bad_buf.get_ref(), &tmp.path().join("out1"), false, |_| {})
        .unwrap_err();
    assert!(err.to_string().contains("unsafe path"));

    // 2. Archive missing root polyglot.toml
    let mut no_manifest_buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut no_manifest_buf);
        zip.start_file("locales/en/app.mf2", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"hello = Hello\n").unwrap();
        zip.finish().unwrap();
    }
    let err = import_archive_from_bytes(
        no_manifest_buf.get_ref(),
        &tmp.path().join("out2"),
        false,
        |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("polyglot.toml"));

    // 3. Invalid zip bytes
    let err = import_archive_from_bytes(b"not a zip", &tmp.path().join("out3"), false, |_| {})
        .unwrap_err();
    assert!(err.to_string().contains("invalid zip archive"));

    // 4. Missing archive path
    assert!(
        import_archive_from_path(
            &tmp.path().join("missing.zip"),
            &tmp.path().join("out4"),
            false,
            |_| {}
        )
        .is_err()
    );
}

#[test]
fn export_and_import_cover_edge_cases_and_directory_entries() {
    let tmp = tempfile::tempdir().unwrap();

    // Project with no targets and no glossaries dir
    let minimal = tmp.path().join("minimal");
    fs::create_dir_all(minimal.join("locales/en")).unwrap();
    fs::write(
        minimal.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"Minimal\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\nsource_format = \"icu_v2\"\n",
    )
    .unwrap();
    fs::write(minimal.join("locales/en/app.mf2"), "ok = OK\n").unwrap();

    let zip_path = tmp.path().join("minimal.zip");
    // Export twice to exercise overwriting an existing output zip
    export_archive(&minimal, &zip_path, |_| {}).unwrap();
    let report = export_archive(&minimal, &zip_path, |_| {}).unwrap();
    assert_eq!(report.files_exported, 2);

    // Import into an existing empty directory (overwrite = false is allowed)
    let empty_dest = tmp.path().join("empty-dest");
    fs::create_dir_all(&empty_dest).unwrap();
    let res = import_archive_from_path(&zip_path, &empty_dest, false, |_| {}).unwrap();
    assert_eq!(res.files_extracted, 2);

    // Pre-populate stale staging dir and a regular file at dest, then overwrite = true
    let file_dest = tmp.path().join("file-dest");
    fs::write(&file_dest, b"old file").unwrap();
    let stale_staging = tmp
        .path()
        .join(format!(".polyglot-archive-staging-{}", std::process::id()));
    fs::create_dir_all(&stale_staging).unwrap();
    // Without overwrite, a file at dest is rejected as non-empty
    assert!(import_archive_from_path(&zip_path, &file_dest, false, |_| {}).is_err());
    // With overwrite, the file is replaced cleanly
    let res = import_archive_from_path(&zip_path, &file_dest, true, |_| {}).unwrap();
    assert!(res.manifest_path.is_file());

    // Zip with explicit directory entries
    let mut dir_zip = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut dir_zip);
        zip.add_directory("locales/en/", SimpleFileOptions::default())
            .unwrap();
        zip.start_file("locales/en/app.mf2", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"hi = Hi\n").unwrap();
        zip.start_file("polyglot.toml", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(
            b"version = 1\n\n[project]\nname = \"DirZip\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\nsource_format = \"icu_v2\"\n",
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let dir_dest = tmp.path().join("dir-dest");
    let res = import_archive_from_bytes(dir_zip.get_ref(), &dir_dest, false, |_| {}).unwrap();
    assert_eq!(res.files_extracted, 3);
    assert!(dir_dest.join("locales/en/app.mf2").is_file());

    // Exercise Debug, Clone, PartialEq on report/progress types
    assert_eq!(report.clone(), report);
    assert!(!format!("{report:?}").is_empty());
    assert_eq!(res.clone(), res);
    assert!(!format!("{res:?}").is_empty());
    let prog = ArchiveProgress {
        current: 1,
        total: 2,
        current_path: Some("polyglot.toml".to_string()),
    };
    assert_eq!(prog.clone(), prog);
    assert!(!format!("{prog:?}").is_empty());

    // Absolute target output & absolute glossaries_dir inside project
    let abs_proj = tmp.path().join("abs-proj");
    let abs_out = abs_proj.join("locales/en/abs-out");
    let abs_gloss = abs_proj.join("glossaries");
    fs::create_dir_all(&abs_out).unwrap();
    fs::create_dir_all(&abs_gloss).unwrap();
    fs::write(abs_proj.join("locales/en/app.mf2"), "hi = Hi\n").unwrap();
    fs::write(abs_out.join("ignored.md"), "# ignored\n").unwrap();
    fs::write(abs_gloss.join("g.json"), "{}").unwrap();
    let abs_out_toml = abs_out.to_string_lossy().replace('\\', "/");
    let abs_gloss_toml = abs_gloss.to_string_lossy().replace('\\', "/");
    fs::write(
        abs_proj.join("polyglot.toml"),
        format!(
            "version = 1\n\n[project]\nname = \"Abs\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\nsource_format = \"icu_v2\"\nglossaries_dir = \"{abs_gloss_toml}\"\n\n[[targets]]\nid = \"web\"\nformat = \"i18next\"\noutput = \"{abs_out_toml}\"\n"
        ),
    )
    .unwrap();
    let (abs_entries, _) = collect_archive_entries(&abs_proj).unwrap();
    let abs_paths: Vec<&str> = abs_entries.iter().map(|(p, _)| p.as_str()).collect();
    assert!(abs_paths.contains(&"glossaries/g.json"));
    assert!(!abs_paths.iter().any(|p| p.contains("abs-out")));

    // Invalid export output path (e.g. root / cannot create staging file) & root dest import
    let bad_parent = tmp.path().join("file-blocker");
    fs::write(&bad_parent, b"blocker").unwrap();
    assert!(export_archive(&minimal, &bad_parent.join("out.zip"), |_| {}).is_err());
    assert!(
        import_archive_from_bytes(dir_zip.get_ref(), std::path::Path::new("/"), true, |_| {})
            .is_err()
    );
}
