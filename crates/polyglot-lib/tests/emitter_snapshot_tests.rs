//! Integration tests: emitter_snapshot_tests.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::cognitive_complexity)]

use polyglot_lib::config::{
    AndroidPluralStyle, PolyglotConfig, SourceFormat, TargetConfig, TargetFormat,
};
use polyglot_lib::diagnostics::WarningCode;
use polyglot_lib::{build_catalog_from_sources, compile_catalog};
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn sample_catalog_and_config(
    targets: Vec<TargetConfig>,
) -> (PolyglotConfig, polyglot_lib::ProjectCatalog) {
    let mut cfg =
        PolyglotConfig::default_sample_with_format("PolyglotFixture", SourceFormat::IcuV2);
    cfg.project.locales = vec!["en".to_string(), "es".to_string()];
    cfg.targets = targets;

    let en_ftl = r#"
### Sample resource header

# Brand term
-brand = Polyglot
    .case = nominative

# Greeting with term and attribute
greeting = Welcome to { -brand(case: "accusative") }, { $user }!
    .tooltip = Open { -brand } settings

# Plural items with exact zero
inbox-count = { $count ->
    [0] No messages
    [one] { NUMBER($count) } message
   *[other] { NUMBER($count) } messages
}

# Gender selector (non-plural)
liked = { $gender ->
    [female] She liked your photo.
    [male] He liked your photo.
   *[other] They liked your photo.
}

# Android special characters & dates
special-chars = It's "@quoted" on { DATETIME($date, dateStyle: "short") }.
"#;

    let es_ftl = r#"
-brand = Polyglot

greeting = ¡Bienvenido a { -brand }, { $user }!
    .tooltip = Abrir ajustes de { -brand }

inbox-count = { $count ->
    [0] Sin mensajes
    [one] { NUMBER($count) } mensaje
   *[other] { NUMBER($count) } mensajes
}

liked = { $gender ->
    [female] A ella le gustó tu foto.
    [male] A él le gustó tu foto.
   *[other] Les gustó tu foto.
}

special-chars = Es "@citado" el { DATETIME($date) }.
"#;

    let en_lang: unic_langid::LanguageIdentifier = "en".parse().unwrap();
    let es_lang: unic_langid::LanguageIdentifier = "es".parse().unwrap();
    let en_parsed =
        polyglot_lib::parser::parse_ftl(en_ftl, &PathBuf::from("locales/en/main.ftl"), "en");
    let es_parsed =
        polyglot_lib::parser::parse_ftl(es_ftl, &PathBuf::from("locales/es/main.ftl"), "es");
    assert!(
        en_parsed.diagnostics.is_empty() && es_parsed.diagnostics.is_empty(),
        "unexpected parse diagnostics: {:?} {:?}",
        en_parsed.diagnostics,
        es_parsed.diagnostics
    );

    let mut en_res = polyglot_lib::LocaleResource::new(en_lang.clone(), SourceFormat::IcuV2);
    en_res.messages = en_parsed.messages;
    en_res.terms = en_parsed.terms;
    en_res.resource_comments = en_parsed.resource_comments;

    let mut es_res = polyglot_lib::LocaleResource::new(es_lang.clone(), SourceFormat::IcuV2);
    es_res.messages = es_parsed.messages;
    es_res.terms = es_parsed.terms;
    es_res.resource_comments = es_parsed.resource_comments;

    let mut locales = indexmap::IndexMap::new();
    locales.insert(en_lang.clone(), en_res);
    locales.insert(es_lang, es_res);

    let catalog = polyglot_lib::ProjectCatalog {
        source_format: SourceFormat::IcuV2,
        source_locale: en_lang,
        locales,
        diagnostics: Vec::new(),
    };
    (cfg, catalog)
}

fn target(id: &str, format: TargetFormat) -> TargetConfig {
    TargetConfig {
        id: id.to_string(),
        format,
        output: PathBuf::from(format!("build/{id}")),
        plural_style: AndroidPluralStyle::Icu,
        include_comments: true,
    }
}

#[test]
fn emits_normalized_fluent_and_rust_keys() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("fluent", TargetFormat::Fluent),
        target("rust", TargetFormat::RustKeys),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    // Fluent target preserves everything without warnings
    let fluent_res = &report.targets[0];
    assert!(fluent_res.diagnostics.is_empty());
    assert_eq!(fluent_res.files.len(), 2);
    let en_out = &fluent_res.files[0].content;
    assert!(en_out.contains("-brand = Polyglot"));
    assert!(en_out.contains(".tooltip = Open { -brand } settings"));

    // Rust keys target generates constants
    let rust_res = &report.targets[1];
    let rust_code = &rust_res.files[0].content;
    assert!(rust_code.contains("pub const GREETING: &str = \"greeting\";"));
    assert!(
        rust_code
            .contains("pub const GREETING_TOOLTIP: (&str, &str) = (\"greeting\", \"tooltip\");")
    );
    assert!(rust_code.contains("pub const INBOX_COUNT: &str = \"inbox-count\";"));
}

#[test]
fn emits_apple_xcstrings_and_warns_on_unsupported_fluent_features() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("xcstrings", TargetFormat::AppleXcstrings)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];

    let codes: Vec<WarningCode> = res.diagnostics.iter().map(|d| d.code).collect();
    assert!(codes.contains(&WarningCode::UnsupportedTermDefinition));
    assert!(codes.contains(&WarningCode::ParameterizedTermReference));
    assert!(codes.contains(&WarningCode::FlattenedAttribute));
    assert!(codes.contains(&WarningCode::UnsupportedExactNumericSelector));
    assert!(codes.contains(&WarningCode::UnsupportedSelector));
    assert!(codes.contains(&WarningCode::LossyFunctionCall));

    let json: serde_json::Value = serde_json::from_str(&res.files[0].content).unwrap();
    assert_eq!(json["sourceLanguage"], "en");
    assert_eq!(json["version"], "1.0");
    assert_eq!(
        json["strings"]["greeting"]["localizations"]["en"]["stringUnit"]["value"],
        "Welcome to Polyglot, %@!"
    );
    assert_eq!(
        json["strings"]["greeting.tooltip"]["localizations"]["es"]["stringUnit"]["value"],
        "Abrir ajustes de Polyglot"
    );
    assert_eq!(
        json["strings"]["inbox-count"]["localizations"]["en"]["variations"]["plural"]["one"]["stringUnit"]
            ["value"],
        "%lld message"
    );
    assert_eq!(
        json["strings"]["liked"]["localizations"]["en"]["stringUnit"]["value"],
        "They liked your photo."
    );
}

#[test]
fn emits_apple_legacy_strings_and_valid_stringsdict_plist() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("apple_legacy", TargetFormat::AppleStrings)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];

    let en_strings = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.lproj/Localizable.strings"))
        .expect("missing en.lproj/Localizable.strings");
    assert!(
        en_strings
            .content
            .contains("\"greeting\" = \"Welcome to Polyglot, %@!\";")
    );
    assert!(
        en_strings
            .content
            .contains("\"greeting.tooltip\" = \"Open Polyglot settings\";")
    );

    let en_dict = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.lproj/Localizable.stringsdict"))
        .expect("missing en.lproj/Localizable.stringsdict");
    let parsed_plist: plist::Value = plist::from_bytes(en_dict.content.as_bytes()).unwrap();
    let root = parsed_plist.as_dictionary().unwrap();
    assert!(root.contains_key("inbox-count"));
}

#[test]
fn emits_android_xml_in_icu_and_plurals_xml_modes() {
    let mut legacy_android = target("android_legacy", TargetFormat::AndroidXml);
    legacy_android.plural_style = AndroidPluralStyle::PluralsXml;

    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("android_icu", TargetFormat::AndroidXml),
        legacy_android,
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    // Modern ICU Android XML
    let icu_res = &report.targets[0];
    let en_xml = icu_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("values/strings.xml"))
        .unwrap();
    let es_xml = icu_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("values-es/strings.xml"))
        .unwrap();

    assert!(
        en_xml
            .content
            .contains("<string name=\"greeting\">Welcome to Polyglot, {user}!</string>")
    );
    assert!(
        en_xml
            .content
            .contains("<string name=\"greeting_tooltip\">Open Polyglot settings</string>")
    );
    assert!(en_xml.content.contains("{count, plural, =0 {No messages} one {{count, number} message} other {{count, number} messages}}"));
    assert!(en_xml.content.contains("{gender, select, female {She liked your photo.} male {He liked your photo.} other {They liked your photo.}}"));
    assert!(en_xml.content.contains("It\\'\\'s \\\"@quoted\\\""));
    assert!(es_xml.content.contains("¡Bienvenido a Polyglot, {user}!"));

    // Legacy <plurals> Android XML warns on exact numeric and string selectors
    let legacy_res = &report.targets[1];
    assert!(
        legacy_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        legacy_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    let legacy_en = legacy_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("values/strings.xml"))
        .unwrap();
    assert!(legacy_en.content.contains("<plurals name=\"inbox_count\">"));
    assert!(
        legacy_en
            .content
            .contains("<item quantity=\"one\">%1$d message</item>")
    );
}

#[test]
fn emits_csv_and_tsv_with_valid_tabular_structure() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("csv", TargetFormat::Csv),
        target("tsv", TargetFormat::Tsv),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    let csv_content = &report.targets[0].files[0].content;
    let first_csv_line = csv_content.lines().next().unwrap();
    assert!(first_csv_line.starts_with("# generated by polyglot on "));
    assert!(first_csv_line.ends_with(", auto-generated - DO NOT EDIT"));
    let mut rdr = csv::ReaderBuilder::new()
        .comment(Some(b'#'))
        .from_reader(csv_content.as_bytes());
    let headers = rdr.headers().unwrap().clone();
    assert_eq!(headers, vec!["key", "comment", "en", "es"]);
    let records: Vec<csv::StringRecord> = rdr.records().map(|r| r.unwrap()).collect();
    assert!(
        records
            .iter()
            .any(|r| &r[0] == "greeting" && &r[2] == "Welcome to Polyglot, {user}!")
    );
    assert!(
        records
            .iter()
            .any(|r| &r[0] == "inbox-count[one]" && &r[3] == "{count} mensaje")
    );

    let tsv_content = &report.targets[1].files[0].content;
    let first_tsv_line = tsv_content.lines().next().unwrap();
    assert!(first_tsv_line.starts_with("# generated by polyglot on "));
    assert!(first_tsv_line.ends_with(", auto-generated - DO NOT EDIT"));
    let mut tsv_rdr = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .comment(Some(b'#'))
        .from_reader(tsv_content.as_bytes());
    assert_eq!(
        tsv_rdr.headers().unwrap(),
        &vec!["key", "comment", "en", "es"]
    );
}

#[test]
fn emits_icu_v1_and_icu_v2_json() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("icu1", TargetFormat::IcuV1),
        target("icu2", TargetFormat::IcuV2),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    let icu1_en: serde_json::Value =
        serde_json::from_str(&report.targets[0].files[0].content).unwrap();
    assert_eq!(
        icu1_en["inbox-count"],
        "{count, plural, =0 {No messages} one {{count, number} message} other {{count, number} messages}}"
    );
    assert_eq!(
        icu1_en["liked"],
        "{gender, select, female {She liked your photo.} male {He liked your photo.} other {They liked your photo.}}"
    );

    let icu2_en: serde_json::Value =
        serde_json::from_str(&report.targets[1].files[0].content).unwrap();
    assert_eq!(icu2_en["greeting"], "Welcome to Polyglot, {$user}!");
    assert_eq!(
        icu2_en["inbox-count"],
        ".input {$count :number}\n.match $count\n0 {{No messages}}\none {{{$count :number} message}}\n* {{{$count :number} messages}}"
    );
    assert_eq!(
        icu2_en["liked"],
        ".match $gender\nfemale {{She liked your photo.}}\nmale {{He liked your photo.}}\n* {{They liked your photo.}}"
    );
}

#[test]
fn emits_valid_gettext_po_parseable_by_polib() {
    let (cfg, catalog) = sample_catalog_and_config(vec![target("po", TargetFormat::GettextPo)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let po_res = &report.targets[0];

    assert!(
        po_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        po_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );

    let es_po = po_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.po"))
        .unwrap();
    let parsed = polib::po_file::parse_from_reader(es_po.content.as_bytes())
        .expect("polib failed to parse generated .po");
    let greeting = parsed
        .find_message(Some("greeting"), "Welcome to Polyglot, {user}!", None)
        .expect("missing greeting in es.po");
    assert_eq!(
        greeting.msgstr().unwrap(),
        "¡Bienvenido a Polyglot, {user}!"
    );

    let inbox = parsed
        .find_message(
            Some("inbox-count"),
            "{count} message",
            Some("{count} messages"),
        )
        .expect("missing plural inbox-count in es.po");
    assert_eq!(
        inbox.msgstr_plural().unwrap().as_slice(),
        &["{count} mensaje", "{count} mensajes"]
    );

    insta::assert_snapshot!(
        "android_icu_en",
        report_android_icu_snapshot(&cfg, &catalog)
    );
}

fn report_android_icu_snapshot(
    _cfg: &PolyglotConfig,
    catalog: &polyglot_lib::ProjectCatalog,
) -> String {
    let mut cfg2 = PolyglotConfig::default_sample("Snap");
    cfg2.project.locales = vec!["en".to_string()];
    cfg2.targets = vec![target("android", TargetFormat::AndroidXml)];
    let rep = compile_catalog(&cfg2, catalog, None).unwrap();
    redact_preamble_timestamp(&rep.targets[0].files[0].content)
}

fn redact_preamble_timestamp(input: &str) -> String {
    const PREFIX: &str = "generated by polyglot on ";
    const SUFFIX: &str = ", auto-generated - DO NOT EDIT";
    if let Some(start) = input.find(PREFIX) {
        let ts_start = start + PREFIX.len();
        if let Some(rel_end) = input[ts_start..].find(SUFFIX) {
            let ts = &input[ts_start..ts_start + rel_end];
            assert!(
                is_rfc3339_utc(ts),
                "expected RFC3339 UTC timestamp in preamble, got '{ts}'"
            );
            let mut redacted = String::with_capacity(input.len());
            redacted.push_str(&input[..ts_start]);
            redacted.push_str("<RFC3339>");
            redacted.push_str(&input[ts_start + rel_end..]);
            return redacted;
        }
    }
    input.to_string()
}

fn is_rfc3339_utc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
        && b[10] == b'T'
        && b[11..13].iter().all(u8::is_ascii_digit)
        && b[13] == b':'
        && b[14..16].iter().all(u8::is_ascii_digit)
        && b[16] == b':'
        && b[17..19].iter().all(u8::is_ascii_digit)
        && b[19] == b'Z'
}

#[test]
fn all_targets_emit_rfc3339_utc_preamble_comment() {
    use polyglot_lib::emitters::common::format_rfc3339_utc;

    assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(format_rfc3339_utc(1_709_251_199), "2024-02-29T23:59:59Z");
    assert_eq!(format_rfc3339_utc(1_709_251_200), "2024-03-01T00:00:00Z");

    let all_targets = vec![
        target("fluent", TargetFormat::Fluent),
        target("rust", TargetFormat::RustKeys),
        target("xcstrings", TargetFormat::AppleXcstrings),
        target("apple_strings", TargetFormat::AppleStrings),
        target("apple_xcloc", TargetFormat::AppleXcloc),
        target("apple_plist", TargetFormat::ApplePlist),
        target("android", TargetFormat::AndroidXml),
        target("flutter", TargetFormat::FlutterArb),
        target("csv", TargetFormat::Csv),
        target("tsv", TargetFormat::Tsv),
        target("icu1", TargetFormat::IcuV1),
        target("icu2", TargetFormat::IcuV2),
        target("i18next", TargetFormat::I18next),
        target("next_intl", TargetFormat::NextIntl),
        target("po", TargetFormat::GettextPo),
        target("pot", TargetFormat::GettextPot),
        target("xliff_v1", TargetFormat::XliffV1),
        target("xliff", TargetFormat::XliffV2),
        target("xliff_v21", TargetFormat::XliffV21),
        target("xliff_v22", TargetFormat::XliffV22),
        target("qt_ts_id", TargetFormat::QtTsId),
        target("qt_ts_context", TargetFormat::QtTsContext),
        target("resjson", TargetFormat::WindowsResjson),
        target("windows_rc", TargetFormat::WindowsRc),
        target("wix", TargetFormat::WixWxl),
        target("wpf_xaml", TargetFormat::WpfXaml),
        target("dotnet_resx", TargetFormat::DotnetResx),
        target("windows_resw", TargetFormat::WindowsResw),
        target("mozilla_dtd", TargetFormat::MozillaDtd),
        target("go_i18n_json", TargetFormat::GoI18nJson),
        target("go_i18n_toml", TargetFormat::GoI18nToml),
        target("compose_resources", TargetFormat::ComposeResources),
        target("vue_i18n_json", TargetFormat::VueI18nJson),
        target("vue_i18n_yaml", TargetFormat::VueI18nYaml),
        target("java_properties", TargetFormat::JavaProperties),
        target("yaml", TargetFormat::Yaml),
        target("ruby_i18n", TargetFormat::RubyI18n),
        target("php_array", TargetFormat::PhpArray),
        target("laravel_json", TargetFormat::LaravelJson),
        target("toml", TargetFormat::Toml),
        target("chrome_json", TargetFormat::ChromeJson),
        target("react_intl_json", TargetFormat::ReactIntlJson),
        target("angular_translate_json", TargetFormat::AngularTranslateJson),
        target("nette_neon", TargetFormat::NetteNeon),
    ];
    let (cfg, catalog) = sample_catalog_and_config(all_targets);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    for target_res in &report.targets {
        assert!(
            !target_res.files.is_empty(),
            "target {} produced no files",
            target_res.target_id
        );
        for file in &target_res.files {
            let redacted = redact_preamble_timestamp(&file.content);
            assert!(
                redacted
                    .contains("generated by polyglot on <RFC3339>, auto-generated - DO NOT EDIT"),
                "missing or malformed preamble in {} ({:?}):\n{}",
                file.relative_path.display(),
                target_res.format,
                &file.content[..file.content.len().min(200)]
            );
        }
    }
}

#[test]
fn emits_flutter_arb_with_placeholders_plurals_and_descriptions() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("flutter", TargetFormat::FlutterArb)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let arb_res = &report.targets[0];

    let en_file = arb_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("app_en.arb"))
        .unwrap();
    let es_file = arb_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("app_es.arb"))
        .unwrap();

    let en_json: serde_json::Value = serde_json::from_str(&en_file.content).unwrap();
    assert_eq!(en_json["@@locale"], "en");
    assert_eq!(en_json["greeting"], "Welcome to Polyglot, {user}!");
    assert_eq!(
        en_json["@greeting"]["description"],
        "Greeting with term and attribute"
    );
    assert_eq!(
        en_json["@greeting"]["placeholders"]["user"]["type"],
        "String"
    );
    assert_eq!(en_json["greeting_tooltip"], "Open Polyglot settings");
    assert_eq!(
        en_json["inbox_count"],
        "{count, plural, =0{No messages} one{{count} message} other{{count} messages}}"
    );
    assert_eq!(
        en_json["@inbox_count"]["placeholders"]["count"]["type"],
        "num"
    );
    assert_eq!(
        en_json["@inbox_count"]["placeholders"]["count"]["format"],
        "decimalPattern"
    );
    assert_eq!(
        en_json["liked"],
        "{gender, select, female{She liked your photo.} male{He liked your photo.} other{They liked your photo.}}"
    );
    assert_eq!(
        en_json["@liked"]["placeholders"]["gender"]["type"],
        "String"
    );
    assert_eq!(en_json["special_chars"], "It''s \"@quoted\" on {date}.");
    assert_eq!(
        en_json["@special_chars"]["placeholders"]["date"]["type"],
        "DateTime"
    );
    assert_eq!(
        en_json["@special_chars"]["placeholders"]["date"]["format"],
        "yMd"
    );
    assert!(
        arb_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );

    let es_json: serde_json::Value = serde_json::from_str(&es_file.content).unwrap();
    assert_eq!(es_json["@@locale"], "es");
    assert_eq!(es_json["greeting"], "¡Bienvenido a Polyglot, {user}!");
}

#[test]
fn cross_compiles_mf2_source_to_targets_and_emits_compatibility_warnings() {
    let mut cfg = PolyglotConfig::default_sample("Mf2CrossCompile");
    cfg.project.locales = vec!["en".to_string(), "es".to_string()];
    cfg.targets = vec![
        target("flutter", TargetFormat::FlutterArb),
        target("icu2", TargetFormat::IcuV2),
        target("fluent", TargetFormat::Fluent),
        target("csv", TargetFormat::Csv),
    ];

    let en_mf2 = "\
# Welcome message
welcome = Welcome, {$user}!

# Highlighted offer
offer = Save {#bold}20%{/bold} today!

# Multi-selector notification
notify =
    .input {$count :number}
    .input {$gender :string}
    .match $count $gender
    one female {{{$count} msg from her}}
    *   *      {{{$count} msgs}}
";
    let es_mf2 = "\
welcome = ¡Bienvenido, {$user}!
offer = ¡Ahorra {#bold}20%{/bold} hoy!
notify =
    .input {$count :number}
    .input {$gender :string}
    .match $count $gender
    one female {{{$count} mensaje de ella}}
    *   *      {{{$count} mensajes}}
";

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/main.mf2"), en_mf2.to_string())],
    );
    raw.insert(
        "es".to_string(),
        vec![(PathBuf::from("locales/es/main.mf2"), es_mf2.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    assert_eq!(catalog.diagnostics, Vec::new());

    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let arb_res = &report.targets[0];
    let icu2_res = &report.targets[1];
    let ftl_res = &report.targets[2];

    // Flutter ARB flattens multi-selector + strips markup cleanly with explicit warnings
    assert!(
        arb_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedMarkup)
    );
    assert!(
        arb_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedMultiSelector)
    );

    let en_arb: serde_json::Value = serde_json::from_str(&arb_res.files[0].content).unwrap();
    assert_eq!(en_arb["welcome"], "Welcome, {user}!");
    assert_eq!(en_arb["@welcome"]["description"], "Welcome message");
    assert_eq!(en_arb["offer"], "Save 20% today!");
    assert_eq!(en_arb["notify"], "{count} msgs");

    // ICU MF2 target preserves multi-selector .match and inline markup natively without warnings
    let en_icu2: serde_json::Value = serde_json::from_str(&icu2_res.files[0].content).unwrap();
    assert_eq!(en_icu2["offer"], "Save {#bold}20%{/bold} today!");
    assert!(
        en_icu2["notify"]
            .as_str()
            .unwrap()
            .contains(".match $count $gender")
    );
    assert!(
        !icu2_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedMarkup)
    );

    // Fluent target nests dotted MF2 keys cleanly, warns on markup/multi-selector, and parses validly as FTL
    assert!(
        ftl_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedMultiSelector)
    );
    assert!(
        ftl_res.files[0]
            .content
            .contains("welcome = Welcome, { $user }!")
    );
    let ftl_roundtrip = polyglot_lib::parser::parse_ftl(
        &ftl_res.files[0].content,
        Path::new("build/fluent/en.ftl"),
        "en",
    );
    assert!(
        ftl_roundtrip
            .diagnostics
            .iter()
            .all(|d| d.severity != polyglot_lib::Severity::Error),
        "emitted .ftl had parse errors: {:#?}\n{}",
        ftl_roundtrip.diagnostics,
        ftl_res.files[0].content
    );
}

#[test]
fn emits_valid_xliff_v2_with_placeholders_groups_notes_and_untranslated_units() {
    let (cfg, mut catalog) =
        sample_catalog_and_config(vec![target("xliff", TargetFormat::XliffV2)]);

    // Remove `special-chars` from `es` to also exercise untranslated `state="initial"` units.
    catalog
        .locales
        .get_mut(&polyglot_lib::config::parse_langid("es").unwrap())
        .unwrap()
        .messages
        .shift_remove("special-chars");

    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let xliff_res = &report.targets[0];
    assert_eq!(xliff_res.format, TargetFormat::XliffV2);
    assert_eq!(xliff_res.files.len(), 2);

    let en_file = xliff_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.xlf"))
        .expect("missing en.xlf");
    let es_file = xliff_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.xlf"))
        .expect("missing es.xlf");

    // Both files must be well-formed XML parseable by quick-xml.
    for file in [en_file, es_file] {
        let mut reader = quick_xml::Reader::from_str(&file.content);
        let mut depth = 0usize;
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Start(_)) => depth += 1,
                Ok(quick_xml::events::Event::End(_)) => {
                    assert!(
                        depth > 0,
                        "unexpected closing tag in {}",
                        file.relative_path.display()
                    );
                    depth -= 1;
                }
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(_) => {}
                Err(err) => panic!(
                    "invalid XML in {}: {err}\n{}",
                    file.relative_path.display(),
                    file.content
                ),
            }
        }
        assert_eq!(
            depth,
            0,
            "unbalanced XML tags in {}",
            file.relative_path.display()
        );
    }

    // Source locale omits trgLang and <target> elements.
    assert!(en_file.content.contains(
        r#"<xliff xmlns="urn:oasis:names:tc:xliff:document:2.0" version="2.0" srcLang="en">"#
    ));
    assert!(!en_file.content.contains("trgLang="));
    assert!(!en_file.content.contains("<target>"));
    assert!(en_file.content.contains(
        r#"<source>Welcome to Polyglot, <ph id="1" dataRef="d1" equiv="{$user}"/>!</source>"#
    ));

    // Target locale includes trgLang, <notes>, <originalData>, matching <ph> IDs, and <group> plurals/selectors.
    assert!(es_file.content.contains(
        r#"<xliff xmlns="urn:oasis:names:tc:xliff:document:2.0" version="2.0" srcLang="en" trgLang="es">"#
    ));
    assert!(
        es_file
            .content
            .contains(r#"<note category="description">Greeting with term and attribute</note>"#)
    );
    assert!(es_file.content.contains(r#"<data id="d1">{$user}</data>"#));
    assert!(es_file.content.contains(
        r#"<source>Welcome to Polyglot, <ph id="1" dataRef="d1" equiv="{$user}"/>!</source>"#
    ));
    assert!(es_file.content.contains(
        r#"<target>¡Bienvenido a Polyglot, <ph id="1" dataRef="d1" equiv="{$user}"/>!</target>"#
    ));
    assert!(es_file.content.contains(r#"<unit id="greeting.tooltip">"#));
    assert!(
        es_file
            .content
            .contains(r#"<group id="inbox-count" name="inbox-count">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<unit id="inbox-count.0" name="0">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<unit id="inbox-count.one" name="one">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<unit id="inbox-count.other" name="other">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<group id="liked" name="liked">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<unit id="liked.female" name="female">"#)
    );

    // Untranslated key in `es` is emitted with `state="initial"` and source-only segment.
    let special_idx = es_file
        .content
        .find(r#"<unit id="special-chars">"#)
        .expect("missing untranslated special-chars unit in es.xlf");
    let special_block = &es_file.content[special_idx..];
    let special_end = special_block
        .find("</unit>")
        .expect("missing </unit> for special-chars");
    let special_unit = &special_block[..special_end];
    assert!(special_unit.contains(r#"<segment state="initial">"#));
    assert!(special_unit.contains("<source>"));
    assert!(!special_unit.contains("<target"));

    // Expected diagnostics: standalone terms, flattened attributes, lossy function calls, and missing message.
    assert!(
        xliff_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        xliff_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        xliff_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
    assert!(
        report
            .all_diagnostics()
            .any(|d| d.code == WarningCode::MissingLocaleMessage)
    );
}

#[test]
fn emits_valid_xliff_v1_with_placeholders_groups_notes_and_untranslated_units() {
    let (cfg, mut catalog) =
        sample_catalog_and_config(vec![target("xliff_v1", TargetFormat::XliffV1)]);

    // Remove `special-chars` from `es` to also exercise untranslated `state="needs-translation"` units.
    catalog
        .locales
        .get_mut(&polyglot_lib::config::parse_langid("es").unwrap())
        .unwrap()
        .messages
        .shift_remove("special-chars");

    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let xliff_res = &report.targets[0];
    assert_eq!(xliff_res.format, TargetFormat::XliffV1);
    assert_eq!(xliff_res.files.len(), 2);

    let en_file = xliff_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.xlf"))
        .expect("missing en.xlf");
    let es_file = xliff_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.xlf"))
        .expect("missing es.xlf");

    assert_valid_xml(&en_file.content);
    assert_valid_xml(&es_file.content);

    // Source locale omits target-language and <target> elements.
    assert!(
        en_file
            .content
            .contains(r#"<xliff xmlns="urn:oasis:names:tc:xliff:document:1.2" version="1.2">"#)
    );
    assert!(
        en_file
            .content
            .contains(r#"<file original="messages" source-language="en" datatype="plaintext">"#)
    );
    assert!(!en_file.content.contains("target-language="));
    assert!(!en_file.content.contains("<target"));
    assert!(en_file.content.contains(
        r#"<source>Welcome to Polyglot, <ph id="1" equiv-text="{$user}">{$user}</ph>!</source>"#
    ));

    // Target locale includes target-language, <note>, matching <ph> IDs, and <group> plurals/selectors.
    assert!(es_file.content.contains(
        r#"<file original="messages" source-language="en" target-language="es" datatype="plaintext">"#
    ));
    assert!(
        es_file
            .content
            .contains("<note>Greeting with term and attribute</note>")
    );
    assert!(es_file.content.contains(
        r#"<source>Welcome to Polyglot, <ph id="1" equiv-text="{$user}">{$user}</ph>!</source>"#
    ));
    assert!(es_file.content.contains(
        r#"<target state="translated">¡Bienvenido a Polyglot, <ph id="1" equiv-text="{$user}">{$user}</ph>!</target>"#
    ));
    assert!(
        es_file
            .content
            .contains(r#"<trans-unit id="greeting.tooltip">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<group id="inbox-count" resname="inbox-count">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<trans-unit id="inbox-count.0" resname="0">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<trans-unit id="inbox-count.one" resname="one">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<trans-unit id="inbox-count.other" resname="other">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<group id="liked" resname="liked">"#)
    );
    assert!(
        es_file
            .content
            .contains(r#"<trans-unit id="liked.female" resname="female">"#)
    );

    // Untranslated key in `es` is emitted with `<target state="needs-translation"/>`.
    let special_idx = es_file
        .content
        .find(r#"<trans-unit id="special-chars">"#)
        .expect("missing untranslated special-chars trans-unit in es.xlf");
    let special_block = &es_file.content[special_idx..];
    let special_end = special_block
        .find("</trans-unit>")
        .expect("missing </trans-unit> for special-chars");
    let special_unit = &special_block[..special_end];
    assert!(special_unit.contains("<source>"));
    assert!(special_unit.contains(r#"<target state="needs-translation"/>"#));

    // Expected diagnostics: standalone terms, flattened attributes, lossy function calls, and missing message.
    assert!(
        xliff_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        xliff_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        xliff_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
    assert!(
        report
            .all_diagnostics()
            .any(|d| d.code == WarningCode::MissingLocaleMessage)
    );
}

#[test]
fn emits_i18next_json_v4_with_plurals_context_formatting_and_combined_match() {
    let (cfg, catalog) = sample_catalog_and_config(vec![target("i18next", TargetFormat::I18next)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let i18n_res = &report.targets[0];
    assert_eq!(i18n_res.format, TargetFormat::I18next);
    assert_eq!(i18n_res.files.len(), 2);

    let en_file = i18n_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en/translation.json"))
        .expect("missing en/translation.json");
    let es_file = i18n_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es/translation.json"))
        .expect("missing es/translation.json");

    let en: serde_json::Value = serde_json::from_str(&en_file.content).unwrap();
    let es: serde_json::Value = serde_json::from_str(&es_file.content).unwrap();

    assert_eq!(en["greeting"], "Welcome to Polyglot, {{user}}!");
    assert_eq!(en["greeting.tooltip"], "Open Polyglot settings");
    assert_eq!(en["inbox-count_zero"], "No messages");
    assert_eq!(en["inbox-count_one"], "{{count, number}} message");
    assert_eq!(en["inbox-count_other"], "{{count, number}} messages");
    assert_eq!(en["liked_female"], "She liked your photo.");
    assert_eq!(en["liked_male"], "He liked your photo.");
    assert_eq!(en["liked"], "They liked your photo.");
    assert_eq!(
        en["special-chars"],
        "It's \"@quoted\" on {{date, datetime(dateStyle: short)}}."
    );

    assert_eq!(es["greeting"], "¡Bienvenido a Polyglot, {{user}}!");
    assert_eq!(es["inbox-count_zero"], "Sin mensajes");
    assert_eq!(es["inbox-count_one"], "{{count, number}} mensaje");
    assert_eq!(es["inbox-count_other"], "{{count, number}} mensajes");
    assert_eq!(es["liked_female"], "A ella le gustó tu foto.");
    assert_eq!(es["liked"], "Les gustó tu foto.");

    assert!(
        i18n_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedComment)
    );
    assert!(
        i18n_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );

    // Combined 2-axis MF2 `.match $count $gender` emits v4 `<key>_<context>_<plural>` keys.
    let mut mf2_cfg = PolyglotConfig::default_sample_with_format("Mf2I18next", SourceFormat::IcuV2);
    mf2_cfg.project.locales = vec!["en".to_string()];
    mf2_cfg.targets = vec![target("i18next", TargetFormat::I18next)];
    let mf2_src = r#"
notify =
    .input {$count :number}
    .input {$gender :string}
    .match $count $gender
    one female {{{$count} message from her}}
    *   female {{{$count} messages from her}}
    *   *      {{{$count} messages}}
"#;
    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/main.mf2"), mf2_src.to_string())],
    );
    let mf2_catalog = build_catalog_from_sources(&mf2_cfg, &raw).unwrap();
    let mf2_report = compile_catalog(&mf2_cfg, &mf2_catalog, None).unwrap();
    let mf2_json: serde_json::Value =
        serde_json::from_str(&mf2_report.targets[0].files[0].content).unwrap();
    assert_eq!(
        mf2_json["notify_female_one"],
        "{{count, number}} message from her"
    );
    assert_eq!(
        mf2_json["notify_female_other"],
        "{{count, number}} messages from her"
    );
    assert_eq!(mf2_json["notify_other"], "{{count, number}} messages");
    assert!(
        !mf2_report.targets[0]
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedMultiSelector)
    );
}

#[test]
fn emits_next_intl_nested_json_with_icu_plurals_rich_text_and_dot_free_keys() {
    fn assert_no_dotted_keys(val: &serde_json::Value) {
        if let Some(obj) = val.as_object() {
            for (k, v) in obj {
                assert!(
                    !k.contains('.'),
                    "next-intl JSON key '{k}' must not contain literal '.'"
                );
                assert_no_dotted_keys(v);
            }
        }
    }

    // 1. MF2 catalog with nested namespaces, rich-text markup, plurals, and dashed variable.
    let mut cfg = PolyglotConfig::default_sample_with_format("NextIntlApp", SourceFormat::IcuV2);
    cfg.project.locales = vec!["en".to_string(), "es".to_string()];
    cfg.targets = vec![target("next_intl", TargetFormat::NextIntl)];

    let en_mf2 = r#"
HomePage.title = Welcome to our app!
HomePage.offer = Save {#bold}20%{/bold} today!
Dashboard.welcomeBack = Hello, {$user-name}!
cart.items =
    .input {$count :number}
    .match $count
    0   {{No items}}
    one {{{$count :number} item}}
    *   {{{$count :number} items}}
"#;
    let es_mf2 = r#"
HomePage.title = ¡Bienvenido a nuestra app!
HomePage.offer = ¡Ahorra {#bold}20%{/bold} hoy!
Dashboard.welcomeBack = ¡Hola, {$user-name}!
cart.items =
    .input {$count :number}
    .match $count
    0   {{Sin artículos}}
    one {{{$count :number} artículo}}
    *   {{{$count :number} artículos}}
"#;

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(PathBuf::from("locales/en/main.mf2"), en_mf2.to_string())],
    );
    raw.insert(
        "es".to_string(),
        vec![(PathBuf::from("locales/es/main.mf2"), es_mf2.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::NextIntl);
    assert_eq!(res.files.len(), 2);

    let en_file = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.json"))
        .expect("missing en.json");
    let es_file = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.json"))
        .expect("missing es.json");

    let en: serde_json::Value = serde_json::from_str(&en_file.content).unwrap();
    let es: serde_json::Value = serde_json::from_str(&es_file.content).unwrap();
    assert_no_dotted_keys(&en);
    assert_no_dotted_keys(&es);

    assert_eq!(en["HomePage"]["title"], "Welcome to our app!");
    assert_eq!(en["HomePage"]["offer"], "Save <bold>20%</bold> today!");
    assert_eq!(en["Dashboard"]["welcomeBack"], "Hello, {user_name}!");
    assert_eq!(
        en["cart"]["items"],
        "{count, plural, =0 {No items} one {{count, number} item} other {{count, number} items}}"
    );
    assert_eq!(es["HomePage"]["offer"], "¡Ahorra <bold>20%</bold> hoy!");
    assert!(
        !res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedMarkup)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );

    // 2. Fluent fixture with colliding value + attribute (`greeting` + `greeting.tooltip`)
    // keeps `greeting` as a string and falls back to dot-free `greeting_tooltip`.
    let (ftl_cfg, ftl_catalog) =
        sample_catalog_and_config(vec![target("next_intl", TargetFormat::NextIntl)]);
    let ftl_report = compile_catalog(&ftl_cfg, &ftl_catalog, None).unwrap();
    let ftl_en: serde_json::Value =
        serde_json::from_str(&ftl_report.targets[0].files[0].content).unwrap();
    assert_no_dotted_keys(&ftl_en);
    assert_eq!(ftl_en["greeting"], "Welcome to Polyglot, {user}!");
    assert_eq!(ftl_en["greeting_tooltip"], "Open Polyglot settings");
    assert_eq!(
        ftl_en["liked"],
        "{gender, select, female {She liked your photo.} male {He liked your photo.} other {They liked your photo.}}"
    );
}

fn assert_valid_xml(xml: &str) {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(err) => panic!("invalid XML emitted: {err}\n{xml}"),
        }
        buf.clear();
    }
}

#[test]
fn emits_valid_qt_ts_id_based_with_placeholders_plurals_comments_and_unfinished() {
    let mut cfg = PolyglotConfig::default_sample_with_format("QtIdDemo", SourceFormat::IcuV2);
    cfg.project.source_locale = "en-US".to_string();
    cfg.project.locales = vec![
        "en-US".to_string(),
        "es-MX".to_string(),
        "ru".to_string(),
        "ja".to_string(),
    ];
    cfg.targets = vec![target("qt_id", TargetFormat::QtTsId)];

    let en_mf2 = r#"
# Checkout greeting
cart.greeting = Ready to check out, {$user}?

# Plural item count with extra user variable and exact zero
cart.items =
    .input {$count :number}
    .match $count
    0   {{{$user} has no items}}
    one {{{$user} has {$count :number} item}}
    *   {{{$user} has {$count :number} items}}

# Missing in es-MX (singular)
help.contact = Contact support

# Missing in es-MX (plural)
notifications =
    .input {$count :number}
    .match $count
    one {{{$count :number} notification}}
    *   {{{$count :number} notifications}}

# Non-plural selector
role.badge =
    .match $role
    admin {{Admin}}
    *     {{Member}}
"#;

    let es_mf2 = r#"
cart.greeting = ¿Listo para pagar, {$user}?

cart.items =
    .input {$count :number}
    .match $count
    one {{{$user} tiene {$count :number} artículo}}
    *   {{{$user} tiene {$count :number} artículos}}

role.badge =
    .match $role
    admin {{Administrador}}
    *     {{Miembro}}
"#;

    let ru_mf2 = r#"
cart.greeting = Готовы оформить заказ, {$user}?

cart.items =
    .input {$count :number}
    .match $count
    one  {{{$user}: {$count :number} товар}}
    few  {{{$user}: {$count :number} товара}}
    many {{{$user}: {$count :number} товаров}}
    *    {{{$user}: {$count :number} товаров}}

help.contact = Связаться с поддержкой

notifications =
    .input {$count :number}
    .match $count
    one  {{{$count :number} уведомление}}
    few  {{{$count :number} уведомления}}
    many {{{$count :number} уведомлений}}
    *    {{{$count :number} уведомлений}}

role.badge = Участник
"#;

    let ja_mf2 = r#"
cart.greeting = {$user}さん、会計の準備はできましたか？
cart.items = {$user}さんのカートに{$count}個の商品があります
help.contact = サポートに連絡
notifications = {$count}件の通知
role.badge = メンバー
"#;

    let mut raw = BTreeMap::new();
    raw.insert(
        "en-US".to_string(),
        vec![(PathBuf::from("locales/en-US/main.mf2"), en_mf2.to_string())],
    );
    raw.insert(
        "es-MX".to_string(),
        vec![(PathBuf::from("locales/es-MX/main.mf2"), es_mf2.to_string())],
    );
    raw.insert(
        "ru".to_string(),
        vec![(PathBuf::from("locales/ru/main.mf2"), ru_mf2.to_string())],
    );
    raw.insert(
        "ja".to_string(),
        vec![(PathBuf::from("locales/ja/main.mf2"), ja_mf2.to_string())],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::QtTsId);
    assert_eq!(res.files.len(), 4);

    for f in &res.files {
        assert_valid_xml(&f.content);
        assert!(f.content.contains("<!DOCTYPE TS>"));
    }

    let en_ts = &res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en_US.ts"))
        .expect("missing en_US.ts")
        .content;
    assert!(en_ts.contains(r#"<TS version="2.1" language="en_US" sourcelanguage="en_US">"#));
    assert!(en_ts.contains("<name></name>"));
    assert!(en_ts.contains(r#"<message id="cart.greeting">"#));
    assert!(en_ts.contains("<source>Ready to check out, %1?</source>"));
    assert!(en_ts.contains("<extracomment>Checkout greeting</extracomment>"));
    assert!(en_ts.contains("<translation>Ready to check out, %1?</translation>"));
    assert!(en_ts.contains(r#"<message id="cart.items" numerus="yes">"#));
    assert!(en_ts.contains("<source>%1 has %n items</source>"));
    assert!(en_ts.contains("<numerusform>%1 has %n item</numerusform>"));
    assert!(en_ts.contains("<numerusform>%1 has %n items</numerusform>"));

    let es_ts = &res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es_MX.ts"))
        .expect("missing es_MX.ts")
        .content;
    assert!(es_ts.contains(r#"<TS version="2.1" language="es_MX" sourcelanguage="en_US">"#));
    assert!(es_ts.contains("<translation>¿Listo para pagar, %1?</translation>"));
    assert!(es_ts.contains("<numerusform>%1 tiene %n artículo</numerusform>"));
    assert!(es_ts.contains("<numerusform>%1 tiene %n artículos</numerusform>"));
    // Unfinished singular and plural entries for keys missing in es-MX
    assert!(es_ts.contains(
        "<message id=\"help.contact\">\n      <source>Contact support</source>\n      <extracomment>Missing in es-MX (singular)</extracomment>\n      <translation type=\"unfinished\"></translation>"
    ));
    assert!(es_ts.contains(
        "<message id=\"notifications\" numerus=\"yes\">\n      <source>%n notifications</source>\n      <extracomment>Missing in es-MX (plural)</extracomment>\n      <translation type=\"unfinished\">\n        <numerusform></numerusform>\n        <numerusform></numerusform>\n      </translation>"
    ));

    // Russian has 3 `<numerusform>` slots (one / few / many)
    let ru_ts = &res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("ru.ts"))
        .expect("missing ru.ts")
        .content;
    assert!(ru_ts.contains("<numerusform>%1: %n товар</numerusform>"));
    assert!(ru_ts.contains("<numerusform>%1: %n товара</numerusform>"));
    assert!(ru_ts.contains("<numerusform>%1: %n товаров</numerusform>"));

    // Japanese has 1 `<numerusform>` slot, even when authored as a flat non-plural pattern
    let ja_ts = &res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("ja.ts"))
        .expect("missing ja.ts")
        .content;
    assert!(ja_ts.contains(
        "<message id=\"cart.items\" numerus=\"yes\">\n      <source>%1 has %n items</source>\n      <extracomment>Plural item count with extra user variable and exact zero</extracomment>\n      <translation>\n        <numerusform>%1さんのカートに%n個の商品があります</numerusform>\n      </translation>"
    ));

    // Expected diagnostics: missing locale messages, exact numeric variant, non-plural selector
    assert!(
        report
            .all_diagnostics()
            .any(|d| d.code == WarningCode::MissingLocaleMessage)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
}

#[test]
fn emits_valid_qt_ts_context_based_with_contexts_and_disambiguation() {
    let mut cfg = PolyglotConfig::default_sample_with_format("QtContextDemo", SourceFormat::IcuV2);
    cfg.project.locales = vec!["en".to_string(), "es".to_string()];
    cfg.targets = vec![target("qt_context", TargetFormat::QtTsContext)];

    let en_main = r#"
# Window title
title = Main Window
# Open action button
action.open = Open
# Open status badge
status.open = Open
"#;
    let en_settings = r#"
heading = Settings
save = Save changes
"#;
    let es_main = r#"
title = Ventana principal
action.open = Abrir
status.open = Abierto
"#;
    let es_settings = r#"
heading = Configuración
save = Guardar cambios
"#;

    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![
            (
                PathBuf::from("locales/en/MainWindow.mf2"),
                en_main.to_string(),
            ),
            (
                PathBuf::from("locales/en/SettingsDialog.mf2"),
                en_settings.to_string(),
            ),
        ],
    );
    raw.insert(
        "es".to_string(),
        vec![
            (
                PathBuf::from("locales/es/MainWindow.mf2"),
                es_main.to_string(),
            ),
            (
                PathBuf::from("locales/es/SettingsDialog.mf2"),
                es_settings.to_string(),
            ),
        ],
    );

    let catalog = build_catalog_from_sources(&cfg, &raw).unwrap();
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::QtTsContext);
    assert_eq!(res.files.len(), 2);

    let es_ts = &res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.ts"))
        .expect("missing es.ts")
        .content;
    assert_valid_xml(es_ts);

    // Contexts come from source file stems and messages have no `id="..."` attribute
    assert!(es_ts.contains("<name>MainWindow</name>"));
    assert!(es_ts.contains("<name>SettingsDialog</name>"));
    assert!(!es_ts.contains(r#"<message id="#));

    // Unique `<source>` strings do NOT get `<comment>` disambiguators
    assert!(es_ts.contains(
        "<message>\n      <source>Main Window</source>\n      <extracomment>Window title</extracomment>\n      <translation>Ventana principal</translation>"
    ));
    // Colliding `<source>Open</source>` entries in the same context get `<comment>` disambiguators
    assert!(es_ts.contains(
        "<message>\n      <source>Open</source>\n      <comment>action.open</comment>\n      <extracomment>Open action button</extracomment>\n      <translation>Abrir</translation>"
    ));
    assert!(es_ts.contains(
        "<message>\n      <source>Open</source>\n      <comment>status.open</comment>\n      <extracomment>Open status badge</extracomment>\n      <translation>Abierto</translation>"
    ));

    // Single-file locale layout (`locales/en.mf2`, `locales/es.mf2`) uses neutral `messages` context
    let mut single_raw = BTreeMap::new();
    single_raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("locales/en.mf2"),
            "hello = Hello\n".to_string(),
        )],
    );
    single_raw.insert(
        "es".to_string(),
        vec![(
            PathBuf::from("locales/es.mf2"),
            "hello = Hola\n".to_string(),
        )],
    );
    let single_catalog = build_catalog_from_sources(&cfg, &single_raw).unwrap();
    let single_report = compile_catalog(&cfg, &single_catalog, None).unwrap();
    for file in &single_report.targets[0].files {
        assert_valid_xml(&file.content);
        assert!(file.content.contains("<name>messages</name>"));
    }
}

#[test]
fn emits_valid_windows_resjson_with_comments_flattened_attributes_and_warnings() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("resjson", TargetFormat::WindowsResjson)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::WindowsResjson);
    assert_eq!(res.files.len(), 2);

    let en_file = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en/resources.resjson"))
        .expect("en/resources.resjson must exist");
    let es_file = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es/resources.resjson"))
        .expect("es/resources.resjson must exist");

    let en_json: serde_json::Value =
        serde_json::from_str(&en_file.content).expect("en/resources.resjson must be valid JSON");
    let es_json: serde_json::Value =
        serde_json::from_str(&es_file.content).expect("es/resources.resjson must be valid JSON");

    assert!(
        en_json["_polyglot.comment"]
            .as_str()
            .unwrap()
            .contains("generated by polyglot on")
    );
    assert_eq!(en_json["greeting"], "Welcome to Polyglot, {user}!");
    assert_eq!(
        en_json["_greeting.comment"],
        "Greeting with term and attribute"
    );
    assert_eq!(en_json["greeting.tooltip"], "Open Polyglot settings");
    assert_eq!(en_json["inbox-count"], "{count} messages");
    assert_eq!(en_json["liked"], "They liked your photo.");
    assert_eq!(en_json["special-chars"], "It's \"@quoted\" on {date}.");

    assert_eq!(es_json["greeting"], "¡Bienvenido a Polyglot, {user}!");
    assert_eq!(es_json["greeting.tooltip"], "Abrir ajustes de Polyglot");
    assert_eq!(es_json["inbox-count"], "{count} mensajes");

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );

    // When include_comments is false, translator `_<key>.comment` entries are omitted.
    let mut no_comments_target = target("resjson_nocomments", TargetFormat::WindowsResjson);
    no_comments_target.include_comments = false;
    let (nc_cfg, nc_catalog) = sample_catalog_and_config(vec![no_comments_target]);
    let nc_report = compile_catalog(&nc_cfg, &nc_catalog, None).unwrap();
    let nc_en: serde_json::Value =
        serde_json::from_str(&nc_report.targets[0].files[0].content).unwrap();
    assert!(nc_en.get("_greeting.comment").is_none());
}

#[test]
fn emits_valid_windows_rc_and_resource_header_with_escaping_and_warnings() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("windows_rc", TargetFormat::WindowsRc)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::WindowsRc);
    assert_eq!(res.files.len(), 3);

    let header = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("resource.h"))
        .expect("resource.h must exist");
    let en_rc = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.rc"))
        .expect("en.rc must exist");
    let es_rc = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.rc"))
        .expect("es.rc must exist");

    assert!(header.content.contains("#pragma once"));
    assert!(header.content.contains("#define IDS_GREETING 101"));
    assert!(header.content.contains("#define IDS_GREETING_TOOLTIP 102"));
    assert!(header.content.contains("#define IDS_INBOX_COUNT 103"));
    assert!(header.content.contains("#define IDS_SPECIAL_CHARS"));

    assert!(en_rc.content.contains("#pragma code_page(65001)"));
    assert!(en_rc.content.contains("#include \"resource.h\""));
    assert!(
        en_rc
            .content
            .contains("LANGUAGE LANG_ENGLISH, SUBLANG_ENGLISH_US")
    );
    assert!(en_rc.content.contains("STRINGTABLE\nBEGIN\n"));
    assert!(
        en_rc
            .content
            .contains("    // Greeting with term and attribute\n")
    );
    assert!(
        en_rc
            .content
            .contains("    IDS_GREETING \"Welcome to Polyglot, {user}!\"\n")
    );
    // Double quotes inside Win32 RC literals must be doubled (`""`).
    assert!(
        en_rc
            .content
            .contains("    IDS_SPECIAL_CHARS \"It's \"\"@quoted\"\" on {date}.\"\n")
    );
    assert!(en_rc.content.ends_with("END\n"));

    assert!(
        es_rc
            .content
            .contains("LANGUAGE LANG_SPANISH, SUBLANG_SPANISH_MODERN")
    );
    assert!(
        es_rc
            .content
            .contains("    IDS_GREETING \"¡Bienvenido a Polyglot, {user}!\"\n")
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
}

#[test]
fn emits_valid_wix_wxl_with_culture_escaping_and_warnings() {
    let (cfg, catalog) = sample_catalog_and_config(vec![target("wix", TargetFormat::WixWxl)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::WixWxl);
    assert_eq!(res.files.len(), 2);

    let en_wxl = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.wxl"))
        .expect("en.wxl must exist");
    let es_wxl = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.wxl"))
        .expect("es.wxl must exist");

    assert_valid_xml(&en_wxl.content);
    assert_valid_xml(&es_wxl.content);

    assert!(en_wxl.content.contains(
        r#"<WixLocalization Culture="en" xmlns="http://wixtoolset.org/schemas/v4/wxl">"#
    ));
    assert!(
        en_wxl
            .content
            .contains("<!-- Greeting with term and attribute -->")
    );
    assert!(
        en_wxl
            .content
            .contains(r#"<String Id="greeting" Value="Welcome to Polyglot, [user]!"/>"#)
    );
    assert!(
        en_wxl
            .content
            .contains(r#"<String Id="greeting.tooltip" Value="Open Polyglot settings"/>"#)
    );
    // Hyphens in keys are sanitized to underscores for valid WiX String/@Id.
    assert!(
        en_wxl
            .content
            .contains(r#"<String Id="inbox_count" Value="[count] messages"/>"#)
    );
    assert!(
        en_wxl.content.contains(
            r#"<String Id="special_chars" Value="It&apos;s &quot;@quoted&quot; on [date]."/>"#
        ) || en_wxl.content.contains(
            r#"<String Id="special_chars" Value="It's &quot;@quoted&quot; on [date]."/>"#
        )
    );

    assert!(es_wxl.content.contains(
        r#"<WixLocalization Culture="es" xmlns="http://wixtoolset.org/schemas/v4/wxl">"#
    ));
    assert!(
        es_wxl
            .content
            .contains(r#"<String Id="greeting" Value="¡Bienvenido a Polyglot, [user]!"/>"#)
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
}

#[test]
fn emits_valid_wpf_xaml_with_markup_extension_escaping_and_warnings() {
    let (cfg, catalog) = sample_catalog_and_config(vec![target("wpf_xaml", TargetFormat::WpfXaml)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::WpfXaml);
    assert_eq!(res.files.len(), 2);

    let en_xaml = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("Strings.en.xaml"))
        .expect("Strings.en.xaml must exist");
    let es_xaml = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("Strings.es.xaml"))
        .expect("Strings.es.xaml must exist");

    assert_valid_xml(&en_xaml.content);
    assert_valid_xml(&es_xaml.content);

    assert!(en_xaml.content.contains(
        r#"<ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml" xmlns:sys="clr-namespace:System;assembly=mscorlib">"#
    ));
    assert!(
        en_xaml
            .content
            .contains("<!-- Greeting with term and attribute -->")
    );
    assert!(
        en_xaml
            .content
            .contains(r#"<sys:String x:Key="greeting">Welcome to Polyglot, {0}!</sys:String>"#)
    );
    assert!(
        en_xaml.content.contains(
            r#"<sys:String x:Key="greeting.tooltip">Open Polyglot settings</sys:String>"#
        )
    );
    // Leading `{` must be escaped with `{}` so XAML does not parse `{0} messages` as a MarkupExtension.
    assert!(
        en_xaml
            .content
            .contains(r#"<sys:String x:Key="inbox-count">{}{0} messages</sys:String>"#)
    );
    assert!(
        es_xaml
            .content
            .contains(r#"<sys:String x:Key="greeting">¡Bienvenido a Polyglot, {0}!</sys:String>"#)
    );
    assert!(
        es_xaml
            .content
            .contains(r#"<sys:String x:Key="inbox-count">{}{0} mensajes</sys:String>"#)
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
}

#[test]
fn emits_valid_apple_xcloc_bundle_with_contents_json_and_xliff_1_2() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("apple_xcloc", TargetFormat::AppleXcloc)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::AppleXcloc);
    assert_eq!(res.files.len(), 2);

    let contents_file = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.xcloc/contents.json"))
        .expect("es.xcloc/contents.json must exist");
    let xliff_file = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es.xcloc/Localized Contents/es.xliff"))
        .expect("es.xcloc/Localized Contents/es.xliff must exist");

    let contents: serde_json::Value =
        serde_json::from_str(&contents_file.content).expect("contents.json must be valid JSON");
    assert_eq!(contents["developmentRegion"], "en");
    assert_eq!(contents["targetLocale"], "es");
    assert_eq!(contents["project"], "apple_xcloc");
    assert_eq!(contents["version"], "1.0");
    assert_eq!(contents["toolInfo"]["toolName"], "Polyglot");

    assert_valid_xml(&xliff_file.content);
    assert!(
        xliff_file
            .content
            .contains(r#"<xliff xmlns="urn:oasis:names:tc:xliff:document:1.2" version="1.2">"#)
    );
    assert!(xliff_file.content.contains(
        r#"<file original="Localizable.strings" source-language="en" target-language="es" datatype="plaintext">"#
    ));
    assert!(
        xliff_file
            .content
            .contains(r#"<trans-unit id="greeting" xml:space="preserve">"#)
    );
    assert!(
        xliff_file
            .content
            .contains("<source>Welcome to Polyglot, %@!</source>")
    );
    assert!(
        xliff_file
            .content
            .contains("<target>¡Bienvenido a Polyglot, %@!</target>")
    );
    assert!(
        xliff_file
            .content
            .contains("<note>Greeting with term and attribute</note>")
    );
    assert!(
        xliff_file
            .content
            .contains("<source>%lld messages</source>")
    );
    assert!(
        xliff_file
            .content
            .contains("<target>%lld mensajes</target>")
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
}

#[test]
fn emits_valid_apple_plist_xml_with_warnings() {
    use std::io::Cursor;

    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("apple_plist", TargetFormat::ApplePlist)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::ApplePlist);
    assert_eq!(res.files.len(), 2);

    let en_plist = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.lproj/Localizable.plist"))
        .expect("en.lproj/Localizable.plist must exist");
    assert_valid_xml(&en_plist.content);
    let parsed_xml = plist::Value::from_reader(Cursor::new(en_plist.content.as_bytes()))
        .expect("XML plist must parse cleanly");
    let dict = parsed_xml.as_dictionary().expect("root must be dict");
    assert_eq!(
        dict.get("greeting").and_then(plist::Value::as_string),
        Some("Welcome to Polyglot, %@!")
    );
    assert_eq!(
        dict.get("greeting.tooltip")
            .and_then(plist::Value::as_string),
        Some("Open Polyglot settings")
    );
    assert_eq!(
        dict.get("inbox-count").and_then(plist::Value::as_string),
        Some("%lld messages")
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedComment)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
}

#[test]
fn emits_valid_mozilla_dtd_with_percent_escaping_and_warnings() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("mozilla_dtd", TargetFormat::MozillaDtd)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::MozillaDtd);
    assert_eq!(res.files.len(), 2);

    let en_dtd = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en/messages.dtd"))
        .expect("en/messages.dtd must exist");
    let es_dtd = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("es/messages.dtd"))
        .expect("es/messages.dtd must exist");

    assert!(
        en_dtd
            .content
            .contains("<!-- Greeting with term and attribute -->\n")
    );
    assert!(
        en_dtd
            .content
            .contains("<!ENTITY greeting \"Welcome to Polyglot, {user}!\">\n")
    );
    assert!(
        en_dtd
            .content
            .contains("<!ENTITY greeting.tooltip \"Open Polyglot settings\">\n")
    );
    assert!(
        en_dtd
            .content
            .contains("<!ENTITY inbox-count \"{count} messages\">\n")
    );
    assert!(
        en_dtd
            .content
            .contains("<!ENTITY special-chars \"It's &quot;@quoted&quot; on {date}.\">\n")
    );
    assert!(
        es_dtd
            .content
            .contains("<!ENTITY greeting \"¡Bienvenido a Polyglot, {user}!\">\n")
    );

    // Verify `%`, `&`, and `<` escaping for XML DTD parameter-entity safety.
    let mut esc_cfg = PolyglotConfig::default_sample_with_format("DtdEsc", SourceFormat::IcuV2);
    esc_cfg.project.locales = vec!["en".to_string()];
    esc_cfg.targets = vec![target("mozilla_dtd", TargetFormat::MozillaDtd)];
    let mut esc_raw = BTreeMap::new();
    esc_raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("locales/en.mf2"),
            "progress = 100% done & <ready>\n".to_string(),
        )],
    );
    let esc_cat = build_catalog_from_sources(&esc_cfg, &esc_raw).unwrap();
    let esc_rep = compile_catalog(&esc_cfg, &esc_cat, None).unwrap();
    assert!(
        esc_rep.targets[0].files[0]
            .content
            .contains("<!ENTITY progress \"100&#37; done &amp; &lt;ready>\">\n")
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedTermDefinition)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::FlattenedAttribute)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::LossyFunctionCall)
    );
}

#[test]
fn emits_valid_go_i18n_json_and_toml_with_plurals_and_descriptions() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("go_json", TargetFormat::GoI18nJson),
        target("go_toml", TargetFormat::GoI18nToml),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    // 1. JSON
    let json_res = &report.targets[0];
    assert_eq!(json_res.format, TargetFormat::GoI18nJson);
    let en_json_file = json_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("active.en.json"))
        .expect("active.en.json must exist");
    let en_json: serde_json::Value =
        serde_json::from_str(&en_json_file.content).expect("active.en.json must be valid JSON");
    assert_eq!(
        en_json["greeting"]["description"],
        "Greeting with term and attribute"
    );
    assert_eq!(
        en_json["greeting"]["other"],
        "Welcome to Polyglot, {{.user}}!"
    );
    assert_eq!(en_json["inbox-count"]["zero"], "No messages");
    assert_eq!(en_json["inbox-count"]["one"], "{{.count}} message");
    assert_eq!(en_json["inbox-count"]["other"], "{{.count}} messages");
    assert_eq!(en_json["liked"]["other"], "They liked your photo.");

    // 2. TOML
    let toml_res = &report.targets[1];
    assert_eq!(toml_res.format, TargetFormat::GoI18nToml);
    let es_toml_file = toml_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("active.es.toml"))
        .expect("active.es.toml must exist");
    let es_toml: toml::Value =
        toml::from_str(&es_toml_file.content).expect("active.es.toml must be valid TOML");
    assert_eq!(
        es_toml["greeting"]["other"].as_str(),
        Some("¡Bienvenido a Polyglot, {{.user}}!")
    );
    assert_eq!(
        es_toml["inbox-count"]["zero"].as_str(),
        Some("Sin mensajes")
    );
    assert_eq!(
        es_toml["inbox-count"]["one"].as_str(),
        Some("{{.count}} mensaje")
    );
    assert_eq!(
        es_toml["inbox-count"]["other"].as_str(),
        Some("{{.count}} mensajes")
    );

    // Non-plural selector (`liked`) emits UnsupportedSelector warning, while `[0]` maps natively to `zero`.
    assert!(
        json_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
    assert!(
        !json_res
            .diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
}

#[test]
fn emits_valid_compose_resources_xml_with_plurals_and_sanitized_ids() {
    let (cfg, catalog) =
        sample_catalog_and_config(vec![target("compose", TargetFormat::ComposeResources)]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::ComposeResources);
    assert_eq!(res.files.len(), 2);

    let en_xml = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("values/strings.xml"))
        .expect("values/strings.xml must exist");
    let es_xml = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("values-es/strings.xml"))
        .expect("values-es/strings.xml must exist");

    assert_valid_xml(&en_xml.content);
    assert_valid_xml(&es_xml.content);

    assert!(
        en_xml
            .content
            .contains(r#"<string name="greeting">Welcome to Polyglot, %1$s!</string>"#)
    );
    assert!(
        en_xml
            .content
            .contains(r#"<string name="greeting_tooltip">Open Polyglot settings</string>"#)
    );
    assert!(en_xml.content.contains(r#"<plurals name="inbox_count">"#));
    assert!(
        en_xml
            .content
            .contains(r#"<item quantity="one">%1$d message</item>"#)
    );
    assert!(
        en_xml
            .content
            .contains(r#"<item quantity="other">%1$d messages</item>"#)
    );
    assert!(
        es_xml
            .content
            .contains(r#"<string name="greeting">¡Bienvenido a Polyglot, %1$s!</string>"#)
    );
    assert!(
        es_xml
            .content
            .contains(r#"<item quantity="other">%1$d mensajes</item>"#)
    );

    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedExactNumericSelector)
    );
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );
}

#[test]
fn emits_valid_vue_i18n_json_and_yaml_with_pipe_plurals_and_safe_yaml_quoting() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("vue_json", TargetFormat::VueI18nJson),
        target("vue_yaml", TargetFormat::VueI18nYaml),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    // 1. JSON
    let json_res = &report.targets[0];
    assert_eq!(json_res.format, TargetFormat::VueI18nJson);
    let en_json_file = json_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.json"))
        .expect("en.json must exist");
    let en_json: serde_json::Value =
        serde_json::from_str(&en_json_file.content).expect("en.json must be valid JSON");
    assert_eq!(en_json["greeting"], "Welcome to Polyglot, {user}!");
    assert_eq!(en_json["greeting.tooltip"], "Open Polyglot settings");
    assert_eq!(
        en_json["inbox-count"],
        "No messages | {count} message | {count} messages"
    );
    assert_eq!(en_json["liked"], "They liked your photo.");

    // 2. YAML
    let yaml_res = &report.targets[1];
    assert_eq!(yaml_res.format, TargetFormat::VueI18nYaml);
    let en_yaml = yaml_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.yaml"))
        .expect("en.yaml must exist");
    assert!(
        en_yaml
            .content
            .contains("# Greeting with term and attribute\n")
    );
    assert!(
        en_yaml
            .content
            .contains("greeting: \"Welcome to Polyglot, {user}!\"\n")
    );
    assert!(
        en_yaml
            .content
            .contains("\"greeting.tooltip\": \"Open Polyglot settings\"\n")
    );
    assert!(
        en_yaml
            .content
            .contains("inbox-count: \"No messages | {count} message | {count} messages\"\n")
    );

    // Verify nested objects + reserved YAML keys (`yes`, `no`, `null`) are safely quoted.
    let mut nested_cfg =
        PolyglotConfig::default_sample_with_format("VueNested", SourceFormat::IcuV2);
    nested_cfg.project.locales = vec!["en".to_string()];
    nested_cfg.targets = vec![
        target("vue_json", TargetFormat::VueI18nJson),
        target("vue_yaml", TargetFormat::VueI18nYaml),
    ];
    let mut nested_raw = BTreeMap::new();
    nested_raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("locales/en.mf2"),
            "nav.home = Home\nconfirm.yes = Yes\nconfirm.no = No\n".to_string(),
        )],
    );
    let nested_cat = build_catalog_from_sources(&nested_cfg, &nested_raw).unwrap();
    let nested_rep = compile_catalog(&nested_cfg, &nested_cat, None).unwrap();
    let nested_json: serde_json::Value =
        serde_json::from_str(&nested_rep.targets[0].files[0].content).unwrap();
    assert_eq!(nested_json["nav"]["home"], "Home");
    assert_eq!(nested_json["confirm"]["yes"], "Yes");
    assert_eq!(nested_json["confirm"]["no"], "No");

    let nested_yaml = &nested_rep.targets[1].files[0].content;
    assert!(nested_yaml.contains("nav:\n  home: \"Home\"\n"));
    assert!(nested_yaml.contains("confirm:\n  \"yes\": \"Yes\"\n  \"no\": \"No\"\n"));
}

#[test]
fn emits_valid_java_properties_with_comments_escaping_and_icu_plurals() {
    let (cfg, catalog) = sample_catalog_and_config(vec![target(
        "java_properties",
        TargetFormat::JavaProperties,
    )]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();
    let res = &report.targets[0];
    assert_eq!(res.format, TargetFormat::JavaProperties);
    assert_eq!(res.files.len(), 2);

    let en = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("messages_en.properties"))
        .expect("messages_en.properties");
    assert!(en.content.contains("# Greeting with term and attribute"));
    assert!(
        en.content
            .contains("greeting = Welcome to Polyglot, {user}!")
    );
    assert!(
        en.content
            .contains("greeting.tooltip = Open Polyglot settings")
    );
    assert!(en.content.contains(
        "inbox-count = {count, plural, =0 {No messages} one {{count, number} message} other {{count, number} messages}}"
    ));

    let es = res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("messages_es.properties"))
        .expect("messages_es.properties");
    assert!(
        es.content
            .contains("greeting = ¡Bienvenido a Polyglot, {user}!")
    );

    // Verify escaping of special characters (newlines and backslashes)
    let mut esc_cfg = PolyglotConfig::default_sample_with_format("JavaEsc", SourceFormat::IcuV2);
    esc_cfg.project.locales = vec!["en".to_string()];
    esc_cfg.targets = vec![target("java_properties", TargetFormat::JavaProperties)];
    let mut esc_raw = BTreeMap::new();
    esc_raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("locales/en.mf2"),
            "# Multi-line note\nplugin-banner =\n    Line 1\n    Line 2\\\\end\n".to_string(),
        )],
    );
    let esc_cat = build_catalog_from_sources(&esc_cfg, &esc_raw).unwrap();
    let esc_rep = compile_catalog(&esc_cfg, &esc_cat, None).unwrap();
    let out = &esc_rep.targets[0].files[0].content;
    assert!(out.contains("# Multi-line note\nplugin-banner = Line 1\\nLine 2\\\\end\n"));
}

#[test]
fn emits_valid_yaml_ruby_i18n_php_array_laravel_json_and_gettext_pot() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("yaml", TargetFormat::Yaml),
        target("ruby_i18n", TargetFormat::RubyI18n),
        target("php_array", TargetFormat::PhpArray),
        target("laravel_json", TargetFormat::LaravelJson),
        target("gettext_pot", TargetFormat::GettextPot),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    // 1. Generic YAML
    let yaml_res = &report.targets[0];
    assert_eq!(yaml_res.format, TargetFormat::Yaml);
    let yaml_en = yaml_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.yaml"))
        .expect("en.yaml");
    assert!(
        yaml_en
            .content
            .contains("# Greeting with term and attribute")
    );
    assert!(
        yaml_en
            .content
            .contains("greeting: \"Welcome to Polyglot, {user}!\"")
    );
    assert!(yaml_en.content.contains("inbox-count:\n"));
    assert!(yaml_en.content.contains("  zero: \"No messages\""));

    // 2. Ruby i18n
    let ruby_res = &report.targets[1];
    assert_eq!(ruby_res.format, TargetFormat::RubyI18n);
    let ruby_en = ruby_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.yml"))
        .expect("en.yml");
    assert!(ruby_en.content.contains("\nen:\n"));
    assert!(
        ruby_en
            .content
            .contains("  greeting: \"Welcome to Polyglot, %{user}!\"")
    );
    assert!(ruby_en.content.contains("    one: \"%{count} message\""));

    // 3. PHP Arrays
    let php_res = &report.targets[2];
    assert_eq!(php_res.format, TargetFormat::PhpArray);
    let php_en = php_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en/messages.php"))
        .expect("en/messages.php");
    assert!(php_en.content.starts_with("<?php\n"));
    assert!(
        php_en
            .content
            .contains("// Greeting with term and attribute")
    );
    assert!(
        php_en
            .content
            .contains("'greeting' => 'Welcome to Polyglot, :user!',")
    );
    assert!(
        php_en.content.contains(
            "'inbox-count' => '{0} No messages|{1} :count message|[2,*] :count messages',"
        )
    );

    // 4. Laravel JSON
    let laravel_res = &report.targets[3];
    assert_eq!(laravel_res.format, TargetFormat::LaravelJson);
    let laravel_en = laravel_res
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.json"))
        .expect("en.json");
    let laravel_val: serde_json::Value = serde_json::from_str(&laravel_en.content).unwrap();
    assert_eq!(laravel_val["greeting"], "Welcome to Polyglot, :user!");
    assert_eq!(
        laravel_val["inbox-count"],
        "{0} No messages|{1} :count message|[2,*] :count messages"
    );

    // 5. GNU gettext PO Template (.pot)
    let pot_res = &report.targets[4];
    assert_eq!(pot_res.format, TargetFormat::GettextPot);
    assert_eq!(pot_res.files.len(), 1);
    let pot = &pot_res.files[0];
    assert_eq!(pot.relative_path, Path::new("messages.pot"));
    assert!(pot.content.contains("#. Greeting with term and attribute"));
    assert!(pot.content.contains("msgctxt \"greeting\""));
    assert!(
        pot.content
            .contains("msgid \"Welcome to Polyglot, {user}!\"")
    );
    assert!(pot.content.contains("msgstr \"\""));
    assert!(pot.content.contains("msgid_plural \"{count} messages\""));
    assert!(pot.content.contains("msgstr[0] \"\""));
}

#[test]
fn emits_valid_dotnet_resx_and_windows_resw_with_comments_and_warnings() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("dotnet_resx", TargetFormat::DotnetResx),
        target("windows_resw", TargetFormat::WindowsResw),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    let resx = &report.targets[0];
    assert_eq!(resx.format, TargetFormat::DotnetResx);
    let resx_en = resx
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("Strings.en.resx"))
        .expect("Strings.en.resx");
    assert!(resx_en.content.contains("<resheader name=\"resmimetype\">"));
    assert!(
        resx_en
            .content
            .contains("<data name=\"greeting\" xml:space=\"preserve\">")
    );
    assert!(
        resx_en
            .content
            .contains("<value>Welcome to Polyglot, {user}!</value>")
    );
    assert!(
        resx_en
            .content
            .contains("<comment>Greeting with term and attribute</comment>")
    );
    assert!(
        resx.diagnostics
            .iter()
            .any(|d| d.code == WarningCode::UnsupportedSelector)
    );

    let resw = &report.targets[1];
    assert_eq!(resw.format, TargetFormat::WindowsResw);
    let resw_es = resw
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("Strings/es/Resources.resw"))
        .expect("Strings/es/Resources.resw");
    assert!(
        resw_es
            .content
            .contains("<value>¡Bienvenido a Polyglot, {user}!</value>")
    );
}

#[test]
fn emits_valid_tier1_web_xliff_toml_and_neon_formats() {
    let (cfg, catalog) = sample_catalog_and_config(vec![
        target("xliff_v21", TargetFormat::XliffV21),
        target("xliff_v22", TargetFormat::XliffV22),
        target("toml", TargetFormat::Toml),
        target("chrome_json", TargetFormat::ChromeJson),
        target("react_intl_json", TargetFormat::ReactIntlJson),
        target("angular_translate_json", TargetFormat::AngularTranslateJson),
        target("nette_neon", TargetFormat::NetteNeon),
    ]);
    let report = compile_catalog(&cfg, &catalog, None).unwrap();

    let xlf21 = &report.targets[0].files[0];
    assert!(xlf21.content.contains("version=\"2.1\""));

    let xlf22 = &report.targets[1].files[0];
    assert!(xlf22.content.contains("version=\"2.2\""));

    let toml_en = report.targets[2]
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.toml"))
        .expect("en.toml");
    assert!(
        toml_en
            .content
            .contains("# Greeting with term and attribute")
    );
    assert!(
        toml_en
            .content
            .contains("greeting = \"Welcome to Polyglot, {user}!\"")
    );

    let chrome_en = report.targets[3]
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("_locales/en/messages.json"))
        .expect("_locales/en/messages.json");
    assert!(chrome_en.content.contains("$USER$"));
    assert!(
        chrome_en
            .content
            .contains("\"description\": \"Greeting with term and attribute\"")
    );

    let react_en = report.targets[4]
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.json"))
        .expect("react_intl en.json");
    assert!(
        react_en
            .content
            .contains("\"defaultMessage\": \"Welcome to Polyglot, {user}!\"")
    );
    assert!(
        react_en
            .content
            .contains("\"description\": \"Greeting with term and attribute\"")
    );

    let angular_en = report.targets[5]
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.json"))
        .expect("angular en.json");
    assert!(
        angular_en
            .content
            .contains("Welcome to Polyglot, {{user}}!")
    );

    let neon_en = report.targets[6]
        .files
        .iter()
        .find(|f| f.relative_path == Path::new("en.neon"))
        .expect("en.neon");
    assert!(
        neon_en
            .content
            .contains("# Greeting with term and attribute")
    );
    assert!(
        neon_en
            .content
            .contains("greeting: \"Welcome to Polyglot, {user}!\"")
    );
}
