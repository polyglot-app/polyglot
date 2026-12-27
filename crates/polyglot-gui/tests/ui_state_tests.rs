//! Integration and headless GPUI tests for the formal `PersistedUiState` / `ui_state.json`
//! visual state tree, multi-window isolation, and single-window project ownership.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, IntoElement, ListOffset, Modifiers,
    ParentElement as _, ScrollDelta, ScrollEvent, TestAppContext, TouchPhase, VisualTestContext,
    Window, WindowHandle, div, point, px, size,
};
use polyglot_gui::history_panel::HistoryFilter;
use polyglot_gui::notes_panel::NotesFilter;
use polyglot_gui::project_summary::{DocumentSummaryFilter, SummaryFilter};
use polyglot_gui::settings::GuiSettings;
use polyglot_gui::workspace_model::{ActiveDocument, WorkspaceModel};
use polyglot_gui::{
    AppBrand, DEFAULT_DIAGNOSTICS_HEIGHT, DockLayoutState, ExtensionOverlaySlot, OverlayId,
    PersistedUiState, PolyglotStudio, ProjectTabUiState, SavedActiveDocument, SavedListOffset,
    SavedWindowBounds, ScreenMode, StudioEvent, StudioExtension, StudioHost,
    UI_STATE_SCHEMA_VERSION, WindowUiState, compute_window_key, install_extension,
};
use polyglot_lib::{GlossaryKind, GlossaryTermUpsert, TranslationStore};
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
        active_workspace_summary: Some(PathBuf::from("/tmp/ws")),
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

fn settle_frames(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.run_until_parked();
}

/// Realistic test extension mirroring ProExtension's side-panel persistence and host bridge.
#[derive(Default)]
struct SidePanelExtState {
    host: Option<StudioHost>,
    side_panel_open: bool,
    active_tab: String,
    current_screen: ScreenMode,
}

#[derive(Clone, Default)]
struct SidePanelTestExtension {
    inner: Arc<Mutex<SidePanelExtState>>,
}

impl SidePanelTestExtension {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SidePanelExtState {
                host: None,
                side_panel_open: false,
                active_tab: "people".to_string(),
                current_screen: ScreenMode::Studio,
            })),
        }
    }

    fn open_side_panel(&self) {
        let host = {
            let mut st = self.inner.lock().unwrap();
            st.side_panel_open = true;
            st.host.clone()
        };
        if let Some(h) = host {
            let _ = h.open_side_panel("people-and-teams");
        }
    }

    fn close_side_panel(&self) {
        let host = {
            let mut st = self.inner.lock().unwrap();
            st.side_panel_open = false;
            st.host.clone()
        };
        if let Some(h) = host {
            let _ = h.close_overlay("people-and-teams");
        }
    }
}

impl StudioExtension for SidePanelTestExtension {
    fn on_attach(&self, host: StudioHost) {
        self.inner.lock().unwrap().host = Some(host);
    }

    fn on_event(&self, event: StudioEvent) {
        let mut st = self.inner.lock().unwrap();
        match event {
            StudioEvent::ScreenChanged { mode } => {
                st.current_screen = mode;
                if mode != ScreenMode::Studio {
                    st.side_panel_open = false;
                }
            }
            StudioEvent::OverlayClosed { id } if id == "people-and-teams" => {
                st.side_panel_open = false;
            }
            _ => {}
        }
    }

    fn render_overlay(
        &self,
        overlay_id: &str,
        _slot: ExtensionOverlaySlot,
        _host: &StudioHost,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        (overlay_id == "people-and-teams").then(|| div().child("People & Teams").into_any_element())
    }

    fn save_ui_state(&self) -> Option<serde_json::Value> {
        let st = self.inner.lock().unwrap();
        Some(serde_json::json!({
            "active_tab": st.active_tab,
            "side_panel_open": st.side_panel_open && st.current_screen == ScreenMode::Studio,
        }))
    }

    fn restore_ui_state(&self, state: serde_json::Value) {
        let should_open = {
            let mut st = self.inner.lock().unwrap();
            if let Some(tab) = state.get("active_tab").and_then(|v| v.as_str()) {
                st.active_tab = tab.to_string();
            }
            let want_open = state
                .get("side_panel_open")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            want_open && st.current_screen == ScreenMode::Studio
        };
        if should_open {
            self.open_side_panel();
        }
    }
}

#[test]
fn permutation_workspace_open_project_preserves_active_glossary() {
    let tmp = TempDir::new("preserve-gloss");
    let proj_root = tmp.path().join("app");
    let cfg = create_test_project(&proj_root, "App");

    let mut model = WorkspaceModel::new();
    let ix = model.open_project(&cfg).expect("open project");
    model.projects[ix].active_doc = Some(ActiveDocument::Glossary {
        glossary_id: "gloss-keep-me".to_string(),
    });

    // Re-opening the same project must NOT clobber ActiveDocument::Glossary.
    let ix2 = model.open_project(&cfg).expect("reopen project");
    assert_eq!(ix, ix2);
    assert_eq!(
        model.projects[ix2].active_doc,
        Some(ActiveDocument::Glossary {
            glossary_id: "gloss-keep-me".to_string(),
        })
    );
}

#[gpui_kit::test]
fn permutation_glossary_scroll_and_extension_side_panel_survive_restart(cx: &mut TestAppContext) {
    let tmp = TempDir::new("gloss-scroll-panel");
    let ws_root = tmp.path().to_path_buf();
    let proj_a_root = ws_root.join("app-a");
    let proj_b_root = ws_root.join("app-b");
    let cfg_a = create_test_project(&proj_a_root, "AppA");
    let _cfg_b = create_test_project(&proj_b_root, "AppB");
    let ws_cfg = ws_root.join("polyglot.toml");
    std::fs::write(
        &ws_cfg,
        "version = 1\n\n[workspace]\nname = \"ws\"\nmembers = [\"app-a\", \"app-b\"]\n",
    )
    .unwrap();
    let ui_state_path = tmp.path().join("ui_state.json");

    // Seed a glossary with 40 terms in the isolated default SQLite DB so scrolling is real.
    let mut store = TranslationStore::open_default().expect("open isolated db");
    let loaded_a = polyglot_lib::PolyglotConfig::load(&cfg_a).unwrap();
    let rec_a = store.sync_project_config(&proj_a_root, &loaded_a).unwrap();
    let glossary = store
        .create_glossary_with_workspace(
            "Big Glossary",
            GlossaryKind::Terminology,
            "en",
            Some("40 terms"),
            false,
            None,
            Some(rec_a.id),
        )
        .unwrap();
    let terms: Vec<GlossaryTermUpsert> = (0..40)
        .map(|i| GlossaryTermUpsert {
            term: format!("Term-{i:02}"),
            ..GlossaryTermUpsert::default()
        })
        .collect();
    store
        .upsert_glossary_terms(&glossary.id, &terms, None)
        .unwrap();
    drop(store);

    let ext = SidePanelTestExtension::new();
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        install_extension(AppBrand::default(), Box::new(ext.clone()), cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Session 1: open workspace, hide AI chat, open glossary, scroll to item 22, open side panel.
    let (handle1, studio1) = open_isolated_window(cx, vec![ws_cfg]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.set_ai_chat_visible(false, cx);
            studio.open_glossary_by_id_for_test(0, &glossary.id, cx);
            studio.glossary_view().update(cx, |gv, _| {
                gv.scroll_to_offset(ListOffset {
                    item_ix: 22,
                    offset_in_item: px(4.0),
                });
            });
            let _ = window;
        });
    });
    settle_frames(&mut vcx1);

    // Open People & Teams via extension host — must automatically persist ui_state.json without
    // any manual save call!
    ext.open_side_panel();
    settle_frames(&mut vcx1);

    // Verify ui_state.json captured Glossary, scroll offset 22, AI chat hidden, and side panel open.
    let persisted = PersistedUiState::load_from(&ui_state_path);
    let saved_win = persisted
        .primary_window()
        .cloned()
        .expect("ui_state.json saved");
    assert!(!saved_win.dock.show_ai_chat);
    assert_eq!(
        saved_win.projects[0].active_doc,
        Some(SavedActiveDocument::Glossary {
            glossary_id: glossary.id.clone(),
        })
    );
    assert_eq!(
        saved_win.projects[0].glossary_scroll.map(|s| s.item_ix),
        Some(22)
    );
    assert_eq!(
        saved_win
            .extensions
            .get("extension")
            .and_then(|v| v.get("side_panel_open"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    // Close Session 1 (without writing to ui_state_path).
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(None);
            studio.close_all_project_tabs(window, cx);
        });
    });
    settle_frames(&mut vcx1);

    // Session 2: fresh window restores ui_state.json, renders frames, AND runs glossary reload()
    // simulating background DB sync completion.
    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_win.clone(), window, cx);
        });
    });
    settle_frames(&mut vcx2);

    // Simulate post-startup background DB sync calling glossary_view.reload(cx).
    vcx2.update(|_, cx| {
        studio2.update(cx, |studio, cx| {
            studio.glossary_view().update(cx, |gv, cx| gv.reload(cx));
        });
    });
    settle_frames(&mut vcx2);

    vcx2.update(|_, cx| {
        studio2.update(cx, |studio, cx| {
            assert!(
                !studio.is_ai_chat_visible(),
                "AI Assistant must stay hidden"
            );
            assert!(
                studio.is_overlay_open(&OverlayId::ExtensionSidePanel(
                    "people-and-teams".to_string()
                )),
                "People & Teams overlay side panel must re-open on restart"
            );
            let snap = studio.capture_ui_state_snapshot(cx);
            assert_eq!(
                snap.projects[0].active_doc,
                Some(SavedActiveDocument::Glossary {
                    glossary_id: glossary.id.clone(),
                }),
                "Active document must remain Glossary and never snap back to Summary"
            );
            let restored_scroll = studio.glossary_view().read(cx).scroll_offset();
            assert_eq!(
                restored_scroll.item_ix, 22,
                "Glossary scroll offset must survive first layout and post-startup reload"
            );
        });
    });
}

#[gpui_kit::test]
fn permutation_source_cursor_summary_scroll_and_workspace_overview_survive_restart(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new("all-docs-perm");
    let ws_root = tmp.path().to_path_buf();
    let proj_a_root = ws_root.join("app-a");
    let proj_b_root = ws_root.join("app-b");
    let _cfg_a = create_test_project(&proj_a_root, "AppA");
    let _cfg_b = create_test_project(&proj_b_root, "AppB");

    // Populate 35 keys in AppA so summary list can scroll cleanly.
    let mut big_en = String::new();
    for i in 0..35 {
        big_en.push_str(&format!("key_{i:02} = Value number {i}\n"));
    }
    let en_path = proj_a_root.join("locales/en/ui.mf2");
    std::fs::write(&en_path, &big_en).unwrap();
    let ws_cfg = ws_root.join("polyglot.toml");
    std::fs::write(
        &ws_cfg,
        "version = 1\n\n[workspace]\nname = \"ws\"\nmembers = [\"app-a\", \"app-b\"]\n",
    )
    .unwrap();
    let ui_state_path = tmp.path().join("ui_state.json");

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Session 1: Tab 0 on Source file at line 10 col 4; save & verify restore.
    let (handle1, studio1) = open_isolated_window(cx, vec![ws_cfg.clone()]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.compile_all_projects_sync(window, cx);
            studio.open_editor_file(&en_path, window, cx);
            studio.source_editor().update(cx, |ed, cx| {
                ed.set_cursor_position(
                    gpui_kit::component::input::Position::new(10, 4),
                    window,
                    cx,
                );
            });
            studio.persist_ui_state_now_for_test(cx);
        });
    });
    settle_frames(&mut vcx1);

    let saved_source = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved source state");
    assert_eq!(
        saved_source.projects[0].active_doc,
        Some(SavedActiveDocument::Source {
            path: en_path.clone()
        })
    );
    assert_eq!(saved_source.projects[0].editor_cursor, Some((10, 4)));

    // Switch to ProjectSummary, scroll to item 12, persist, close window 1.
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.open_active_project_summary(window, cx);
            studio.project_summary().update(cx, |summary, _| {
                summary.scroll_to_offset(ListOffset {
                    item_ix: 12,
                    offset_in_item: px(0.0),
                });
            });
            studio.persist_ui_state_now_for_test(cx);
        });
    });
    settle_frames(&mut vcx1);
    let saved_summary = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved summary state");
    assert_eq!(
        saved_summary.projects[0].summary_scroll.map(|s| s.item_ix),
        Some(12)
    );

    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(None);
            studio.close_all_project_tabs(window, cx);
        });
    });
    settle_frames(&mut vcx1);

    // Session 2: restore Source cursor state.
    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_source, window, cx);
        });
    });
    settle_frames(&mut vcx2);
    vcx2.update(|_, cx| {
        let pos = studio2.read(cx).source_editor().read(cx).cursor_position();
        assert_eq!((pos.line, pos.character), (10, 4));
    });
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| studio.close_all_project_tabs(window, cx));
    });
    settle_frames(&mut vcx2);

    // Session 3: restore ProjectSummary scroll offset, THEN compile (simulating async startup compile).
    let (handle3, studio3) = open_isolated_window(cx, Vec::new());
    let mut vcx3 = VisualTestContext::from_window(handle3.into(), cx);
    vcx3.update(|window, cx| {
        studio3.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_summary, window, cx);
        });
    });
    vcx3.update(|window, cx| {
        studio3.update(cx, |studio, cx| {
            studio.compile_all_projects_sync(window, cx);
        });
    });
    settle_frames(&mut vcx3);
    vcx3.update(|_, cx| {
        let off = studio3.read(cx).project_summary().read(cx).scroll_offset();
        assert_eq!(
            off.item_ix, 12,
            "ProjectSummary scroll offset must survive async startup compile"
        );
    });
}

#[gpui_kit::test]
fn permutation_launch_screen_preserves_dock_layout_and_suppresses_extension_side_panel(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new("launch-perm");
    let proj_root = tmp.path().join("demo");
    let cfg = create_test_project(&proj_root, "Demo");
    let ui_state_path = tmp.path().join("ui_state.json");

    let ext = SidePanelTestExtension::new();
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        install_extension(AppBrand::default(), Box::new(ext.clone()), cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Customize dock + open side panel, then close last project to enter Launch screen.
    let (handle1, studio1) = open_isolated_window(cx, vec![cfg.clone()]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|_, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.set_diagnostics_visible(false, cx);
            studio.set_notes_visible(true, cx);
            studio.set_history_visible(true, cx);
            studio.set_ai_chat_visible(false, cx);
        });
    });
    ext.open_side_panel();
    settle_frames(&mut vcx1);
    assert!(vcx1.update(|_, cx| {
        studio1
            .read(cx)
            .is_overlay_open(&OverlayId::ExtensionSidePanel(
                "people-and-teams".to_string(),
            ))
    }));

    // Close last project -> enters Launch, dismisses side panel, preserves dock layout.
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.close_all_project_tabs(window, cx);
            studio.persist_ui_state_now_for_test(cx);
        });
    });
    settle_frames(&mut vcx1);

    let saved_launch = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved launch state");
    assert_eq!(saved_launch.screen, ScreenMode::Launch);
    assert!(!saved_launch.dock.show_diagnostics);
    assert!(saved_launch.dock.show_notes);
    assert!(saved_launch.dock.show_history);
    assert!(!saved_launch.dock.show_ai_chat);
    assert_eq!(
        saved_launch
            .extensions
            .get("extension")
            .and_then(|v| v.get("side_panel_open"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    // Reopen into Launch state -> side panel stays closed, then open a project -> exact dock restored.
    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_launch, window, cx);
        });
    });
    settle_frames(&mut vcx2);
    vcx2.update(|window, cx| {
        let studio = studio2.read(cx);
        assert_eq!(studio.screen_mode(), ScreenMode::Launch);
        assert!(!studio.is_overlay_open(&OverlayId::ExtensionSidePanel(
            "people-and-teams".to_string()
        )));
        let _ = window;
    });

    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.open_project_path(&cfg, window, cx).unwrap();
        });
    });
    settle_frames(&mut vcx2);
    vcx2.update(|_, cx| {
        let studio = studio2.read(cx);
        assert_eq!(studio.screen_mode(), ScreenMode::Studio);
        assert!(!studio.is_diagnostics_visible());
        assert!(studio.is_notes_visible());
        assert!(studio.is_history_visible());
        assert!(!studio.is_ai_chat_visible());
    });
}

#[gpui_kit::test]
fn permutation_workspace_glossary_and_workspace_overview_survive_restart(cx: &mut TestAppContext) {
    let tmp = TempDir::new("ws-gloss-overview");
    let ws_root = tmp.path().to_path_buf();
    let proj_a_root = ws_root.join("app-a");
    let proj_b_root = ws_root.join("app-b");
    let _cfg_a = create_test_project(&proj_a_root, "AppA");
    let _cfg_b = create_test_project(&proj_b_root, "AppB");
    let ws_cfg = ws_root.join("polyglot.toml");
    std::fs::write(
        &ws_cfg,
        "version = 1\n\n[workspace]\nname = \"ws\"\nmembers = [\"app-a\", \"app-b\"]\n",
    )
    .unwrap();
    let ui_state_path = tmp.path().join("ui_state.json");

    // Seed a Workspace Glossary with 30 terms in the isolated default SQLite DB.
    let mut store = TranslationStore::open_default().expect("open isolated db");
    let ws_gloss = store
        .create_glossary_with_workspace(
            "Workspace Terms",
            GlossaryKind::Protected,
            "en",
            Some("Workspace brand glossary"),
            false,
            Some(&ws_root),
            None,
        )
        .unwrap();
    let terms: Vec<GlossaryTermUpsert> = (0..30)
        .map(|i| GlossaryTermUpsert {
            term: format!("Brand-{i:02}"),
            ..GlossaryTermUpsert::default()
        })
        .collect();
    store
        .upsert_glossary_terms(&ws_gloss.id, &terms, None)
        .unwrap();
    drop(store);

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Session 1: open Workspace Glossary, scroll to item 14, persist automatically.
    let (handle1, studio1) = open_isolated_window(cx, vec![ws_cfg]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|_, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.open_workspace_glossary_for_test(0, &ws_gloss.id, cx);
            studio.glossary_view().update(cx, |gv, _| {
                gv.scroll_to_offset(ListOffset {
                    item_ix: 14,
                    offset_in_item: px(2.0),
                });
            });
            studio.persist_ui_state_now_for_test(cx);
        });
    });
    settle_frames(&mut vcx1);
    let saved_ws_gloss = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved workspace glossary state");
    assert_eq!(
        saved_ws_gloss.projects[0].active_doc,
        Some(SavedActiveDocument::Glossary {
            glossary_id: ws_gloss.id.clone(),
        })
    );
    assert_eq!(
        saved_ws_gloss.projects[0]
            .glossary_scroll
            .map(|s| s.item_ix),
        Some(14)
    );

    // Close Session 1.
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(None);
            studio.close_all_project_tabs(window, cx);
        });
    });
    settle_frames(&mut vcx1);

    // Session 2: restore Workspace Glossary, render frames + reload — must NOT snap to Summary!
    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved_ws_gloss, window, cx);
        });
    });
    settle_frames(&mut vcx2);
    vcx2.update(|_, cx| {
        studio2.update(cx, |studio, cx| {
            let snap = studio.capture_ui_state_snapshot(cx);
            assert_eq!(
                snap.projects[0].active_doc,
                Some(SavedActiveDocument::Glossary {
                    glossary_id: ws_gloss.id.clone(),
                })
            );
            assert_eq!(studio.glossary_view().read(cx).scroll_offset().item_ix, 14);
        });
    });
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| studio.close_all_project_tabs(window, cx));
    });
    settle_frames(&mut vcx2);

    // Session 3: restore saved Workspace Overview state (`active_workspace_summary: Some(ws_root)`).
    let mut ws_overview_state = WindowUiState {
        window_key: compute_window_key(std::slice::from_ref(&ws_root), &[proj_a_root, proj_b_root]),
        open_workspaces: vec![ws_root.clone()],
        active_workspace_summary: Some(ws_root.clone()),
        ..WindowUiState::default()
    };
    ws_overview_state.screen = ScreenMode::Studio;

    let (handle3, studio3) = open_isolated_window(cx, Vec::new());
    let mut vcx3 = VisualTestContext::from_window(handle3.into(), cx);
    vcx3.update(|window, cx| {
        studio3.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(ws_overview_state, window, cx);
        });
    });
    settle_frames(&mut vcx3);
    vcx3.update(|_, cx| {
        studio3.update(cx, |studio, cx| {
            let snap = studio.capture_ui_state_snapshot(cx);
            assert_eq!(
                snap.active_workspace_summary
                    .as_deref()
                    .and_then(|p| p.canonicalize().ok()),
                ws_root.canonicalize().ok(),
                "Workspace Overview must be preserved and restored across restart"
            );
        });
    });
}

#[gpui_kit::test]
fn permutation_closing_side_panel_persists_closed_state_and_stays_closed_on_restart(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new("close-panel-persist");
    let proj_root = tmp.path().join("demo");
    let cfg = create_test_project(&proj_root, "Demo");
    let ui_state_path = tmp.path().join("ui_state.json");

    let ext = SidePanelTestExtension::new();
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        install_extension(AppBrand::default(), Box::new(ext.clone()), cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    let (handle1, studio1) = open_isolated_window(cx, vec![cfg]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|_, cx| {
        studio1.update(cx, |studio, _| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
        });
    });
    settle_frames(&mut vcx1);

    // Open side panel -> automatically persisted as true.
    ext.open_side_panel();
    settle_frames(&mut vcx1);
    let after_open = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved after open");
    assert_eq!(
        after_open
            .extensions
            .get("extension")
            .and_then(|v| v.get("side_panel_open"))
            .and_then(|v| v.as_bool()),
        Some(true)
    );

    // Close side panel -> automatically persisted as false without manual save.
    ext.close_side_panel();
    settle_frames(&mut vcx1);
    let after_close = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved after close");
    assert_eq!(
        after_close
            .extensions
            .get("extension")
            .and_then(|v| v.get("side_panel_open"))
            .and_then(|v| v.as_bool()),
        Some(false)
    );

    // Close Session 1 and restore in Session 2 -> People & Teams stays closed.
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(None);
            studio.close_all_project_tabs(window, cx);
        });
    });
    settle_frames(&mut vcx1);

    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(after_close, window, cx);
        });
    });
    settle_frames(&mut vcx2);
    vcx2.update(|_, cx| {
        assert!(
            !studio2
                .read(cx)
                .is_overlay_open(&OverlayId::ExtensionSidePanel(
                    "people-and-teams".to_string()
                ))
        );
    });
}

#[gpui_kit::test]
fn permutation_multi_tab_and_compiled_output_document_survive_restart(cx: &mut TestAppContext) {
    let tmp = TempDir::new("multi-tab-output");
    let proj_a_root = tmp.path().join("proj-a");
    let proj_b_root = tmp.path().join("proj-b");
    let cfg_a = create_test_project(&proj_a_root, "ProjA");
    let cfg_b = create_test_project(&proj_b_root, "ProjB");
    let en_a = proj_a_root.join("locales/en/ui.mf2");
    let ui_state_path = tmp.path().join("ui_state.json");

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    // Session 1: Tab 0 on Source, then open Tab 1 so Tab 1 is active, save & verify JSON.
    let (handle1, studio1) = open_isolated_window(cx, vec![cfg_a]);
    let mut vcx1 = VisualTestContext::from_window(handle1.into(), cx);
    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.compile_all_projects_sync(window, cx);
            studio.open_editor_file(&en_a, window, cx);
            studio.open_project_path(&cfg_b, window, cx).unwrap();
            studio.compile_all_projects_sync(window, cx);
            studio.persist_ui_state_now_for_test(cx);
        });
    });
    settle_frames(&mut vcx1);

    let mut saved = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("saved multi-tab state");
    assert_eq!(saved.projects.len(), 2);
    // Simulate Tab 1 having an Output document active and focused.
    saved.projects[1].active_doc = Some(SavedActiveDocument::Output {
        target_id: "i18next".to_string(),
        relative_path: PathBuf::from("en.json"),
    });
    saved.active_project = Some(proj_b_root);

    vcx1.update(|window, cx| {
        studio1.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(None);
            studio.close_all_project_tabs(window, cx);
        });
    });
    settle_frames(&mut vcx1);

    // Session 2: restore multi-tab session with Tab 1 active on Output doc.
    let (handle2, studio2) = open_isolated_window(cx, Vec::new());
    let mut vcx2 = VisualTestContext::from_window(handle2.into(), cx);
    vcx2.update(|window, cx| {
        studio2.update(cx, |studio, cx| {
            studio.apply_ui_state_for_test(saved, window, cx);
        });
    });
    settle_frames(&mut vcx2);
    vcx2.update(|_, cx| {
        studio2.update(cx, |studio, cx| {
            assert_eq!(studio.open_project_count(), 2);
            assert_eq!(studio.active_project_index(), Some(1));
            let snap = studio.capture_ui_state_snapshot(cx);
            assert_eq!(
                snap.projects[0].active_doc,
                Some(SavedActiveDocument::Source { path: en_a.clone() })
            );
            assert_eq!(
                snap.projects[1].active_doc,
                Some(SavedActiveDocument::Output {
                    target_id: "i18next".to_string(),
                    relative_path: PathBuf::from("en.json"),
                })
            );
        });
    });
}

#[gpui_kit::test]
fn regression_wheel_scrolling_glossary_list_does_not_reborrow_and_persists_offset(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new("wheel-scroll-glossary");
    let proj_root = tmp.path().join("proj");
    let cfg = create_test_project(&proj_root, "WheelGlossary");
    let ui_state_path = tmp.path().join("ui_state.json");

    let mut store = TranslationStore::open_default().expect("open default store");
    let loaded = polyglot_lib::PolyglotConfig::load(&cfg).unwrap();
    let rec = store.sync_project_config(&proj_root, &loaded).unwrap();
    let glossary = store
        .create_glossary_with_workspace(
            "WheelScrollGlossary",
            GlossaryKind::Terminology,
            "en",
            Some("60 terms"),
            false,
            None,
            Some(rec.id),
        )
        .expect("create glossary");
    let terms: Vec<GlossaryTermUpsert> = (0..60)
        .map(|i| GlossaryTermUpsert {
            term: format!("WheelTerm{i:03}"),
            definition: Some(format!("Definition for term {i}")),
            ..GlossaryTermUpsert::default()
        })
        .collect();
    store
        .upsert_glossary_terms(&glossary.id, &terms, None)
        .expect("insert terms");
    drop(store);

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    let (handle, studio) = open_isolated_window(cx, vec![cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.compile_all_projects_sync(window, cx);
            studio.open_glossary_by_id_for_test(0, &glossary.id, cx);
        });
    });
    settle_frames(&mut vcx);

    // Dispatch real GPUI wheel scroll events over the GlossaryView list viewport.
    // Previously this panicked with `RefCell already mutably borrowed` inside GPUI's
    // `ListState::logical_scroll_top()` because `set_scroll_handler` ran synchronously while
    // `StateInner::scroll` held a mutable borrow on `ListState`.
    let scroll_pos = point(px(640.0), px(480.0));
    for _ in 0..4 {
        vcx.simulate_event(ScrollEvent {
            position: scroll_pos,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-180.0))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        });
        settle_frames(&mut vcx);
    }

    // Advance past the 400ms debounced session save without calling `persist_ui_state_now_for_test`.
    vcx.background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    vcx.run_until_parked();

    let live_offset = vcx.update(|_, cx| studio.read(cx).glossary_view().read(cx).scroll_offset());
    assert!(
        live_offset.item_ix > 0 || live_offset.offset_in_item > px(0.0),
        "wheel scroll must advance GlossaryView list offset (got {live_offset:?})"
    );

    let saved = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("debounced ui_state.json written after wheel scroll");
    assert_eq!(
        saved.projects[0].glossary_scroll,
        Some(SavedListOffset::from_list_offset(live_offset)),
        "GlossaryView wheel scroll must automatically persist the scrolled offset"
    );
}

#[gpui_kit::test]
fn regression_wheel_scrolling_project_summary_list_does_not_reborrow_and_persists_offset(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new("wheel-scroll-summary");
    let proj_root = tmp.path().join("proj");
    let cfg = create_test_project(&proj_root, "WheelSummary");
    let ui_state_path = tmp.path().join("ui_state.json");

    let mut big_mf2 = String::new();
    for i in 0..60 {
        big_mf2.push_str(&format!("msg_{i:03} = Message number {i}\n"));
    }
    std::fs::write(proj_root.join("locales/en/ui.mf2"), big_mf2).expect("write many messages");

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    let (handle, studio) = open_isolated_window(cx, vec![cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |studio, cx| {
            studio.set_ui_state_path_for_test(Some(ui_state_path.clone()));
            studio.compile_all_projects_sync(window, cx);
            studio.open_active_project_summary(window, cx);
        });
    });
    settle_frames(&mut vcx);

    let scroll_pos = point(px(640.0), px(480.0));
    for _ in 0..4 {
        vcx.simulate_event(ScrollEvent {
            position: scroll_pos,
            delta: ScrollDelta::Pixels(point(px(0.0), px(-220.0))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            ..Default::default()
        });
        settle_frames(&mut vcx);
    }

    vcx.background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    vcx.run_until_parked();

    let live_offset =
        vcx.update(|_, cx| studio.read(cx).project_summary().read(cx).scroll_offset());
    assert!(
        live_offset.item_ix > 0 || live_offset.offset_in_item > px(0.0),
        "wheel scroll must advance ProjectSummaryView list offset (got {live_offset:?})"
    );

    let saved = PersistedUiState::load_from(&ui_state_path)
        .primary_window()
        .cloned()
        .expect("debounced ui_state.json written after summary wheel scroll");
    assert_eq!(
        saved.projects[0].summary_scroll,
        Some(SavedListOffset::from_list_offset(live_offset)),
        "ProjectSummaryView wheel scroll must automatically persist the scrolled offset"
    );
}
