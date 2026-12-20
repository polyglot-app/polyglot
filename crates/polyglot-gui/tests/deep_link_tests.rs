//! Integration tests for `polyglot://` deep-link parsing and stub dispatch.

use polyglot_gui::deep_link::{
    DeepLink, DeepLinkAction, handle_deep_links, is_deep_link_url, parse_deep_link,
    take_pending_deep_links,
};
use std::path::PathBuf;

#[test]
fn detects_polyglot_scheme_case_insensitively() {
    assert!(is_deep_link_url("polyglot://activate?key=abc"));
    assert!(is_deep_link_url("POLYGLOT://join/room-1"));
    assert!(is_deep_link_url("  Polyglot://open  "));
    assert!(!is_deep_link_url("https://polyglot.app"));
    assert!(!is_deep_link_url("/tmp/polyglot.toml"));
    assert!(!is_deep_link_url("polyglot:/missing-slash"));
}

#[test]
fn parses_activate_join_and_unknown_deep_links() {
    assert_eq!(
        parse_deep_link("polyglot://activate?key=PG-123%2D456&source=web"),
        Some(DeepLink {
            raw: "polyglot://activate?key=PG-123%2D456&source=web".to_string(),
            action: DeepLinkAction::Activate {
                key: Some("PG-123-456".to_string()),
            },
        })
    );

    assert_eq!(
        parse_deep_link("polyglot://activate"),
        Some(DeepLink {
            raw: "polyglot://activate".to_string(),
            action: DeepLinkAction::Activate { key: None },
        })
    );

    assert_eq!(
        parse_deep_link("polyglot://join/team%20alpha#section"),
        Some(DeepLink {
            raw: "polyglot://join/team%20alpha#section".to_string(),
            action: DeepLinkAction::Join {
                token: Some("team alpha".to_string()),
            },
        })
    );

    assert_eq!(
        parse_deep_link("polyglot://join?token=tok_99"),
        Some(DeepLink {
            raw: "polyglot://join?token=tok_99".to_string(),
            action: DeepLinkAction::Join {
                token: Some("tok_99".to_string()),
            },
        })
    );

    assert_eq!(
        parse_deep_link("POLYGLOT://Settings/billing%20info"),
        Some(DeepLink {
            raw: "POLYGLOT://Settings/billing%20info".to_string(),
            action: DeepLinkAction::Unknown {
                host: "settings".to_string(),
                path: "billing info".to_string(),
            },
        })
    );

    assert_eq!(parse_deep_link("polyglot://"), None);
    assert_eq!(parse_deep_link("https://example.com"), None);
}

#[test]
fn stub_handler_queues_valid_links_and_ignores_invalid_ones() {
    let _ = take_pending_deep_links();

    let parsed = handle_deep_links(&[
        "polyglot://activate?key=abc".to_string(),
        "https://not-polyglot.example".to_string(),
        "polyglot://join/invite-42".to_string(),
        "polyglot://open/project".to_string(),
    ]);
    assert_eq!(parsed.len(), 3);

    let drained = take_pending_deep_links();
    assert_eq!(drained, parsed);
    assert!(take_pending_deep_links().is_empty());
}

#[test]
fn parse_launch_args_separates_deep_links_from_project_paths() {
    let parsed = polyglot_gui::parse_launch_args([
        "--isolated",
        "polyglot://activate?key=test",
        "/tmp/my_project",
    ]);
    assert!(parsed.isolated);
    assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
    assert_eq!(
        parsed.deep_links,
        vec!["polyglot://activate?key=test".to_string()]
    );
}
