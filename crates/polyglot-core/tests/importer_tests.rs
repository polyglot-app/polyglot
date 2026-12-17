#![allow(clippy::unwrap_used, clippy::expect_used)]

use polyglot_core::{
    ImportOptions, ImportSelection, SourceFormat, TargetFormat, compile_project, import_sources,
    scan_directory_for_imports, write_imported_project,
};
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn codec_fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/codec")
        .canonicalize()
        .expect("fixtures/codec directory must exist")
}

/// Maps every importable [`TargetFormat`] to its static on-disk fixture directory under
/// `fixtures/codec/<dir>/`.
const STATIC_FORMAT_FIXTURES: &[(TargetFormat, &str, bool)] = &[
    (TargetFormat::AppleXcstrings, "apple_xcstrings", true),
    (TargetFormat::AppleStrings, "apple_strings", true),
    (TargetFormat::AppleXcloc, "apple_xcloc", true),
    (TargetFormat::ApplePlist, "apple_plist", true),
    (TargetFormat::AndroidXml, "android_xml", true),
    (TargetFormat::ComposeResources, "compose_resources", true),
    (TargetFormat::FlutterArb, "flutter_arb", true),
    (TargetFormat::Fluent, "fluent", true),
    (TargetFormat::IcuV1, "icu_v1", false),
    (TargetFormat::IcuV2, "icu_v2", false),
    (TargetFormat::I18next, "i18next", false),
    (TargetFormat::NextIntl, "next_intl", false),
    (TargetFormat::GettextPo, "gettext_po", true),
    (TargetFormat::XliffV1, "xliff_v1", true),
    (TargetFormat::XliffV2, "xliff_v2", true),
    (TargetFormat::QtTsId, "qt_ts_id", true),
    (TargetFormat::QtTsContext, "qt_ts_context", true),
    (TargetFormat::WindowsResjson, "windows_resjson", true),
    (TargetFormat::WindowsRc, "windows_rc", true),
    (TargetFormat::WixWxl, "wix_wxl", true),
    (TargetFormat::WpfXaml, "wpf_xaml", true),
    (TargetFormat::MozillaDtd, "mozilla_dtd", true),
    (TargetFormat::GoI18nJson, "go_i18n_json", true),
    (TargetFormat::GoI18nToml, "go_i18n_toml", true),
    (TargetFormat::VueI18nJson, "vue_i18n_json", false),
    (TargetFormat::VueI18nYaml, "vue_i18n_yaml", true),
    (TargetFormat::JavaProperties, "java_properties", true),
    (TargetFormat::Csv, "csv", true),
    (TargetFormat::Tsv, "tsv", true),
];

#[test]
fn static_codec_fixtures_cover_all_importable_targets_and_import_to_mf2_and_fluent() {
    let importable: Vec<TargetFormat> = TargetFormat::ALL
        .iter()
        .copied()
        .filter(|f| f.is_importable())
        .collect();
    assert_eq!(importable.len(), STATIC_FORMAT_FIXTURES.len());
    assert!(!TargetFormat::RustKeys.is_importable());

    let root = codec_fixtures_root();

    for &(format, dir_name, expects_comment) in STATIC_FORMAT_FIXTURES {
        let fixture_dir = root.join(dir_name);
        assert!(
            fixture_dir.is_dir(),
            "missing static fixture directory {}",
            fixture_dir.display()
        );

        let scan = scan_directory_for_imports(&fixture_dir)
            .unwrap_or_else(|e| panic!("scan failed for {dir_name}: {e}"));
        assert!(
            !scan.files.is_empty(),
            "scanner found no files in {}",
            fixture_dir.display()
        );
        assert!(
            scan.files.iter().all(|f| f.format == format),
            "scanner format mismatch for {dir_name}: expected {format:?}, got {:?}",
            scan.files
                .iter()
                .map(|f| (&f.relative_path, f.format))
                .collect::<Vec<_>>()
        );

        let selections: Vec<ImportSelection> = scan
            .files
            .iter()
            .map(|f| ImportSelection {
                path: f.path.clone(),
                format: f.format,
                logical_stem: Some(f.logical_stem.clone()),
                locale_override: None,
            })
            .collect();

        for output_format in [SourceFormat::IcuV2, SourceFormat::Fluent] {
            let result = import_sources(&ImportOptions {
                project_name: format!("Fixture-{dir_name}"),
                source_locale: "en".to_string(),
                output_format,
                include_comments: true,
                add_imported_targets: true,
                selected_files: selections.clone(),
            })
            .unwrap_or_else(|e| {
                panic!("import_sources failed for {dir_name} -> {output_format:?}: {e}")
            });

            assert!(
                !result.files.is_empty(),
                "no source files emitted for {dir_name} -> {output_format:?}"
            );

            let total_msgs: usize = result
                .catalog
                .locales
                .values()
                .map(|r| r.messages.len())
                .sum();
            assert!(
                total_msgs >= 2,
                "expected at least 2 imported messages for {dir_name} (got {total_msgs})"
            );

            if expects_comment {
                let has_comment = result.catalog.locales.values().any(|r| {
                    r.messages
                        .values()
                        .any(|m| m.comment.as_deref().is_some_and(|c| c.contains("welcome")))
                });
                assert!(
                    has_comment,
                    "expected preserved translator comment in {dir_name} ({format:?})"
                );
            }

            let dest_project = tempdir().expect("create dest project");
            let cfg_path = write_imported_project(dest_project.path(), &result)
                .expect("write imported project");
            let (_, _, report) = compile_project(&cfg_path, None).unwrap_or_else(|e| {
                panic!("re-compile failed for {dir_name} -> {output_format:?}: {e}")
            });
            assert_eq!(
                report.error_count(),
                0,
                "re-compile errors for {dir_name} -> {output_format:?}: {:?}",
                report.all_diagnostics().collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn smart_scanner_and_importer_handle_mixed_codec_fixture() {
    let fixture_dir = codec_fixtures_root().join("mixed");

    let scan = scan_directory_for_imports(&fixture_dir).expect("scan mixed fixture");
    assert_eq!(scan.files.len(), 8, "expected 8 files in mixed fixture");
    assert_eq!(scan.suggested_source_locale.as_deref(), Some("en"));
    assert!(scan.candidate_locales.contains(&"en".to_string()));
    assert!(scan.candidate_locales.contains(&"fr".to_string()));

    let detected_formats: Vec<TargetFormat> = scan.files.iter().map(|f| f.format).collect();
    assert!(detected_formats.contains(&TargetFormat::AndroidXml));
    assert!(detected_formats.contains(&TargetFormat::AppleStrings));
    assert!(detected_formats.contains(&TargetFormat::FlutterArb));
    assert!(detected_formats.contains(&TargetFormat::VueI18nYaml));

    let selections: Vec<ImportSelection> = scan
        .files
        .iter()
        .map(|f| ImportSelection {
            path: f.path.clone(),
            format: f.format,
            logical_stem: Some(f.logical_stem.clone()),
            locale_override: None,
        })
        .collect();

    let result = import_sources(&ImportOptions {
        project_name: "MixedImport".to_string(),
        source_locale: "en".to_string(),
        output_format: SourceFormat::IcuV2,
        include_comments: true,
        add_imported_targets: true,
        selected_files: selections,
    })
    .expect("import mixed fixture");

    // Logical stems should be preserved (`strings`, `localizable`, `app`, `messages`).
    let rel_paths: Vec<String> = result
        .files
        .iter()
        .map(|f| f.relative_path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(rel_paths.contains(&"locales/en/strings.mf2".to_string()));
    assert!(rel_paths.contains(&"locales/fr/strings.mf2".to_string()));
    assert!(rel_paths.contains(&"locales/en/localizable.mf2".to_string()));
    assert!(rel_paths.contains(&"locales/en/app.mf2".to_string()));
    assert!(rel_paths.contains(&"locales/en/messages.mf2".to_string()));

    // Comments from every format should be preserved in the emitted MF2 files.
    let strings_en = result
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("locales/en/strings.mf2"))
        .expect("en/strings.mf2");
    assert!(
        strings_en
            .content
            .contains("# Greeting shown on the Android home screen")
    );

    let vue_en = result
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("locales/en/messages.mf2"))
        .expect("en/messages.mf2");
    assert!(vue_en.content.contains("# Primary home link"));

    // Written project must compile with zero errors.
    let dest = tempdir().expect("create mixed dest");
    let cfg_path = write_imported_project(dest.path(), &result).expect("write mixed project");
    let (_, _, report) = compile_project(&cfg_path, None).expect("compile mixed project");
    assert_eq!(
        report.error_count(),
        0,
        "mixed import compile errors: {:?}",
        report.all_diagnostics().collect::<Vec<_>>()
    );
}

#[test]
fn imports_java_properties_with_continuations_unicode_escapes_and_alt_syntax() {
    let dir = tempdir().expect("create java properties tmpdir");
    std::fs::write(
        dir.path().join("messages_en.properties"),
        concat!(
            "! Bang-style comment\n",
            "plugin.title: Polyglot\\u0020Plugin\n",
            "# Multi-line continuation\n",
            "plugin.desc = First part \\\n",
            "    and second part for {player}\n",
        ),
    )
    .expect("write messages_en.properties");

    let scan = scan_directory_for_imports(dir.path()).expect("scan java properties");
    assert_eq!(scan.files.len(), 1);
    assert_eq!(scan.files[0].format, TargetFormat::JavaProperties);
    assert_eq!(scan.suggested_source_locale.as_deref(), Some("en"));

    let opts = ImportOptions {
        project_name: "MinecraftPlugin".to_string(),
        source_locale: "en".to_string(),
        output_format: SourceFormat::IcuV2,
        include_comments: true,
        add_imported_targets: true,
        selected_files: vec![ImportSelection {
            path: scan.files[0].path.clone(),
            format: TargetFormat::JavaProperties,
            logical_stem: Some(scan.files[0].logical_stem.clone()),
            locale_override: None,
        }],
    };
    let result = import_sources(&opts).expect("import java properties");
    let en = &result.files[0].content;
    assert!(en.contains("# Bang-style comment"));
    assert!(en.contains("plugin.title = Polyglot Plugin"));
    assert!(en.contains("# Multi-line continuation"));
    assert!(en.contains("plugin.desc = First part and second part for {$player}"));
}
