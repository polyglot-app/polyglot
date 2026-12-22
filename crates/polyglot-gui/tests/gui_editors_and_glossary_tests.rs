//! Headless GPUI integration tests for `ConfigEditorView`, `WorkspaceConfigEditorView`,
//! `GlossaryView` and `GlossaryWizardModal`.

use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, ElementId, Entity, Focusable as _, Modifiers, Pixels, Point, Render, Size,
    TestAppContext, VisualTestContext, Window, WindowHandle, point, px, size,
};
use polyglot_gui::config_editor::{ConfigEditorEvent, ConfigEditorView};
use polyglot_gui::glossary_view::{
    GlossaryScopeLocales, GlossaryView, GlossaryViewEvent, collect_scope_target_locales,
};
use polyglot_gui::glossary_wizard_modal::{GlossaryWizardEvent, GlossaryWizardModal};
use polyglot_gui::settings::ConfigEditorMode;
use polyglot_gui::term_editor_panel::{TermEditorPanel, TermEditorPanelEvent};
use polyglot_gui::workspace_config_editor::{
    WorkspaceConfigEditorEvent, WorkspaceConfigEditorView, normalize_and_validate_member,
};
use polyglot_lib::{
    AndroidPluralStyle, GlossaryKind, GlossaryRecord, GlossaryScope, GlossaryTermRecord,
    GlossaryTermUpsert, PolyglotConfig, SourceFormat, TargetFormat, TranslationStore,
};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

fn must<T, E: std::fmt::Display>(res: Result<T, E>, context: &str) -> T {
    res.unwrap_or_else(|err| panic!("{context}: {err}"))
}

fn must_some<T>(opt: Option<T>, context: &str) -> T {
    opt.unwrap_or_else(|| panic!("{context}"))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "polyglot-gui-{prefix}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        must(std::fs::create_dir_all(&path), "create temp dir");
        Self(path)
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

/// RAII cleanup guard for records created in the default `TranslationStore`.
struct StoreCleanupGuard {
    glossary_ids: Vec<String>,
    project_roots: Vec<PathBuf>,
}

impl StoreCleanupGuard {
    fn new() -> Self {
        Self {
            glossary_ids: Vec::new(),
            project_roots: Vec::new(),
        }
    }

    fn track_glossary(&mut self, id: String) {
        self.glossary_ids.push(id);
    }

    fn track_project(&mut self, root: PathBuf) {
        self.project_roots.push(root);
    }
}

impl Drop for StoreCleanupGuard {
    fn drop(&mut self) {
        if let Ok(mut store) = TranslationStore::open_default() {
            for gid in &self.glossary_ids {
                let _ = store.delete_glossary(gid);
            }
            for root in &self.project_roots {
                let _ = store.delete_workspace_data(root);
            }
        }
    }
}

/// Opens a headless GPUI window hosting a standalone view wrapped in `Root`.
fn open_view_window<V: Render + 'static>(
    cx: &mut TestAppContext,
    win_size: Size<Pixels>,
    build: impl FnOnce(&mut Window, &mut gpui_kit::Context<V>) -> V + 'static,
) -> (WindowHandle<Root>, Entity<V>) {
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
    });
    let mut created = None;
    let handle = cx.open_window(win_size, |window, cx| {
        let view = cx.new(|cx| build(window, cx));
        created = Some(view.clone());
        Root::new(view, window, cx)
    });
    (
        handle,
        must_some(created, "window builder must create view"),
    )
}

fn click_id(vcx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let id = id.into();
    let center = vcx.update(|window, cx| {
        window.render_frame(cx);
        let el = window.find(id.clone());
        assert!(el.visible(), "element `{id:?}` should be visible");
        el.bounds().center()
    });
    vcx.simulate_click(center, Modifiers::default());
    vcx.update(|window, cx| window.render_frame(cx));
}

fn click_within(
    vcx: &mut VisualTestContext,
    scope: impl Into<ElementId>,
    child: impl Into<ElementId>,
) {
    let scope = scope.into();
    let child = child.into();
    let center = vcx.update(|window, cx| {
        window.render_frame(cx);
        let el = window.within(scope.clone()).find(child.clone());
        assert!(
            el.visible(),
            "element `{child:?}` within `{scope:?}` should be visible"
        );
        el.bounds().center()
    });
    vcx.simulate_click(center, Modifiers::default());
    vcx.update(|window, cx| window.render_frame(cx));
}

fn click_point(vcx: &mut VisualTestContext, pt: Point<Pixels>) {
    vcx.simulate_click(pt, Modifiers::default());
    vcx.update(|window, cx| window.render_frame(cx));
}

fn click_point_and_type(vcx: &mut VisualTestContext, pt: Point<Pixels>, text: &str) {
    click_point(vcx, pt);
    vcx.simulate_keystrokes("secondary-a backspace");
    if !text.is_empty() {
        vcx.simulate_input(text);
    }
    vcx.update(|window, cx| window.render_frame(cx));
}

fn type_in_wrapped_input(vcx: &mut VisualTestContext, wrapper: impl Into<ElementId>, text: &str) {
    let wrapper = wrapper.into();
    let center = vcx.update(|window, cx| {
        window.render_frame(cx);
        let el = window.within(wrapper.clone()).find("input-state");
        assert!(
            el.visible(),
            "input-state within `{wrapper:?}` should be visible"
        );
        el.bounds().center()
    });
    click_point_and_type(vcx, center, text);
}

fn select_in_wrapped_select(
    vcx: &mut VisualTestContext,
    wrapper: impl Into<ElementId>,
    query: &str,
) {
    click_within(vcx, wrapper, "input");
    vcx.simulate_input(query);
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.render_frame(cx));
}

fn write_sample_project(dir: &Path, name: &str) -> PathBuf {
    let locales_dir = dir.join("locales/en");
    must(std::fs::create_dir_all(&locales_dir), "create locales/en");
    must(
        std::fs::write(locales_dir.join("ui.mf2"), "hello = Hello\n"),
        "write ui.mf2",
    );
    let config_path = dir.join("polyglot.toml");
    let toml = format!(
        r#"version = 1

[project]
name = "{name}"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#
    );
    must(std::fs::write(&config_path, toml), "write polyglot.toml");
    config_path
}

// ============================================================================
// 1. GlossaryWizardModal tests
// ============================================================================

#[gpui_kit::test]
fn glossary_wizard_modal_validation_scopes_kinds_and_creation(cx: &mut TestAppContext) {
    let project_dir = TempDir::new("gwiz-proj");
    let ws_dir = TempDir::new("gwiz-ws");
    let cfg_path = write_sample_project(project_dir.path(), "WizardDemo");

    let mut cleanup = StoreCleanupGuard::new();
    let default_store_ok = if let Ok(mut store) = TranslationStore::open_default() {
        let cfg = must(PolyglotConfig::load(&cfg_path), "load sample config");
        let _ = store.init_project_from_disk(project_dir.path(), &cfg);
        cleanup.track_project(project_dir.path().to_path_buf());
        true
    } else {
        false
    };

    let (handle, modal) = open_view_window(cx, size(px(1200.), px(800.)), GlossaryWizardModal::new);
    let events: Rc<RefCell<Vec<GlossaryWizardEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&modal, move |_, event: &GlossaryWizardEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Clicking create before open_for_project is a no-op.
    click_id(&mut vcx, "glossary-wizard-create");
    assert!(events.borrow().is_empty());

    // Open with workspace_root = None and default_scope = Workspace -> falls back to Project.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(
                project_dir.path().to_path_buf(),
                None,
                GlossaryScope::Workspace,
                "en".to_string(),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(window.find("glossary-wizard-scope-project").visible());
        assert!(window.find("glossary-wizard-scope-global").visible());
        assert!(window.try_find("glossary-wizard-scope-workspace").is_none());
    });

    // Empty name shows validation error and emits nothing.
    click_id(&mut vcx, "glossary-wizard-create");
    assert!(events.borrow().is_empty());

    // Open with workspace_root = Some(...) -> Workspace scope button is visible and name is focused.
    let scope_bottom = vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(
                project_dir.path().to_path_buf(),
                Some(ws_dir.path().to_path_buf()),
                GlossaryScope::Workspace,
                "en".to_string(),
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(window.find("glossary-wizard-scope-workspace").visible());
        window
            .find("glossary-wizard-scope-project")
            .bounds()
            .bottom()
    });

    // Type glossary name while name_input is focused by open_for_project.
    let unique_name = format!("WizardTerm-{}", std::process::id());
    vcx.simulate_input(&unique_name);
    vcx.update(|window, cx| window.render_frame(cx));

    // Click each of the three kind cards (Protected, Terminology, Forbidden) and finish on Terminology.
    click_point(&mut vcx, point(px(600.), scope_bottom + px(180.)));
    click_point(&mut vcx, point(px(600.), scope_bottom + px(36.)));
    click_point(&mut vcx, point(px(600.), scope_bottom + px(108.)));

    // Exercise all scope buttons and finish on Workspace.
    click_id(&mut vcx, "glossary-wizard-scope-global");
    click_id(&mut vcx, "glossary-wizard-scope-project");
    click_id(&mut vcx, "glossary-wizard-scope-workspace");

    click_id(&mut vcx, "glossary-wizard-create");

    if default_store_ok {
        let created_id = {
            let evs = events.borrow();
            assert_eq!(evs.len(), 1, "expected one Created event, got {evs:?}");
            match &evs[0] {
                GlossaryWizardEvent::Created {
                    project_root,
                    glossary_id,
                } => {
                    assert_eq!(project_root, project_dir.path());
                    glossary_id.clone()
                }
                other => panic!("expected Created event, got {other:?}"),
            }
        };
        cleanup.track_glossary(created_id.clone());

        let store = must(TranslationStore::open_default(), "open default store");
        let record = must_some(
            must(store.get_glossary(&created_id), "get created glossary"),
            "glossary must exist in store",
        );
        assert_eq!(record.name, unique_name);
        assert_eq!(record.kind, GlossaryKind::Terminology);
        assert_eq!(record.scope(), GlossaryScope::Workspace);
    } else {
        assert!(events.borrow().is_empty());
    }
}

#[gpui_kit::test]
fn glossary_wizard_modal_dismissal_via_close_escape_and_backdrop(cx: &mut TestAppContext) {
    let (handle, modal) = open_view_window(cx, size(px(1200.), px(800.)), GlossaryWizardModal::new);
    let events: Rc<RefCell<Vec<GlossaryWizardEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&modal, move |_, event: &GlossaryWizardEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Clicking inside the modal header stops propagation (no Closed event).
    let modal_title_pt = vcx.update(|window, cx| {
        window.render_frame(cx);
        let close_b = window.find("glossary-wizard-close").bounds();
        point(close_b.origin.x - px(40.), close_b.center().y)
    });
    click_point(&mut vcx, modal_title_pt);
    assert!(
        events.borrow().is_empty(),
        "clicking modal body must not dismiss"
    );

    // 2. Clicking the close button emits Closed.
    click_id(&mut vcx, "glossary-wizard-close");
    assert_eq!(events.borrow().as_slice(), &[GlossaryWizardEvent::Closed]);
    events.borrow_mut().clear();

    // 3. Pressing Escape while modal is focused emits Closed.
    vcx.update(|window, cx| {
        let fh = modal.read(cx).focus_handle(cx);
        fh.focus(window, cx);
        window.render_frame(cx);
    });
    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| window.render_frame(cx));
    assert_eq!(events.borrow().as_slice(), &[GlossaryWizardEvent::Closed]);
    events.borrow_mut().clear();

    // 4. Clicking backdrop outside the centered modal emits Closed.
    click_point(&mut vcx, point(px(16.), px(16.)));
    assert_eq!(events.borrow().as_slice(), &[GlossaryWizardEvent::Closed]);
}

// ============================================================================
// 2. WorkspaceConfigEditorView tests
// ============================================================================

fn build_temp_workspace(root: &Path) -> PathBuf {
    let app_a = root.join("packages/app-a");
    let app_b = root.join("packages/app-b");
    let app_c = root.join("packages/app-c");
    let app_d = root.join("packages/app-d");
    let _ = write_sample_project(&app_a, "AppA");
    let _ = write_sample_project(&app_b, "AppB");
    let _ = write_sample_project(&app_c, "AppC");
    let _ = write_sample_project(&app_d, "AppD");

    let ws_path = root.join("polyglot.toml");
    must(
        std::fs::write(
            &ws_path,
            r#"version = 1

[workspace]
name = "AcmeSuite"
members = ["packages/app-a", "packages/app-b"]
"#,
        ),
        "write workspace polyglot.toml",
    );
    ws_path
}

#[gpui_kit::test]
fn workspace_config_editor_gui_mode_edits_members_and_validation(cx: &mut TestAppContext) {
    let dir = TempDir::new("ws-cfg-gui");
    let ws_path = build_temp_workspace(dir.path());

    let (handle, editor) = open_view_window(
        cx,
        size(px(1200.), px(900.)),
        WorkspaceConfigEditorView::new,
    );
    let events: Rc<RefCell<Vec<WorkspaceConfigEditorEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &WorkspaceConfigEditorEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.load_workspace(0, &ws_path, ConfigEditorMode::Gui, window, cx);
        });
        window.render_frame(cx);
        assert!(
            window
                .within("ws-config-name-wrap")
                .find("input-state")
                .visible()
        );
        assert!(window.find("ws-config-member-remove-0").visible());
        assert!(window.find("ws-config-member-remove-1").visible());
        assert!(window.find("ws-config-browse-member-btn").visible());
    });

    // 1. Rename workspace, then clear name (None), then set again -> emits Changed.
    type_in_wrapped_input(&mut vcx, "ws-config-name-wrap", "");
    type_in_wrapped_input(&mut vcx, "ws-config-name-wrap", "RenamedSuite");
    let last_name = events.borrow().iter().rev().find_map(|e| match e {
        WorkspaceConfigEditorEvent::Changed { config, .. } => config.workspace.name.clone(),
        _ => None,
    });
    assert_eq!(last_name.as_deref(), Some("RenamedSuite"));

    // 2. Empty member submit triggers validation error and disables Close button.
    events.borrow_mut().clear();
    click_id(&mut vcx, "ws-config-add-member-submit-btn");
    assert!(
        events.borrow().is_empty(),
        "empty member must not emit Changed"
    );
    click_id(&mut vcx, "ws-config-close-btn");
    assert!(
        events.borrow().is_empty(),
        "Close must be disabled while validation error is shown"
    );

    // 3. Add valid relative member via submit button.
    type_in_wrapped_input(&mut vcx, "ws-config-add-member-wrap", "packages/app-c");
    click_id(&mut vcx, "ws-config-add-member-submit-btn");
    let members_after_add = events.borrow().iter().rev().find_map(|e| match e {
        WorkspaceConfigEditorEvent::Changed { config, .. } => {
            Some(config.workspace.members.clone())
        }
        _ => None,
    });
    assert_eq!(
        members_after_add,
        Some(vec![
            PathBuf::from("packages/app-a"),
            PathBuf::from("packages/app-b"),
            PathBuf::from("packages/app-c"),
        ])
    );

    // 4. Add valid member via pressing Enter in input (passing polyglot.toml path).
    events.borrow_mut().clear();
    let app_d_toml = dir.path().join("packages/app-d/polyglot.toml");
    type_in_wrapped_input(
        &mut vcx,
        "ws-config-add-member-wrap",
        &app_d_toml.display().to_string(),
    );
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.render_frame(cx));
    let members_after_enter = events.borrow().iter().rev().find_map(|e| match e {
        WorkspaceConfigEditorEvent::Changed { config, .. } => {
            Some(config.workspace.members.clone())
        }
        _ => None,
    });
    assert_eq!(
        members_after_enter.as_ref().map(Vec::len),
        Some(4),
        "pressing Enter should add fourth member"
    );

    // 5. Remove members down to 1; last remaining member cannot be removed.
    click_id(&mut vcx, "ws-config-member-remove-3");
    click_id(&mut vcx, "ws-config-member-remove-2");
    click_id(&mut vcx, "ws-config-member-remove-1");
    events.borrow_mut().clear();
    click_id(&mut vcx, "ws-config-member-remove-0");
    assert!(
        events.borrow().is_empty(),
        "cannot remove the last remaining workspace member"
    );

    // 6. Close button emits Close when no errors are active.
    click_id(&mut vcx, "ws-config-close-btn");
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, WorkspaceConfigEditorEvent::Close)),
        "clicking Close should emit Close"
    );
}

#[gpui_kit::test]
fn workspace_config_editor_toml_mode_and_error_banners(cx: &mut TestAppContext) {
    let dir = TempDir::new("ws-cfg-toml");
    let ws_path = build_temp_workspace(dir.path());
    let missing_path = dir.path().join("missing-polyglot.toml");

    let (handle, editor) = open_view_window(
        cx,
        size(px(1200.), px(900.)),
        WorkspaceConfigEditorView::new,
    );
    let events: Rc<RefCell<Vec<WorkspaceConfigEditorEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &WorkspaceConfigEditorEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Loading a missing file renders parse error banner with switch-to-TOML button.
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.load_workspace(0, &missing_path, ConfigEditorMode::Gui, window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("ws-config-switch-toml-btn").visible());
    });

    // 2. Loading invalid TOML renders error banner; clicking switch-toml enters TOML mode.
    let bad_path = dir.path().join("bad.toml");
    must(
        std::fs::write(&bad_path, "not = [valid toml"),
        "write bad.toml",
    );
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.load_workspace(0, &bad_path, ConfigEditorMode::Gui, window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("ws-config-switch-toml-btn").visible());
    });
    click_id(&mut vcx, "ws-config-switch-toml-btn");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .within("ws-config-toml-wrap")
                .find("input-state")
                .visible()
        );
    });

    // 3. Load valid workspace in GUI mode, switch to TOML via tab, sync_toml_text, edit TOML,
    //    set/clear validation error, and switch back to GUI mode.
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| {
            ed.load_workspace(0, &ws_path, ConfigEditorMode::Gui, window, cx);
        });
        window.render_frame(cx);
    });

    click_within(&mut vcx, "ws-config-mode-tabs", 1usize);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .within("ws-config-toml-wrap")
                .find("input-state")
                .visible()
        );
        editor.update(cx, |ed, cx| {
            ed.sync_toml_text(
                "version = 1\n[workspace]\nname = \"Synced\"\nmembers = [\"packages/app-a\"]\n"
                    .to_string(),
                window,
                cx,
            );
            ed.set_validation_error(Some("Simulated TOML parse failure".to_string()), cx);
        });
        window.render_frame(cx);
    });
    assert!(
        events.borrow().is_empty(),
        "sync_toml_text must not emit TomlChanged"
    );

    // Clear validation error and type in TOML editor -> emits TomlChanged.
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| ed.set_validation_error(None, cx));
        window.render_frame(cx);
    });
    click_within(&mut vcx, "ws-config-toml-wrap", "input-state");
    vcx.simulate_input("# edited\n");
    vcx.update(|window, cx| window.render_frame(cx));
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, WorkspaceConfigEditorEvent::TomlChanged { .. })),
        "typing in TOML editor should emit TomlChanged"
    );

    // Switch back to GUI mode via tab, then corrupt disk file and round-trip TOML -> GUI to hit reload error.
    click_within(&mut vcx, "ws-config-mode-tabs", 0usize);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .within("ws-config-name-wrap")
                .find("input-state")
                .visible()
        );
    });
    click_within(&mut vcx, "ws-config-mode-tabs", 1usize);
    must(
        std::fs::write(&ws_path, "invalid = [toml"),
        "corrupt ws toml",
    );
    click_within(&mut vcx, "ws-config-mode-tabs", 0usize);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("ws-config-switch-toml-btn").visible());
    });

    // Direct validation checks on normalize_and_validate_member.
    assert!(normalize_and_validate_member(dir.path(), "", &[]).is_err());
    assert!(normalize_and_validate_member(dir.path(), "does-not-exist", &[]).is_err());
    assert!(
        normalize_and_validate_member(
            dir.path(),
            "packages/app-a",
            &[PathBuf::from("packages/app-a")]
        )
        .is_err()
    );
    assert!(normalize_and_validate_member(dir.path(), ".", &[]).is_err());
}

// ============================================================================
// 3. GlossaryView tests
// ============================================================================

#[gpui_kit::test]
fn glossary_view_empty_fixtures_inline_editing_and_all_kinds(cx: &mut TestAppContext) {
    let (handle, view) = open_view_window(cx, size(px(1200.), px(900.)), GlossaryView::new);
    let events: Rc<RefCell<Vec<GlossaryViewEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &GlossaryViewEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Empty state renders New Glossary button; clicking emits RequestNewGlossary.
    click_id(&mut vcx, "glossary-empty-new-btn");
    assert_eq!(
        events.borrow().as_slice(),
        &[GlossaryViewEvent::RequestNewGlossary]
    );

    // 2. Build fixture records in memory for Protected, Forbidden and Terminology kinds.
    let mut mem = must(TranslationStore::open_in_memory(), "open in-memory store");
    let prot = must(
        mem.create_glossary_with_workspace(
            "ProtectedBrand",
            GlossaryKind::Protected,
            "en",
            None,
            true,
            None,
            None,
        ),
        "create protected fixture",
    );
    let prot_terms = must(
        mem.upsert_glossary_terms(
            &prot.id,
            &[GlossaryTermUpsert {
                term: "Polyglot".to_string(),
                notes: Some("Do not translate brand name".to_string()),
                ..GlossaryTermUpsert::default()
            }],
            None,
        ),
        "upsert protected term",
    );

    let forbid = must(
        mem.create_glossary_with_workspace(
            "ForbiddenWords",
            GlossaryKind::Forbidden,
            "en",
            None,
            true,
            None,
            None,
        ),
        "create forbidden fixture",
    );
    let forbid_terms = must(
        mem.upsert_glossary_terms(
            &forbid.id,
            &[GlossaryTermUpsert {
                term: "master".to_string(),
                replacement: Some("main".to_string()),
                definition: Some("Use inclusive terminology".to_string()),
                ..GlossaryTermUpsert::default()
            }],
            None,
        ),
        "upsert forbidden term",
    );

    let mut term_upsert = GlossaryTermUpsert {
        term: "Catalog".to_string(),
        definition: Some("Collection of messages".to_string()),
        ..GlossaryTermUpsert::default()
    };
    term_upsert
        .translations
        .insert("fr".to_string(), "Catalogue".to_string());
    let term_g: GlossaryRecord = must(
        mem.create_glossary_with_workspace(
            "UITerminology",
            GlossaryKind::Terminology,
            "en",
            None,
            true,
            None,
            None,
        ),
        "create terminology fixture",
    );
    let term_rows: Vec<GlossaryTermRecord> = must(
        mem.upsert_glossary_terms(&term_g.id, &[term_upsert], None),
        "upsert terminology term",
    );
    let term_empty_locales_rows: Vec<GlossaryTermRecord> = must(
        mem.upsert_glossary_terms(
            &term_g.id,
            &[GlossaryTermUpsert {
                term: "Dashboard".to_string(),
                ..GlossaryTermUpsert::default()
            }],
            None,
        ),
        "upsert terminology term without translations",
    );

    // 3. Render Protected fixture, scroll_to_term, click row emits EditTerm, Escape clears selection.
    let first_row_pt = vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            let _ = v.focus_handle(cx);
            v.load_fixture(
                Some(PathBuf::from("/tmp/fake-proj")),
                Some(PathBuf::from("/tmp/fake-ws")),
                prot.clone(),
                prot_terms.clone(),
                cx,
            );
            v.scroll_to_term(None, "Polyglot", window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("glossary-scope-project").visible());
        assert!(window.find("glossary-scope-workspace").visible());
        assert!(window.find("glossary-scope-global").visible());
        let add_b = window.find("glossary-add-term-btn").bounds();
        point(px(100.), add_b.bottom() + px(30.))
    });

    events.borrow_mut().clear();
    click_point(&mut vcx, first_row_pt);
    assert_eq!(
        events.borrow().as_slice(),
        &[GlossaryViewEvent::EditTerm {
            glossary_id: prot.id.clone(),
            term_id: prot_terms[0].id.clone(),
        }]
    );
    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).selected_term_ids().is_empty());
    });

    // 4. Render Forbidden fixture and Terminology fixtures (with and without target locales).
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.load_fixture(None, None, forbid.clone(), forbid_terms.clone(), cx);
        });
        window.render_frame(cx);
    });
    events.borrow_mut().clear();
    click_point(&mut vcx, first_row_pt);
    assert_eq!(
        events.borrow().as_slice(),
        &[GlossaryViewEvent::EditTerm {
            glossary_id: forbid.id.clone(),
            term_id: forbid_terms[0].id.clone(),
        }]
    );

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.load_fixture(None, None, term_g.clone(), term_rows.clone(), cx);
        });
        window.render_frame(cx);
    });

    let no_trans_term: Vec<GlossaryTermRecord> = term_empty_locales_rows
        .into_iter()
        .filter(|t| t.term == "Dashboard")
        .collect();
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.load_fixture(None, None, term_g.clone(), no_trans_term.clone(), cx);
        });
        window.render_frame(cx);
    });

    // clear_if_matching with non-matching ID keeps glossary; matching ID clears it.
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.clear_if_matching("non-matching-id", cx));
        window.render_frame(cx);
        assert!(view.read(cx).glossary().is_some());

        view.update(cx, |v, cx| v.clear_if_matching(&term_g.id, cx));
        window.render_frame(cx);
        assert!(window.find("glossary-empty-new-btn").visible());
    });

    // 5. Verify TermEditorPanel across Protected, Forbidden and Terminology kinds + scope sync.
    let (panel_handle, panel) =
        open_view_window(cx, size(px(520.), px(700.)), TermEditorPanel::new);
    let panel_events: Rc<RefCell<Vec<TermEditorPanelEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let panel_events_sub = panel_events.clone();
    let _panel_sub = cx.update(|cx| {
        cx.subscribe(&panel, move |_, ev: &TermEditorPanelEvent, _| {
            panel_events_sub.borrow_mut().push(ev.clone());
        })
    });
    let mut pvcx = VisualTestContext::from_window(panel_handle.into(), cx);
    let scopes = GlossaryScopeLocales {
        project: vec![" ".to_string(), "en".to_string(), "fr".to_string()],
        workspace: vec!["fr".to_string(), "de".to_string()],
        global: vec!["es".to_string()],
    };
    pvcx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.load_term(
                forbid.clone(),
                forbid_terms[0].clone(),
                &scopes,
                false,
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(window.find("term-editor-panel").visible());
        assert!(!panel.read(cx).has_unsaved_changes(cx));
    });
    click_id(&mut pvcx, "term-editor-case-switch");
    click_id(&mut pvcx, "term-editor-exact-switch");
    pvcx.update(|window, cx| {
        assert!(panel.read(cx).has_unsaved_changes(cx));
        panel.update(cx, |p, cx| p.trigger_save(cx));
        window.render_frame(cx);
    });
    assert!(matches!(
        panel_events.borrow().last(),
        Some(TermEditorPanelEvent::SaveTerm { .. })
    ));

    // Load Terminology term with translations and without target locales + sync_locales_for_scope.
    pvcx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.load_term(
                term_g.clone(),
                term_rows[0].clone(),
                &scopes,
                true,
                false,
                window,
                cx,
            );
            p.sync_locales_for_scope(term_g.clone(), &scopes, window, cx);
        });
        window.render_frame(cx);
        assert!(!panel.read(cx).locale_inputs().is_empty());
        panel.update(cx, |p, cx| {
            p.load_term(
                term_g.clone(),
                no_trans_term[0].clone(),
                &GlossaryScopeLocales::default(),
                false,
                false,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(panel.read(cx).locale_inputs().is_empty());
    });

    // Edge case on collect_scope_target_locales: trims, skips blanks and source locale.
    assert_eq!(
        collect_scope_target_locales(&scopes, GlossaryScope::Project, "EN", ["ja".to_string()]),
        vec!["fr".to_string(), "ja".to_string()]
    );
}

#[gpui_kit::test]
fn glossary_view_store_crud_filter_and_scope_switching(cx: &mut TestAppContext) {
    let Ok(mut store) = TranslationStore::open_default() else {
        // Default DB unavailable (e.g. stale local schema without POLYGLOT_DATA_DIR);
        // fixture tests above still verify all UI paths.
        return;
    };

    let project_dir = TempDir::new("gview-proj");
    let ws_dir = TempDir::new("gview-ws");
    let cfg_path = write_sample_project(project_dir.path(), "GlossaryViewDemo");
    let cfg = must(PolyglotConfig::load(&cfg_path), "load sample config");
    must(
        store.sync_project_config(project_dir.path(), &cfg),
        "sync project config",
    );

    let mut cleanup = StoreCleanupGuard::new();
    cleanup.track_project(project_dir.path().to_path_buf());

    let proj = must_some(
        must(store.get_project_by_root(project_dir.path()), "get project"),
        "registered project must exist",
    );
    let term_g = must(
        store.create_glossary_with_workspace(
            &format!("TerminologyTest-{}", std::process::id()),
            GlossaryKind::Terminology,
            "en",
            Some("UI terms"),
            false,
            None,
            Some(proj.id),
        ),
        "create terminology glossary",
    );
    let term_gid = term_g.id.clone();
    cleanup.track_glossary(term_gid.clone());

    let (handle, view) = open_view_window(cx, size(px(1200.), px(900.)), GlossaryView::new);
    let events: Rc<RefCell<Vec<GlossaryViewEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&view, move |_, event: &GlossaryViewEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    let scope_locales = GlossaryScopeLocales {
        project: vec!["fr".to_string()],
        workspace: vec!["fr".to_string(), "de".to_string()],
        global: vec!["fr".to_string(), "de".to_string(), "es".to_string()],
    };

    let add_btn_bounds = vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.load_glossary(
                Some(project_dir.path().to_path_buf()),
                Some(ws_dir.path().to_path_buf()),
                scope_locales,
                &term_gid,
                cx,
            );
        });
        window.render_frame(cx);
        window.find("glossary-add-term-btn").bounds()
    });
    let row_y = add_btn_bounds.center().y;
    let first_row_pt = point(px(100.), add_btn_bounds.bottom() + px(30.));

    // Add first term via Add button; add second term via Enter.
    click_point_and_type(&mut vcx, point(px(60.), row_y), "Workspace");
    click_point_and_type(
        &mut vcx,
        point(add_btn_bounds.origin.x - px(60.), row_y),
        "Multi-project container",
    );
    click_id(&mut vcx, "glossary-add-term-btn");
    assert!(
        events
            .borrow()
            .contains(&GlossaryViewEvent::GlossariesChanged),
        "adding a term should emit GlossariesChanged"
    );

    click_point_and_type(&mut vcx, point(px(60.), row_y), "Catalog");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| window.render_frame(cx));

    // Filter terms, then scroll_to_term clears filter and highlights hidden term.
    click_point_and_type(
        &mut vcx,
        point(add_btn_bounds.right() + px(40.), row_y),
        "Catalog",
    );
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.scroll_to_term(None, "Workspace", window, cx);
        });
        window.render_frame(cx);
    });

    // Click row 0 emits EditTerm; switch scopes emits ScopeChanged & GlossariesChanged.
    events.borrow_mut().clear();
    click_point(&mut vcx, first_row_pt);
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, GlossaryViewEvent::EditTerm { .. })),
        "clicking a term row should emit EditTerm"
    );
    click_id(&mut vcx, "glossary-scope-workspace");
    click_id(&mut vcx, "glossary-scope-global");
    click_id(&mut vcx, "glossary-scope-project");
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, GlossaryViewEvent::ScopeChanged { .. })),
        "switching glossary scope should emit ScopeChanged"
    );

    // Right-click row 0 to trigger single-term context menu rendering.
    vcx.simulate_mouse_down(
        first_row_pt,
        gpui_kit::MouseButton::Right,
        Modifiers::default(),
    );
    vcx.simulate_mouse_up(
        first_row_pt,
        gpui_kit::MouseButton::Right,
        Modifiers::default(),
    );
    vcx.update(|window, cx| window.render_frame(cx));

    // Verify Forbidden glossary via real store (replacement input + add term).
    let forbid_g = must(
        store.create_glossary_with_workspace(
            &format!("ForbiddenStore-{}", std::process::id()),
            GlossaryKind::Forbidden,
            "en",
            None,
            true,
            None,
            None,
        ),
        "create forbidden glossary",
    );
    cleanup.track_glossary(forbid_g.id.clone());
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.load_glossary(
                None,
                None,
                GlossaryScopeLocales::default(),
                &forbid_g.id,
                cx,
            );
        });
        window.render_frame(cx);
    });
    click_point_and_type(&mut vcx, point(px(60.), row_y), "whitelist");
    click_point_and_type(&mut vcx, point(px(260.), row_y), "allowlist");
    click_id(&mut vcx, "glossary-add-term-btn");

    let saved_forbid = must(store.list_glossary_terms(&forbid_g.id, None), "list forbid");
    assert!(saved_forbid.iter().any(|t| t.term == "whitelist"));
}

// ============================================================================
// 4. ConfigEditorView tests
// ============================================================================

#[gpui_kit::test]
fn config_editor_parse_error_and_unconfigured_setup_flow(cx: &mut TestAppContext) {
    let dir = TempDir::new("cfg-ed-setup");
    let bad_path = dir.path().join("bad.toml");
    must(std::fs::write(&bad_path, "[[broken"), "write broken toml");

    let empty_cfg_path = dir.path().join("empty.toml");
    must(
        std::fs::write(
            &empty_cfg_path,
            r#"version = 1

[project]
name = "BrandNew"
source_dir = "locales"
"#,
        ),
        "write unconfigured polyglot.toml",
    );

    let (handle, editor) = open_view_window(cx, size(px(1200.), px(2200.)), ConfigEditorView::new);
    let events: Rc<RefCell<Vec<ConfigEditorEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &ConfigEditorEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Initial blank render (draft = None, parse_error = None).
    vcx.update(|window, cx| window.render_frame(cx));

    // 2. Malformed TOML shows parse error card and SwitchToToml button.
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| ed.load_from_path(&bad_path, window, cx));
        window.render_frame(cx);
        assert!(window.find("config-parse-err-switch-toml").visible());
    });
    click_id(&mut vcx, "config-parse-err-switch-toml");
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, ConfigEditorEvent::SwitchToToml)),
        "clicking switch-toml should emit SwitchToToml"
    );

    // 3. Unconfigured draft renders setup banner, unselected formats, empty locales & targets.
    events.borrow_mut().clear();
    let (mf2_pt, fluent_pt) = vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| ed.load_from_path(&empty_cfg_path, window, cx));
        window.render_frame(cx);
        let name_b = window
            .within("cfg-project-name-wrap")
            .find("input-state")
            .bounds();
        let src_loc_b = window
            .within("cfg-source-locale-wrap")
            .find("input")
            .bounds();
        let card_y = (name_b.bottom() + src_loc_b.origin.y) * 0.5;
        (
            point(name_b.origin.x + px(80.), card_y),
            point(name_b.right() - px(80.), card_y),
        )
    });

    // Select MF2, then Fluent, then Fluent again (no-op).
    click_point(&mut vcx, mf2_pt);
    click_point(&mut vcx, fluent_pt);
    let count_before_noop = events.borrow().len();
    click_point(&mut vcx, fluent_pt);
    assert_eq!(events.borrow().len(), count_before_noop);

    let last_format = events.borrow().iter().rev().find_map(|e| match e {
        ConfigEditorEvent::Changed { draft, .. } => draft.project.source_format,
        _ => None,
    });
    assert_eq!(last_format, Some(SourceFormat::Fluent));
}

#[gpui_kit::test]
fn config_editor_metadata_locales_targets_android_and_readonly(cx: &mut TestAppContext) {
    let dir = TempDir::new("cfg-ed-full");
    let config_path = dir.path().join("polyglot.toml");
    must(
        std::fs::write(
            &config_path,
            r#"version = 1

[project]
name = "StudioApp"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "x-custom"]
source_dir = "locales"
include = ["**/*.mf2"]
strict = false

[[targets]]
id = "android"
format = "android_xml"
output = "out/android"
plural_style = "icu"
include_comments = true

[[targets]]
id = "apple"
format = "apple_xcstrings"
output = "out/apple"
include_comments = true
"#,
        ),
        "write full polyglot.toml",
    );

    let (handle, editor) = open_view_window(cx, size(px(1200.), px(2400.)), ConfigEditorView::new);
    let events: Rc<RefCell<Vec<ConfigEditorEvent>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = events.clone();
    let _sub = cx.update(|cx| {
        cx.subscribe(&editor, move |_, event: &ConfigEditorEvent, _| {
            events_sub.borrow_mut().push(event.clone());
        })
    });

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| ed.load_from_path(&config_path, window, cx));
        window.render_frame(cx);
        assert!(
            window
                .within("cfg-project-name-wrap")
                .find("input-state")
                .visible()
        );
        assert!(window.find(("rm-locale-btn", 1usize)).visible());
        assert!(
            window
                .within(("cfg-target-id-wrap", 1usize))
                .find("input-state")
                .visible()
        );
    });

    // 1. Edit project name -> clear name (triggers validation warning) -> set valid name.
    type_in_wrapped_input(&mut vcx, "cfg-project-name-wrap", "");
    type_in_wrapped_input(&mut vcx, "cfg-project-name-wrap", "RenamedApp");

    // 2. Edit source_dir (clear -> falls back to "locales", then set "i18n") and include globs.
    type_in_wrapped_input(&mut vcx, "cfg-source-dir-wrap", "");
    type_in_wrapped_input(&mut vcx, "cfg-source-dir-wrap", "i18n");
    type_in_wrapped_input(&mut vcx, "cfg-include-wrap", "**/*.mf2, extra/*.mf2");

    // 3. Toggle strict mode switch twice.
    click_id(&mut vcx, "cfg-strict-switch");
    let strict_after_first = events.borrow().iter().rev().find_map(|e| match e {
        ConfigEditorEvent::Changed { draft, .. } => Some(draft.project.strict),
        _ => None,
    });
    assert_eq!(strict_after_first, Some(true));
    click_id(&mut vcx, "cfg-strict-switch");

    // 4. Remove non-source locale "fr" (index 1).
    click_id(&mut vcx, ("rm-locale-btn", 1usize));
    let locales_after_rm = events.borrow().iter().rev().find_map(|e| match e {
        ConfigEditorEvent::Changed { draft, .. } => Some(draft.project.locales.clone()),
        _ => None,
    });
    assert_eq!(
        locales_after_rm,
        Some(vec!["en".to_string(), "x-custom".to_string()])
    );

    // 5. Open Add Locale dropdown, search "German" and confirm with Enter.
    select_in_wrapped_select(&mut vcx, "cfg-add-locale-wrap", "German");

    // 6. Open Source Locale dropdown, search "Spanish" and confirm with Enter.
    select_in_wrapped_select(&mut vcx, "cfg-source-locale-wrap", "Spanish");

    // 7. Android target plural style toggle (XML then ICU) and include_comments switch.
    click_within(&mut vcx, ("cfg-android-plural", 0usize), 1usize);
    let plural_after_xml = events.borrow().iter().rev().find_map(|e| match e {
        ConfigEditorEvent::Changed { draft, .. } => draft.targets.first().map(|t| t.plural_style),
        _ => None,
    });
    assert_eq!(plural_after_xml, Some(AndroidPluralStyle::PluralsXml));
    click_within(&mut vcx, ("cfg-android-plural", 0usize), 0usize);

    click_id(&mut vcx, ("cfg-target-comments", 0usize));
    let comments_after_toggle = events.borrow().iter().rev().find_map(|e| match e {
        ConfigEditorEvent::Changed { draft, .. } => {
            draft.targets.first().map(|t| t.include_comments)
        }
        _ => None,
    });
    assert_eq!(comments_after_toggle, Some(false));

    // 8. Edit target 0 ID (empty -> duplicate -> unique) and output path.
    type_in_wrapped_input(&mut vcx, ("cfg-target-id-wrap", 0usize), "");
    type_in_wrapped_input(&mut vcx, ("cfg-target-id-wrap", 0usize), "apple");
    type_in_wrapped_input(&mut vcx, ("cfg-target-id-wrap", 0usize), "android");
    type_in_wrapped_input(
        &mut vcx,
        ("cfg-target-output-wrap", 0usize),
        "build/android",
    );

    // 9. Add a third target, change its format via searchable select, then remove target 2.
    click_id(&mut vcx, "cfg-add-target-btn");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .within(("cfg-target-fmt-wrap", 2usize))
                .find("input")
                .visible()
        );
    });
    select_in_wrapped_select(&mut vcx, ("cfg-target-fmt-wrap", 2usize), "CSV");

    click_id(&mut vcx, ("cfg-rm-target", 2usize));
    let final_draft = events.borrow().iter().rev().find_map(|e| match e {
        ConfigEditorEvent::Changed { draft, .. } => Some(draft.clone()),
        _ => None,
    });
    let final_draft = must_some(final_draft, "should have emitted Changed draft");
    assert_eq!(final_draft.project.name, "RenamedApp");
    assert_eq!(final_draft.project.source_dir, PathBuf::from("i18n"));
    assert_eq!(final_draft.project.include, vec!["**/*.mf2", "extra/*.mf2"]);
    assert_eq!(final_draft.targets.len(), 2);
    assert_eq!(final_draft.targets[0].format, TargetFormat::AndroidXml);
    assert_eq!(
        final_draft.targets[0].output,
        PathBuf::from("build/android")
    );

    // 10. Readonly mode disables controls and suppresses mutations.
    events.borrow_mut().clear();
    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| ed.set_readonly(true, cx));
        window.render_frame(cx);
    });
    click_id(&mut vcx, "cfg-strict-switch");
    click_id(&mut vcx, "cfg-add-target-btn");
    assert!(
        events.borrow().is_empty(),
        "readonly mode must not emit Changed events"
    );

    vcx.update(|window, cx| {
        editor.update(cx, |ed, cx| ed.set_readonly(false, cx));
        window.render_frame(cx);
    });
}
