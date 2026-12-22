//! Tests for Message Editor syntax-aware spell checking, Protected Terms filtering and settings.

use polyglot_gui::settings::GuiSettings;
use polyglot_gui::spellcheck::{filter_ignored_ranges, mask_message_syntax};
use polyglot_lib::{ProtectedTermMatcher, SourceFormat};
use std::collections::HashSet;

#[test]
fn mf2_syntax_masking_preserves_byte_length_and_masks_variables_selectors_and_tags() {
    let text = ".input {$count :number}\n.match $count\none {{You have {$count} item in {#b}Polyglot{/b}.}}\n*   {{You have {$count} items at https://polyglotstudio.app and `code_tok` %1$@}}";
    let masked = mask_message_syntax(text, SourceFormat::IcuV2);

    assert_eq!(masked.len(), text.len());
    assert!(!masked.contains(".input"));
    assert!(!masked.contains(".match"));
    assert!(!masked.contains("$count"));
    assert!(!masked.contains(":number"));
    assert!(!masked.contains("one"));
    assert!(!masked.contains("{{"));
    assert!(!masked.contains("}}"));
    assert!(!masked.contains("{#b}"));
    assert!(!masked.contains("{/b}"));
    assert!(!masked.contains("https://"));
    assert!(!masked.contains("code_tok"));
    assert!(!masked.contains("%1$@"));

    // Prose text stays intact at the exact same byte offsets
    let idx = text.find("You have").unwrap_or(0);
    assert_eq!(&masked[idx..idx + "You have".len()], "You have");
    assert!(masked.contains("Polyglot"));
    assert!(masked.contains("items"));
}

#[test]
fn fluent_syntax_masking_preserves_variant_prose_and_masks_placeables_and_selectors() {
    let text = "{ $count ->\n    [one] You have { $count } item from { -brand-name }.\n   *[other] You have { NUMBER($count) } items in <b>studio</b>.\n}";
    let masked = mask_message_syntax(text, SourceFormat::Fluent);

    assert_eq!(masked.len(), text.len());
    assert!(!masked.contains("$count"));
    assert!(!masked.contains("[one]"));
    assert!(!masked.contains("*[other]"));
    assert!(!masked.contains("-brand-name"));
    assert!(!masked.contains("NUMBER"));
    assert!(!masked.contains("<b>"));
    assert!(!masked.contains("</b>"));

    let idx = text.find("You have").unwrap_or(0);
    assert_eq!(&masked[idx..idx + "You have".len()], "You have");
    assert!(masked.contains("items"));
}

#[test]
fn filter_ignored_ranges_skips_protected_terms_and_learned_words() {
    let text = "Welcome to Polyglot Studio with Automerge CRDT and customword plus wrld.";
    let protected = vec![
        "Polyglot Studio".to_string(),
        "Automerge".to_string(),
        "CRDT".to_string(),
    ];
    let mut learned = HashSet::new();
    learned.insert("customword".to_string());

    let range_of = |needle: &str| {
        let start = text.find(needle).unwrap_or(0);
        start..start + needle.len()
    };

    let raw = vec![
        range_of("Polyglot"),
        range_of("Studio"),
        range_of("Automerge"),
        range_of("CRDT"),
        range_of("customword"),
        range_of("wrld"),
    ];

    let filtered = filter_ignored_ranges(text, raw, &protected, &learned);
    let words: Vec<&str> = filtered.iter().map(|r| &text[r.clone()]).collect();
    assert_eq!(words, vec!["wrld"]);
}

#[test]
fn protected_term_matcher_all_terms_returns_both_sensitive_and_insensitive() {
    let mut matcher = ProtectedTermMatcher::new();
    matcher.insert("Polyglot", true);
    matcher.insert("Automerge", false);
    let mut terms = matcher.all_terms();
    terms.sort();
    assert_eq!(terms, vec!["Polyglot".to_string(), "automerge".to_string()]);
}

#[test]
fn gui_settings_persists_spellcheck_enabled_and_learned_words() {
    let mut settings = GuiSettings::default();
    assert!(settings.spellcheck_enabled);
    assert!(settings.learned_spellcheck_words.is_empty());

    settings.spellcheck_enabled = false;
    settings.learned_spellcheck_words = vec!["automerge".to_string(), "polyglot".to_string()];

    let path = std::env::temp_dir().join(format!(
        "polyglot-spellcheck-settings-{}.json",
        std::process::id()
    ));
    assert!(settings.save_to(&path).is_ok());
    let reloaded = GuiSettings::load_from(&path);
    let _ = std::fs::remove_file(&path);

    assert!(!reloaded.spellcheck_enabled);
    assert_eq!(
        reloaded.learned_spellcheck_words,
        vec!["automerge".to_string(), "polyglot".to_string()]
    );
}
