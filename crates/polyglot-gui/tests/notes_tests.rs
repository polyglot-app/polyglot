//! Headless GUI integration tests for locale-specific Notes in Message Editor, File Editor and History.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, px, size};
use polyglot_gui::editor_notes::Mf2LineIndex;
use polyglot_gui::history_panel::HistoryFilter;
use polyglot_lib::{PolyglotConfig, ProjectConfig, SourceFormat, TranslationStore};
use std::path::PathBuf;

struct TempFolder(PathBuf);
impl TempFolder {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "polyglot-notes-gui-test-{prefix}-{}-{}",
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

#[test]
fn mf2_line_index_pins_multiline_plural_body_rows_to_declaration_line() {
    let idx = Mf2LineIndex::from_declarations(
        vec![
            ("greeting".to_string(), 1),
            ("items".to_string(), 3),
            ("footer".to_string(), 8),
        ],
        10,
    );
    assert_eq!(idx.resolve_row(0), Some(("greeting", 0)));
    assert_eq!(idx.resolve_row(2), Some(("items", 2)));
    // Multiline plural body lines (rows 3..=6) all resolve to `items` declaration row 2.
    assert_eq!(idx.resolve_row(4), Some(("items", 2)));
    assert_eq!(idx.resolve_row(6), Some(("items", 2)));
    assert_eq!(idx.resolve_row(7), Some(("footer", 7)));
    assert_eq!(idx.declaration_row_for_key("items"), Some(2));
}

#[gpui_kit::test]
fn message_editor_inline_note_editing_disclosure_and_file_editor_notes_rail(
    cx: &mut TestAppContext,
) {
    let tmp = TempFolder::new("notes-e2e");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "NotesGui".to_string(),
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
    let doc_path = root.join("locales/en/docs/guide.md");
    std::fs::create_dir_all(doc_path.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_mf2.parent().unwrap()).unwrap();
    let en_src = "hello = Hello\nitems = .input {$n :number}\n  .match $n\n  one {{1 item}}\n  * {{{$n} items}}\n";
    std::fs::write(&en_mf2, en_src).unwrap();
    std::fs::write(&fr_mf2, "hello = Bonjour\n").unwrap();
    std::fs::write(&doc_path, "# Guide\nFirst paragraph\nSecond paragraph\n").unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_message_note(root, &cfg, "en", "items", "Initial plural note")
            .unwrap();
        store
            .upsert_message_note(root, &cfg, "en", "items", "Pluralization note for items")
            .unwrap();
        store
            .upsert_document_note(root, &cfg, "en", "docs/guide.md", None, 2, "Check phrasing")
            .unwrap();
        store
            .upsert_document_note(
                root,
                &cfg,
                "en",
                "docs/guide.md",
                None,
                2,
                "Check phrasing and tone",
            )
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    // 1. Open `en/ui.mf2` in the File Editor: note on multiline `items` pins gutter icon to row 1.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.jump_to_span_in_source_editor(
                &polyglot_lib::SpanInfo {
                    file: Some(en_mf2.clone()),
                    line: Some(1),
                    column: Some(1),
                    byte_range: None,
                },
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
        let s = studio.read(cx);
        assert_eq!(s.file_note_gutter_rows(), vec![1]);
        assert_eq!(s.file_notes_count(), 1);
        assert!(!s.is_file_notes_open());
    })
    .unwrap();

    // 2. Open `docs/guide.md` in the File Editor: gutter icon is on row 2, toggle rail off/on.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.jump_to_span_in_source_editor(
                &polyglot_lib::SpanInfo {
                    file: Some(doc_path.clone()),
                    line: Some(1),
                    column: Some(1),
                    byte_range: None,
                },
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
        assert_eq!(studio.read(cx).file_note_gutter_rows(), vec![2]);
        studio.update(cx, |s, cx| {
            s.open_file_note_editor_for_row(1, window, cx);
        });
        window.render_frame(cx);
        studio.update(cx, |s, cx| {
            s.save_editing_file_note(false, window, cx);
        });
        window.render_frame(cx);
        studio.update(cx, |s, cx| {
            s.open_file_note_editor_for_row(2, window, cx);
        });
        window.render_frame(cx);
        studio.update(cx, |s, cx| {
            s.save_editing_file_note(true, window, cx);
        });
        window.render_frame(cx);
        studio.update(cx, |s, cx| {
            s.open_file_note_editor_for_row(0, window, cx);
            s.cancel_editing_file_note(cx);
            s.toggle_file_notes_pane(cx);
        });
        assert!(studio.read(cx).is_file_notes_open());
        studio.update(cx, |s, cx| {
            s.toggle_file_notes_pane(cx);
        });
        assert!(!studio.read(cx).is_file_notes_open());
    })
    .unwrap();
    cx.run_until_parked();

    // 3. History Notes tab shows the persisted notes.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.set_history_visible(true, cx);
        });
        let panel = studio.read(cx).history_panel();
        panel.update(cx, |p, cx| {
            p.set_filter(HistoryFilter::Notes, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).history_panel();
        assert_eq!(panel.read(cx).filter(), HistoryFilter::Notes);
        assert!(panel.read(cx).visible_row_count() >= 2);
    })
    .unwrap();

    // 4. Message Editor loads notes for `items`, toggles disclosure and enters/saves inline note mode.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_message_editor(None, "items", window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert_eq!(
            panel.read(cx).locale_note("en"),
            Some("Pluralization note for items")
        );
        panel.update(cx, |p, cx| {
            p.toggle_note_expanded("en", cx);
            assert!(p.is_note_expanded("en"));
            p.start_editing_note("fr", window, cx);
            assert!(p.is_editing_note());
            p.save_editing(window, cx);
            assert!(!p.is_editing_note());
            p.start_editing_note("en", window, cx);
            assert!(p.is_editing_note());
            p.cancel_inline_edit(window, cx);
            assert!(!p.is_editing_note());
            p.delete_locale_note("en", cx);
            assert_eq!(p.locale_note("en"), None);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // 5. File editor delete_file_note_for_row deletes note from a multiline `.mf2` body line.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.jump_to_span_in_source_editor(
                &polyglot_lib::SpanInfo {
                    file: Some(en_mf2.clone()),
                    line: Some(1),
                    column: Some(1),
                    byte_range: None,
                },
                window,
                cx,
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            // Row 3 is inside `items` multiline plural body -> resolves to row 1.
            s.delete_file_note_for_row(3, window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).file_note_gutter_rows().is_empty());
    })
    .unwrap();

    // Original `.mf2` file on disk was never modified by note operations.
    assert_eq!(std::fs::read_to_string(&en_mf2).unwrap(), en_src);
}

#[gpui_kit::test]
fn scrolled_large_mf2_file_keeps_note_card_and_edit_card_visible_inside_rail(
    cx: &mut TestAppContext,
) {
    let tmp = TempFolder::new("notes-scroll-bounds");
    let root = tmp.path();

    let cfg = PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "ScrollNotes".to_string(),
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
    let mut lines = String::new();
    for i in 0..200 {
        lines.push_str(&format!(
            "msg-{i} = Message number {i} with enough text to test layout\n"
        ));
    }
    std::fs::write(&en_mf2, &lines).unwrap();
    std::fs::write(root.join("polyglot.toml"), cfg.to_toml_string().unwrap()).unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_message_note(root, &cfg, "en", "msg-150", "Deep line note at 150")
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    // Jump directly to line 151 (0-based row 150) so the editor scrolls deep into the file.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.jump_to_span_in_source_editor(
                &polyglot_lib::SpanInfo {
                    file: Some(en_mf2.clone()),
                    line: Some(151),
                    column: Some(1),
                    byte_range: None,
                },
                window,
                cx,
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        // Expand floating speech-bubble cards to verify overlay and card bounds.
        studio.update(cx, |s, cx| {
            s.toggle_file_notes_pane(cx);
        });
        window.render_frame(cx);
        let overlay = window.find("editor-source-wrap");
        assert!(overlay.visible(), "editor source container must be visible");
        let overlay_bounds = overlay.bounds();
        assert!(f32::from(overlay_bounds.size.height) > 200.0);

        let card = window.find(("editor-note-card", 0usize));
        assert!(
            card.visible(),
            "note card at row 150 must be visible inside overlay"
        );
        let card_bounds = card.bounds();
        assert!(
            card_bounds.origin.y >= overlay_bounds.origin.y - px(20.0)
                && card_bounds.origin.y < overlay_bounds.bottom(),
            "card y {:?} should be inside overlay {:?}..{:?}",
            card_bounds.origin.y,
            overlay_bounds.origin.y,
            overlay_bounds.bottom()
        );

        // Trigger "Add note" on row 152 and verify the edit card is visible inside the overlay.
        studio.update(cx, |s, cx| {
            s.open_file_note_editor_for_row(152, window, cx);
        });
        window.render_frame(cx);
        let edit_card = window.find(("editor-note-card-edit", 1usize));
        assert!(
            edit_card.visible(),
            "edit card for Add note at row 152 must be visible"
        );
        let edit_bounds = edit_card.bounds();
        assert!(
            edit_bounds.origin.y >= overlay_bounds.origin.y
                && edit_bounds.origin.y < overlay_bounds.bottom(),
            "edit card y {:?} should be inside overlay {:?}..{:?}",
            edit_bounds.origin.y,
            overlay_bounds.origin.y,
            overlay_bounds.bottom()
        );
    })
    .unwrap();
}

#[gpui_kit::test]
fn notes_panel_lists_filters_jumps_and_deletes_notes(cx: &mut gpui_kit::TestAppContext) {
    let tmp = TempFolder::new("notes-panel-demo");
    let root = tmp.path();
    let toml_str = r#"[project]
name = "Notes Panel Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#;
    std::fs::write(root.join("polyglot.toml"), toml_str).unwrap();
    let cfg = PolyglotConfig::load(&root.join("polyglot.toml")).unwrap();
    let en_mf2 = root.join("locales/en/ui.mf2");
    let fr_mf2 = root.join("locales/fr/ui.mf2");
    let en_doc = root.join("locales/en/guide.md");
    std::fs::create_dir_all(en_mf2.parent().unwrap()).unwrap();
    std::fs::create_dir_all(fr_mf2.parent().unwrap()).unwrap();
    std::fs::write(&en_mf2, "hello = Hello\ncheckout = Pay now\n").unwrap();
    std::fs::write(&fr_mf2, "hello = Bonjour\ncheckout = Payer\n").unwrap();
    std::fs::write(&en_doc, "# Guide\nLine two\nLine three\n").unwrap();

    let db_path = root.join(".polyglot-test-db").join("polyglot.db");
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(root, &cfg).unwrap();
        store
            .upsert_message_note(root, &cfg, "en", "checkout", "Keep CTA concise")
            .unwrap();
        store
            .upsert_message_note(root, &cfg, "fr", "hello", "Formal greeting")
            .unwrap();
        store
            .upsert_document_note(root, &cfg, "en", "guide.md", None, 2, "Check line 3")
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![root.to_path_buf()]);

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            assert!(!s.is_notes_visible());
            s.set_notes_visible(true, cx);
            assert!(s.is_notes_visible());
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Verify all 3 notes are loaded into NotesPanelView.
    let (all_items, notes_panel) = cx
        .update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let panel = studio.read(cx).notes_panel();
            let items = panel.read(cx).items().to_vec();
            assert_eq!(panel.read(cx).total_unfiltered_count(), 3);
            (items, panel)
        })
        .unwrap();
    assert_eq!(all_items.len(), 3);

    // Filter to Documents only.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |p, cx| {
            p.select_filter(polyglot_gui::notes_panel::NotesFilter::Documents, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let doc_item = cx
        .update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let items = notes_panel.read(cx).items().to_vec();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].note.target_key, "guide.md");
            items[0].clone()
        })
        .unwrap();

    // Filter to Messages + search query.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |p, cx| {
            p.select_filter(polyglot_gui::notes_panel::NotesFilter::Messages, cx);
            p.set_search_query("concise".into(), cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let msg_item = cx
        .update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let items = notes_panel.read(cx).items().to_vec();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].note.target_key, "checkout");
            items[0].clone()
        })
        .unwrap();

    // Jump to message note definition -> opens en/ui.mf2.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |_p, cx| {
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::JumpToNote {
                project_root: msg_item.project_root.clone(),
                note: msg_item.note.clone(),
            });
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(studio.read(cx).active_file(), Some(en_mf2.as_path()));
    })
    .unwrap();

    // Jump to document note line -> opens en/guide.md.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |_p, cx| {
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::JumpToNote {
                project_root: doc_item.project_root.clone(),
                note: doc_item.note.clone(),
            });
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(studio.read(cx).active_file(), Some(en_doc.as_path()));
    })
    .unwrap();

    // Delete document note via NotesPanelEvent::DeleteNote and verify count drops to 2.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |p, cx| {
            p.select_filter(polyglot_gui::notes_panel::NotesFilter::All, cx);
            p.set_search_query(String::new(), cx);
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::DeleteNote {
                project_root: doc_item.project_root.clone(),
                note: doc_item.note.clone(),
            });
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(notes_panel.read(cx).total_unfiltered_count(), 2);
        assert_eq!(notes_panel.read(cx).items().len(), 2);
        // Close via NotesPanelEvent::Close.
        notes_panel.update(cx, |_p, cx| {
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::Close);
        });
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, _window, cx| {
        assert!(!studio.read(cx).is_notes_visible());
    })
    .unwrap();
}

#[gpui_kit::test]
fn notes_panel_covers_locale_select_open_message_editor_and_workspace_scope(
    cx: &mut gpui_kit::TestAppContext,
) {
    let tmp = TempFolder::new("notes-panel-ws");
    let ws_root = tmp.path();
    let app_dir = ws_root.join("app");
    let docs_dir = ws_root.join("docs");
    std::fs::create_dir_all(app_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(app_dir.join("locales/fr")).unwrap();
    std::fs::create_dir_all(docs_dir.join("locales/en")).unwrap();

    std::fs::write(
        ws_root.join("polyglot.toml"),
        "version = 1\n[workspace]\nname = \"Demo WS\"\nmembers = [\"app\", \"docs\"]\n",
    )
    .unwrap();
    let app_toml = "[project]\nname = \"App\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\", \"fr\"]\nsource_dir = \"locales\"\n";
    let docs_toml = "[project]\nname = \"Docs\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n";
    std::fs::write(app_dir.join("polyglot.toml"), app_toml).unwrap();
    std::fs::write(docs_dir.join("polyglot.toml"), docs_toml).unwrap();
    std::fs::write(app_dir.join("locales/en/ui.mf2"), "hello = Hello\n").unwrap();
    std::fs::write(app_dir.join("locales/fr/ui.mf2"), "hello = Bonjour\n").unwrap();
    std::fs::write(docs_dir.join("locales/en/ui.mf2"), "title = Docs\n").unwrap();
    std::fs::write(docs_dir.join("locales/en/readme.md"), "# Title\nBody\n").unwrap();

    let app_cfg = PolyglotConfig::load(&app_dir.join("polyglot.toml")).unwrap();
    let docs_cfg = PolyglotConfig::load(&docs_dir.join("polyglot.toml")).unwrap();
    let db_path = ws_root.join(".polyglot-test-db").join("polyglot.db");
    let long_note = "A".repeat(220);
    {
        let mut store = TranslationStore::open_at(&db_path).unwrap();
        store.sync_project_from_disk(&app_dir, &app_cfg).unwrap();
        store.sync_project_from_disk(&docs_dir, &docs_cfg).unwrap();
        store
            .upsert_message_note(&app_dir, &app_cfg, "en", "hello", &long_note)
            .unwrap();
        store
            .upsert_message_note(&app_dir, &app_cfg, "fr", "hello", "Note en français")
            .unwrap();
        store
            .upsert_document_note(&docs_dir, &docs_cfg, "en", "readme.md", None, 1, "Doc note")
            .unwrap();
    }

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1400.0), px(900.0)), vec![ws_root.to_path_buf()]);

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.set_notes_visible(true, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let notes_panel = cx
        .update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let panel = studio.read(cx).notes_panel();
            assert_eq!(panel.read(cx).items().len(), 2);
            assert!(matches!(
                panel.read(cx).scope(),
                polyglot_gui::notes_panel::NotesScope::Project { .. }
            ));
            assert_eq!(
                panel.read(cx).filter(),
                polyglot_gui::notes_panel::NotesFilter::All
            );
            assert_eq!(panel.read(cx).search_query(), "");
            assert_eq!(panel.read(cx).selected_locale(), None);
            panel
        })
        .unwrap();

    // Select locale "fr" -> only 1 note remains.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |_p, cx| {
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::SelectLocale(
                Some("fr".into()),
            ));
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let fr_item = cx
        .update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(notes_panel.read(cx).selected_locale(), Some("fr"));
            let items = notes_panel.read(cx).items().to_vec();
            assert_eq!(items.len(), 1);
            items[0].clone()
        })
        .unwrap();

    // Open in Message Editor from Notes Panel event.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |_p, cx| {
            cx.emit(
                polyglot_gui::notes_panel::NotesPanelEvent::OpenInMessageEditor {
                    project_root: fr_item.project_root.clone(),
                    locale: fr_item.note.locale.clone(),
                    entry_key: fr_item.note.target_key.clone(),
                },
            );
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    // Delete message note and clear filters.
    cx.update_window(handle.into(), |_, window, cx| {
        notes_panel.update(cx, |p, cx| {
            p.reset_filters_silent(cx);
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::SelectLocale(
                None,
            ));
            cx.emit(polyglot_gui::notes_panel::NotesPanelEvent::DeleteNote {
                project_root: fr_item.project_root.clone(),
                note: fr_item.note.clone(),
            });
        });
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(notes_panel.read(cx).total_unfiltered_count(), 1);
        let remaining = notes_panel.read(cx).items().to_vec();
        notes_panel.update(cx, |p, cx| {
            p.set_notes(
                polyglot_gui::notes_panel::NotesScope::Workspace {
                    workspace_root: ws_root.to_path_buf(),
                    workspace_name: "Demo WS".into(),
                    locale: None,
                    available_locales: vec!["en".into(), "fr".into()],
                },
                remaining,
                1,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(matches!(
            notes_panel.read(cx).scope(),
            polyglot_gui::notes_panel::NotesScope::Workspace { .. }
        ));
        notes_panel.update(cx, |p, cx| p.clear(cx));
        window.render_frame(cx);
        assert_eq!(
            *notes_panel.read(cx).scope(),
            polyglot_gui::notes_panel::NotesScope::None
        );
    })
    .unwrap();
}
