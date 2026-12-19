//! Comprehensive integration tests targeting high line coverage across all
//! `crates/polyglot-lib/src/importers/*` modules.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use indexmap::IndexMap;
use polyglot_lib::importers::{
    apple, common, json_formats, php_yaml, text_formats, web_formats, xml_formats,
};
use polyglot_lib::ir::{LocaleResource, PatternElement};
use polyglot_lib::{
    DuplicateKeyStrategy, ImportOptions, ImportSelection, KeyConflictResolution, SourceFormat,
    TargetFormat, analyze_import_duplicates, import_sources, scan_directory_for_imports,
    write_imported_project,
};
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::tempdir;
use unic_langid::LanguageIdentifier;

fn new_locales() -> IndexMap<LanguageIdentifier, LocaleResource> {
    IndexMap::new()
}

// ============================================================================
// importers/common.rs
// ============================================================================

#[test]
fn common_locale_and_stem_inference_edge_cases() {
    // Base.lproj returns None; invalid.lproj falls through to filename
    assert_eq!(
        common::infer_locale_from_path(Path::new("Base.lproj/Localizable.strings")),
        None
    );
    assert_eq!(
        common::infer_locale_from_path(Path::new("notalocale.lproj/fr.json")),
        Some("fr".to_string())
    );
    // Dot-separated segments from right to left
    assert_eq!(
        common::infer_locale_from_path(Path::new("dir/active.fr-CA.toml")),
        Some("fr-CA".to_string())
    );
    // Underscore-separated 3+ parts with last two forming locale
    assert_eq!(
        common::infer_locale_from_path(Path::new("dir/my_app_pt_BR.arb")),
        Some("pt-BR".to_string())
    );
    // Android values qualifiers: b+ and -rXX
    assert_eq!(
        common::parse_android_values_qualifier("b+sr+Latn"),
        Some("sr-Latn".to_string())
    );
    assert_eq!(
        common::parse_android_values_qualifier("pt-rBR"),
        Some("pt-BR".to_string())
    );
    assert_eq!(
        common::infer_locale_from_path(Path::new("res/values-pt-rBR/strings.xml")),
        Some("pt-BR".to_string())
    );

    // infer_logical_stem edge cases
    assert_eq!(
        common::infer_logical_stem(Path::new("app.notalocale.json")),
        "app_notalocale"
    );
    assert_eq!(
        common::infer_logical_stem(Path::new("my_app_pt_BR.arb")),
        "my_app"
    );
    assert_eq!(
        common::infer_logical_stem(Path::new("my_app_en.arb")),
        "my_app"
    );
    assert_eq!(
        common::infer_logical_stem(Path::new("my_app_foo.arb")),
        "my_app_foo"
    );
    assert_eq!(
        common::infer_logical_stem(Path::new("my app!@#.json")),
        "my_app"
    );
    assert_eq!(
        common::infer_logical_stem(Path::new("!!!.json")),
        "messages"
    );
}

#[test]
fn common_icu_v1_quoting_markup_and_select_edge_cases() {
    // Single-quote escaping: '', '{literal}', '' inside quoted, literal ', unterminated '{
    let p1 =
        common::parse_icu_v1_pattern("It''s '{not_var}' and '{it''s}' 'plain' '{unterm", false);
    assert!(!p1.elements.is_empty());

    // Markup parsing: open, close, standalone, invalid tags
    let p2 = common::parse_icu_v1_pattern("<b>Bold</b><br/> <> <a<b <a{b <bad tag> <ok-1>", true);
    assert!(
        p2.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Markup { name, .. } if name == "b"))
    );
    assert!(
        p2.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Markup { name, .. } if name == "br"))
    );

    // Empty braces {} and unmatched {foo
    let p3 = common::parse_icu_v1_pattern("{ } and {unmatched", false);
    assert!(!p3.elements.is_empty());

    // Date, time, datetime, unknown arg type
    let p4 = common::parse_icu_v1_pattern(
        "{d, date, short} {t, time} {dt, datetime} {x, custom_type}",
        false,
    );
    assert!(p4.elements.len() >= 4);

    // Plural with offset, =0, #, quotes inside brace scan, no other (last becomes default)
    let p5 = common::parse_icu_v1_pattern(
        "{count, plural, offset:1 =0 {none} one {'{' # '' 'a' '{x}'}   }",
        false,
    );
    assert!(matches!(p5.elements[0], PatternElement::Select { .. }));

    // Plural with empty variants, select with variants, select with empty variants
    let p6 = common::parse_icu_v1_pattern(
        "{c, plural, } {g, select, male {He} female {She} other {They}} {e, select, }",
        false,
    );
    assert!(
        p6.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Select { .. }))
    );

    // Malformed plural variants: missing '{' after key falls back to Variable("c"),
    // while unclosed '{' keeps raw text verbatim.
    let p7 = common::parse_icu_v1_pattern("{c, plural, one no_brace}", false);
    assert_eq!(p7.elements, vec![PatternElement::Variable("c".to_string())]);
    let p8 = common::parse_icu_v1_pattern("{c, plural, one {unclosed", false);
    assert_eq!(
        p8.elements,
        vec![PatternElement::Text(
            "{c, plural, one {unclosed".to_string()
        )]
    );

    // Unterminated quote inside brace scan unescapes `'{` -> `{` and keeps the rest as text.
    let p9 = common::parse_icu_v1_pattern("{c, plural, one {'{unterminated", false);
    assert_eq!(
        p9.elements,
        vec![PatternElement::Text(
            "{c, plural, one {{unterminated".to_string()
        )]
    );
}

#[test]
fn common_printf_mustache_brace_and_helpers() {
    // Printf: %%, %(name)s, %(count)d, truncated %(name), trailing %, %12, invalid %!
    let pf = common::parse_printf_pattern("100%% %(user)s %(n)d %(cut) %12 %! %");
    assert!(
        pf.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Variable(v) if v == "user"))
    );
    assert!(
        pf.elements
            .iter()
            .any(|e| matches!(e, PatternElement::FunctionCall { name, .. } if name == "NUMBER"))
    );

    // Mustache: unclosed {{ and empty {{}}
    let mu = common::parse_mustache_pattern("Hi {{}} {{unclosed");
    assert!(!mu.elements.is_empty());

    // Brace: {{ escaped, }} escaped, invalid {not valid!}
    let br = common::parse_brace_pattern("{{escaped}} {not valid!} {ok}");
    assert!(
        br.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Variable(v) if v == "ok"))
    );

    // sanitize_var_name empty
    assert_eq!(common::sanitize_var_name(""), "arg");

    // merge_text_elements adjacent Text
    let merged = common::merge_text_elements(vec![
        PatternElement::Text("hello ".to_string()),
        PatternElement::Text("world".to_string()),
    ]);
    assert_eq!(merged.elements.len(), 1);

    // text_pattern empty and non-empty
    assert!(common::text_pattern("").elements.is_empty());
    assert_eq!(common::text_pattern("hi").elements.len(), 1);
}

// ============================================================================
// importers/web_formats.rs
// ============================================================================

#[test]
fn web_formats_toml_chrome_react_angular_neon_edge_cases() {
    let mut locales = new_locales();
    let p = Path::new("test.toml");

    // Invalid TOML
    assert!(
        web_formats::import_generic_toml(
            p,
            "not valid = [",
            "en",
            SourceFormat::IcuV2,
            &mut locales
        )
        .is_err()
    );
    // Invalid locale
    web_formats::import_generic_toml(
        p,
        "k = \"v\"",
        "!!!invalid!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    // Nested table, comments, blank lines clearing pending comment, non-string value, leaf comment
    let toml_src = r#"
# Dropped comment

# Section comment
[section]
# Greeting comment
hello = "Hello {name}"
count = 42

[section.sub]
leaf = "Leaf value"
"#;
    web_formats::import_generic_toml(p, toml_src, "en", SourceFormat::IcuV2, &mut locales).unwrap();
    let en: LanguageIdentifier = "en".parse().unwrap();
    assert!(locales[&en].messages.contains_key("section.hello"));
    assert!(locales[&en].messages.contains_key("section.sub.leaf"));

    // Chrome JSON edge cases
    let cp = Path::new("messages.json");
    web_formats::import_chrome_json(cp, "[]", "en", SourceFormat::IcuV2, &mut locales).unwrap();
    web_formats::import_chrome_json(cp, "{}", "!!!bad!!!", SourceFormat::IcuV2, &mut locales)
        .unwrap();
    let chrome_src = r#"{
        "$comment": "skip",
        "not_obj": "skip",
        "no_msg": { "description": "only desc" },
        "ok": {
            "message": "Cost $$5 for $USER$ and $bad token$ tail",
            "description": "Price note"
        }
    }"#;
    web_formats::import_chrome_json(cp, chrome_src, "en", SourceFormat::IcuV2, &mut locales)
        .unwrap();
    assert!(locales[&en].messages.contains_key("ok"));

    // React Intl JSON edge cases
    let rp = Path::new("react.json");
    web_formats::import_react_intl_json(rp, "[]", "en", SourceFormat::IcuV2, &mut locales).unwrap();
    web_formats::import_react_intl_json(rp, "{}", "!!!bad!!!", SourceFormat::IcuV2, &mut locales)
        .unwrap();
    let react_src = r#"{
        "$comment": "skip",
        "not_obj": 123,
        "missing_default": { "description": "no defaultMessage" },
        "react_ok": { "defaultMessage": "Hi {name}", "description": "Greeting" }
    }"#;
    web_formats::import_react_intl_json(rp, react_src, "en", SourceFormat::IcuV2, &mut locales)
        .unwrap();
    assert!(locales[&en].messages.contains_key("react_ok"));

    // Angular Translate JSON edge cases
    let ap = Path::new("ngx.json");
    web_formats::import_angular_translate_json(ap, "[]", "en", SourceFormat::IcuV2, &mut locales)
        .unwrap();
    web_formats::import_angular_translate_json(
        ap,
        "{}",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let ngx_src = r#"{
        "$comment": "skip",
        "num": 42,
        "nav": { "home": "Home {{user}}" }
    }"#;
    web_formats::import_angular_translate_json(
        ap,
        ngx_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("nav.home"));

    // Nette NEON with tab indentation
    let np = Path::new("messages.neon");
    let neon_src = "section:\n\ttitle: Hello\n\t\tnested: World\n";
    web_formats::import_nette_neon(np, neon_src, "en", SourceFormat::IcuV2, &mut locales).unwrap();
    assert!(locales[&en].messages.contains_key("section.title"));
}

// ============================================================================
// importers/json_formats.rs
// ============================================================================

#[test]
fn json_formats_edge_cases() {
    let mut locales = new_locales();
    let en: LanguageIdentifier = "en".parse().unwrap();

    // Flutter ARB: no locale -> Ok(None), invalid locale -> Ok(Some), fallback locale, non-string val
    let arb_path = Path::new("app.arb");
    assert_eq!(
        json_formats::import_flutter_arb(
            arb_path,
            r#"{"k": "v"}"#,
            None,
            SourceFormat::IcuV2,
            &mut locales
        )
        .unwrap(),
        None
    );
    assert_eq!(
        json_formats::import_flutter_arb(
            arb_path,
            r#"{"@@locale": "!!!bad!!!", "k": "v"}"#,
            None,
            SourceFormat::IcuV2,
            &mut locales,
        )
        .unwrap(),
        Some("!!!bad!!!".to_string())
    );
    assert_eq!(
        json_formats::import_flutter_arb(
            arb_path,
            r#"{"num": 123, "arb_ok": "Hello"}"#,
            Some("en"),
            SourceFormat::IcuV2,
            &mut locales,
        )
        .unwrap(),
        Some("en".to_string())
    );
    assert!(locales[&en].messages.contains_key("arb_ok"));

    // ICU v1 JSON: invalid locale + non-string value
    json_formats::import_icu_v1_json(
        Path::new("en.json"),
        r#"{"a": "b"}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_icu_v1_json(
        Path::new("en.json"),
        r#"{"num": 99, "icu1": "Hi {name}"}"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();

    // ICU v2: invalid locale, .mf2 file path, and .json fallback to icu_v1 on unparseable MF2
    json_formats::import_icu_v2(
        Path::new("en.json"),
        r#"{}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_icu_v2(
        Path::new("messages.mf2"),
        "# Resource comment\nmf2_key = Hello {$name}\n",
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("mf2_key"));
    json_formats::import_icu_v2(
        Path::new("en.json"),
        r#"{"": "fallback text", "bad key!": "Hello {name}"}"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();

    // i18next: invalid locale + lone _one key without _other
    json_formats::import_i18next_json(
        Path::new("en.json"),
        r#"{}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_i18next_json(
        Path::new("en.json"),
        r#"{"lone_one": "Just one"}"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("lone_one"));

    // next-intl & resjson: invalid locale + non-string value
    json_formats::import_next_intl_json(
        Path::new("en.json"),
        r#"{}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_windows_resjson(
        Path::new("en.resjson"),
        r#"{}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_windows_resjson(
        Path::new("en.resjson"),
        r#"{"num": 5, "res_ok": "Hi"}"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();

    // go-i18n JSON: invalid locale, string value, translation field, empty obj, array layout, scalar root
    json_formats::import_go_i18n_json(
        Path::new("go.json"),
        r#"{}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_go_i18n_json(
        Path::new("go.json"),
        r#"{"plain": "Hi {{.Name}}", "trans": {"translation": "Translated", "description": "Note"}, "empty": {}}"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_go_i18n_json(
        Path::new("go_arr.json"),
        r#"[42, {"no_id": "x"}, {"ID": "arr_id", "translation": "From array"}, {"id": "empty_arr"}]"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    json_formats::import_go_i18n_json(
        Path::new("go_num.json"),
        "123",
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("plain"));
    assert!(locales[&en].messages.contains_key("trans"));
    assert!(locales[&en].messages.contains_key("arr_id"));

    // Vue I18n JSON: invalid locale, 3-part plural, 4-part pipe fallback
    json_formats::import_vue_i18n_json(
        Path::new("vue.json"),
        r#"{}"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let p3 = json_formats::parse_vue_pattern("no apples | one apple | {count} apples");
    assert!(matches!(p3.elements[0], PatternElement::Select { .. }));
    let p4 = json_formats::parse_vue_pattern("a | b | c | d");
    assert!(!matches!(p4.elements[0], PatternElement::Select { .. }));
}

// ============================================================================
// importers/apple.rs
// ============================================================================

#[test]
fn apple_xcstrings_strings_stringsdict_plist_xcloc_edge_cases() {
    let mut locales = new_locales();
    let mut diags = Vec::new();
    let en: LanguageIdentifier = "en".parse().unwrap();

    // xcstrings: missing "strings"
    assert_eq!(
        apple::import_apple_xcstrings(
            Path::new("empty.xcstrings"),
            r#"{"sourceLanguage": "en"}"#,
            SourceFormat::IcuV2,
            &mut locales,
            &mut diags,
        )
        .unwrap(),
        Some("en".to_string())
    );

    // xcstrings: untranslated key, invalid locale, empty localization, plural without other & missing value
    let xc_src = r#"{
        "sourceLanguage": "en",
        "strings": {
            "untranslated_key": { "comment": "Source only" },
            "bad_loc_key": {
                "localizations": {
                    "!!!bad!!!": { "stringUnit": { "value": "x" } },
                    "en": {}
                }
            },
            "plural_no_other": {
                "localizations": {
                    "en": {
                        "variations": {
                            "plural": {
                                "zero": {},
                                "one": { "stringUnit": { "value": "%d item" } }
                            }
                        }
                    }
                }
            },
            "plural_empty_fallback": {
                "localizations": {
                    "en": {
                        "variations": { "plural": { "one": {} } },
                        "stringUnit": { "value": "Fallback" }
                    }
                }
            }
        }
    }"#;
    apple::import_apple_xcstrings(
        Path::new("Localizable.xcstrings"),
        xc_src,
        SourceFormat::IcuV2,
        &mut locales,
        &mut diags,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("untranslated_key"));
    assert!(locales[&en].messages.contains_key("plural_no_other"));
    assert!(locales[&en].messages.contains_key("plural_empty_fallback"));
    assert!(!diags.is_empty());

    // .strings: invalid locale + lexer edge cases
    apple::import_apple_strings(
        Path::new("Localizable.strings"),
        "\"a\" = \"b\";",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let strings_src = r#"
/* Multi-line
   block comment */
// Line comment 1
// Line comment 2
"k1"
= "line1\n\r\t\"\\\x
line2"
"orphan_no_eq"
"missing_val" = ;
@
/* unclosed comment"#;
    let parsed = apple::parse_dot_strings(strings_src);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].0, "k1");

    // .stringsdict direct import: non-dict root, non-dict entry, empty variants, plural without other
    apple::import_apple_strings(
        Path::new("bad.stringsdict"),
        r#"<?xml version="1.0"?><plist version="1.0"><array/></plist>"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let sd_src = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
    <key>not_a_dict</key><string>skip</string>
    <key>empty_rules</key>
    <dict>
        <key>NSStringLocalizedFormatKey</key><string>%#@n@</string>
        <key>not_rule_dict</key><string>skip</string>
    </dict>
    <key>no_other_plural</key>
    <dict>
        <key>NSStringLocalizedFormatKey</key><string>%#@n@</string>
        <key>n</key>
        <dict>
            <key>one</key><string>%d item</string>
        </dict>
    </dict>
</dict>
</plist>"#;
    apple::import_apple_strings(
        Path::new("Localizable.stringsdict"),
        sd_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("no_other_plural"));

    // .plist: non-dict root, invalid locale, non-string value
    apple::import_apple_plist(
        Path::new("arr.plist"),
        r#"<?xml version="1.0"?><plist version="1.0"><array/></plist>"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    apple::import_apple_plist(
        Path::new("d.plist"),
        r#"<?xml version="1.0"?><plist version="1.0"><dict><key>a</key><string>b</string></dict></plist>"#,
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    apple::import_apple_plist(
        Path::new("d.plist"),
        r#"<?xml version="1.0"?><plist version="1.0"><dict><key>num</key><integer>5</integer><key>ok</key><string>v</string></dict></plist>"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();

    // .xcloc without contents.json (derives dev_region from xliff) and with invalid UTF-8 xliff (IO error)
    let tmp = tempdir().unwrap();
    let bundle = tmp.path().join("NoContents.xcloc");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(
        bundle.join("en.xliff"),
        r#"<xliff version="1.2"><file source-language="en" target-language="fr"><body><trans-unit id="hi"><source>Hi</source><target>Salut</target></trans-unit></body></file></xliff>"#,
    )
    .unwrap();
    let dev =
        apple::import_apple_xcloc(&bundle, SourceFormat::IcuV2, &mut locales, &mut diags).unwrap();
    assert_eq!(dev.as_deref(), Some("en"));

    let bad_bundle = tmp.path().join("BadUtf8.xcloc");
    std::fs::create_dir_all(&bad_bundle).unwrap();
    std::fs::write(bad_bundle.join("bad.xlf"), [0xff, 0xfe, 0xfd]).unwrap();
    assert!(
        apple::import_apple_xcloc(&bad_bundle, SourceFormat::IcuV2, &mut locales, &mut diags)
            .is_err()
    );
}

// ============================================================================
// importers/xml_formats.rs
// ============================================================================

#[test]
fn xml_formats_android_xliff_qt_wix_xaml_resx_edge_cases() {
    let mut locales = new_locales();
    let mut diags = Vec::new();
    let en: LanguageIdentifier = "en".parse().unwrap();

    // Android XML: invalid locale, GeneralRef, CData, escapes, quoted string, plural without other, malformed XML
    xml_formats::import_android_xml(
        Path::new("strings.xml"),
        "<resources/>",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let android_xml = r#"<resources>
        <string name="quoted">"Hi &amp; &lt; &gt; &quot; &apos; &#65; &custom; \n\t\'\"\\\@\?\z"</string>
        <string name="cdata"><![CDATA[Raw <text>]]></string>
        <string>no_name</string>
        <plurals name="items_no_other">
            <item quantity="one">&amp; <![CDATA[1 item]]></item>
            <item>no_qty</item>
        </plurals>
        <plurals name="empty_plurals"></plurals>
    </resources>"#;
    xml_formats::import_android_xml(
        Path::new("strings.xml"),
        android_xml,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("quoted"));
    assert!(locales[&en].messages.contains_key("cdata"));
    assert!(locales[&en].messages.contains_key("items_no_other"));
    assert!(
        xml_formats::import_android_xml(
            Path::new("bad.xml"),
            "<resources><string></resources>",
            "en",
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );

    // XLIFF: GeneralRef in source, target, note; invalid locale; malformed XML
    let xliff_xml = r#"<xliff version="1.2">
        <file source-language="en" target-language="fr">
            <body>
                <trans-unit id="u1">
                    <source>A &amp; B</source>
                    <target>A &amp; B</target>
                    <note>Note &amp; info</note>
                </trans-unit>
            </body>
        </file>
    </xliff>"#;
    xml_formats::import_xliff_str(
        Path::new("a.xlf"),
        xliff_xml,
        None,
        SourceFormat::IcuV2,
        &mut locales,
        &mut diags,
    )
    .unwrap();
    assert!(
        xml_formats::import_xliff_str(
            Path::new("bad.xlf"),
            "<xliff><file></xliff>",
            None,
            SourceFormat::IcuV2,
            &mut locales,
            &mut diags,
        )
        .is_err()
    );

    // Qt TS: GeneralRef in all tags, no context/id, empty translation fallback to source, 3+ numerusform, %n and %1, malformed XML
    let qt_xml = r#"<TS version="2.1" language="fr">
        <extra/>
        <context>
            <name>Ctx &amp; 1</name>
            <message>
                <source>Hello &amp; %1</source>
                <translation></translation>
                <comment>Cmt &amp; 1</comment>
            </message>
            <message id="num3" numerus="yes">
                <source>Items</source>
                <translation>
                    <numerusform>Zero &amp; %n</numerusform>
                    <numerusform>One %n</numerusform>
                    <numerusform>Many %n items %1 done</numerusform>
                </translation>
            </message>
        </context>
        <context>
            <message>
                <source>BareSource</source>
                <translation>Bare &amp; Trans</translation>
            </message>
        </context>
    </TS>"#;
    xml_formats::import_qt_ts(
        Path::new("app.ts"),
        qt_xml,
        None,
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let fr: LanguageIdentifier = "fr".parse().unwrap();
    assert!(locales[&fr].messages.contains_key("num3"));
    assert!(locales[&fr].messages.contains_key("BareSource"));
    assert!(
        xml_formats::import_qt_ts(
            Path::new("bad.ts"),
            "<TS><context></TS>",
            None,
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );

    // WiX WXL: Start/Text/GeneralRef/End <String>, unknown tag, invalid culture, malformed XML
    let wxl_xml = r#"<WixLocalization Culture="de-DE">
        <Other/>
        <String Id="wix_body">Hello &amp; {name}</String>
    </WixLocalization>"#;
    xml_formats::import_wix_wxl(
        Path::new("de.wxl"),
        wxl_xml,
        None,
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    xml_formats::import_wix_wxl(
        Path::new("bad_cult.wxl"),
        r#"<WixLocalization Culture="!!!bad!!!"><String Id="a" Value="b"/></WixLocalization>"#,
        None,
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(
        xml_formats::import_wix_wxl(
            Path::new("bad.wxl"),
            "<WixLocalization><String></WixLocalization>",
            None,
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );

    // WPF XAML: invalid locale, GeneralRef, malformed XML
    xml_formats::import_wpf_xaml(
        Path::new("a.xaml"),
        "<ResourceDictionary/>",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    xml_formats::import_wpf_xaml(
        Path::new("a.xaml"),
        r#"<ResourceDictionary><sys:String x:Key="x_amp">A &amp; B</sys:String></ResourceDictionary>"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(
        xml_formats::import_wpf_xaml(
            Path::new("bad.xaml"),
            "<ResourceDictionary><sys:String></ResourceDictionary>",
            "en",
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );

    // RESX/RESW: invalid locale, binary data skipped, GeneralRef & CData, missing value, malformed XML
    xml_formats::import_resx_or_resw(
        Path::new("a.resx"),
        "<root/>",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let resx_xml = r#"<root>
        <data name="img" type="System.Drawing.Bitmap"><value>bin</value></data>
        <data name="missing_val"><comment>only comment</comment></data>
        <data name="resx_ok"><value>A &amp; <![CDATA[B]]></value><comment>Note &amp; 1</comment></data>
    </root>"#;
    xml_formats::import_resx_or_resw(
        Path::new("a.resx"),
        resx_xml,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("resx_ok"));
    assert!(!locales[&en].messages.contains_key("img"));
    assert!(
        xml_formats::import_resx_or_resw(
            Path::new("bad.resx"),
            "<root><data></root>",
            "en",
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );
}

// ============================================================================
// importers/text_formats.rs
// ============================================================================

#[test]
fn text_formats_po_csv_toml_yaml_rc_dtd_ftl_properties_edge_cases() {
    let mut locales = new_locales();
    let tmp = tempdir().unwrap();
    let en: LanguageIdentifier = "en".parse().unwrap();

    // Gettext PO: missing file error, no Language header (None and fallback), invalid locale, comments, 3-form plural
    assert!(
        text_formats::import_gettext_po(
            &tmp.path().join("missing.po"),
            Some("en"),
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );
    let po_no_lang = tmp.path().join("no_lang.po");
    std::fs::write(
        &po_no_lang,
        r#"msgid ""
msgstr ""
"Content-Type: text/plain; charset=UTF-8\n"

# Translator comment
#. Extracted comment
msgid "hello"
msgstr "Hello"

msgid "no_comment"
msgstr "Plain"

msgid "item"
msgid_plural "items"
msgstr[0] "zero %d"
msgstr[1] "one %d"
msgstr[2] "many %d"
"#,
    )
    .unwrap();
    assert_eq!(
        text_formats::import_gettext_po(&po_no_lang, None, SourceFormat::IcuV2, &mut locales)
            .unwrap(),
        None
    );
    assert_eq!(
        text_formats::import_gettext_po(
            &po_no_lang,
            Some("!!!bad!!!"),
            SourceFormat::IcuV2,
            &mut locales
        )
        .unwrap(),
        Some("!!!bad!!!".to_string())
    );
    text_formats::import_gettext_po(&po_no_lang, Some("en"), SourceFormat::IcuV2, &mut locales)
        .unwrap();
    assert!(locales[&en].messages.contains_key("hello"));
    assert!(locales[&en].messages.contains_key("item"));

    // CSV: non-locale header column, empty key row, short row, empty cell
    let csv_src = "key,extra_col,en,fr\n,ignored,a,b\nshort_row,x\nempty_fr,x,Hello,\n";
    text_formats::import_tabular(
        Path::new("t.csv"),
        csv_src,
        b',',
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("empty_fr"));

    // Go i18n TOML: parse error, invalid locale, top-level string, empty table, non-table value
    assert!(
        text_formats::import_go_i18n_toml(
            Path::new("bad.toml"),
            "invalid = [",
            "en",
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );
    text_formats::import_go_i18n_toml(
        Path::new("ok.toml"),
        "a = \"b\"",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let go_toml = "top = \"Hi {{.Name}}\"\nnum = 42\n[empty_tbl]\ndescription = \"none\"\n";
    text_formats::import_go_i18n_toml(
        Path::new("ok.toml"),
        go_toml,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("top"));

    // Vue I18n YAML & parse_yaml_mappings: invalid locale, multi-line comments, block scalars | and >,
    // quoted keys with escapes, single-quoted scalars, invalid line without ':'
    text_formats::import_vue_i18n_yaml(
        Path::new("v.yaml"),
        "a: b",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let yaml_src = r#"# Comment 1
# Comment 2
not_a_kv_line
"escaped\"key": "val\n\r\t\"\\\x"
'single:key': 'it''s'
literal: |
  line 1

  line 2
folded: >
  hello
  world
parent:
  child: a:b
sibling: after_dedent
"#;
    let parsed_yaml = text_formats::parse_yaml_mappings(yaml_src);
    assert!(parsed_yaml.iter().any(|(k, _, _, _)| k == "literal"));
    assert!(parsed_yaml.iter().any(|(k, _, _, _)| k == "folded"));
    assert!(parsed_yaml.iter().any(|(k, _, _, _)| k == "sibling"));

    // Windows RC: invalid locale, /* comment */, missing id, doubled "", backslash escapes
    text_formats::import_windows_rc(
        Path::new("a.rc"),
        "STRINGTABLE\nBEGIN\nEND\n",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let rc_src = r#"STRINGTABLE
BEGIN
    /* Block note */
    ""
    IDS_ESC "Quote ""here"" \n\t\\\"\x"
END"#;
    text_formats::import_windows_rc(
        Path::new("a.rc"),
        rc_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("IDS_ESC"));

    // Mozilla DTD: invalid locale, stray tag, malformed entities, unclosed comment/entity
    text_formats::import_mozilla_dtd(
        Path::new("a.dtd"),
        "",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let dtd_src = "<stray><!ENTITY bad1 noquotes><!ENTITY bad2 \"><!ENTITY ok 'hi'><!-- unclosed";
    text_formats::import_mozilla_dtd(
        Path::new("a.dtd"),
        dtd_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let dtd_unclosed_ent = "<!ENTITY unclosed \"abc";
    text_formats::import_mozilla_dtd(
        Path::new("b.dtd"),
        dtd_unclosed_ent,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("ok"));

    // Fluent FTL: invalid locale, resource comment
    text_formats::import_fluent_ftl(
        Path::new("a.ftl"),
        "k = v",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    text_formats::import_fluent_ftl(
        Path::new("a.ftl"),
        "### File header\nftl_k = Hello\n",
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("ftl_k"));

    // Java properties: invalid locale, no comment, escaped key, empty key, key-only, escapes, trailing continuation
    text_formats::import_java_properties(
        Path::new("a.properties"),
        "a=b",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let props_src =
        "=empty_key\njustkey\na\\:b = line\\n\\r\\t\\f\\u0041\\u12\\uZZZZ\\x\\\ncontinued\\";
    text_formats::import_java_properties(
        Path::new("a.properties"),
        props_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("a:b"));
    assert!(locales[&en].messages.contains_key("justkey"));
}

// ============================================================================
// importers/php_yaml.rs
// ============================================================================

#[test]
fn php_yaml_laravel_and_pot_edge_cases() {
    let mut locales = new_locales();
    let en: LanguageIdentifier = "en".parse().unwrap();

    // YAML/Ruby: empty content, invalid locale, non-plural sibling, single plural leaf,
    // dedent, no-colon line, empty key, anchor/alias, quoted keys/values, escapes
    php_yaml::import_yaml_or_ruby(
        Path::new("empty.yaml"),
        "# only comment\n",
        "en",
        false,
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    php_yaml::import_yaml_or_ruby(
        Path::new("badloc.yaml"),
        "a: b\n",
        "!!!bad!!!",
        false,
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let yaml_src = r#"not_a_kv
"": empty_key_val
anchor: &myanchor
alias: *myanchor
mixed:
  title: Items
  one: One item
lone_plural:
  one: Lone one
"esc\"key": "val\n\r\t\"\\\x"
'single:key': 'it''s'
after_dedent: plain:colon
"#;
    php_yaml::import_yaml_or_ruby(
        Path::new("en.yaml"),
        yaml_src,
        "en",
        false,
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("mixed.title"));
    assert!(locales[&en].messages.contains_key("lone_plural.one"));

    // parse_yaml_placeholder_pattern: %{bad!}, %sym%, %123%, {brace}
    let yp = php_yaml::parse_yaml_placeholder_pattern("%{bad!} %sym% %123% {brace} %{ok}", true);
    assert!(
        yp.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Variable(v) if v == "sym"))
    );
    assert!(
        yp.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Variable(v) if v == "brace"))
    );
    assert!(
        yp.elements
            .iter()
            .any(|e| matches!(e, PatternElement::Variable(v) if v == "ok"))
    );

    // Laravel JSON: non-object root, invalid locale, non-string value
    php_yaml::import_laravel_json(
        Path::new("l.json"),
        "[]",
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    php_yaml::import_laravel_json(
        Path::new("l.json"),
        "{}",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    php_yaml::import_laravel_json(
        Path::new("l.json"),
        r#"{"num": 1, "ok": "Hi :name"}"#,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();

    // Laravel plural patterns: {0}|{1}|{2}|[3,*], {0}|{1} (no default), 3-part plain pipe
    let lp1 = php_yaml::parse_laravel_pattern("{0} None|{1} One|{2} Two|[3,*] Many :count");
    assert!(matches!(lp1.elements[0], PatternElement::Select { .. }));
    let lp2 = php_yaml::parse_laravel_pattern("{0} None|{1} One");
    assert!(matches!(lp2.elements[0], PatternElement::Select { .. }));
    let lp3 = php_yaml::parse_laravel_pattern("none|one|many");
    assert!(matches!(lp3.elements[0], PatternElement::Select { .. }));

    // PHP array: invalid locale, no return, legacy array(...), nested, concat, comments, unknown exprs, escapes, unclosed string
    php_yaml::import_php_array(
        Path::new("a.php"),
        "<?php return [];",
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    php_yaml::import_php_array(
        Path::new("no_ret.php"),
        "<?php $x = 1;",
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let php_src = r#"<?php
# Hash comment
/* Block comment */
return array(
    // Line 1
    # Line 2
    'concat' => 'hello ' . 'world',
    'nested' => array(
        'dq' => "a\n\r\t\"\\\$\x",
        'sq' => 'it\'s \\ \n',
    ),
    'no_arrow'
    'unknown_fn' => foo(1, [2, (3)]),
    'unknown_end' => bar(1)
    123,
);"#;
    php_yaml::import_php_array(
        Path::new("a.php"),
        php_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    // Bracket array with unknown expr ending at ']' and unclosed string
    let php_src2 = "<?php return ['unk' => foo([1]), 'last' => 99]; 'unclosed";
    php_yaml::import_php_array(
        Path::new("b.php"),
        php_src2,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("concat"));
    assert!(locales[&en].messages.contains_key("nested.dq"));
    assert!(locales[&en].messages.contains_key("nested.sq"));

    // Gettext POT: invalid syntax, invalid locale, no msgctxt, translator comment fallback
    assert!(
        php_yaml::import_gettext_pot(
            Path::new("bad.pot"),
            "msgid \"unclosed",
            "en",
            SourceFormat::IcuV2,
            &mut locales,
        )
        .is_err()
    );
    let pot_header = "msgid \"\"\nmsgstr \"Content-Type: text/plain; charset=UTF-8\\n\"\n\n";
    php_yaml::import_gettext_pot(
        Path::new("ok.pot"),
        &format!("{pot_header}msgid \"hi\"\nmsgstr \"\"\n"),
        "!!!bad!!!",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    let pot_src =
        format!("{pot_header}# Translator fallback comment\nmsgid \"pot_bare\"\nmsgstr \"\"\n");
    php_yaml::import_gettext_pot(
        Path::new("ok.pot"),
        &pot_src,
        "en",
        SourceFormat::IcuV2,
        &mut locales,
    )
    .unwrap();
    assert!(locales[&en].messages.contains_key("pot_bare"));
}

// ============================================================================
// importers/mod.rs (scanning, sniffing, duplicates, import_sources, write_imported_project)
// ============================================================================

#[test]
fn scanner_sniffing_and_ignored_files_coverage() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    // Non-existent root returns error
    assert!(scan_directory_for_imports(&root.join("does_not_exist")).is_err());

    // Ignored dir (node_modules) & polyglot.toml & Cargo.toml
    std::fs::create_dir_all(root.join("node_modules")).unwrap();
    std::fs::write(root.join("node_modules/en.json"), r#"{"a": "b"}"#).unwrap();
    std::fs::write(root.join("polyglot.toml"), "version = 1\n").unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();

    // .xcloc with contents.json containing both developmentRegion and targetLocale
    let xcloc = root.join("App.xcloc");
    std::fs::create_dir_all(&xcloc).unwrap();
    std::fs::write(
        xcloc.join("contents.json"),
        r#"{"developmentRegion": "en", "targetLocale": "fr"}"#,
    )
    .unwrap();

    // .mf2 file
    std::fs::write(root.join("en.mf2"), "hello = Hello\n").unwrap();

    // Invalid / rejected format files
    std::fs::write(root.join("bad.xlf"), "<not_xliff/>").unwrap();
    std::fs::write(root.join("bad.ts"), "<not_ts/>").unwrap();
    std::fs::write(root.join("bad.rc"), "not a stringtable").unwrap();
    std::fs::write(root.join("bad.xaml"), "<Window/>").unwrap();
    std::fs::write(root.join("bad.dtd"), "<!-- no entity -->").unwrap();
    std::fs::write(root.join("bad.php"), "<?php echo 1;").unwrap();
    std::fs::write(root.join("empty.yaml"), "# comment only\n").unwrap();
    std::fs::write(root.join("nums.toml"), "[sec]\na = 1\n").unwrap();
    std::fs::write(root.join("nolocs.csv"), "key,comment\na,b\n").unwrap();

    // .xml sniffing variants: xliff, wix, xaml, unknown
    std::fs::write(
        root.join("a_xliff.xml"),
        r#"<xliff version="2.0" srcLang="en" trgLang="de"></xliff>"#,
    )
    .unwrap();
    std::fs::write(
        root.join("a_wix.xml"),
        r#"<WixLocalization Culture="en-US"></WixLocalization>"#,
    )
    .unwrap();
    std::fs::write(
        root.join("a_xaml.xml"),
        r#"<ResourceDictionary></ResourceDictionary>"#,
    )
    .unwrap();
    std::fs::write(root.join("a_unknown.xml"), r#"<other/>"#).unwrap();

    // Empty XML attribute in .ts
    std::fs::write(
        root.join("empty_attr.ts"),
        r#"<TS language=""><context/></TS>"#,
    )
    .unwrap();

    // .json sniffing variants
    std::fs::write(
        root.join("s_xc.json"),
        r#"{"sourceLanguage": "en", "strings": {"k": {"localizations": {"en": {"stringUnit": {"value": "v"}}}}}}"#,
    )
    .unwrap();
    std::fs::write(root.join("s_arb.json"), r#"{"@@locale": "en", "k": "v"}"#).unwrap();
    std::fs::write(
        root.join("s_resjson.json"),
        r#"{"k": "v", "_k.comment": "note"}"#,
    )
    .unwrap();
    std::fs::write(root.join("s_nostr.json"), r#"{"n": 42}"#).unwrap();
    std::fs::write(
        root.join("s_nested.json"),
        r#"{"a": {"b": {"c": "hi", "n": 1}}}"#,
    )
    .unwrap();
    std::fs::write(root.join("s_flat.json"), r#"{"k": "plain text"}"#).unwrap();
    std::fs::write(
        root.join("s_go_arr.json"),
        r#"[{"id": "k", "translation": "v"}]"#,
    )
    .unwrap();
    std::fs::write(root.join("s_bad_arr.json"), r#"[1, 2, 3]"#).unwrap();
    // Mustache edge cases & Laravel URL / pipe-range detection
    std::fs::write(
        root.join("s_laravel_range.json"),
        r#"{"items": "{0} None|[1,*] Many", "url": "https://example.com/:path/x"}"#,
    )
    .unwrap();
    std::fs::write(
        root.join("s_bad_mustache.json"),
        r#"{"k": "{{}} {{a{b}}}"}"#,
    )
    .unwrap();

    let scan = scan_directory_for_imports(root).unwrap();
    let formats: Vec<TargetFormat> = scan.files.iter().map(|f| f.format).collect();
    assert!(formats.contains(&TargetFormat::AppleXcloc));
    assert!(formats.contains(&TargetFormat::IcuV2));
    assert!(formats.contains(&TargetFormat::XliffV2));
    assert!(formats.contains(&TargetFormat::WixWxl));
    assert!(formats.contains(&TargetFormat::WpfXaml));
    assert!(formats.contains(&TargetFormat::AppleXcstrings));
    assert!(formats.contains(&TargetFormat::FlutterArb));
    assert!(formats.contains(&TargetFormat::WindowsResjson));
    assert!(formats.contains(&TargetFormat::NextIntl));
    assert!(formats.contains(&TargetFormat::IcuV1));
    assert!(formats.contains(&TargetFormat::GoI18nJson));
    assert!(formats.contains(&TargetFormat::LaravelJson));
}

#[test]
fn duplicate_analysis_import_sources_and_write_project_errors() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();

    // Create two stems with overlapping keys, plus a Fluent file with a term
    let fr1 = root.join("123app_fr.json");
    let fr2 = root.join("my stem!_fr.json");
    let en_ftl = root.join("brand_en.ftl");
    std::fs::write(&fr1, r#"{"shared": "Un", "imported-shared": "Existing"}"#).unwrap();
    std::fs::write(&fr2, r#"{"shared": "Deux"}"#).unwrap();
    std::fs::write(&en_ftl, "-brand = Polyglot\nwelcome = Welcome\n").unwrap();

    // Empty duplicate analysis -> is_empty() == true
    let no_dups = analyze_import_duplicates(
        &[ImportSelection {
            path: en_ftl.clone(),
            format: TargetFormat::Fluent,
            logical_stem: None,
            locale_override: Some("en".to_string()),
        }],
        "en",
        SourceFormat::IcuV2,
    )
    .unwrap();
    assert!(no_dups.is_empty());

    // Duplicate key present only in non-source locale ("fr") -> hits preview fallback
    let dup_selections = vec![
        ImportSelection {
            path: root.join("ignored.rs"),
            format: TargetFormat::RustKeys,
            logical_stem: None,
            locale_override: None,
        },
        ImportSelection {
            path: fr1.clone(),
            format: TargetFormat::IcuV1,
            logical_stem: Some("123app".to_string()),
            locale_override: Some("fr".to_string()),
        },
        ImportSelection {
            path: fr2.clone(),
            format: TargetFormat::IcuV1,
            logical_stem: Some("my stem!".to_string()),
            locale_override: Some("fr".to_string()),
        },
        ImportSelection {
            path: en_ftl.clone(),
            format: TargetFormat::Fluent,
            logical_stem: Some("---".to_string()),
            locale_override: Some("en".to_string()),
        },
    ];
    let analysis = analyze_import_duplicates(&dup_selections, "en", SourceFormat::Fluent).unwrap();
    assert!(!analysis.is_empty());
    assert_eq!(analysis.conflicting_count(), 1);

    // import_sources with KeepAll and empty project_name
    let res_keep = import_sources(&ImportOptions {
        project_name: "   ".to_string(),
        source_locale: "en".to_string(),
        output_format: SourceFormat::Fluent,
        include_comments: true,
        add_imported_targets: true,
        selected_files: dup_selections.clone(),
        duplicate_strategy: DuplicateKeyStrategy::KeepAll,
        key_resolutions: BTreeMap::new(),
    })
    .unwrap();
    assert_eq!(res_keep.config.project.name, "Imported Project");

    // import_sources with KeepStem pointing to a nonexistent stem (falls back to first stem)
    let mut bad_winner = BTreeMap::new();
    bad_winner.insert(
        "shared".to_string(),
        KeyConflictResolution::KeepStem("nonexistent".to_string()),
    );
    let res_fallback = import_sources(&ImportOptions {
        project_name: "Test".to_string(),
        source_locale: "en".to_string(),
        output_format: SourceFormat::Fluent,
        include_comments: true,
        add_imported_targets: false,
        selected_files: dup_selections.clone(),
        duplicate_strategy: DuplicateKeyStrategy::Deduplicate,
        key_resolutions: bad_winner,
    })
    .unwrap();
    let shared_hits: usize = res_fallback
        .files
        .iter()
        .filter(|f| f.content.contains("shared ="))
        .count();
    assert_eq!(
        shared_hits, 1,
        "fallback KeepStem should keep exactly one deduplicated 'shared' entry"
    );

    // import_sources with PrefixWithStem + Fluent (hits '-', non-alnum, digit-leading, collision _2)
    let res_prefix = import_sources(&ImportOptions {
        project_name: "Prefixed".to_string(),
        source_locale: "en".to_string(),
        output_format: SourceFormat::Fluent,
        include_comments: true,
        add_imported_targets: false,
        selected_files: dup_selections,
        duplicate_strategy: DuplicateKeyStrategy::PrefixWithStem,
        key_resolutions: BTreeMap::new(),
    })
    .unwrap();
    assert!(!res_prefix.files.is_empty());

    // Missing file error in import_sources
    assert!(
        import_sources(&ImportOptions {
            project_name: "Err".to_string(),
            source_locale: "en".to_string(),
            output_format: SourceFormat::IcuV2,
            include_comments: false,
            add_imported_targets: false,
            selected_files: vec![ImportSelection {
                path: root.join("missing.json"),
                format: TargetFormat::IcuV1,
                logical_stem: None,
                locale_override: Some("en".to_string()),
            }],
            duplicate_strategy: DuplicateKeyStrategy::Deduplicate,
            key_resolutions: BTreeMap::new(),
        })
        .is_err()
    );

    // write_imported_project IO error paths:
    // 1. dest_dir is a regular file
    let file_as_dir = root.join("file_as_dir");
    std::fs::write(&file_as_dir, "blocking").unwrap();
    assert!(write_imported_project(&file_as_dir, &res_prefix).is_err());

    // 2. polyglot.toml is a directory
    let bad_toml_dir = root.join("bad_toml_dir");
    std::fs::create_dir_all(bad_toml_dir.join("polyglot.toml")).unwrap();
    assert!(write_imported_project(&bad_toml_dir, &res_prefix).is_err());

    // 3. locales is a regular file (blocks create_dir_all(parent))
    let bad_locales_dir = root.join("bad_locales_dir");
    std::fs::create_dir_all(&bad_locales_dir).unwrap();
    std::fs::write(bad_locales_dir.join("locales"), "blocking").unwrap();
    assert!(write_imported_project(&bad_locales_dir, &res_prefix).is_err());

    // 4. target output file path is a directory (blocks fs::write)
    let bad_out_dir = root.join("bad_out_dir");
    let first_rel = &res_prefix.files[0].relative_path;
    std::fs::create_dir_all(bad_out_dir.join(first_rel)).unwrap();
    assert!(write_imported_project(&bad_out_dir, &res_prefix).is_err());
}
