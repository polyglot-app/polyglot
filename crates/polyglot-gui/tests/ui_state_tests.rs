//! Integration and headless GPUI tests for the formal `PersistedUiState` / `ui_state.json`
//! visual state tree, multi-window isolation, and single-window project ownership.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui_kit::component::Root;
use gpui_kit::{
    AppContext as _, Entity, ListOffset, TestAppContext, VisualTestContext, Window, WindowHandle,
    px, size,
};
use polyglot_gui::history_panel::HistoryFilter;
use polyglot_gui::notes_panel::NotesFilter;
use polyglot_gui::project_summary::{DocumentSummaryFilter, SummaryFilter};
use polyglot_gui::settings::GuiSettings;
use polyglot_gui::{
    AppBrand, DEFAULT_DIAGNOSTICS_HEIGHT, DockLayoutState, PersistedUiState, PolyglotStudio,
    ProjectTabUiState, SavedActiveDocument, SavedListOffset, SavedWindowBounds, ScreenMode,
    StudioExtension, UI_STATE_SCHEMA_VERSION, WindowUiState, compute_window_key, install_extension,
};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "polyglot-ui-state-test-{prefix}-{}-{id}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_test_project(root: &Path, name: &str) -> PathBuf {
    let en_dir = root.join("locales/en");
    let fr_dir = root.join("locales/fr");
    std::fs::create_dir_all(&en_dir).expect("create en dir");
    std::fs::create_dir_all(&fr_dir).expect("create fr dir");
    std::fs::write(
        root.join("polyglot.toml"),
        format!(
            r#"version = 1

[project]
name = "{name}"
source_locale = "en"
source_dir = "locales"
source_format = "icu_v2"

[[targets]]
id = "i18next"
format = "i18next"
output = "build/i18next"
"#
        ),
    )
    .expect("write polyglot.toml");
    std::fs::write(en_dir.join("ui.mf2"), "hello = Hello\nbye = Goodbye\n").expect("write en");
    std::fs::write(fr_dir.join("ui.mf2"), "hello = Bonjour\n").expect("write fr");
    root.join("polyglot.toml")
}

struct PersistingTestExtension {
    saved_payload: Mutex<Option<serde_json::Value>>,
    restored_payloads: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl StudioExtension for PersistingTestExtension {
    fn save_ui_state(&self) -> Option<serde_json::Value> {
        self.saved_payload.lock().unwrap().clone()
    }

    fn restore_ui_state(&self, state: serde_json::Value) {
        self.restored_payloads.lock().unwrap().push(state);
    }
}

fn open_isolated_window(
    cx: &mut TestAppContext,
    initial_paths: Vec<PathBuf>,
) -> (WindowHandle<Root>, Entity<PolyglotStudio>) {
    let mut studio = None;
    let window = cx.open_window(
        size(px(1280.), px(800.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| {
                PolyglotStudio::new_isolated_with_layout(
                    GuiSettings::default(),
                    DockLayoutState::default(),
                    initial_paths,
                    window,
                    cx,
                )
            });
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    (window, studio.expect("window must create studio"))
}

#[test]
fn persisted_ui_state_full_json_roundtrip_and_clamping() {
    let tmp = TempDir::new("roundtrip");
    let path = tmp.path().join("ui_state.json");

    let mut tree_ids = BTreeSet::new();
    tree_ids.insert("proj:/tmp/alpha/polyglot.toml".to_string());
    tree_ids.insert("loc:/tmp/alpha/polyglot.toml:en".to_string());

    let mut ws_tree_ids = BTreeSet::new();
    ws_tree_ids.insert("ws:/tmp/ws".to_string());

    let mut extensions = HashMap::new();
    extensions.insert(
        "extension".to_string(),
        serde_json::json!({"active_tab": "teams", "side_panel_open": true}),
    );

    let win = WindowUiState {
        window_key: compute_window_key(
            &[PathBuf::from("/tmp/ws")],
            &[PathBuf::from("/tmp/alpha"), PathBuf::from("/tmp/beta")],
        ),
        bounds: Some(SavedWindowBounds {
            x: 100.0,
            y: 60.0,
            width: 1440.0,
            height: 900.0,
            maximized: false,
        }),
        screen: ScreenMode::Studio,
        dock: DockLayoutState {
            show_sidebar: true,
            show_editor: true,
            show_diagnostics: false,
            show_notes: true,
            show_history: true,
            show_ai_chat: false,
            left_sidebar_width: 280.0,
            notes_panel_width: 310.0,
            history_panel_width: 330.0,
            ai_panel_width: 390.0,
            diagnostics_height: 220.0,
        },
        open_workspaces: vec![PathBuf::from("/tmp/ws")],
        workspace_tree_expanded_ids: ws_tree_ids,
        projects: vec![
            ProjectTabUiState {
                root_dir: PathBuf::from("/tmp/alpha"),
                active_doc: Some(SavedActiveDocument::Glossary {
                    glossary_id: "gloss-42".to_string(),
                }),
                tree_expanded_ids: tree_ids,
                summary_filter: SummaryFilter::Missing,
                summary_doc_filter: DocumentSummaryFilter::Stale,
                summary_scroll: Some(SavedListOffset::from_list_offset(ListOffset {
                    item_ix: 14,
                    offset_in_item: px(12.5),
                })),
                glossary_scroll: Some(SavedListOffset {
                    item_ix: 7,
                    offset_in_item_px: 4.0,
                }),
                editor_cursor: Some((22, 8)),
                history_locale: Some("fr".to_string()),
            },
            ProjectTabUiState {
                root_dir: PathBuf::from("/tmp/beta"),
                active_doc: Some(SavedActiveDocument::Output {
                    target_id: "apple".to_string(),
                    relative_path: PathBuf::from("Localizable.xcstrings"),
                }),
                ..ProjectTabUiState::default()
            },
            ProjectTabUiState {
                root_dir: PathBuf::from("/tmp/gamma"),
                active_doc: Some(SavedActiveDocument::Source {
                    path: PathBuf::from("/tmp/gamma/locales/en/ui.mf2"),
                }),
                ..ProjectTabUiState::default()
            },
            ProjectTabUiState {
                root_dir: PathBuf::from("/tmp/delta"),
                active_doc: Some(SavedActiveDocument::ProjectSummary),
                ..ProjectTabUiState::default()
            },
        ],
        active_project: Some(PathBuf::from("/tmp/alpha")),
        no_project_ai_draft: "Translate missing French keys".to_string(),
        notes_filter: NotesFilter::Messages,
        history_filter: HistoryFilter::Documents,
        history_edited_only: false,
        extensions,
    };

    let state = PersistedUiState {
        schema_version: UI_STATE_SCHEMA_VERSION,
        default_layout: win.dock.clone(),
        windows: vec![win.clone()],
    };
    state.save_to(&path).expect("save_to");

    let loaded = PersistedUiState::load_from(&path);
    assert_eq!(loaded, state);
    assert_eq!(loaded.primary_window(), Some(&win));

    // Verify SavedListOffset round-trip with non-finite offset fallback.
    let bad_off = SavedListOffset {
        item_ix: 3,
        offset_in_item_px: f32::NAN,
    }
    .to_list_offset();
    assert_eq!(bad_off.item_ix, 3);
    assert_eq!(f32::from(bad_off.offset_in_item), 0.0);

    // Out-of-range panel dimensions clamp safely on load.
    let mut bad_state = state;
    bad_state.windows[0].dock.left_sidebar_width = 50.0;
    bad_state.windows[0].dock.diagnostics_height = 9999.0;
    bad_state.save_to(&path).expect("save unclamped");
    let clamped = PersistedUiState::load_from(&path);
    assert_eq!(clamped.windows[0].dock.left_sidebar_width, 170.0);
    assert_eq!(clamped.windows[0].dock.diagnostics_height, 460.0);

    // Non-finite panel dimensions fall back to defaults.
    let mut nan_state = clamped;
    nan_state.windows[0].dock.diagnostics_height = f32::NAN;
    let clamped_nan = nan_state.windows[0].dock.clamped();
    assert_eq!(clamped_nan.diagnostics_height, DEFAULT_DIAGNOSTICS_HEIGHT);
}

#[test]
fn persisted_ui_state_corrupt_or_unknown_schema_falls_back_to_defaults() {
    let tmp = TempDir::new("fallback");

    let missing = tmp.path().join("does-not-exist.json");
    assert_eq!(
        PersistedUiState::load_from(&missing),
        PersistedUiState::default()
    );

    let corrupt = tmp.path().join("corrupt.json");
    std::fs::write(&corrupt, "{ invalid json").expect("write corrupt");
    assert_eq!(
        PersistedUiState::load_from(&corrupt),
        PersistedUiState::default()
    );

    let future = tmp.path().join("future.json");
    std::fs::write(&future, r#"{"schema_version": 999, "windows": []}"#).expect("write future");
    assert_eq!(
        PersistedUiState::load_from(&future),
        PersistedUiState::default()
    );
}

#[test]
fn multi_window_merge_and_save_prevents_clobbering_and_updates_key() {
    let tmp = TempDir::new("multi-window");
    let path = tmp.path().join("ui_state.json");

    let proj_a = tmp.path().join("proj-a");
    let proj_b = tmp.path().join("proj-b");
    let proj_c = tmp.path().join("proj-c");

    let key_a = compute_window_key(&[], std::slice::from_ref(&proj_a));
    let key_b = compute_window_key(&[], std::slice::from_ref(&proj_b));

    let win_a = WindowUiState {
        window_key: key_a.clone(),
        dock: DockLayoutState {
            left_sidebar_width: 240.0,
            ..DockLayoutState::default()
        },
        projects: vec![ProjectTabUiState {
            root_dir: proj_a.clone(),
            ..ProjectTabUiState::default()
        }],
        active_project: Some(proj_a.clone()),
        ..WindowUiState::default()
    };
    PersistedUiState::merge_and_save_window(&path, None, win_a).expect("save win_a");

    let win_b = WindowUiState {
        window_key: key_b.clone(),
        dock: DockLayoutState {
            left_sidebar_width: 310.0,
            show_ai_chat: false,
            ..DockLayoutState::default()
        },
        projects: vec![ProjectTabUiState {
            root_dir: proj_b.clone(),
            ..ProjectTabUiState::default()
        }],
        active_project: Some(proj_b.clone()),
        ..WindowUiState::default()
    };
    PersistedUiState::merge_and_save_window(&path, None, win_b).expect("save win_b");

    let after_both = PersistedUiState::load_from(&path);
    assert_eq!(after_both.windows.len(), 2);
    assert_eq!(after_both.windows[0].window_key, key_b);
    assert_eq!(after_both.windows[1].window_key, key_a);

    // Window A adds Project C and updates its sidebar width, passing its previous_key so the
    // superseded key_a entry is replaced cleanly without touching Window B.
    let key_ac = compute_window_key(&[], &[proj_a.clone(), proj_c.clone()]);
    let win_ac = WindowUiState {
        window_key: key_ac.clone(),
        dock: DockLayoutState {
            left_sidebar_width: 295.0,
            ..DockLayoutState::default()
        },
        projects: vec![
            ProjectTabUiState {
                root_dir: proj_a,
                ..ProjectTabUiState::default()
            },
            ProjectTabUiState {
                root_dir: proj_c,
                ..ProjectTabUiState::default()
            },
        ],
        ..WindowUiState::default()
    };
    PersistedUiState::merge_and_save_window(&path, Some(&key_a), win_ac).expect("save win_ac");

    let after_update = PersistedUiState::load_from(&path);
    assert_eq!(after_update.windows.len(), 2);
    assert!(after_update.window_for_key(&key_a).is_none());
    assert_eq!(
        after_update
            .window_for_key(&key_ac)
            .expect("win_ac present")
            .dock
            .left_sidebar_width,
        295.0
    );
    let saved_b = after_update.window_for_key(&key_b).expect("win_b intact");
    assert_eq!(saved_b.dock.left_sidebar_width, 310.0);
    assert!(!saved_b.dock.show_ai_chat);
}

#[gpui_kit::test]
fn headless_studio_persists_and_restores_visual_state_across_restart(cx: &mut TestAppContext) {
    let tmp = TempDir::new("headless-restart");
    let proj_root = tmp.path().join("demo");
    let cfg_path = create_test_project(&proj_root, "Demo");
    let ui_state_path = tmp.path().join("ui_state.json");
    let glossary_id = "gloss-brand-terms".to_string();

    let restored_ext_payloads = Arc::new(Mutex::new(Vec::new()));
    let ext = PersistingTestExtension {
        saved_payload: Mutex::new(Some(
            serde_json::json!({"active_tab": "teams", "side_panel_open": true}),
        )),
        restored_payloads: restored_ext_payloads.clone(),
    };
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        install_extension(AppBrand::default(), Box::new(ext), cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Session 1: customize dock, filters, open Glossary, and persist to ui_state.json.
    let (handle1, studio1) = open_isolated_window(cx, vec![cfg_path.clone()]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.set_diagnostics_visible(false, cx);
            studio.set_notes_visible(true, cx);
            studio.set_history_visible(true, cx);
            studio.set_ai_chat_visible(false, cx);
            studio.project_summary().update(cx, |summary, cx| {
                summary.set_message_filter(SummaryFilter::Missing, cx);
                summary.set_document_filter(DocumentSummaryFilter::Stale, cx);
            });
            studio.notes_panel().update(cx, |notes, cx| {
                notes.select_filter(NotesFilter::Messages, cx);
            });
            studio.history_panel().update(cx, |history, cx| {
                history.select_filter(HistoryFilter::Messages, cx);
            });
            studio.open_glossary_by_id_for_test(0, &glossary_id, cx);
        });
        let _ = window;
    });
    vcx1.run_until_parked();
    vcx1.update(|_, cx| {
        studio1.update(cx, |studio, cx| {
            studio.persist_ui_state_now_for_test(cx);
        });
    });
    vcx1.run_until_parked();

    let persisted = PersistedUiState::load_from(&ui_state_path);
    let saved_win = persisted
        .primary_window()
        .cloned()
        .expect("window state persisted");
    assert!(!saved_win.dock.show_diagnostics);
    assert!(saved_win.dock.show_notes);
    assert!(saved_win.dock.show_history);
    assert!(!saved_win.dock.show_ai_chat);
    assert_eq!(saved_win.notes_filter, NotesFilter::Messages);
    assert_eq!(saved_win.history_filter, HistoryFilter::Messages);
    assert_eq!(saved_win.projects.len(), 1);
    assert_eq!(
        saved_win.projects[0].active_doc,
        Some(SavedActiveDocument::Glossary {
            glossary_id: glossary_id.clone()
        })
    );
    assert_eq!(saved_win.projects[0].summary_filter, SummaryFilter::Missing);
    assert_eq!(
        saved_win.projects[0].summary_doc_filter,
        DocumentSummaryFilter::Stale
    );
    assert_eq!(
        saved_win.extensions.get("extension"),
        Some(&serde_json::json!({"active_tab": "teams", "side_panel_open": true}))
    );

    // Close project in window 1 so window 2 is allowed to claim ownership cleanly.
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(None);
            studio.close_all_project_tabs(window, cx);
        });
    });
    vcx1.run_until_parked();

    // Session 2: fresh window applies the persisted WindowUiState.
    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_win.clone(), window, cx);
        });
    });
    vcx2.run_until_parked();

    vcx2.update(|_, cx| {
        studio2.update(cx, |studio, cx| {
            assert_eq!(studio.open_project_count(), 1);
            assert_eq!(studio.active_project_index(), Some(0));
            assert!(!studio.is_diagnostics_visible());
            assert!(studio.is_notes_visible());
            assert!(studio.is_history_visible());
            assert!(!studio.is_ai_chat_visible());
            assert_eq!(
                studio.project_summary().read(cx).message_filter(),
                SummaryFilter::Missing
            );
            assert_eq!(
                studio.project_summary().read(cx).document_filter(),
                DocumentSummaryFilter::Stale
            );
            assert_eq!(
                studio.notes_panel().read(cx).filter(),
                NotesFilter::Messages
            );
            assert_eq!(
                studio.history_panel().read(cx).filter(),
                HistoryFilter::Messages
            );
            let recaptured = studio.capture_ui_state_snapshot(cx);
            assert_eq!(
                recaptured.projects[0].active_doc,
                Some(SavedActiveDocument::Glossary {
                    glossary_id: glossary_id.clone()
                })
            );
        });
    });

    let restored = restored_ext_payloads.lock().unwrap();
    assert_eq!(
        restored.as_slice(),
        &[serde_json::json!({"active_tab": "teams", "side_panel_open": true})]
    );
}

#[gpui_kit::test]
fn headless_restore_enforces_single_window_project_ownership(cx: &mut TestAppContext) {
    let tmp = TempDir::new("ownership");
    let proj_a_root = tmp.path().join("proj-a");
    let proj_b_root = tmp.path().join("proj-b");
    let cfg_a = create_test_project(&proj_a_root, "ProjA");
    let _cfg_b = create_test_project(&proj_b_root, "ProjB");

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Window 1 already owns ProjA.
    let (handle1, _studio1) = open_isolated_window(cx, vec![cfg_a]);
    let vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.run_until_parked();

    // Window 2 attempts to restore a saved state containing both ProjA and ProjB.
    let saved_win2 = WindowUiState {
        window_key: compute_window_key(&[], &[proj_a_root.clone(), proj_b_root.clone()]),
        projects: vec![
            ProjectTabUiState {
                root_dir: proj_a_root,
                ..ProjectTabUiState::default()
            },
            ProjectTabUiState {
                root_dir: proj_b_root.clone(),
                ..ProjectTabUiState::default()
            },
        ],
        active_project: Some(proj_b_root),
        ..WindowUiState::default()
    };

    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_win2, window, cx);
        });
    });
    vcx2.run_until_parked();

    vcx2.update(|_, cx| {
        let studio = studio2.read(cx);
        // ProjA was skipped because Window 1 owns it; only ProjB opened in Window 2.
        assert_eq!(studio.open_project_count(), 1);
    });
}
