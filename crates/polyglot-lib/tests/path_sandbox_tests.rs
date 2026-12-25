//! Rigorous unit and integration tests for `polyglot_lib::PathSandbox` and storage/compiler
//! path containment guarantees.

use polyglot_lib::{
    EntryUpsert, PathSandbox, PolyglotConfig, SandboxMode, SourceFormat, TranslationOrigin,
    TranslationStore, discover_plain_text_files, discover_source_files, scaffold_sample_project,
    validate_locale_segment, validate_relative_path,
};
use std::path::Path;
use tempfile::TempDir;

#[test]
fn validate_relative_path_rejects_traversal_absolute_nul_and_prefixes() {
    let invalid_cases = [
        "",
        "   ",
        ".",
        "./",
        "..",
        "../secret.mf2",
        "locales/../../secret.mf2",
        "locales\\..\\..\\secret.mf2",
        "/etc/passwd",
        "\\Windows\\System32\\drivers\\etc\\hosts",
        "C:\\Users\\victim\\secret.mf2",
        "C:/Users/victim/secret.mf2",
        "C:secret.mf2",
        "locales/en/app\0.mf2",
    ];
    for raw in invalid_cases {
        assert!(
            validate_relative_path(raw).is_err(),
            "expected validate_relative_path to reject '{raw}'"
        );
    }

    assert_eq!(
        validate_relative_path("locales/en/app.mf2").ok(),
        Some(Path::new("locales/en/app.mf2").to_path_buf())
    );
    assert_eq!(
        validate_relative_path("./locales/en/app.mf2").ok(),
        Some(Path::new("locales/en/app.mf2").to_path_buf())
    );
}

#[test]
fn validate_locale_segment_rejects_path_injection() {
    let invalid = [
        "",
        ".",
        "..",
        "../outside",
        "en/../../etc",
        "en\\..\\outside",
        "/tmp",
        "C:en",
        "en\0fr",
        "not a locale!",
    ];
    for raw in invalid {
        assert!(
            validate_locale_segment(raw).is_err(),
            "expected validate_locale_segment to reject '{raw}'"
        );
    }

    assert!(validate_locale_segment("en").is_ok());
    assert!(validate_locale_segment("es-MX").is_ok());
    assert!(validate_locale_segment("zh-Hans").is_ok());
}

#[test]
fn validate_config_paths_rejects_out_of_project_dirs_and_targets() {
    let tmp = TempDir::new().unwrap_or_else(|e| panic!("tempdir: {e}"));
    let cfg_path = scaffold_sample_project(tmp.path(), Some("demo"), SourceFormat::IcuV2, true)
        .unwrap_or_else(|e| panic!("scaffold: {e}"));
    let sandbox = PathSandbox::new(tmp.path()).unwrap_or_else(|e| panic!("sandbox: {e}"));
    let base_cfg = PolyglotConfig::load(&cfg_path).unwrap_or_else(|e| panic!("load: {e}"));

    assert!(sandbox.validate_config_paths(&base_cfg).is_ok());

    let mut bad_source = base_cfg.clone();
    bad_source.project.source_dir = "../outside".into();
    assert!(sandbox.validate_config_paths(&bad_source).is_err());

    let mut bad_glossary = base_cfg.clone();
    bad_glossary.project.glossaries_dir = Some("/tmp/outside-glossaries".into());
    assert!(sandbox.validate_config_paths(&bad_glossary).is_err());

    let mut bad_target = base_cfg.clone();
    bad_target.targets[0].output = "../../outside/strings.xcstrings".into();
    assert!(sandbox.validate_config_paths(&bad_target).is_err());
}

#[cfg(unix)]
#[test]
fn path_sandbox_blocks_dangling_and_escaping_symlinks() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap_or_else(|e| panic!("root: {e}"));
    let outside = TempDir::new().unwrap_or_else(|e| panic!("outside: {e}"));

    let locales_en = root.path().join("locales/en");
    std::fs::create_dir_all(&locales_en).unwrap_or_else(|e| panic!("mkdir: {e}"));

    // 1. Existing file outside root linked inside root
    let outside_existing = outside.path().join("secret.mf2");
    std::fs::write(&outside_existing, "secret = top-secret\n")
        .unwrap_or_else(|e| panic!("write: {e}"));
    let link_existing = locales_en.join("escape.mf2");
    symlink(&outside_existing, &link_existing).unwrap_or_else(|e| panic!("symlink: {e}"));

    // 2. Dangling symlink pointing to non-existent file outside root
    let outside_nonexistent = outside.path().join("created-by-dangling.mf2");
    let link_dangling = locales_en.join("dangling.mf2");
    symlink(&outside_nonexistent, &link_dangling).unwrap_or_else(|e| panic!("symlink: {e}"));

    // 3. Symlinked directory pointing outside root
    let link_dir = root.path().join("locales/fr");
    symlink(outside.path(), &link_dir).unwrap_or_else(|e| panic!("symlink dir: {e}"));

    // 4. Internal symlink inside root (allowed for Read, blocked for Write)
    let internal_target = locales_en.join("real.mf2");
    std::fs::write(&internal_target, "hi = Hello\n").unwrap_or_else(|e| panic!("write: {e}"));
    let internal_link = locales_en.join("alias.mf2");
    symlink(&internal_target, &internal_link).unwrap_or_else(|e| panic!("symlink: {e}"));

    let sandbox = PathSandbox::new(root.path()).unwrap_or_else(|e| panic!("sandbox: {e}"));

    assert!(sandbox.resolve_read("locales/en/escape.mf2").is_err());
    assert!(sandbox.resolve_write("locales/en/escape.mf2").is_err());

    assert!(sandbox.resolve_read("locales/en/dangling.mf2").is_err());
    assert!(sandbox.resolve_write("locales/en/dangling.mf2").is_err());

    assert!(sandbox.resolve_read("locales/fr/secret.mf2").is_err());
    assert!(sandbox.resolve_write("locales/fr/new.mf2").is_err());

    // Internal symlink: readable inside root, but write refuses symlinks unconditionally
    assert!(sandbox.resolve_read("locales/en/alias.mf2").is_ok());
    assert!(sandbox.resolve_write("locales/en/alias.mf2").is_err());

    // Direct absolute path outside root
    assert!(
        sandbox
            .ensure_within_root(&outside_existing, SandboxMode::Read)
            .is_err()
    );
    assert!(
        sandbox
            .ensure_within_root(&outside_nonexistent, SandboxMode::Write)
            .is_err()
    );

    // Non-existent root fails PathSandbox::new; canonical_root returns canonicalized path
    assert!(PathSandbox::new(&root.path().join("does-not-exist")).is_err());
    assert!(sandbox.canonical_root().is_absolute());
    // Relative path with CurDir + nested non-existent directory for write succeeds
    assert!(
        sandbox
            .ensure_within_root(Path::new("./locales/es/sub/new.mf2"), SandboxMode::Write)
            .is_ok()
    );
    // Relative path with ParentDir or NUL fails ensure_within_root
    assert!(
        sandbox
            .ensure_within_root(Path::new("../escape.mf2"), SandboxMode::Read)
            .is_err()
    );
    assert!(
        sandbox
            .ensure_within_root(Path::new("locales/en/bad\0.mf2"), SandboxMode::Read)
            .is_err()
    );
}

#[test]
fn storage_upsert_entries_and_documents_reject_path_escapes() {
    let root = TempDir::new().unwrap_or_else(|e| panic!("root: {e}"));
    let outside = TempDir::new().unwrap_or_else(|e| panic!("outside: {e}"));
    let db_dir = TempDir::new().unwrap_or_else(|e| panic!("db_dir: {e}"));

    let cfg_path = scaffold_sample_project(root.path(), Some("demo"), SourceFormat::IcuV2, true)
        .unwrap_or_else(|e| panic!("scaffold: {e}"));
    let config = PolyglotConfig::load(&cfg_path).unwrap_or_else(|e| panic!("load: {e}"));
    let mut store = TranslationStore::open_at(&db_dir.path().join("polyglot.db"))
        .unwrap_or_else(|e| panic!("open db: {e}"));
    store
        .sync_project_from_disk(root.path(), &config)
        .unwrap_or_else(|e| panic!("sync: {e}"));

    // 1. Malicious `entry.file` traversal and absolute path
    let abs_evil = outside.path().join("pwn.mf2").to_string_lossy().to_string();
    for bad_file in ["../../outside.mf2", abs_evil.as_str(), "evil.sh"] {
        let res = store.upsert_entries(
            root.path(),
            &config,
            "es",
            &[EntryUpsert {
                key: "hello".to_string(),
                body: "Hola".to_string(),
                attributes: Default::default(),
                comment: None,
                file: Some(bad_file.to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Ai,
            Some("test"),
            None,
        );
        assert!(
            res.is_err(),
            "upsert_entries should reject malicious file '{bad_file}'"
        );
    }

    // 2. Malicious `locale` in `upsert_document_and_materialize`
    let abs_dir = outside.path().to_string_lossy().to_string();
    for bad_locale in ["../../outside", abs_dir.as_str(), "es/../../outside"] {
        let res = store.upsert_document_and_materialize(
            root.path(),
            &config,
            bad_locale,
            "note.md",
            "pwned",
            TranslationOrigin::Ai,
        );
        assert!(
            res.is_err(),
            "upsert_document_and_materialize should reject locale '{bad_locale}'"
        );
    }

    assert!(!outside.path().join("pwn.mf2").exists());
    assert!(!outside.path().join("note.md").exists());
}

#[cfg(unix)]
#[test]
fn discover_files_skips_symlinks_escaping_project_root() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap_or_else(|e| panic!("root: {e}"));
    let outside = TempDir::new().unwrap_or_else(|e| panic!("outside: {e}"));

    let cfg_path = scaffold_sample_project(root.path(), Some("demo"), SourceFormat::IcuV2, true)
        .unwrap_or_else(|e| panic!("scaffold: {e}"));
    let config = PolyglotConfig::load(&cfg_path).unwrap_or_else(|e| panic!("load: {e}"));

    std::fs::write(outside.path().join("leak.mf2"), "k = v\n")
        .unwrap_or_else(|e| panic!("write: {e}"));
    std::fs::write(outside.path().join("leak.md"), "# secret\n")
        .unwrap_or_else(|e| panic!("write: {e}"));

    // Replace `locales/es` with a symlink pointing outside `root`
    let es_dir = root.path().join("locales/es");
    if es_dir.exists() {
        std::fs::remove_dir_all(&es_dir).unwrap_or_else(|e| panic!("rm: {e}"));
    }
    symlink(outside.path(), &es_dir).unwrap_or_else(|e| panic!("symlink: {e}"));

    let src = discover_source_files(root.path(), &config)
        .unwrap_or_else(|e| panic!("discover_source_files: {e}"));
    let es_src = src
        .iter()
        .find(|(loc, _)| loc.to_string() == "es")
        .map(|(_, files)| files.len())
        .unwrap_or(0);
    assert_eq!(
        es_src, 0,
        "symlinked out-of-root locale dir must be skipped"
    );

    let docs = discover_plain_text_files(root.path(), &config)
        .unwrap_or_else(|e| panic!("discover_plain_text_files: {e}"));
    let es_docs = docs
        .iter()
        .find(|(loc, _)| loc.to_string() == "es")
        .map(|(_, files)| files.len())
        .unwrap_or(0);
    assert_eq!(
        es_docs, 0,
        "symlinked out-of-root plain-text locale dir must be skipped"
    );
}
