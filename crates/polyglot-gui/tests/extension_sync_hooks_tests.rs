//! Tests for Phase 0 `polyglot-gui` extension hooks: `polyglot://` deep links (`connect`,
//! `link-device`, `join-project`), `StudioExtension` FTS5 search-provider hook,
//! `HostCommand::ReloadProject` with `touched_keys`, and `subscribe_project_lock_released`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui_kit::assets::IconName;
use polyglot_gui::deep_link::{DeepLinkAction, parse_deep_link};
use polyglot_gui::extension::{
    ExtensionSearchHit, ExtensionSearchQuery, HostCommand, StudioExtension, StudioHost,
};
use polyglot_gui::toolbar_search::{FlatSearchRow, first_selectable_index, step_selectable_index};
use polyglot_gui::{subscribe_project_lock_released, try_acquire_project_locks};
use std::path::PathBuf;
use std::sync::Mutex;

struct MockSearchExtension {
    selected: Mutex<Vec<String>>,
}

impl StudioExtension for MockSearchExtension {
    fn search_extension_documents(&self, query: &ExtensionSearchQuery) -> Vec<ExtensionSearchHit> {
        if query.query.contains("tone") {
            vec![ExtensionSearchHit {
                id: "thread-42".to_string(),
                project_root: query.project_roots.first().cloned(),
                badge_label: "Discussion".to_string(),
                title: "Formal vs informal tone".to_string(),
                snippet: "Should we use vous in French?".to_string(),
                locale: Some("fr".to_string()),
                icon: IconName::Info,
            }]
        } else {
            Vec::new()
        }
    }

    fn on_search_hit_selected(&self, hit: &ExtensionSearchHit, _host: &StudioHost) {
        self.selected.lock().unwrap().push(hit.id.clone());
    }
}

#[test]
fn deep_link_forwards_unknown_urls_to_extensions() {
    let connect = parse_deep_link("polyglot://connect/abc123").unwrap();
    assert_eq!(connect.raw, "polyglot://connect/abc123");
    assert_eq!(
        connect.action,
        DeepLinkAction::Unknown {
            host: "connect".to_string(),
            path: "abc123".to_string(),
        }
    );

    let link_device = parse_deep_link("polyglot://link-device/dev999").unwrap();
    assert_eq!(link_device.raw, "polyglot://link-device/dev999");
    assert_eq!(
        link_device.action,
        DeepLinkAction::Unknown {
            host: "link-device".to_string(),
            path: "dev999".to_string(),
        }
    );

    let join_project = parse_deep_link("polyglot://join-project/proj777").unwrap();
    assert_eq!(join_project.raw, "polyglot://join-project/proj777");
    assert_eq!(
        join_project.action,
        DeepLinkAction::Unknown {
            host: "join-project".to_string(),
            path: "proj777".to_string(),
        }
    );
}

#[test]
fn extension_search_hits_are_selectable_and_dispatch_selection() {
    let ext = MockSearchExtension {
        selected: Mutex::new(Vec::new()),
    };
    let hits = ext.search_extension_documents(&ExtensionSearchQuery {
        query: "tone".to_string(),
        project_roots: vec![PathBuf::from("/tmp/app")],
        limit: 10,
    });
    assert_eq!(hits.len(), 1);

    let rows = vec![FlatSearchRow::ExtensionHit {
        hit: hits[0].clone(),
    }];
    assert_eq!(first_selectable_index(&rows), Some(0));
    assert_eq!(step_selectable_index(&rows, None, 1), Some(0));

    let (host, mut rx) = StudioHost::channel();
    ext.on_search_hit_selected(&hits[0], &host);
    assert_eq!(*ext.selected.lock().unwrap(), vec!["thread-42".to_string()]);

    assert!(host.reload_project_keys("/tmp/app", vec!["hello".to_string()]));
    assert_eq!(
        rx.try_recv().unwrap(),
        HostCommand::ReloadProject {
            root_dir: PathBuf::from("/tmp/app"),
            touched_keys: Some(vec!["hello".to_string()]),
        }
    );
}

#[test]
fn project_lock_guard_broadcasts_release_on_drop() {
    let mut rx = subscribe_project_lock_released();
    let cfg = std::env::temp_dir().join("polyglot-lock-notify-test/polyglot.toml");
    {
        let _guard = try_acquire_project_locks(999, std::slice::from_ref(&cfg)).unwrap();
    }
    let released = rx.try_recv().unwrap();
    assert_eq!(released, cfg);
}
