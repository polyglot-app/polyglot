//! Tests for `polyglot-spellcheck` UTF-16 offset mapping, locale tag matching and OS backend.

use polyglot_spellcheck::{
    OsSpellChecker, resolve_locale_tag, utf16_span_to_utf8_range, utf16_to_utf8_map,
};

#[test]
fn utf16_to_utf8_map_handles_ascii_accents_cjk_and_emoji() {
    let text = "café 🚀 world";
    let map = utf16_to_utf8_map(text);
    // "café" = 4 UTF-16 units (5 bytes), " " = 1 (1 byte), "🚀" = 2 UTF-16 units (4 bytes), " " = 1 (1 byte), "world" = 5 (5 bytes)
    assert_eq!(map.len(), text.encode_utf16().count() + 1);

    let cafe_range = utf16_span_to_utf8_range(&map, 0, 4);
    assert_eq!(cafe_range.as_ref().map(|r| &text[r.clone()]), Some("café"));

    let world_start_u16 = "café 🚀 ".encode_utf16().count();
    let world_range = utf16_span_to_utf8_range(&map, world_start_u16, 5);
    assert_eq!(
        world_range.as_ref().map(|r| &text[r.clone()]),
        Some("world")
    );

    assert_eq!(utf16_span_to_utf8_range(&map, 0, 0), None);
    assert_eq!(utf16_span_to_utf8_range(&map, 999, 1), None);
}

#[test]
fn resolve_locale_tag_matches_exact_underscore_and_primary_fallback() {
    let available = vec![
        "en_US".to_string(),
        "en_GB".to_string(),
        "fr".to_string(),
        "es_MX".to_string(),
        "de".to_string(),
    ];

    assert_eq!(
        resolve_locale_tag("es-MX", &available).as_deref(),
        Some("es_MX")
    );
    assert_eq!(
        resolve_locale_tag("EN-gb", &available).as_deref(),
        Some("en_GB")
    );
    assert_eq!(
        resolve_locale_tag("fr-CA", &available).as_deref(),
        Some("fr")
    );
    assert_eq!(
        resolve_locale_tag("en", &available).as_deref(),
        Some("en_US")
    );
    assert_eq!(resolve_locale_tag("xx-ZZ", &available), None);
    assert_eq!(resolve_locale_tag("   ", &available), None);
}

#[test]
fn os_spell_checker_handles_empty_inputs_and_per_locale_checks() {
    let checker = OsSpellChecker::new();
    assert!(checker.check("", "en").is_empty());
    assert!(checker.check("hello", "").is_empty());
    assert!(checker.suggestions("", "en").is_empty());
    assert!(checker.suggestions("helo", "").is_empty());

    #[cfg(target_os = "macos")]
    {
        // Headless/sandboxed macOS runners may not have the `mul-xpc` spell server running;
        // verify calls never panic and validate results whenever the OS spell service responds.
        if checker.supports_locale("en") {
            let text = "Hello wrld";
            let ranges = checker.check(text, "en");
            for r in &ranges {
                assert!(text.get(r.clone()).is_some());
            }
            if !ranges.is_empty() {
                assert!(ranges.iter().any(|r| &text[r.clone()] == "wrld"));
                let guesses = checker.suggestions("wrld", "en");
                assert!(!guesses.is_empty());
            }
        }
        if checker.supports_locale("fr") {
            let fr_text = "Bonjour tout le monde";
            let ranges = checker.check(fr_text, "fr");
            assert!(
                ranges.is_empty(),
                "expected valid French sentence to have no errors in 'fr', got {ranges:?}"
            );
        }
    }
}
