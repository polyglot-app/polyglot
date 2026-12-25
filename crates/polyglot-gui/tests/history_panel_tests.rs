//! Integration tests: headless GPUI tests for the History & Time Travel right-hand sidebar.

mod common;

use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, TestAppContext, VisualTestContext, Window, px, size,
};
use polyglot_gui::history_panel::{
    HistoryFilter, HistoryPanelEvent, HistoryPanelView, HistoryScope, WorkspaceHistoryItem,
};
use polyglot_lib::{
    EntryUpsert, GlossaryHistoryItem, GlossaryKind, GlossaryTermUpsert, HistoryChangeAction,
    HistoryItemKind, LocaleHistoryItem, PolyglotConfig, ProjectConfig, SourceFormat,
    TranslationOrigin, TranslationStore,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

struct TempFolder(PathBuf);
impl TempFolder {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "polyglot-history-test-{prefix}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&dir);
        Self(dir)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample_locale_items() -> Vec<LocaleHistoryItem> {
    vec![
        LocaleHistoryItem {
            row_id: 4,
            is_truncated: false,
            change_hash_hex: "aa".repeat(32),
            created_at: 1_735_000_200_000,
            author_label: "Alice".to_string(),
            author_person_id: None,
            actor_id: "11223344".to_string(),
            commit_message: Some("Edit greeting".to_string()),
            locale: "fr".to_string(),
            file_path: "ui.mf2".to_string(),
            entry_key: "greeting".to_string(),
            attribute_name: None,
            kind: HistoryItemKind::Message,
            action: HistoryChangeAction::Modified,
            previous_value: Some("Bonjour !".to_string()),
            value: Some("Salut !".to_string()),
        },
        LocaleHistoryItem {
            row_id: 3,
            is_truncated: false,
            change_hash_hex: "a1".repeat(32),
            created_at: 1_735_000_180_000,
            author_label: "Alice".to_string(),
            author_person_id: None,
            actor_id: "11223344".to_string(),
            commit_message: Some("Initial greeting".to_string()),
            locale: "fr".to_string(),
            file_path: "ui.mf2".to_string(),
            entry_key: "greeting".to_string(),
            attribute_name: None,
            kind: HistoryItemKind::Message,
            action: HistoryChangeAction::Added,
            previous_value: None,
            value: Some("Bonjour !".to_string()),
        },
        LocaleHistoryItem {
            row_id: 2,
            is_truncated: false,
            change_hash_hex: "bb".repeat(32),
            created_at: 1_735_000_150_000,
            author_label: "Bob".to_string(),
            author_person_id: None,
            actor_id: "55667788".to_string(),
            commit_message: Some("Update comment".to_string()),
            locale: "fr".to_string(),
            file_path: "ui.mf2".to_string(),
            entry_key: "greeting".to_string(),
            attribute_name: None,
            kind: HistoryItemKind::Comment,
            action: HistoryChangeAction::Added,
            previous_value: None,
            value: Some("Friendly greeting".to_string()),
        },
        LocaleHistoryItem {
            row_id: 1,
            is_truncated: false,
            change_hash_hex: "cc".repeat(32),
            created_at: 1_735_000_100_000,
            author_label: "Alice".to_string(),
            author_person_id: None,
            actor_id: "11223344".to_string(),
            commit_message: None,
            locale: "fr".to_string(),
            file_path: "app.ftl".to_string(),
            entry_key: "save".to_string(),
            attribute_name: Some("tooltip".to_string()),
            kind: HistoryItemKind::Attribute,
            action: HistoryChangeAction::Deleted,
            previous_value: Some("Enregistrer".to_string()),
            value: None,
        },
    ]
}

fn sample_glossary_items() -> Vec<GlossaryHistoryItem> {
    vec![
        GlossaryHistoryItem {
            row_id: 3,
            is_truncated: false,
            change_hash_hex: "dd".repeat(32),
            created_at: 1_735_000_300_000,
            author_label: "Carol".to_string(),
            author_person_id: None,
            actor_id: "99aabbcc".to_string(),
            commit_message: Some("Refine translation".to_string()),
            glossary_id: "g-1".to_string(),
            file_label: "glossaries/product.json".to_string(),
            term_id: "t-1".to_string(),
            term_label: "Workspace".to_string(),
            locale: Some("fr".to_string()),
            kind: HistoryItemKind::GlossaryTranslation,
            action: HistoryChangeAction::Modified,
            previous_value: Some("Espace".to_string()),
            value: Some("Espace de travail".to_string()),
        },
        GlossaryHistoryItem {
            row_id: 2,
            is_truncated: false,
            change_hash_hex: "d1".repeat(32),
            created_at: 1_735_000_280_000,
            author_label: "Carol".to_string(),
            author_person_id: None,
            actor_id: "99aabbcc".to_string(),
            commit_message: Some("Add translation".to_string()),
            glossary_id: "g-1".to_string(),
            file_label: "glossaries/product.json".to_string(),
            term_id: "t-1".to_string(),
            term_label: "Workspace".to_string(),
            locale: Some("fr".to_string()),
            kind: HistoryItemKind::GlossaryTranslation,
            action: HistoryChangeAction::Added,
            previous_value: None,
            value: Some("Espace".to_string()),
        },
        GlossaryHistoryItem {
            row_id: 1,
            is_truncated: false,
            change_hash_hex: "ee".repeat(32),
            created_at: 1_735_000_250_000,
            author_label: "Carol".to_string(),
            author_person_id: None,
            actor_id: "99aabbcc".to_string(),
            commit_message: None,
            glossary_id: "g-1".to_string(),
            file_label: "glossaries/product.json".to_string(),
            term_id: "t-2".to_string(),
            term_label: "Legacy".to_string(),
            locale: None,
            kind: HistoryItemKind::GlossaryTerm,
            action: HistoryChangeAction::Deleted,
            previous_value: Some("Legacy".to_string()),
            value: None,
        },
    ]
}

#[gpui_kit::test]
fn standalone_history_panel_filters_searches_switches_scopes_and_emits_events(
    cx: &mut TestAppContext,
) {
    cx.update(polyglot_gui::init_gui_kit);
    let events: Arc<Mutex<Vec<HistoryPanelEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_sub = Arc::clone(&events);

    let mut panel_slot: Option<Entity<HistoryPanelView>> = None;
    let handle = cx.open_window(
        size(px(420.), px(720.)),
        |window: &mut Window, cx: &mut Context<Root>| {
            let panel = cx.new(|cx| HistoryPanelView::new(window, cx));
            cx.subscribe(&panel, move |_root, _p, ev: &HistoryPanelEvent, _cx| {
                events_sub.lock().unwrap().push(ev.clone());
            })
            .detach();
            panel_slot = Some(panel.clone());
            Root::new(panel, window, cx)
        },
    );
    let panel = panel_slot.expect("panel entity");

    // 1. Empty state renders cleanly.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("history-close-btn").visible());
        assert_eq!(panel.read(cx).visible_row_count(), 0);
        assert_eq!(panel.read(cx).filter(), HistoryFilter::All);
        assert!(panel.read(cx).edited_only());
    })
    .unwrap();

    // 2. Load locale items: default Messages filter shows Message + Attribute (2), hides Comment.
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.set_locale_history(
                PathBuf::from("/tmp/demo"),
                "Demo".to_string(),
                Some("fr".to_string()),
                vec!["en".to_string(), "fr".to_string()],
                false,
                sample_locale_items(),
                cx,
            );
        });
        window.render_frame(cx);
        // Collapsed by default: `greeting` (2 versions -> 1 primary) + `save.tooltip` (1 primary) = 2 rows.
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        assert!(!panel.read(cx).is_row_expanded(0));
        assert!(window.find("history-filter-tabs-wrap").visible());
        assert!(window.find("history-locale-select").visible());
        assert!(window.find("history-search-wrap").visible());

        // Verify control layout: tabs on top, joined search input (left) + language select (right) below.
        let tabs_y = window.find("history-filter-tabs-wrap").bounds().origin.y;
        let locale_bounds = window.find("history-locale-select").bounds();
        let search_bounds = window.find("history-search-wrap").bounds();
        assert!(tabs_y < search_bounds.origin.y);
        assert!(search_bounds.origin.x < locale_bounds.origin.x);

        // Expand `greeting` group -> reveals indented older version at row 1 (total 3 rows).
        panel.update(cx, |p, cx| p.toggle_group_at_row(0, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 3);
        assert!(panel.read(cx).is_row_expanded(0));
        assert!(panel.read(cx).is_row_child(1));
        assert!(!panel.read(cx).is_row_child(2));

        // Collapse `greeting` group again -> back to 2 rows.
        panel.update(cx, |p, cx| p.toggle_group_at_row(0, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        assert!(!panel.read(cx).is_row_expanded(0));
    })
    .unwrap();

    // 3. Switch filter pills: Edited-only is ON by default so single-commit `Added` comment is hidden
    // until toggled OFF: Comments -> 0 (edited_only) / 1 (all), All -> 2 (edited_only) / 3 (all).
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| p.set_filter(HistoryFilter::Comments, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 0);

        panel.update(cx, |p, cx| p.set_edited_only(false, cx));
        window.render_frame(cx);
        assert!(!panel.read(cx).edited_only());
        assert_eq!(panel.read(cx).visible_row_count(), 1);

        // Comments are intentionally hidden from `All` (only messages, attributes, terms, documents and notes appear).
        panel.update(cx, |p, cx| p.set_filter(HistoryFilter::All, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 2);

        // Re-enabling Edited-only keeps `greeting` (2 versions) and `save.tooltip` (Deleted).
        panel.update(cx, |p, cx| p.set_edited_only(true, cx));
        window.render_frame(cx);
        assert!(panel.read(cx).edited_only());
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        panel.update(cx, |p, cx| p.set_edited_only(false, cx));
        window.render_frame(cx);
        assert!(!panel.read(cx).edited_only());
        assert_eq!(panel.read(cx).visible_row_count(), 2);

        panel.update(cx, |p, cx| p.set_search_query("save", window, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 1);

        panel.update(cx, |p, cx| p.set_search_query("no-such-match", window, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 0);

        panel.update(cx, |p, cx| p.set_search_query("", window, cx));
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 2);

        // Expand `greeting` (row 0) and trigger revert on both its older child (row 1) and deleted attribute (row 2).
        panel.update(cx, |p, cx| {
            p.toggle_group_at_row(0, cx);
            p.trigger_revert_row(1, cx);
            p.trigger_revert_row(2, cx);
        });
    })
    .unwrap();

    // 4. Switch to Glossary scope and trigger revert on both glossary items.
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.set_glossary_history(
                "g-1".to_string(),
                "Product".to_string(),
                sample_glossary_items(),
                cx,
            );
        });
        window.render_frame(cx);
        assert!(matches!(
            panel.read(cx).scope(),
            HistoryScope::Glossary { glossary_id, .. } if glossary_id == "g-1"
        ));
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        assert!(window.find("history-close-btn").visible());
        // Busy state shows header spinner and blocks duplicate revert triggers while in flight.
        panel.update(cx, |p, cx| {
            p.set_busy(true, cx);
            p.trigger_revert_row(0, cx);
        });
        assert!(panel.read(cx).is_busy());
        window.render_frame(cx);
        panel.update(cx, |p, cx| p.set_busy(false, cx));
        assert!(!panel.read(cx).is_busy());

        // Read-only mode (e.g., while AI assistant is active) blocks revert triggers while browsing stays enabled.
        panel.update(cx, |p, cx| {
            p.set_readonly(true, cx);
            p.trigger_revert_row(0, cx);
        });
        assert!(panel.read(cx).is_readonly());
        window.render_frame(cx);
        panel.update(cx, |p, cx| p.set_readonly(false, cx));
        assert!(!panel.read(cx).is_readonly());

        // Current live primary row (0) is disabled for revert; expanding reveals older child (1) which reverts,
        // and deleted primary row (2) restores its previous version.
        panel.update(cx, |p, cx| {
            p.trigger_revert_row(0, cx); // no-op: current live version
            p.toggle_group_at_row(0, cx);
            p.trigger_revert_row(1, cx);
            p.trigger_revert_row(2, cx);
        });
    })
    .unwrap();

    // 5. Switch to Workspace scope aggregating two member projects and emit project-targeted revert.
    cx.update_window(handle.into(), |_, window, cx| {
        let items = sample_locale_items();
        let ws_items = vec![
            WorkspaceHistoryItem {
                project_root: PathBuf::from("/tmp/ws/app"),
                project_name: "App".to_string(),
                item: items[0].clone(),
            },
            WorkspaceHistoryItem {
                project_root: PathBuf::from("/tmp/ws/web"),
                project_name: "Web".to_string(),
                item: items[0].clone(),
            },
            WorkspaceHistoryItem {
                project_root: PathBuf::from("/tmp/ws/web"),
                project_name: "Web".to_string(),
                item: items[1].clone(),
            },
        ];
        panel.update(cx, |p, cx| {
            p.set_workspace_history(
                PathBuf::from("/tmp/ws"),
                "Suite".to_string(),
                Some("fr".to_string()),
                vec!["en".to_string(), "fr".to_string()],
                ws_items,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(matches!(
            panel.read(cx).scope(),
            HistoryScope::Workspace { workspace_name, .. } if workspace_name == "Suite"
        ));
        // Both member projects have `greeting`, kept distinct per project -> 2 primary rows.
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        // Primary row 1 (Web's current live version) is a no-op; expanding reveals Web's older child at row 2.
        panel.update(cx, |p, cx| {
            p.trigger_revert_row(1, cx);
            p.toggle_group_at_row(1, cx);
            p.trigger_revert_row(2, cx);
        });
    })
    .unwrap();

    // 6. Initial preloader and lazy-load pagination on scroll (`LoadMore` + append).
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.begin_loading_scope(
                HistoryScope::Locale {
                    project_root: PathBuf::from("/tmp/demo"),
                    project_name: "Demo".to_string(),
                    locale: Some("fr".to_string()),
                    available_locales: vec!["en".to_string(), "fr".to_string()],
                    is_source: false,
                },
                cx,
            );
        });
        assert!(panel.read(cx).is_loading_initial());
        window.render_frame(cx);

        let all = sample_locale_items();
        panel.update(cx, |p, cx| {
            p.set_locale_history_page(
                PathBuf::from("/tmp/demo"),
                "Demo".to_string(),
                Some("fr".to_string()),
                vec!["en".to_string(), "fr".to_string()],
                false,
                vec![all[0].clone()],
                true,
                cx,
            );
        });
        assert!(!panel.read(cx).is_loading_initial());
        assert!(panel.read(cx).has_more());
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        let all = sample_locale_items();
        panel.update(cx, |p, cx| {
            p.append_locale_history_page(vec![all[3].clone()], false, cx);
        });
        window.render_frame(cx);
        assert!(!panel.read(cx).has_more());
        assert!(!panel.read(cx).is_loading_more());
        assert_eq!(panel.read(cx).visible_row_count(), 2);
    })
    .unwrap();

    let all_recorded = events.lock().unwrap();
    let search_events = all_recorded
        .iter()
        .filter(|e| matches!(e, HistoryPanelEvent::SetSearchQuery(_)))
        .count();
    assert_eq!(search_events, 3);
    let recorded: Vec<&HistoryPanelEvent> = all_recorded
        .iter()
        .filter(|e| !matches!(e, HistoryPanelEvent::SetSearchQuery(_)))
        .collect();
    assert_eq!(recorded.len(), 6);
    assert!(matches!(recorded[5], HistoryPanelEvent::LoadMore));
    assert!(matches!(
        recorded[0],
        HistoryPanelEvent::RevertLocaleItem {
            entry_key,
            change_hash_hex,
            restore_deleted_previous: false,
            ..
        } if entry_key == "greeting" && change_hash_hex == &"a1".repeat(32)
    ));
    assert!(matches!(
        &recorded[1],
        HistoryPanelEvent::RevertLocaleItem {
            entry_key,
            attribute_name: Some(attr),
            restore_deleted_previous: true,
            ..
        } if entry_key == "save" && attr == "tooltip"
    ));
    assert!(matches!(
        &recorded[2],
        HistoryPanelEvent::RevertGlossaryItem {
            term_id,
            restore_deleted_previous: false,
            ..
        } if term_id == "t-1"
    ));
    assert!(matches!(
        &recorded[3],
        HistoryPanelEvent::RevertGlossaryItem {
            term_id,
            restore_deleted_previous: true,
            ..
        } if term_id == "t-2"
    ));
    assert!(matches!(
        &recorded[4],
        HistoryPanelEvent::RevertLocaleItem {
            project_root: Some(root),
            entry_key,
            ..
        } if root == &PathBuf::from("/tmp/ws/web") && entry_key == "greeting"
    ));
}

#[gpui_kit::test]
fn studio_history_sidebar_shows_before_ai_adapts_scopes_and_reverts_on_disk(
    cx: &mut TestAppContext,
) {
    let tmp = TempFolder::new("studio");
    let root = tmp.path();
    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "History Studio".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();
    std::fs::create_dir_all(root.join("locales/en")).unwrap();
    std::fs::create_dir_all(root.join("locales/fr")).unwrap();
    let en_file = root.join("locales/en/ui.mf2");
    std::fs::write(&en_file, "welcome = Welcome v1\n").unwrap();
    std::fs::write(root.join("locales/fr/ui.mf2"), "welcome = Bienvenue v1\n").unwrap();

    // Seed real Automerge history in an isolated temp SQLite store.
    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    let mut store = TranslationStore::open_at(&db_path).unwrap();
    let sync = store.sync_project_from_disk(root, &cfg).unwrap();
    store
        .upsert_entries(
            root,
            &cfg,
            "en",
            &[EntryUpsert {
                key: "welcome".to_string(),
                body: "Welcome v2".to_string(),
                attributes: Default::default(),
                comment: Some("Updated wording".to_string()),
                file: Some("ui.mf2".to_string()),
                approved_identical: false,
            }],
            TranslationOrigin::Human,
            Some("Alice"),
            Some("Update welcome"),
        )
        .unwrap();
    let glossary = store
        .create_glossary(
            "Brand",
            GlossaryKind::Protected,
            "en",
            None,
            false,
            Some(sync.project_id),
        )
        .unwrap();
    store
        .upsert_glossary_terms(
            &glossary.id,
            &[GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                ..Default::default()
            }],
            Some("Alice"),
        )
        .unwrap();
    drop(store);

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1440.), px(860.)), vec![root.to_path_buf()]);

    // Enable both History and AI Assistant sidebars; verify History is rendered to the LEFT of AI.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.set_ai_chat_visible(true, cx);
            s.set_history_visible(true, cx);
        });
        window.render_frame(cx);

        assert!(studio.read(cx).is_history_visible());
        assert!(studio.read(cx).is_ai_chat_visible());
        let hist_close_bounds = window.find("history-close-btn").bounds();
        let ai_close_bounds = window.find("close-ai-chat-btn").bounds();
        assert!(hist_close_bounds.size.width > px(0.));
        assert!(
            hist_close_bounds.origin.x < ai_close_bounds.origin.x,
            "History sidebar must be positioned before (left of) the AI assistant panel"
        );

        let panel = studio.read(cx).history_panel();
        assert!(matches!(
            panel.read(cx).scope(),
            HistoryScope::Locale { locale: None, .. }
        ));
        // Preloader is shown immediately while page 1 loads asynchronously off the UI thread.
        assert!(panel.read(cx).is_loading_initial());
    })
    .unwrap();

    // Wait for async page-1 load to complete, then verify grouped rows appear.
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(!panel.read(cx).is_loading_initial());
        // Grouped by message key: `welcome` has 2 versions collapsed into 1 primary row.
        assert_eq!(panel.read(cx).visible_row_count(), 1);
    })
    .unwrap();

    // Expand `welcome` (row 0) to reveal older v1 child (row 1), then revert child row 1 and verify disk reverts.
    cx.update_window(handle.into(), |_, window, cx| {
        let panel = studio.read(cx).history_panel();
        panel.update(cx, |p, cx| {
            p.toggle_group_at_row(0, cx);
        });
        window.render_frame(cx);
        assert!(panel.read(cx).visible_row_count() >= 2);
        assert!(panel.read(cx).is_row_expanded(0));
        assert!(panel.read(cx).is_row_child(1));

        panel.update(cx, |p, cx| {
            p.trigger_revert_row(1, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(!panel.read(cx).is_busy());
    })
    .unwrap();

    let on_disk = std::fs::read_to_string(&en_file).unwrap();
    assert!(
        on_disk.contains("welcome = Welcome v1"),
        "expected disk file to revert to Welcome v1, got:\n{on_disk}"
    );

    // Real-time update: write a new edit to disk, schedule DB sync (as source-editor saves do),
    // and verify the already-open History sidebar automatically picks up the new version while keeping row 0 expanded.
    std::fs::write(&en_file, "welcome = Welcome v3\n").unwrap();
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.schedule_db_sync(&[0], window, cx);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(panel.read(cx).is_row_expanded(0));
        // Original Added + Modified v2 + Reverted v1 + Modified v3 = 4 visible rows when expanded.
        assert!(
            panel.read(cx).visible_row_count() >= 4,
            "expected real-time DB sync to refresh open History sidebar, got {} rows",
            panel.read(cx).visible_row_count()
        );
    })
    .unwrap();

    // Select `fr` in the History locale dropdown, hide & re-show History, and verify `fr` is retained.
    cx.update_window(handle.into(), |_, window, cx| {
        let panel = studio.read(cx).history_panel();
        panel.update(cx, |p, cx| p.select_locale(Some("fr"), window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(matches!(
            panel.read(cx).scope(),
            HistoryScope::Locale { locale, .. } if locale.as_deref() == Some("fr")
        ));
        studio.update(cx, |s, cx| {
            s.set_history_visible(false, cx);
            s.set_history_visible(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(matches!(
            panel.read(cx).scope(),
            HistoryScope::Locale { locale, .. } if locale.as_deref() == Some("fr")
        ));
    })
    .unwrap();
}

#[gpui_kit::test]
fn history_panel_pinned_entry_key_auto_expands_shows_added_and_emits_clear(
    cx: &mut TestAppContext,
) {
    cx.update(polyglot_gui::init_gui_kit);
    let events: Arc<Mutex<Vec<HistoryPanelEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_sink = Arc::clone(&events);

    let mut panel_slot: Option<Entity<HistoryPanelView>> = None;
    let handle = cx.open_window(
        size(px(420.), px(720.)),
        |window: &mut Window, cx: &mut Context<Root>| {
            let panel = cx.new(|cx| HistoryPanelView::new(window, cx));
            cx.subscribe(&panel, move |_root, _p, ev: &HistoryPanelEvent, _cx| {
                events_sink.lock().unwrap().push(ev.clone());
            })
            .detach();
            panel_slot = Some(panel.clone());
            Root::new(panel, window, cx)
        },
    );
    let panel = panel_slot.expect("panel entity");

    // Pin to "greeting" (which has 2 versions in `sample_locale_items`) -> should auto-expand!
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.set_pinned_entry_key(Some("greeting".to_string()), window, cx);
            p.set_locale_history(
                PathBuf::from("/tmp/proj"),
                "Demo".to_string(),
                Some("fr".to_string()),
                vec!["en".to_string(), "fr".to_string()],
                false,
                sample_locale_items(),
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(panel.read(cx).pinned_entry_key(), Some("greeting"));
        assert!(panel.read(cx).is_row_expanded(0));
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        assert!(events.lock().unwrap().is_empty());
    })
    .unwrap();

    // Even when `edited_only` is true, a pinned single-Added message is still displayed.
    let single_added = vec![LocaleHistoryItem {
        row_id: 10,
        is_truncated: false,
        change_hash_hex: "ee".repeat(32),
        created_at: 1_735_000_050_000,
        author_label: "Alice".to_string(),
        author_person_id: None,
        actor_id: "11223344".to_string(),
        commit_message: Some("Initial".to_string()),
        locale: "fr".to_string(),
        file_path: "ui.mf2".to_string(),
        entry_key: "brand_new".to_string(),
        attribute_name: None,
        kind: HistoryItemKind::Message,
        action: HistoryChangeAction::Added,
        previous_value: None,
        value: Some("Nouveau".to_string()),
    }];
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| {
            assert!(p.edited_only());
            p.set_pinned_entry_key(Some("brand_new".to_string()), window, cx);
            p.set_locale_history(
                PathBuf::from("/tmp/proj"),
                "Demo".to_string(),
                Some("fr".to_string()),
                vec!["en".to_string(), "fr".to_string()],
                false,
                single_added,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(panel.read(cx).visible_row_count(), 1);

        // Editing search query away from the pinned key clears the pin and emits ClearEntryKeyFilter.
        panel.update(cx, |p, cx| {
            p.set_search_query("", window, cx);
        });
        window.render_frame(cx);
        assert_eq!(panel.read(cx).pinned_entry_key(), None);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        events
            .lock()
            .unwrap()
            .contains(&HistoryPanelEvent::ClearEntryKeyFilter)
    );

    // Programmatic `clear_pinned_entry_key` clears without emitting another ClearEntryKeyFilter.
    events.lock().unwrap().clear();
    cx.update_window(handle.into(), |_, window, cx| {
        panel.update(cx, |p, cx| {
            p.set_pinned_entry_key(Some("greeting".to_string()), window, cx);
            p.clear_pinned_entry_key(cx);
        });
        window.render_frame(cx);
        assert_eq!(panel.read(cx).pinned_entry_key(), None);
        assert!(events.lock().unwrap().is_empty());
    })
    .unwrap();
}

#[gpui_kit::test]
fn studio_open_message_history_filters_switches_locales_and_clears(cx: &mut TestAppContext) {
    let tmp = TempFolder::new("studio-msg-history");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "Demo".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_file = root.join("locales/en/ui.mf2");
    let fr_file = root.join("locales/fr/ui.mf2");
    std::fs::create_dir_all(en_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_file.parent().unwrap()).unwrap();
    std::fs::write(&en_file, "welcome = Welcome v1\nother = Other v1\n").unwrap();
    std::fs::write(&fr_file, "welcome = Bienvenue v1\nother = Autre v1\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_entries(
                root,
                &cfg,
                "en",
                &[
                    EntryUpsert {
                        key: "welcome".to_string(),
                        body: "Welcome v2".to_string(),
                        attributes: Default::default(),
                        comment: None,
                        file: Some("ui.mf2".to_string()),
                        approved_identical: false,
                    },
                    EntryUpsert {
                        key: "other".to_string(),
                        body: "Other v2".to_string(),
                        attributes: Default::default(),
                        comment: None,
                        file: Some("ui.mf2".to_string()),
                        approved_identical: false,
                    },
                ],
                TranslationOrigin::Human,
                Some("Alice"),
                Some("Edit both"),
            )
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    // Open message history specifically for `welcome` in `en`.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.open_message_history(
                Some(0),
                "welcome".to_string(),
                Some("en".to_string()),
                window,
                cx,
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Verify only `welcome`'s 2 versions are loaded and auto-expanded (`other` is excluded).
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).pinned_entry_key(), Some("welcome"));
        assert!(panel.read(cx).is_row_expanded(0));
        assert_eq!(panel.read(cx).visible_row_count(), 2);

        // Switch locale to `fr`: pin stays active and shows `welcome`'s single initial Added commit.
        panel.update(cx, |p, cx| p.select_locale(Some("fr"), window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(matches!(
            panel.read(cx).scope(),
            HistoryScope::Locale { locale, .. } if locale.as_deref() == Some("fr")
        ));
        assert_eq!(panel.read(cx).pinned_entry_key(), Some("welcome"));
        assert_eq!(panel.read(cx).visible_row_count(), 1);

        // Switch back to `en` (hits cache) and then clear the search box to return to full history.
        panel.update(cx, |p, cx| p.select_locale(Some("en"), window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        panel.update(cx, |p, cx| {
            p.set_search_query("", window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Full `en` history has both `welcome` and `other` (2 collapsed primary rows).
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).pinned_entry_key(), None);
        assert_eq!(panel.read(cx).visible_row_count(), 2);
        assert!(!panel.read(cx).is_row_expanded(0));

        // Re-open message history, then close History -> clears pin.
        studio.update(cx, |s, cx| {
            s.open_message_history(Some(0), "welcome".to_string(), None, window, cx);
            s.set_history_visible(false, cx);
        });
        window.render_frame(cx);
        assert_eq!(panel.read(cx).pinned_entry_key(), None);
    })
    .unwrap();
}

#[gpui_kit::test]
fn panel_title_bars_align_and_scale_consistently_across_font_sizes(cx: &mut TestAppContext) {
    let tmp = TempFolder::new("panel-title-bar-parity");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "TitleBarParity".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_file = root.join("locales/en/ui.mf2");
    let fr_file = root.join("locales/fr/ui.mf2");
    std::fs::create_dir_all(en_file.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_file.parent().unwrap()).unwrap();
    std::fs::write(&en_file, "welcome = Welcome\n").unwrap();
    std::fs::write(&fr_file, "welcome = Bienvenue\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1600.0), px(960.0)), vec![root.to_path_buf()]);

    // Open Message Editor, History, AI Assistant and Diagnostics simultaneously.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_message_editor(Some(0), "welcome", window, cx);
            s.set_history_visible(true, cx);
            s.set_ai_chat_visible(true, cx);
            s.set_diagnostics_visible(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let mut height_at_default = px(0.0);
    cx.update_window(handle.into(), |_, window, cx| {
        polyglot_gui::themes::apply_base_font_size(
            polyglot_gui::settings::DEFAULT_BASE_FONT_SIZE,
            Some(window),
            cx,
        );
        window.render_frame(cx);

        let msg_bar = window.find("message-editor-title-bar").bounds();
        let hist_bar = window.find("history-title-bar").bounds();
        let ai_bar = window.find("ai-chat-title-bar").bounds();
        let diag_bar = window.find("diagnostics-title-bar").bounds();

        assert_eq!(msg_bar.size.height, hist_bar.size.height);
        assert_eq!(hist_bar.size.height, ai_bar.size.height);
        assert_eq!(ai_bar.size.height, diag_bar.size.height);
        assert_eq!(msg_bar.origin.y, hist_bar.origin.y);
        assert_eq!(hist_bar.origin.y, ai_bar.origin.y);
        height_at_default = msg_bar.size.height;
    })
    .unwrap();

    // Scale base font size up to MAX_BASE_FONT_SIZE (22px): all title bars grow together and stay equal.
    cx.update_window(handle.into(), |_, window, cx| {
        polyglot_gui::themes::apply_base_font_size(
            polyglot_gui::settings::MAX_BASE_FONT_SIZE,
            Some(window),
            cx,
        );
        window.render_frame(cx);

        let msg_bar = window.find("message-editor-title-bar").bounds();
        let hist_bar = window.find("history-title-bar").bounds();
        let ai_bar = window.find("ai-chat-title-bar").bounds();
        let diag_bar = window.find("diagnostics-title-bar").bounds();

        assert!(
            msg_bar.size.height > height_at_default,
            "expected PanelTitleBar height to scale up at 22px font size"
        );
        assert_eq!(msg_bar.size.height, hist_bar.size.height);
        assert_eq!(hist_bar.size.height, ai_bar.size.height);
        assert_eq!(ai_bar.size.height, diag_bar.size.height);
        assert_eq!(msg_bar.origin.y, hist_bar.origin.y);
        assert_eq!(hist_bar.origin.y, ai_bar.origin.y);

        // Restore default font size so other tests in the process start clean.
        polyglot_gui::themes::apply_base_font_size(
            polyglot_gui::settings::DEFAULT_BASE_FONT_SIZE,
            Some(window),
            cx,
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn studio_document_history_tab_lists_and_reverts_markdown_document(cx: &mut TestAppContext) {
    let tmp = TempFolder::new("studio-doc-history");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "DocHistory".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/guide.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(root.join("locales/fr")).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(&doc_path, "# Guide v1\n\nInitial multi-line content.\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_document_and_materialize(
                root,
                &cfg,
                "en",
                "docs/guide.md",
                "# Guide v2\n\nUpdated multi-line content.\n",
                TranslationOrigin::Human,
            )
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.set_history_visible(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Switch to Documents tab: shows 1 grouped row for `docs/guide.md` (with 2 versions).
    cx.update_window(handle.into(), |_, window, cx| {
        let panel = studio.read(cx).history_panel();
        panel.update(cx, |p, cx| {
            p.set_filter(HistoryFilter::Documents, cx);
        });
        window.render_frame(cx);
        assert_eq!(panel.read(cx).filter(), HistoryFilter::Documents);
        assert_eq!(panel.read(cx).visible_row_count(), 1);

        // Expand row 0 to reveal v1 at row 1, then revert row 1.
        panel.update(cx, |p, cx| {
            p.toggle_group_at_row(0, cx);
        });
        window.render_frame(cx);
        assert!(panel.read(cx).is_row_expanded(0));
        assert_eq!(panel.read(cx).visible_row_count(), 2);

        panel.update(cx, |p, cx| {
            p.trigger_revert_row(1, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let on_disk = std::fs::read_to_string(&doc_path).unwrap();
    assert_eq!(on_disk, "# Guide v1\n\nInitial multi-line content.\n");
}

#[gpui_kit::test]
fn history_diff_modal_compares_document_and_reverts_on_disk(cx: &mut TestAppContext) {
    let tmp = TempFolder::new("history-diff-modal");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "DiffModal".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/guide.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(&doc_path, "# Guide\nOld line\nFooter\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_document_and_materialize(
                root,
                &cfg,
                "en",
                "docs/guide.md",
                "# Guide\nNew line\nFooter\n",
                TranslationOrigin::Human,
            )
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.set_history_visible(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        let panel = studio.read(cx).history_panel();
        panel.update(cx, |p, cx| {
            p.set_filter(HistoryFilter::Documents, cx);
            p.toggle_group_at_row(0, cx);
            p.trigger_compare_row(1, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    // Modal opens immediately in loading state before the background diff task finishes.
    cx.update_window(handle.into(), |_, window, cx| {
        assert!(studio.read(cx).is_history_diff_modal_open());
        let modal = studio.read(cx).history_diff_modal();
        assert!(modal.read(cx).is_loading());
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_history_diff_modal_open());
        let modal = studio.read(cx).history_diff_modal();
        assert!(!modal.read(cx).is_loading());
        assert_eq!(modal.read(cx).change_counts(), (1, 1));
        assert_eq!(modal.read(cx).diff_line_count(), 4);

        modal.update(cx, |m, cx| m.trigger_revert(cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_history_diff_modal_open());
    })
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(&doc_path).unwrap(),
        "# Guide\nOld line\nFooter\n"
    );
}

#[gpui_kit::test]
fn source_editor_explicit_save_and_auto_save_on_leave_setting(cx: &mut TestAppContext) {
    let tmp = TempFolder::new("explicit-save-docs");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "ExplicitSave".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_mf2 = root.join("locales/en/ui.mf2");
    let doc_path = root.join("locales/en/docs/notes.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(&doc_path, "# Notes v1\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Open `docs/notes.md` and type into the source editor: disk should NOT be written yet.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.jump_to_span(
                &polyglot_lib::SpanInfo {
                    file: Some(doc_path.clone()),
                    line: None,
                    column: None,
                    byte_range: None,
                },
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("v2 ");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).has_unsaved_source_file());
    });
    assert_eq!(std::fs::read_to_string(&doc_path).unwrap(), "# Notes v1\n");

    // Explicit save writes to disk and clears dirty state.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.save_active_source_file(window, cx);
        });
        window.render_frame(cx);
        assert!(!studio.read(cx).has_unsaved_source_file());
    });
    vcx.run_until_parked();
    let saved_v2 = std::fs::read_to_string(&doc_path).unwrap();
    assert!(saved_v2.contains("v2 "));

    // With `auto_save_on_leave = true` (default), guard_unsaved_source_editor saves and proceeds.
    let proceeded = Arc::new(Mutex::new(false));
    let proceeded_a = Arc::clone(&proceeded);
    vcx.simulate_input("v3 ");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.guard_unsaved_source_editor(window, cx, move |_, _, _| {
                *proceeded_a.lock().unwrap() = true;
            });
        });
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    assert!(*proceeded.lock().unwrap());
    let saved_v3 = std::fs::read_to_string(&doc_path).unwrap();
    assert!(saved_v3.contains("v3 "));

    // With `auto_save_on_leave = false`, guard_unsaved_source_editor opens confirmation dialog
    // instead of immediately proceeding or writing to disk.
    let proceeded_false = Arc::new(Mutex::new(false));
    let proceeded_b = Arc::clone(&proceeded_false);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_auto_save_on_leave(false, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("v4 ");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.guard_unsaved_source_editor(window, cx, move |_, _, _| {
                *proceeded_b.lock().unwrap() = true;
            });
        });
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    assert!(!*proceeded_false.lock().unwrap());
    assert_eq!(std::fs::read_to_string(&doc_path).unwrap(), saved_v3);
}

#[gpui_kit::test]
fn summary_document_context_menu_shows_history_and_deletes_document(cx: &mut TestAppContext) {
    let tmp = TempFolder::new("summary-doc-ctx-menu");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "DocCtxMenu".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_mf2 = root.join("locales/en/ui.mf2");
    let fr_mf2 = root.join("locales/fr/ui.mf2");
    let en_doc = root.join("locales/en/docs/guide.md");
    let fr_doc = root.join("locales/fr/docs/guide.md");
    std::fs::create_dir_all(en_doc.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_doc.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\n").unwrap();
    std::fs::write(&fr_mf2, "hello = Bonjour\n").unwrap();
    std::fs::write(&en_doc, "# Guide v1\n").unwrap();
    std::fs::write(&fr_doc, "# Guide FR v1\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_document_and_materialize(
                root,
                &cfg,
                "en",
                "docs/guide.md",
                "# Guide v2\n",
                TranslationOrigin::Human,
            )
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    // 1. Show document history opens History sidebar on Documents tab pinned to `docs/guide.md`.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.open_document_history(None, "docs/guide.md".to_string(), None, window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).filter(), HistoryFilter::Documents);
        assert_eq!(panel.read(cx).pinned_entry_key(), Some("docs/guide.md"));
        assert!(panel.read(cx).visible_row_count() >= 2);
    })
    .unwrap();

    // 2. Delete document confirmation dialog deletes the document across all locale folders.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_document_dialog(None, "docs/guide.md".to_string(), window, cx);
        });
        window.render_frame(cx);
        window.click("delete-document-confirm-btn", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(!en_doc.exists());
    assert!(!fr_doc.exists());
}

#[gpui_kit::test]
fn go_to_message_in_file_opens_source_editor_even_when_prefer_message_editor_is_enabled(
    cx: &mut TestAppContext,
) {
    let tmp = TempFolder::new("goto-message-file");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "GoToMsg".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    let en_mf2 = root.join("locales/en/ui.mf2");
    std::fs::create_dir_all(en_mf2.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "first = One\nsecond = Two\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.set_prefer_message_editor(true, cx);
            s.jump_to_span_in_source_editor(
                &polyglot_lib::SpanInfo {
                    file: Some(en_mf2.clone()),
                    line: Some(2),
                    column: Some(1),
                    byte_range: None,
                },
                window,
                cx,
            );
        });
        window.render_frame(cx);
        let s = studio.read(cx);
        assert!(!s.is_message_editor_panel_open());
        let ed = s.source_editor();
        assert_eq!(ed.read(cx).value().as_ref(), "first = One\nsecond = Two\n");
        assert_eq!(ed.read(cx).cursor_position().line, 1);
    })
    .unwrap();
}

#[gpui_kit::test]
fn studio_history_terms_tab_all_languages_truncated_compare_copy_and_workspace(
    cx: &mut TestAppContext,
) {
    let tmp = TempFolder::new("history-terms-and-truncated");
    let root = tmp.path();
    let ws_root = root.join("ws");
    let proj_a = ws_root.join("app-a");
    std::fs::create_dir_all(proj_a.join("locales/en/docs")).unwrap();
    std::fs::create_dir_all(proj_a.join("locales/fr")).unwrap();

    let cfg_a = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "AppA".to_string(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    };
    std::fs::write(
        proj_a.join("polyglot.toml"),
        cfg_a.to_toml_string().unwrap(),
    )
    .unwrap();
    std::fs::write(proj_a.join("locales/en/ui.mf2"), "hello = Hello v1\n").unwrap();
    std::fs::write(proj_a.join("locales/fr/ui.mf2"), "hello = Bonjour v1\n").unwrap();
    std::fs::write(
        proj_a.join("locales/en/docs/guide.md"),
        "# Guide v1\nLine two v1\nLine three v1\n",
    )
    .unwrap();
    std::fs::write(
        ws_root.join("polyglot.toml"),
        "[workspace]\nname = \"Suite\"\nmembers = [\"app-a\"]\n",
    )
    .unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        let sync = store.sync_project_from_disk(&proj_a, &cfg_a).unwrap();
        store
            .upsert_document_and_materialize(
                &proj_a,
                &cfg_a,
                "en",
                "docs/guide.md",
                "# Guide v2\nLine two v2\nLine three v2\n",
                polyglot_lib::TranslationOrigin::Human,
            )
            .unwrap();
        let gl = store
            .create_glossary(
                "App Terms",
                polyglot_lib::GlossaryKind::Terminology,
                "en",
                None,
                false,
                Some(sync.project_id),
            )
            .unwrap();
        store
            .upsert_glossary_terms(
                &gl.id,
                &[polyglot_lib::GlossaryTermUpsert {
                    term: "Workspace".to_string(),
                    case_sensitive: true,
                    exact_match: true,
                    part_of_speech: None,
                    definition: Some("Container v1".to_string()),
                    notes: None,
                    replacement: None,
                    translations: [("fr".to_string(), "Espace".to_string())]
                        .into_iter()
                        .collect(),
                }],
                None,
            )
            .unwrap();
        store
            .upsert_glossary_terms(
                &gl.id,
                &[polyglot_lib::GlossaryTermUpsert {
                    term: "Workspace".to_string(),
                    case_sensitive: true,
                    exact_match: true,
                    part_of_speech: None,
                    definition: Some("Container v2".to_string()),
                    notes: None,
                    replacement: None,
                    translations: [("fr".to_string(), "Espace de travail".to_string())]
                        .into_iter()
                        .collect(),
                }],
                None,
            )
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![ws_root.clone()]);

    // 1. Open History on the workspace (defaults to All languages + All tab including terms).
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.set_history_visible(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(panel.read(cx).visible_row_count() >= 2);
        // Switch to Terms tab in workspace scope and verify glossary terms load.
        panel.update(cx, |p, cx| p.select_filter(HistoryFilter::Terms, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).filter(), HistoryFilter::Terms);
        assert!(panel.read(cx).visible_row_count() >= 1);
    })
    .unwrap();

    // 2. Focus project `app-a`, switch to Documents tab, expand `docs/guide.md`, trigger
    // lazy full-text Compare with current AND lazy full-text Copy value on the truncated v1 row.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_document_history(
                Some(0),
                "docs/guide.md".to_string(),
                Some("en".to_string()),
                window,
                cx,
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert!(panel.read(cx).is_row_expanded(0));
        assert!(panel.read(cx).visible_row_count() >= 2);
        panel.update(cx, |p, cx| {
            p.trigger_copy_row(1, String::new(), cx);
            p.trigger_compare_row(1, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_history_diff_modal_open());
        let modal = studio.read(cx).history_diff_modal();
        assert!(!modal.read(cx).is_loading());
        // Switch to Terms tab on single project and revert a glossary term child row.
        let panel = studio.read(cx).history_panel();
        panel.update(cx, |p, cx| {
            p.set_search_query("", window, cx);
            p.select_filter(HistoryFilter::Terms, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).filter(), HistoryFilter::Terms);
        if panel.read(cx).visible_row_count() > 0 {
            panel.update(cx, |p, cx| {
                p.toggle_group_at_row(0, cx);
                if p.visible_row_count() > 1 {
                    p.trigger_revert_row(1, cx);
                }
            });
        }
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}
