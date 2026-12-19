//! Integration tests: locales_tests.

use fy_bcp47::Bcp47Tag;
use polyglot_lib::locales::{
    SUPPORTED_LOCALES, detect_host_locale, find_supported_locale, match_supported_locale,
    parse_and_canonicalize_bcp47, search_supported_locales,
};
use std::collections::HashSet;

#[test]
fn supported_locales_are_valid_unique_canonical_bcp47() {
    let mut seen = HashSet::new();
    for entry in SUPPORTED_LOCALES {
        assert!(
            seen.insert(entry.tag),
            "duplicate supported locale tag: {}",
            entry.tag
        );
        let parsed = Bcp47Tag::parse(entry.tag)
            .unwrap_or_else(|err| panic!("invalid BCP 47 tag '{}': {err}", entry.tag));
        let Bcp47Tag::Normal(normal) = parsed else {
            panic!(
                "supported locale '{}' must be a Normal BCP 47 tag",
                entry.tag
            );
        };
        assert_eq!(
            normal.to_string(),
            entry.tag,
            "supported locale '{}' is not in canonical BCP 47 form (expected '{}')",
            entry.tag,
            normal
        );
        let canonical = parse_and_canonicalize_bcp47(entry.tag)
            .unwrap_or_else(|err| panic!("failed canonicalizing '{}': {err}", entry.tag));
        assert_eq!(canonical, entry.tag);
        assert!(!entry.english_name.is_empty());
        assert!(!entry.native_name.is_empty());
    }
}

#[test]
fn canonicalizes_and_validates_bcp47_tags() {
    assert_eq!(parse_and_canonicalize_bcp47("en-us").unwrap(), "en-US");
    assert_eq!(
        parse_and_canonicalize_bcp47("zh-hans-cn").unwrap(),
        "zh-Hans-CN"
    );
    assert_eq!(parse_and_canonicalize_bcp47("iw").unwrap(), "he");
    assert_eq!(parse_and_canonicalize_bcp47("  FR-ca ").unwrap(), "fr-CA");

    assert!(parse_and_canonicalize_bcp47("").is_err());
    assert!(parse_and_canonicalize_bcp47("xx-ZZ").is_err());
    assert!(parse_and_canonicalize_bcp47("en-999").is_err());
    assert!(parse_and_canonicalize_bcp47("x-private").is_err());
    assert!(parse_and_canonicalize_bcp47("qaa").is_err());
}

#[test]
fn lookup_and_search_work() {
    let fr_ca = find_supported_locale("FR-CA").expect("fr-CA exists");
    assert_eq!(fr_ca.tag, "fr-CA");
    assert_eq!(fr_ca.english_name, "French (Canada)");

    let he = find_supported_locale("iw").expect("iw canonicalizes to he");
    assert_eq!(he.tag, "he");
    assert!(he.rtl);

    let all = search_supported_locales(None);
    assert_eq!(all.len(), SUPPORTED_LOCALES.len());

    let french = search_supported_locales(Some("french"));
    assert!(french.iter().any(|l| l.tag == "fr"));
    assert!(french.iter().any(|l| l.tag == "fr-CA"));

    let japanese = search_supported_locales(Some("日本語"));
    assert_eq!(japanese.len(), 1);
    assert_eq!(japanese[0].tag, "ja");
}

#[test]
fn matches_host_os_locale_preferring_regional_variants() {
    assert_eq!(match_supported_locale("en-US"), Some("en-US"));
    assert_eq!(match_supported_locale("en_GB.UTF-8"), Some("en-GB"));
    assert_eq!(match_supported_locale("fr_CA@euro"), Some("fr-CA"));
    assert_eq!(match_supported_locale("zh-Hans-CN"), Some("zh-CN"));
    assert_eq!(match_supported_locale("zh-Hant-TW"), Some("zh-TW"));
    assert_eq!(match_supported_locale("zh-Hans-US"), Some("zh-Hans"));
    assert_eq!(match_supported_locale("sr-Latn-RS"), Some("sr-Latn"));
    assert_eq!(match_supported_locale("es-PE"), Some("es"));
    assert_eq!(match_supported_locale("en-JP"), Some("en"));
    assert_eq!(match_supported_locale("C"), None);
    assert_eq!(match_supported_locale("POSIX"), None);
    assert_eq!(match_supported_locale(""), None);

    let detected = detect_host_locale();
    assert!(
        find_supported_locale(detected).is_some(),
        "detected host locale '{detected}' must exist in SUPPORTED_LOCALES"
    );
}
