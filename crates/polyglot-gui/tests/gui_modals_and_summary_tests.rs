//! Headless GPUI integration tests for modals, command palette and project summary views.

use gpui_kit::base::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, Focusable as _, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, Size, TestAppContext, TouchPhase, VisualTestContext, Window,
    WindowHandle, point, px, size,
};
use polyglot_gui::command_palette::{
    CommandPaletteContext, CommandPaletteEvent, CommandPaletteView, kbd_for_shortcut,
};
use polyglot_gui::import_wizard_modal::{ImportWizardEvent, ImportWizardModal};
use polyglot_gui::message_editor_panel::{MessageEditorPanel, MessageEditorPanelEvent};
use polyglot_gui::project_action_modal::{
    ProjectActionKind, ProjectActionModal, ProjectActionModalEvent, ProjectOption,
};
use polyglot_gui::project_summary::{
    ProjectSummaryEvent, ProjectSummaryView, WorkspaceProjectSlice, aggregate_compile_status,
    resolve_span_path,
};
use polyglot_gui::workspace_model::CompileStatus;
use polyglot_lib::{
    EnforceableProtectedStats, MessagePreviewSnapshot, PolyglotConfig, PreviewLocaleStatus,
    ProjectStatusSummary, ProtectedTermMatcher, SourceFormat, SpanInfo, StaleKeysStats,
    SyncKeysStats, TargetFormat, build_message_preview, compute_project_status_with_protected,
    load_catalog,
};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "polyglot-gui-modals-{label}-{}-{seq}-{nanos}",
            std::process::id()
        ));
        if let Err(err) = std::fs::create_dir_all(&path) {
            panic!("failed to create temp dir {}: {err}", path.display());
        }
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open_view_window<V, E, F>(
    cx: &mut TestAppContext,
    win_size: Size<Pixels>,
    build: F,
) -> (WindowHandle<Root>, Entity<V>, Rc<RefCell<Vec<E>>>)
where
    V: Render + EventEmitter<E> + 'static,
    E: Clone + 'static,
    F: FnOnce(&mut Window, &mut Context<V>) -> V,
{
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
    });
    let events: Rc<RefCell<Vec<E>>> = Rc::new(RefCell::new(Vec::new()));
    let events_sub = Rc::clone(&events);
    let mut created: Option<Entity<V>> = None;
    let handle = cx.open_window(win_size, |window: &mut Window, cx: &mut Context<Root>| {
        let view = cx.new(|cx| build(window, cx));
        cx.subscribe(&view, move |_, _, event: &E, _| {
            events_sub.borrow_mut().push(event.clone());
        })
        .detach();
        created = Some(view.clone());
        Root::new(view, window, cx)
    });
    let Some(view) = created else {
        panic!("window builder must construct view");
    };
    (handle, view, events)
}

fn send_key(vcx: &mut VisualTestContext, key: &'static str) {
    let stroke = Keystroke::parse(key).unwrap_or_else(|e| panic!("invalid keystroke `{key}`: {e}"));
    vcx.simulate_event(KeyDownEvent {
        keystroke: stroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.simulate_event(KeyUpEvent { keystroke: stroke });
}

fn send_right_click(vcx: &mut VisualTestContext, pos: Point<Pixels>) {
    vcx.simulate_event(MouseDownEvent {
        position: pos,
        modifiers: Modifiers::default(),
        button: MouseButton::Right,
        click_count: 1,
        first_mouse: false,
    });
    vcx.simulate_event(MouseUpEvent {
        position: pos,
        modifiers: Modifiers::default(),
        button: MouseButton::Right,
        click_count: 1,
    });
}

fn send_scroll(vcx: &mut VisualTestContext, pos: Point<Pixels>, dy: f32) {
    vcx.simulate_event(ScrollEvent {
        position: pos,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        ..Default::default()
    });
}

fn sample_span(path: &Path, line: usize) -> SpanInfo {
    SpanInfo {
        file: Some(path.to_path_buf()),
        line: Some(line),
        column: Some(1),
        byte_range: None,
    }
}

fn make_project_option(project_ix: usize, name: &str) -> ProjectOption {
    ProjectOption {
        project_ix,
        workspace_ix: None,
        indent_level: 0,
        display_name: name.to_string(),
        source_locale: "en".to_string(),
        is_configured: true,
        is_locked: false,
        source_ext: "mf2".to_string(),
        used_targets: HashSet::from([TargetFormat::IcuV1]),
        used_locales: HashSet::from(["en".to_string()]),
        enforceable_protected: EnforceableProtectedStats::default(),
        sync_keys: SyncKeysStats::default(),
        stale_keys: StaleKeysStats::default(),
        extra_key_samples: Vec::new(),
    }
}

// ===========================================================================
// 1. Command Palette
// ===========================================================================

#[test]
fn kbd_for_shortcut_handles_valid_and_invalid_strings() {
    let _valid = kbd_for_shortcut("secondary-p");
    let _invalid = kbd_for_shortcut("not-a-valid-keystroke-!!!");
}

#[gpui_kit::test]
fn command_palette_navigation_empty_state_mouse_and_overlay_events(cx: &mut TestAppContext) {
    let (handle, palette, events) =
        open_view_window(cx, size(px(1280.), px(800.)), CommandPaletteView::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let all_enabled = CommandPaletteContext {
        ai_available: true,
        can_enforce_protected: true,
        can_sync_keys: true,
        can_remove_stale_keys: true,
        can_format_files: true,
    };

    vcx.update(|window, cx| {
        let _focus = palette.read(cx).focus_handle(cx);
        palette.update(cx, |p, cx| p.open(all_enabled, window, cx));
        window.render_frame(cx);
        assert!(palette.read(cx).highlighted_command_id().is_some());
    });

    // Modifier key is ignored; down and up move selection.
    send_key(&mut vcx, "ctrl-k");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let first = palette.read(cx).highlighted_command_id();
        window.press("down", cx);
        window.render_frame(cx);
        let second = palette.read(cx).highlighted_command_id();
        assert_ne!(first, second);
        window.press("up", cx);
        window.render_frame(cx);
        assert_eq!(palette.read(cx).highlighted_command_id(), first);
    });

    // Hover and click a command row to trigger on_mouse_move and on_click.
    vcx.update(|window, cx| {
        window.hover("command-palette-item-new-glossary", cx);
        window.render_frame(cx);
        assert_eq!(
            palette.read(cx).highlighted_command_id(),
            Some("new-glossary")
        );
        window.click("command-palette-item-new-glossary", cx);
        window.render_frame(cx);
        assert_eq!(
            palette.read(cx).last_selected_command_id(),
            Some("new-glossary")
        );
    });
    assert!(events.borrow().contains(&CommandPaletteEvent::Selected {
        command_id: "new-glossary"
    }));

    // Re-open with AI disabled and filter to an AI-only command: down/up cannot move off disabled.
    vcx.update(|window, cx| {
        palette.update(cx, |p, cx| {
            p.open(CommandPaletteContext::default(), window, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("translation");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(palette.read(cx).filtered_count(), 1);
        window.press("down", cx);
        window.press("up", cx);
        window.render_frame(cx);
    });

    // Filter to empty results: down, up, enter are all safe no-ops and empty state renders.
    vcx.update(|window, cx| {
        palette.update(cx, |p, cx| p.open(all_enabled, window, cx));
        window.render_frame(cx);
    });
    vcx.simulate_input("zzzz-no-such-command-999");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(palette.read(cx).filtered_count(), 0);
        window.press("down", cx);
        window.press("up", cx);
        window.press("enter", cx);
        window.render_frame(cx);
    });

    // Right-click & scroll on overlay, left-click on panel (all stop propagation, no close).
    let prev_events = events.borrow().len();
    let panel_center = vcx.update(|window, cx| {
        window.render_frame(cx);
        window.find("command-palette-panel").bounds().center()
    });
    send_right_click(&mut vcx, point(px(12.), px(12.)));
    send_scroll(&mut vcx, point(px(12.), px(12.)), -40.0);
    vcx.simulate_click(panel_center, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(events.borrow().len(), prev_events);
    });

    // Clicking the header close button emits Closed.
    vcx.update(|window, cx| {
        window.click("command-palette-close-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(events.borrow().last(), Some(&CommandPaletteEvent::Closed));
}

// ===========================================================================
// 2. Message Preview Modal
// ===========================================================================

fn load_preview_catalog(root: &Path) -> polyglot_lib::ProjectCatalog {
    for loc in ["en", "fr", "es", "de", "it"] {
        if let Err(err) = std::fs::create_dir_all(root.join("locales").join(loc)) {
            panic!("create locale dir {loc}: {err}");
        }
    }
    let toml_path = root.join("polyglot.toml");
    let toml = r#"version = 1

[project]
name = "PreviewTest"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "es", "de", "it"]
source_dir = "locales"
"#;
    if let Err(err) = std::fs::write(&toml_path, toml) {
        panic!("write polyglot.toml: {err}");
    }
    let en = concat!(
        "plain = Hello\n",
        "role-msg =\n",
        "    .input {$count :number}\n",
        "    .match $role\n",
        "    admin {{Admin ({$count :number})}}\n",
        "    user  {{User ({$count :number})}}\n",
        "    *     {{Guest ({$count :number})}}\n",
    );
    let fr = concat!(
        "plain = Bonjour\n",
        "role-msg =\n",
        "    .input {$count :number}\n",
        "    .match $role\n",
        "    admin {{Administrateur ({$count :number})}}\n",
        "    *     {{Invité ({$count :number})}}\n",
    );
    let es = "plain = Hello\n";
    let de = "other = Nur Deutsch\n";
    let it = "plain =\n";
    for (loc, content) in [("en", en), ("fr", fr), ("es", es), ("de", de), ("it", it)] {
        if let Err(err) = std::fs::write(root.join("locales").join(loc).join("ui.mf2"), content) {
            panic!("write {loc}/ui.mf2: {err}");
        }
    }
    let cfg =
        PolyglotConfig::load(&toml_path).unwrap_or_else(|e| panic!("load preview config: {e}"));
    load_catalog(root, &cfg).unwrap_or_else(|e| panic!("load preview catalog: {e}"))
}

#[gpui_kit::test]
fn message_editor_panel_covers_empty_states_hints_inputs_and_buttons(cx: &mut TestAppContext) {
    let tmp = TempDirGuard::new("preview-modal");
    let catalog = load_preview_catalog(tmp.path());

    let (handle, modal, events) =
        open_view_window(cx, size(px(1280.), px(800.)), MessageEditorPanel::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Before opening: focus_handle, current_key, rendered_previews, reset_defaults, render.
    vcx.update(|window, cx| {
        let _fh = modal.read(cx).focus_handle(cx);
        assert_eq!(modal.read(cx).current_key(), None);
        assert!(modal.read(cx).rendered_previews().is_empty());
        modal.update(cx, |m, cx| m.reset_defaults(window, cx));
        window.render_frame(cx);
    });

    // Open with empty locales list.
    let empty_locales = MessagePreviewSnapshot {
        key: "empty-key".to_string(),
        source_format: SourceFormat::IcuV2,
        source_locale: "en".to_string(),
        is_protected: false,
        variables: Vec::new(),
        locales: Vec::new(),
    };
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| m.open(empty_locales, window, cx));
        window.render_frame(cx);
        assert_eq!(modal.read(cx).current_key(), Some("empty-key"));
    });

    // Open with no variables and all 4 locale statuses + empty translated text.
    let no_vars = build_message_preview(&catalog, "plain")
        .unwrap_or_else(|| panic!("plain preview snapshot must build"));
    assert!(
        no_vars
            .locales
            .iter()
            .any(|l| l.status == PreviewLocaleStatus::Untranslated)
    );
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| m.open(no_vars, window, cx));
        window.render_frame(cx);
        assert!(modal.read(cx).variable_values().is_empty());
        // Zero variables: the Variables editor section must not be shown.
        assert!(window.try_find("message-preview-schema-toggle").is_none());
        // Click header close button.
        window.click("message-preview-close-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        events.borrow().last(),
        Some(&MessageEditorPanelEvent::Closed)
    );

    // Open with variable hints + number variable, type into input, reset via button, test overlay.
    let with_hints = build_message_preview(&catalog, "role-msg")
        .unwrap_or_else(|| panic!("role-msg preview snapshot must build"));
    let mut panel_center = point(px(0.), px(0.));
    let mut first_input_pos = point(px(0.), px(0.));
    let mut default_first_val = String::new();
    let mut first_var_name = String::new();
    vcx.update(|window, cx| {
        if let Some(first_var) = with_hints.variables.first() {
            first_var_name = first_var.name.clone();
            default_first_val = first_var.default_value.clone();
        }
        modal.update(cx, |m, cx| m.open(with_hints, window, cx));
        window.render_frame(cx);
        window.click("message-preview-schema-toggle", cx);
        window.render_frame(cx);
        assert!(window.find("message-preview-schema-body").visible());
        let body_bounds = window.find("message-preview-schema-body").bounds();
        first_input_pos = point(
            body_bounds.origin.x + px(240.),
            body_bounds.origin.y + px(16.),
        );
        panel_center = window.find("message-preview-panel").bounds().center();
    });

    // Click the first variable input and type to fire InputEvent::Change -> on_var_input_change.
    vcx.simulate_click(first_input_pos, Modifiers::default());
    vcx.simulate_input("9");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let cur_val = modal
            .read(cx)
            .variable_values()
            .get(&first_var_name)
            .cloned();
        assert!(cur_val.as_deref().is_some_and(|v| v.contains('9')));
        // Click reset button (exercises stop_propagation + reset_defaults).
        window.click("message-preview-reset-btn", cx);
        window.render_frame(cx);
        assert_eq!(
            modal
                .read(cx)
                .variable_values()
                .get(&first_var_name)
                .map(String::as_str),
            Some(default_first_val.as_str())
        );
    });

    // Modifier key and right-click/scroll do not close the docked split panel.
    let count_before = events.borrow().len();
    vcx.update(|window, cx| {
        modal.read(cx).focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
    });
    send_key(&mut vcx, "ctrl-a");
    send_right_click(&mut vcx, point(px(10.), px(10.)));
    send_scroll(&mut vcx, point(px(10.), px(10.)), -30.0);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(events.borrow().len(), count_before);
    });

    // Click-to-edit a locale row -> invalid syntax blocks Save -> valid edit -> Save emits SaveLocaleEdits.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.start_editing_locale("fr", window, cx);
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), Some("fr"));

        // Invalid syntax sets edit_diagnostic to Error and blocks save_editing.
        modal.update(cx, |m, cx| {
            m.set_editing_value("{{{ broken".to_string(), window, cx);
        });
        window.render_frame(cx);
        assert!(modal.read(cx).has_edit_error());
        assert!(modal.read(cx).has_unsaved_changes());
        modal.update(cx, |m, cx| {
            m.save_editing(window, cx);
        });
        assert_eq!(
            modal.read(cx).editing_locale(),
            Some("fr"),
            "Save should be blocked when a compiler error is present"
        );

        // Fixing syntax clears error and allows Save to emit SaveLocaleEdits.
        modal.update(cx, |m, cx| {
            m.set_editing_value("Bonjour {$name}".to_string(), window, cx);
        });
        window.render_frame(cx);
        assert!(!modal.read(cx).has_edit_error());
        assert!(modal.read(cx).has_unsaved_changes());
        modal.update(cx, |m, cx| {
            m.save_editing(window, cx);
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), None);
        assert!(!modal.read(cx).has_unsaved_changes());
    });
    assert!(events.borrow().iter().any(|ev| matches!(
        ev,
        MessageEditorPanelEvent::SaveLocaleEdits { edits, .. }
            if edits.as_slice() == [("fr".to_string(), "Bonjour {$name}".to_string())]
    )));

    // Escape while editing discards unsaved changes, loses focus and returns to preview;
    // Cmd+Enter while editing saves edits and returns to preview; Escape outside edit closes.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.start_editing_locale("en", window, cx);
        });
        assert!(
            modal.read(cx).edit_cursor_offset(cx).unwrap_or(0) > 0,
            "focusing the inline editor should place the caret at the end of the message"
        );
        modal.update(cx, |m, cx| {
            m.set_editing_value("Temporary discarded edit".to_string(), window, cx);
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), Some("en"));
        assert!(modal.read(cx).has_unsaved_changes());
    });
    send_key(&mut vcx, "escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), None);
        assert!(
            !modal.read(cx).has_unsaved_changes(),
            "Escape should discard unsaved changes for the edited locale"
        );
        // Cmd+Enter saves valid edits and returns to preview mode.
        modal.update(cx, |m, cx| {
            m.start_editing_locale("en", window, cx);
            m.set_editing_value("Updated {$name}".to_string(), window, cx);
        });
        window.render_frame(cx);
        assert!(modal.read(cx).has_unsaved_changes());
    });
    send_key(&mut vcx, "cmd-enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), None);
        assert!(
            !modal.read(cx).has_unsaved_changes(),
            "Cmd+Enter should save edits and clear unsaved state"
        );
    });
    assert!(events.borrow().iter().any(|ev| matches!(
        ev,
        MessageEditorPanelEvent::SaveLocaleEdits { edits, .. }
            if edits.as_slice() == [("en".to_string(), "Updated {$name}".to_string())]
    )));

    // Focus-shift guard: invalid syntax denies switching to another locale; valid dirty edit
    // auto-saves when switching focus to another locale.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.start_editing_locale("fr", window, cx);
            m.set_editing_value("{{{ broken".to_string(), window, cx);
            m.start_editing_locale("en", window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            modal.read(cx).editing_locale(),
            Some("fr"),
            "focus change should be denied when active edit has compiler errors"
        );
        modal.update(cx, |m, cx| {
            m.set_editing_value("Salut {$name}".to_string(), window, cx);
            m.start_editing_locale("en", window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            modal.read(cx).editing_locale(),
            Some("en"),
            "valid dirty edit should auto-save and allow focus change"
        );
        modal.update(cx, |m, cx| {
            m.cancel_inline_edit(window, cx);
        });
    });
    assert!(events.borrow().iter().any(|ev| matches!(
        ev,
        MessageEditorPanelEvent::SaveLocaleEdits { edits, .. }
            if edits.as_slice() == [("fr".to_string(), "Salut {$name}".to_string())]
    )));

    // Two-phase background translation progress (Translating -> Cancel, Saving) and header Undo.
    let active_key = vcx.update(|_, cx| {
        modal
            .read(cx)
            .current_key()
            .expect("active key")
            .to_string()
    });
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.set_translation_state(
                Some((
                    None,
                    active_key.clone(),
                    polyglot_gui::message_editor_panel::MessageTranslationPhase::Translating {
                        provider_label: "Anthropic".to_string(),
                        model_name: "claude-3-5-haiku".to_string(),
                    },
                )),
                cx,
            );
        });
        window.render_frame(cx);
        assert!(modal.read(cx).is_translating_current());
        // Target locale rows cannot be edited while translating.
        modal.update(cx, |m, cx| {
            m.start_editing_locale("fr", window, cx);
        });
        assert_eq!(modal.read(cx).editing_locale(), None);
        modal.update(cx, |m, cx| {
            m.request_cancel_translation(cx);
            m.set_translation_state(
                Some((
                    None,
                    active_key.clone(),
                    polyglot_gui::message_editor_panel::MessageTranslationPhase::Saving,
                )),
                cx,
            );
        });
        window.render_frame(cx);
        assert!(modal.read(cx).is_translating_current());
        modal.update(cx, |m, cx| {
            m.set_translation_state(None, cx);
            m.set_translation_error(Some("rate limited".to_string()), cx);
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).translation_error(), Some("rate limited"));
        modal.update(cx, |m, cx| {
            m.set_translation_error(None, cx);
            m.set_undo_ai_translation(
                Some(polyglot_gui::message_editor_panel::UndoAiTranslation {
                    project_ix: None,
                    key: active_key.clone(),
                    previous_targets: vec![("fr".to_string(), Some("Bonjour {$name}".to_string()))],
                }),
                cx,
            );
        });
        window.render_frame(cx);
        assert!(modal.read(cx).can_undo_ai_translation());
        modal.update(cx, |m, cx| {
            m.request_undo_translation(cx);
        });
        window.render_frame(cx);
        assert!(!modal.read(cx).can_undo_ai_translation());
    });
    assert!(
        events
            .borrow()
            .iter()
            .any(|ev| matches!(ev, MessageEditorPanelEvent::CancelTranslation))
    );
    assert!(events.borrow().iter().any(
        |ev| matches!(ev, MessageEditorPanelEvent::UndoTranslation { key, .. } if key == &active_key)
    ));

    // Manual context-menu translation requests are blocked when AI is unavailable and emit
    // TranslateTargets (for all targets or a single target) when AI is available.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.set_ai_available(false, cx);
            m.request_translate_targets(vec!["fr".to_string()], window, cx);
        });
        assert!(
            !events
                .borrow()
                .iter()
                .any(|ev| matches!(ev, MessageEditorPanelEvent::TranslateTargets { .. })),
            "manual translation should be blocked when no AI provider is available"
        );
        modal.update(cx, |m, cx| {
            m.set_ai_available(true, cx);
            m.request_translate_targets(vec!["fr".to_string()], window, cx);
        });
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|ev| matches!(
        ev,
        MessageEditorPanelEvent::TranslateTargets { key, target_locales, .. }
            if key == &active_key && target_locales.as_slice() == ["fr"]
    )));

    let before_close = events.borrow().len();
    send_key(&mut vcx, "escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    assert_eq!(events.borrow().len(), before_close + 1);
    assert_eq!(
        events.borrow().last(),
        Some(&MessageEditorPanelEvent::Closed)
    );
    let _ = panel_center;
}

// ===========================================================================
// 3. Import Wizard Modal
// ===========================================================================

fn create_simple_import_source(root: &Path) {
    let en_dir = root.join("en");
    let fr_dir = root.join("fr");
    if let Err(err) = std::fs::create_dir_all(&en_dir) {
        panic!("create en dir: {err}");
    }
    if let Err(err) = std::fs::create_dir_all(&fr_dir) {
        panic!("create fr dir: {err}");
    }
    if let Err(err) = std::fs::write(en_dir.join("app.json"), r#"{"hello":"Hello","bye":"Bye"}"#) {
        panic!("write en/app.json: {err}");
    }
    if let Err(err) = std::fs::write(
        fr_dir.join("app.json"),
        r#"{"hello":"Bonjour","bye":"Au revoir"}"#,
    ) {
        panic!("write fr/app.json: {err}");
    }
}

#[gpui_kit::test]
fn import_wizard_covers_errors_review_controls_configure_output_and_switches(
    cx: &mut TestAppContext,
) {
    let tmp = TempDirGuard::new("import-wizard-full");
    let empty_dir = tmp.path().join("empty");
    let src_dir = tmp.path().join("src");
    let dest_dir = tmp.path().join("dest");
    if let Err(err) = std::fs::create_dir_all(&empty_dir) {
        panic!("create empty dir: {err}");
    }
    if let Err(err) = std::fs::create_dir_all(&dest_dir) {
        panic!("create dest dir: {err}");
    }
    create_simple_import_source(&src_dir);

    let (handle, wizard, events) =
        open_view_window(cx, size(px(1280.), px(800.)), ImportWizardModal::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Step 1: PickSourceFolder button + empty folder error + nonexistent folder error.
    vcx.update(|window, cx| {
        let _fh = wizard.read(cx).focus_handle(cx);
        wizard.update(cx, |w, cx| w.open(window, cx));
        window.render_frame(cx);
        window.click("import-wizard-pick-source-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        events.borrow().last(),
        Some(&ImportWizardEvent::PickSourceFolder)
    );

    vcx.update(|window, cx| {
        wizard.update(cx, |w, cx| w.load_source_folder(&empty_dir, window, cx));
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-folder").visible());

        let missing = tmp.path().join("does-not-exist");
        wizard.update(cx, |w, cx| w.load_source_folder(&missing, window, cx));
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-folder").visible());
    });

    // Step 2: Load valid source folder, exercise source lang picker, select/deselect all, file row toggle, back & next.
    vcx.update(|window, cx| {
        wizard.update(cx, |w, cx| w.load_source_folder(&src_dir, window, cx));
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-review").visible());
        assert_eq!(wizard.read(cx).discovered_file_count(), 2);

        window.click("import-src-lang-fr", cx);
        window.render_frame(cx);
        assert_eq!(wizard.read(cx).selected_source_locale(), Some("fr"));

        window.click("import-src-lang-en", cx);
        window.render_frame(cx);
        assert_eq!(wizard.read(cx).selected_source_locale(), Some("en"));

        window.click("import-wizard-deselect-all-btn", cx);
        window.render_frame(cx);
        assert_eq!(wizard.read(cx).selected_file_count(), 0);
        wizard.update(cx, |w, cx| w.advance_from_review(cx));
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-review").visible());

        window.click("import-wizard-select-all-btn", cx);
        window.render_frame(cx);
        assert_eq!(wizard.read(cx).selected_file_count(), 2);
    });

    // Click first file row inside the review list to toggle its selection off and back on.
    let file_row_pos = vcx.update(|window, _cx| {
        let back_bounds = window.find("import-wizard-review-back-btn").bounds();
        let select_bounds = window.find("import-wizard-select-all-btn").bounds();
        point(
            back_bounds.origin.x + px(40.),
            select_bounds.origin.y + select_bounds.size.height + px(24.),
        )
    });
    vcx.simulate_click(file_row_pos, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(wizard.read(cx).selected_file_count(), 1);
    });
    vcx.simulate_click(file_row_pos, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(wizard.read(cx).selected_file_count(), 2);
    });

    // Back to Step 1, then reload and advance to Step 4 (ConfigureOutput, no duplicates).
    vcx.update(|window, cx| {
        window.click("import-wizard-review-back-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-folder").visible());

        wizard.update(cx, |w, cx| w.load_source_folder(&src_dir, window, cx));
        window.render_frame(cx);
        window.click("import-wizard-review-next-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-output").visible());
    });

    // Step 4: PickDestFolder, format buttons, switches, sanitization, dest-exists error, back, submit.
    let existing_proj = dest_dir.join("already-here");
    if let Err(err) = std::fs::create_dir_all(&existing_proj) {
        panic!("create existing proj dir: {err}");
    }
    if let Err(err) = std::fs::write(existing_proj.join("polyglot.toml"), "version = 1\n") {
        panic!("write existing polyglot.toml: {err}");
    }

    vcx.update(|window, cx| {
        window.click("import-wizard-pick-dest-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        events.borrow().last(),
        Some(&ImportWizardEvent::PickDestFolder)
    );

    vcx.update(|window, cx| {
        window.click("import-format-mf2-btn", cx);
        window.render_frame(cx);

        // Toggle both switches.
        if window.try_find("import-wizard-comments-switch").is_some() {
            window.click("import-wizard-comments-switch", cx);
            window.click("import-wizard-comments-switch", cx);
        }
        if window.try_find("import-wizard-targets-switch").is_some() {
            window.click("import-wizard-targets-switch", cx);
            window.click("import-wizard-targets-switch", cx);
        }
        window.render_frame(cx);

        // Sanitization edge cases + dest-already-exists error.
        wizard.update(cx, |w, cx| {
            w.set_dest_folder(dest_dir.clone(), cx);
            w.set_project_name("...", window, cx);
            assert_eq!(w.resolved_project_dir(cx), None);
            w.execute_import(cx);
            w.set_project_name("my:cool/app", window, cx);
            assert_eq!(
                w.resolved_project_dir(cx),
                Some(dest_dir.join("my-cool-app"))
            );
            w.set_project_name("already-here", window, cx);
        });
        window.render_frame(cx);
        window.click("import-wizard-submit-btn", cx);
        window.render_frame(cx);
        // Should remain on output step with error banner (no ImportCompleted emitted).
        assert!(window.find("import-wizard-step-output").visible());

        // Back from ConfigureOutput returns to ReviewFiles when there are no duplicates.
        window.click("import-wizard-output-back-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-review").visible());
        window.click("import-wizard-review-next-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-output").visible());

        // Submit with a clean project name via button click.
        wizard.update(cx, |w, cx| {
            w.set_project_name("clean-output", window, cx);
        });
        window.render_frame(cx);
        window.click("import-wizard-submit-btn", cx);
        window.render_frame(cx);
    });

    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, ImportWizardEvent::ImportCompleted { project_name, .. } if project_name == "clean-output"))
    );
    assert!(dest_dir.join("clean-output/polyglot.toml").is_file());

    // Overlay events: modifier key, right-click, scroll, panel click, close button, Escape, backdrop click.
    let count_before = events.borrow().len();
    let panel_center = vcx.update(|window, cx| {
        window.render_frame(cx);
        window.find("import-wizard-panel").bounds().center()
    });
    send_key(&mut vcx, "ctrl-w");
    send_right_click(&mut vcx, point(px(10.), px(10.)));
    send_scroll(&mut vcx, point(px(10.), px(10.)), -20.0);
    vcx.simulate_click(panel_center, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(events.borrow().len(), count_before);
        window.click("import-wizard-close-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(events.borrow().last(), Some(&ImportWizardEvent::Closed));

    let closed_before = events.borrow().len();
    vcx.update(|window, cx| {
        wizard.read(cx).focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
    });
    send_key(&mut vcx, "escape");
    vcx.simulate_click(point(px(10.), px(10.)), Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    assert_eq!(events.borrow().len(), closed_before + 2);
}

#[gpui_kit::test]
fn import_wizard_duplicates_step_buttons_strategies_and_back_navigation(cx: &mut TestAppContext) {
    let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/codec/conflicts")
        .canonicalize()
        .unwrap_or_else(|e| panic!("fixtures/codec/conflicts must exist: {e}"));

    let (handle, wizard, _events) =
        open_view_window(cx, size(px(1280.), px(800.)), ImportWizardModal::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        wizard.update(cx, |w, cx| {
            w.open(window, cx);
            w.load_source_folder(&fixture_dir, window, cx);
        });
        window.render_frame(cx);
        window.click("import-wizard-review-next-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-duplicates").visible());
        assert_eq!(wizard.read(cx).duplicate_count(), 3);

        // Exercise all 3 global duplicate strategy buttons + per-key prefix button.
        window.click("import-dup-prefix-btn", cx);
        window.render_frame(cx);
        window.click("import-dup-keep-btn", cx);
        window.render_frame(cx);
        window.click("import-dup-dedup-btn", cx);
        window.render_frame(cx);
        window.click("import-dup-prefix-key-0", cx);
        window.render_frame(cx);
    });

    // Click a candidate row below the first prefix button to exercise KeepStem click handler.
    let cand_pos = vcx.update(|window, _| {
        let prefix_bounds = window.find("import-dup-prefix-key-0").bounds();
        point(
            prefix_bounds.origin.x - px(40.),
            prefix_bounds.origin.y + prefix_bounds.size.height + px(14.),
        )
    });
    vcx.simulate_click(cand_pos, Modifiers::default());

    // Advance to ConfigureOutput, go Back (must return to ResolveDuplicates), then Back to ReviewFiles.
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("import-wizard-dup-next-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-output").visible());

        window.click("import-wizard-output-back-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-duplicates").visible());

        window.click("import-wizard-dup-back-btn", cx);
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-review").visible());
    });
}

// ===========================================================================
// 4. Project Action Modal
// ===========================================================================

#[gpui_kit::test]
fn project_action_modal_empty_state_project_picker_and_new_file_flow(cx: &mut TestAppContext) {
    let (handle, modal, events) =
        open_view_window(cx, size(px(1280.), px(800.)), ProjectActionModal::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Empty state: New Project and Open Project buttons + empty list key handling.
    vcx.update(|window, cx| {
        let _fh = modal.read(cx).focus_handle(cx);
        modal.update(cx, |m, cx| {
            m.open(
                ProjectActionKind::NewSourceFile,
                Vec::new(),
                None,
                None,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).kind(), ProjectActionKind::NewSourceFile);
        window.press("down", cx);
        window.click("project-action-empty-new-btn", cx);
        window.click("project-action-empty-open-btn", cx);
        window.render_frame(cx);
    });
    assert!(
        events
            .borrow()
            .contains(&ProjectActionModalEvent::NewProject)
    );
    assert!(
        events
            .borrow()
            .contains(&ProjectActionModalEvent::OpenProject)
    );

    // Project picker with unconfigured project, locked project, and 2 configured projects.
    let mut unconfigured = make_project_option(0, "Unconfigured");
    unconfigured.is_configured = false;
    let proj_a = make_project_option(1, "Alpha");
    let proj_b = make_project_option(2, "Beta");

    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open(
                ProjectActionKind::NewSourceFile,
                vec![unconfigured, proj_a, proj_b],
                Some(1),
                None,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        // Clicking unconfigured project row does nothing.
        window.click("project-action-project-0", cx);
        window.render_frame(cx);
        assert!(modal.read(cx).is_selecting_project());

        // Keyboard down/up and mouse hover on selectable rows.
        window.press("down", cx);
        window.press("up", cx);
        window.hover("project-action-project-2", cx);
        window.render_frame(cx);
        window.press("enter", cx);
        window.render_frame(cx);
        assert!(!modal.read(cx).is_selecting_project());
        assert!(window.find("project-action-new-file-body").visible());

        // Header Back button returns to project picker.
        window.click("project-action-back-btn", cx);
        window.render_frame(cx);
        assert!(modal.read(cx).is_selecting_project());

        // Enter NewSourceFile again, set inline error, type to clear error, click Create & Cancel.
        window.click("project-action-project-1", cx);
        window.render_frame(cx);
        modal.update(cx, |m, cx| {
            m.set_file_error(Some("File already exists".to_string()), cx);
        });
        window.render_frame(cx);
        window.input("alerts", cx);
        window.render_frame(cx);
        window.click("new-file-create-btn", cx);
        window.click("new-file-cancel-btn", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::SubmitNewSourceFile { project_ix: 1, raw_name, .. } if raw_name == "alerts"
    )));
    assert_eq!(
        events.borrow().last(),
        Some(&ProjectActionModalEvent::Closed)
    );

    // Overlay events: modifier key, right-click, scroll, close button, backdrop click.
    let count_before = events.borrow().len();
    send_key(&mut vcx, "ctrl-k");
    send_right_click(&mut vcx, point(px(12.), px(12.)));
    send_scroll(&mut vcx, point(px(12.), px(12.)), -24.0);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(events.borrow().len(), count_before);
        window.click("project-action-close-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(events.borrow().len(), count_before + 1);
    vcx.simulate_click(point(px(12.), px(12.)), Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(events.borrow().len(), count_before + 2);
    });
}

#[gpui_kit::test]
fn project_action_modal_language_and_target_pickers_cover_keys_hover_and_empty_search(
    cx: &mut TestAppContext,
) {
    let (handle, modal, events) =
        open_view_window(cx, size(px(1280.), px(800.)), ProjectActionModal::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let proj = make_project_option(0, "Demo");

    // AddLanguage: arrow down/up, hover, click configured ("en" -> no-op), click available ("fr"), empty search.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::AddLanguage, proj.clone(), window, cx);
        });
        window.render_frame(cx);
        window.press("down", cx);
        window.press("up", cx);
        window.render_frame(cx);
    });

    // Filter to "en" (already configured) and click -> should not emit SelectLanguage.
    vcx.simulate_input("english");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("project-action-language-en", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().is_empty());

    // Filter to nonexistent -> empty state + keys are no-ops.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::AddLanguage, proj.clone(), window, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("zzzz-no-locale");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
        window.press("enter", cx);
    });

    // Filter to "french", hover & click.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::AddLanguage, proj.clone(), window, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("french");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.hover("project-action-language-fr", cx);
        window.click("project-action-language-fr", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::SelectLanguage { tag, .. } if tag == "fr"
    )));

    // AddTarget: arrow down/up, hover, click already-used ("icu_v1" -> no-op), empty search, click available ("csv").
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::AddTarget, proj.clone(), window, cx);
        });
        window.render_frame(cx);
        window.press("down", cx);
        window.press("up", cx);
        window.render_frame(cx);
    });
    vcx.simulate_input("icu_v1");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("project-action-target-icu_v1", cx);
        window.render_frame(cx);
    });
    assert!(!events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::SelectOutputTarget {
            format: TargetFormat::IcuV1,
            ..
        }
    )));

    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::AddTarget, proj.clone(), window, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("zzzz-no-target");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
        window.press("enter", cx);
    });

    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::AddTarget, proj.clone(), window, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("csv");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.hover("project-action-target-csv", cx);
        window.click("project-action-target-csv", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::SelectOutputTarget {
            format: TargetFormat::Csv,
            ..
        }
    )));
}

#[gpui_kit::test]
fn project_action_modal_covers_enforce_sync_remove_stale_and_manage_db_steps(
    cx: &mut TestAppContext,
) {
    let (handle, modal, events) =
        open_view_window(cx, size(px(1280.), px(800.)), ProjectActionModal::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let mut with_issues = make_project_option(0, "NeedsWork");
    with_issues.enforceable_protected = EnforceableProtectedStats {
        translations: 3,
        messages: 2,
        locales: 1,
    };
    with_issues.sync_keys = SyncKeysStats {
        missing_keys: 4,
        extra_keys: 5,
        locales: 2,
    };
    with_issues.stale_keys = StaleKeysStats {
        stale_keys: 5,
        locales: 2,
    };
    with_issues.extra_key_samples = vec!["old_a".to_string(), "old_b".to_string()];

    let clean = make_project_option(1, "AllClean");

    // 1. EnforceProtectedTerms: picker tags (count > 0 and count == 0), then step Cancel + Confirm.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open(
                ProjectActionKind::EnforceProtectedTerms,
                vec![with_issues.clone(), clean.clone()],
                None,
                None,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("project-action-project-1", cx);
        window.render_frame(cx);
        assert!(modal.read(cx).is_selecting_project());
        window.click("project-action-project-0", cx);
        window.render_frame(cx);
        window.click("enforce-protected-cancel-btn", cx);
        window.click("enforce-protected-confirm-btn", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::ConfirmEnforceProtectedTerms { project_ix: 0, .. }
    )));

    // 2. SyncMissingKeys: picker tags + add-and-delete (with "more"), add-only, delete-only.
    let mut add_only = make_project_option(2, "AddOnly");
    add_only.sync_keys = SyncKeysStats {
        missing_keys: 2,
        extra_keys: 0,
        locales: 1,
    };
    let mut delete_only = make_project_option(3, "DeleteOnly");
    delete_only.sync_keys = SyncKeysStats {
        missing_keys: 0,
        extra_keys: 2,
        locales: 1,
    };
    delete_only.extra_key_samples = vec!["stale_1".to_string(), "stale_2".to_string()];

    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open(
                ProjectActionKind::SyncMissingKeys,
                vec![with_issues.clone(), clean.clone()],
                None,
                None,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("project-action-project-0", cx);
        window.render_frame(cx);
        window.click("sync-keys-cancel-btn", cx);
        window.click("sync-keys-confirm-btn", cx);
        window.render_frame(cx);

        // Render add-only and delete-only variants.
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::SyncMissingKeys, add_only, window, cx);
        });
        window.render_frame(cx);
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::SyncMissingKeys, delete_only, window, cx);
        });
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::ConfirmSyncMissingKeys { project_ix: 0, .. }
    )));

    // 3. RemoveStaleKeys: picker tags + step Cancel + Confirm.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open(
                ProjectActionKind::RemoveStaleKeys,
                vec![with_issues.clone(), clean.clone()],
                None,
                None,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("project-action-project-0", cx);
        window.render_frame(cx);
        window.click("remove-stale-cancel-btn", cx);
        window.click("remove-stale-confirm-btn", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::ConfirmRemoveStaleKeys { project_ix: 0, .. }
    )));

    // 4. ManageDatabase: step Cancel + Confirm.
    vcx.update(|window, cx| {
        modal.update(cx, |m, cx| {
            m.open_for_project(ProjectActionKind::ManageDatabase, clean, window, cx);
        });
        window.render_frame(cx);
        window.click("manage-database-cancel-btn", cx);
        window.click("manage-database-confirm-btn", cx);
        window.render_frame(cx);
    });
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ProjectActionModalEvent::ConfirmManageDatabase { project_ix: 1, .. }
    )));
}

// ===========================================================================
// 5. Project Summary View
// ===========================================================================

fn build_rich_summary(root: &Path) -> ProjectStatusSummary {
    for loc in ["en", "fr", "de"] {
        if let Err(err) = std::fs::create_dir_all(root.join("locales").join(loc)) {
            panic!("create locale dir {loc}: {err}");
        }
    }
    let toml_path = root.join("polyglot.toml");
    let toml = r#"version = 1

[project]
name = "RichSummary"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "de"]
source_dir = "locales"
"#;
    if let Err(err) = std::fs::write(&toml_path, toml) {
        panic!("write polyglot.toml: {err}");
    }
    let en = "hello = Hello world\nhello = Hello duplicate\nbrand = Polyglot\nwelcome = Welcome aboard\n";
    let fr = "hello = Bonjour\nhello = Bonjour bis\nbrand = Polyglot\nwelcome = Welcome aboard\nlegacy = Ancien texte\n";
    let de = "hello = Hallo Welt\nbrand = Polyglot\n";
    for (loc, content) in [("en", en), ("fr", fr), ("de", de)] {
        if let Err(err) =
            std::fs::write(root.join("locales").join(loc).join("messages.mf2"), content)
        {
            panic!("write {loc}/messages.mf2: {err}");
        }
    }
    let cfg =
        PolyglotConfig::load(&toml_path).unwrap_or_else(|e| panic!("load summary config: {e}"));
    let catalog = load_catalog(root, &cfg).unwrap_or_else(|e| panic!("load summary catalog: {e}"));
    let mut protected = ProtectedTermMatcher::new();
    protected.insert("Polyglot", true);
    compute_project_status_with_protected(&catalog, &protected)
}

#[test]
fn summary_helpers_cover_compile_status_and_span_path_resolution() {
    let tmp = TempDirGuard::new("summary-helpers");
    let root = tmp.path();
    let rel_file = PathBuf::from("locales/en/ui.mf2");
    let abs_file = root.join(&rel_file);
    if let Some(parent) = abs_file.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        panic!("create parent dir: {err}");
    }
    if let Err(err) = std::fs::write(&abs_file, "hi = Hi\n") {
        panic!("write ui.mf2: {err}");
    }

    assert_eq!(
        resolve_span_path(
            root,
            &SpanInfo {
                file: None,
                line: None,
                column: None,
                byte_range: None,
            }
        ),
        None
    );
    assert_eq!(
        resolve_span_path(root, &sample_span(&abs_file, 1)),
        Some(abs_file.clone())
    );
    assert_eq!(
        resolve_span_path(root, &sample_span(&rel_file, 1)),
        Some(abs_file)
    );
    let missing_rel = PathBuf::from("locales/en/missing.mf2");
    assert_eq!(
        resolve_span_path(root, &sample_span(&missing_rel, 1)),
        Some(root.join(&missing_rel))
    );

    let slice_with = |status: CompileStatus| WorkspaceProjectSlice {
        project_ix: 0,
        project_name: "P".to_string(),
        project_root: root.to_path_buf(),
        source_format: SourceFormat::IcuV2,
        source_locale: "en".to_string(),
        target_count: 1,
        compile_status: status,
        summary: None,
    };
    assert_eq!(aggregate_compile_status(&[]), CompileStatus::NoProject);
    assert_eq!(
        aggregate_compile_status(&[slice_with(CompileStatus::UpToDate)]),
        CompileStatus::UpToDate
    );
    assert_eq!(
        aggregate_compile_status(&[slice_with(CompileStatus::NeedsSetup)]),
        CompileStatus::NeedsSetup
    );
    assert_eq!(
        aggregate_compile_status(&[slice_with(CompileStatus::Dirty)]),
        CompileStatus::Dirty
    );
    assert_eq!(
        aggregate_compile_status(&[slice_with(CompileStatus::Warnings(2))]),
        CompileStatus::Warnings(2)
    );
    assert_eq!(
        aggregate_compile_status(&[slice_with(CompileStatus::Errors(3))]),
        CompileStatus::Errors(3)
    );
    assert_eq!(
        aggregate_compile_status(&[
            slice_with(CompileStatus::Errors(1)),
            slice_with(CompileStatus::Compiling),
        ]),
        CompileStatus::Compiling
    );
}

#[gpui_kit::test]
fn project_summary_covers_loading_empty_filters_search_tiles_and_clicks(cx: &mut TestAppContext) {
    let tmp = TempDirGuard::new("summary-ui");
    let root = tmp.path().to_path_buf();

    let (handle, view, events) =
        open_view_window(cx, size(px(1280.), px(960.)), ProjectSummaryView::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Initial loading state before any summary is synced.
    vcx.update(|window, cx| {
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.sync_project(
                "EmptyApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                0,
                CompileStatus::Compiling,
                None,
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });

    // 2. Empty project summary (0 locales, 0 messages, Compiling status) -> OpenConfig buttons.
    let empty_summary = ProjectStatusSummary {
        source_locale: "en".to_string(),
        target_locales: Vec::new(),
        total_messages: 0,
        total_translated: 0,
        total_protected: 0,
        total_missing_keys: 0,
        total_untranslated: 0,
        total_stale: 0,
        total_duplicate_keys: 0,
        total_extra_keys: 0,
        locales: Vec::new(),
        items: Vec::new(),
        extra_items: Vec::new(),
        duplicates: Vec::new(),
        documents: Default::default(),
    };
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_project(
                "EmptyApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                0,
                CompileStatus::Compiling,
                Some(empty_summary),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("summary-config-btn", cx);
        window.click("summary-configure-locales-btn", cx);
        window.render_frame(cx);
    });
    assert_eq!(
        events
            .borrow()
            .iter()
            .filter(|e| matches!(e, ProjectSummaryEvent::OpenConfig))
            .count(),
        2
    );

    // 3. Rich summary with all statuses, protected glossary, duplicates and extras.
    let rich = build_rich_summary(&root);
    let mut header_bottom = px(0.);
    let mut filter_top = px(0.);
    let mut filter_bottom = px(0.);
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.set_has_protected_glossary(true);
            v.sync_project(
                "RichApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                2,
                CompileStatus::UpToDate,
                Some(rich.clone()),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        let cfg = window.find("summary-config-btn").bounds();
        let pill = window.find("filter-all").bounds();
        header_bottom = cfg.origin.y + cfg.size.height;
        filter_top = pill.origin.y;
        filter_bottom = pill.origin.y + pill.size.height;

        // Exercise every filter pill button.
        for pill_id in [
            "filter-issues",
            "filter-missing",
            "filter-untranslated",
            "filter-protected",
            "filter-duplicates",
            "filter-extra",
            "filter-translated",
            "filter-all",
        ] {
            window.click(pill_id, cx);
            window.render_frame(cx);
        }
    });

    // Click a stat tile (row directly below header) twice to toggle filter on and back to All.
    let stat_tile_pos = point(px(300.), header_bottom + px(40.));
    vcx.simulate_click(stat_tile_pos, Modifiers::default());
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.simulate_click(stat_tile_pos, Modifiers::default());
    vcx.update(|window, cx| window.render_frame(cx));

    // Initially no language filter is active so the clear link is hidden, and Languages is expanded.
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(view.read(cx).is_locales_expanded());
        assert!(window.try_find("summary-clear-locale-filter").is_none());
        // Collapse and re-expand the Languages section via its disclosure toggle.
        window.click("summary-locales-toggle", cx);
        window.render_frame(cx);
        assert!(!view.read(cx).is_locales_expanded());
        assert!(window.try_find(("summary-locale-row", 0usize)).is_none());
        window.click("summary-locales-toggle", cx);
        window.render_frame(cx);
        assert!(view.read(cx).is_locales_expanded());
    });

    // Click the first visible locale row ("fr") to select it, then Ctrl-click the third ("de")
    // or Shift-click to select multiple languages, then clear via `summary-clear-locale-filter`.
    let fr_pos = vcx.update(|window, _| {
        window
            .try_find(("summary-locale-row", 0usize))
            .map(|el| el.bounds().center())
    });
    let es_pos = vcx.update(|window, _| {
        window
            .try_find(("summary-locale-row", 1usize))
            .map(|el| el.bounds().center())
    });
    if let (Some(p0), Some(p1)) = (fr_pos, es_pos) {
        vcx.simulate_click(p0, Modifiers::default());
        vcx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_locale_filters().len(), 1);
            assert!(window.try_find("summary-clear-locale-filter").is_some());
        });

        // Ctrl-click adds a second language to the active filter.
        vcx.simulate_click(
            p1,
            Modifiers {
                control: true,
                ..Modifiers::default()
            },
        );
        vcx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_locale_filters().len(), 2);
        });

        // Shift-click from anchor selects the contiguous range.
        vcx.simulate_click(p0, Modifiers::default());
        vcx.update(|window, cx| window.render_frame(cx));
        vcx.simulate_click(
            p1,
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        vcx.update(|window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).active_locale_filters().len(), 2);
            window.click("summary-clear-locale-filter", cx);
            window.render_frame(cx);
            assert!(view.read(cx).active_locale_filters().is_empty());
            assert!(window.try_find("summary-clear-locale-filter").is_none());
        });
    }

    // Click the search input (just above filter pills), type a query, clear via button, then test no-match.
    let search_pos = point(px(200.), filter_top - px(24.));
    vcx.simulate_click(search_pos, Modifiers::default());
    vcx.simulate_input("hello");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        if window.try_find("summary-search-clear-btn").is_some() {
            window.click("summary-search-clear-btn", cx);
            window.render_frame(cx);
        }
    });

    // Type a non-matching query to render MessagesEmpty { no_source_messages: false }, then reset_filters: true.
    vcx.simulate_click(search_pos, Modifiers::default());
    vcx.simulate_input("zzzz-no-match");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        view.update(cx, |v, cx| {
            v.sync_project(
                "RichApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                2,
                CompileStatus::UpToDate,
                Some(rich.clone()),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });

    // Filter to Extra and click the extra row to emit JumpToSpan.
    vcx.update(|window, cx| {
        window.click("filter-extra", cx);
        window.render_frame(cx);
    });
    let first_list_row = point(px(120.), filter_bottom + px(56.));
    vcx.simulate_click(first_list_row, Modifiers::default());

    // Filter to Duplicates and click inside the duplicate row.
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("filter-duplicates", cx);
        window.render_frame(cx);
    });
    vcx.simulate_click(first_list_row, Modifiers::default());

    // Filter to Protected and click the message item row to emit JumpToSpan.
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("filter-protected", cx);
        window.render_frame(cx);
    });
    vcx.simulate_click(first_list_row, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, ProjectSummaryEvent::JumpToSpan { .. }))
    );
}

#[gpui_kit::test]
fn project_summary_covers_workspace_overview_and_empty_workspace(cx: &mut TestAppContext) {
    let tmp = TempDirGuard::new("summary-workspace");
    let ws_root = tmp.path().to_path_buf();
    let app_a = ws_root.join("app-a");
    let app_b = ws_root.join("app-b");

    let (handle, view, events) =
        open_view_window(cx, size(px(1280.), px(960.)), ProjectSummaryView::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let rich_a = build_rich_summary(&app_a);
    let mut rich_b = build_rich_summary(&app_b);
    rich_b.items.truncate(1);
    rich_b.total_messages = 1;

    let slices = vec![
        WorkspaceProjectSlice {
            project_ix: 0,
            project_name: "App Alpha".to_string(),
            project_root: app_a.clone(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            target_count: 2,
            compile_status: CompileStatus::UpToDate,
            summary: Some(rich_a),
        },
        WorkspaceProjectSlice {
            project_ix: 1,
            project_name: "App Beta".to_string(),
            project_root: app_b.clone(),
            source_format: SourceFormat::IcuV2,
            source_locale: "en".to_string(),
            target_count: 1,
            compile_status: CompileStatus::Warnings(1),
            summary: Some(rich_b),
        },
    ];

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_workspace(
                "My Workspace".to_string(),
                ws_root.clone(),
                slices,
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        window.click("summary-config-btn", cx);
        window.render_frame(cx);
    });
    assert!(
        events
            .borrow()
            .iter()
            .any(|e| matches!(e, ProjectSummaryEvent::OpenWorkspaceConfig))
    );

    vcx.update(|window, cx| {
        // Exercise filters in workspace mode.
        window.click("filter-issues", cx);
        window.render_frame(cx);
        window.click("filter-all", cx);
        window.render_frame(cx);

        // Sync empty workspace (0 slices -> SUMMARY_WORKSPACE_NO_MESSAGES).
        view.update(cx, |v, cx| {
            v.sync_workspace(
                "Empty Workspace".to_string(),
                ws_root.clone(),
                Vec::new(),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);

        // Sync unloaded workspace (slices present, summaries all None -> loading spinner).
        view.update(cx, |v, cx| {
            v.sync_workspace(
                "Loading Workspace".to_string(),
                ws_root.clone(),
                vec![WorkspaceProjectSlice {
                    project_ix: 0,
                    project_name: "Pending".to_string(),
                    project_root: app_a,
                    source_format: SourceFormat::IcuV2,
                    source_locale: "en".to_string(),
                    target_count: 0,
                    compile_status: CompileStatus::Compiling,
                    summary: None,
                }],
                false,
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });
}

#[gpui_kit::test]
fn project_summary_covers_locale_pruning_clean_accents_and_context_menu(cx: &mut TestAppContext) {
    let tmp = TempDirGuard::new("summary-ctx-menu");
    let root = tmp.path().to_path_buf();
    for loc in ["en", "fr", "de"] {
        if let Err(err) = std::fs::create_dir_all(root.join("locales").join(loc)) {
            panic!("create locale dir {loc}: {err}");
        }
    }
    let toml_path = root.join("polyglot.toml");
    let toml_all = r#"version = 1

[project]
name = "CleanApp"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "de"]
source_dir = "locales"
"#;
    if let Err(err) = std::fs::write(&toml_path, toml_all) {
        panic!("write polyglot.toml: {err}");
    }
    if let Err(err) = std::fs::write(root.join("locales/en/ui.mf2"), "hello = Hello\n") {
        panic!("write en/ui.mf2: {err}");
    }
    if let Err(err) = std::fs::write(root.join("locales/fr/ui.mf2"), "hello = Bonjour\n") {
        panic!("write fr/ui.mf2: {err}");
    }
    if let Err(err) = std::fs::write(root.join("locales/de/ui.mf2"), "hello = Hallo\n") {
        panic!("write de/ui.mf2: {err}");
    }
    let cfg = PolyglotConfig::load(&toml_path).unwrap_or_else(|e| panic!("load clean config: {e}"));
    let catalog = load_catalog(&root, &cfg).unwrap_or_else(|e| panic!("load clean catalog: {e}"));
    let clean_summary =
        compute_project_status_with_protected(&catalog, &ProtectedTermMatcher::new());

    let (handle, view, _events) =
        open_view_window(cx, size(px(1280.), px(960.)), ProjectSummaryView::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 100% translated clean summary (hits success bar_color and success coverage_accent).
    let mut filter_top = px(0.);
    let mut filter_bottom = px(0.);
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_project(
                "CleanApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                1,
                CompileStatus::UpToDate,
                Some(clean_summary.clone()),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        let pill = window.find("filter-all").bounds();
        filter_top = pill.origin.y;
        filter_bottom = pill.origin.y + pill.size.height;
    });

    // Click the first locale row ("fr") to activate locale_filter, then sync a summary without "fr"
    // with reset_filters = false to exercise locale_filter pruning.
    let locale_row_pos = point(px(120.), filter_top - px(80.));
    vcx.simulate_click(locale_row_pos, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let mut without_fr = clean_summary.clone();
        without_fr.locales.retain(|l| l.locale != "fr");
        without_fr.target_locales.retain(|l| l != "fr");
        view.update(cx, |v, cx| {
            v.sync_project(
                "CleanApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                1,
                CompileStatus::UpToDate,
                Some(without_fr),
                false,
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });

    // Right-click the message item row to open its context menu (exercises context_menu builder).
    let item_row_pos = point(px(120.), filter_bottom + px(60.));
    send_right_click(&mut vcx, item_row_pos);
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    send_key(&mut vcx, "escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
}

#[test]
fn scroll_position_memory_saves_restores_clamps_and_clears() {
    use gpui_kit::{ListAlignment, ListOffset, ListState};
    use polyglot_gui::scroll_memory::ScrollPositionMemory;

    let mut mem: ScrollPositionMemory<&str> = ScrollPositionMemory::default();
    assert_eq!(mem.active_key(), None);
    let list_state = ListState::new(30, ListAlignment::Top, px(200.));
    assert!(!mem.restore_active(&list_state));

    mem.switch_to("proj_a", &list_state);
    assert_eq!(mem.active_key(), Some(&"proj_a"));
    list_state.scroll_to(ListOffset {
        item_ix: 18,
        offset_in_item: px(4.),
    });

    // Switch to proj_b -> saves proj_a's offset (18).
    mem.switch_to("proj_b", &list_state);
    assert_eq!(mem.get(&"proj_a").map(|o| o.item_ix), Some(18));
    list_state.reset(10);
    assert!(!mem.restore_active(&list_state));
    list_state.scroll_to(ListOffset {
        item_ix: 6,
        offset_in_item: px(0.),
    });

    // Switch back to proj_a when list shrunk to 10 items -> clamps 18 down to 9.
    mem.switch_to("proj_a", &list_state);
    assert_eq!(mem.get(&"proj_b").map(|o| o.item_ix), Some(6));
    assert!(mem.restore_active(&list_state));
    assert_eq!(list_state.logical_scroll_top().item_ix, 9);

    // Empty list does not restore.
    list_state.reset(0);
    assert!(!mem.restore_active(&list_state));

    mem.remove(&"proj_b");
    assert_eq!(mem.get(&"proj_b"), None);
    mem.clear();
    assert_eq!(mem.active_key(), None);
    assert_eq!(mem.get(&"proj_a"), None);
}

#[gpui_kit::test]
fn project_summary_remembers_scroll_position_across_project_and_workspace_switches(
    cx: &mut TestAppContext,
) {
    use gpui_kit::ListOffset;

    let base = std::env::temp_dir().join(format!(
        "polyglot-scroll-mem-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let proj_a_root = base.join("proj-a");
    let ws_root = base.clone();

    // Build a summary with 40 messages so the virtualized list is tall enough to scroll.
    let mut summary_a = build_rich_summary(&proj_a_root);
    let template = summary_a.items[0].clone();
    for i in 0..40 {
        let mut entry = template.clone();
        entry.key = format!("row_key_{i:02}");
        summary_a.items.push(entry);
    }

    let (handle, view, _events) =
        open_view_window(cx, size(px(1280.), px(960.)), ProjectSummaryView::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_project(
                "ProjA".to_string(),
                proj_a_root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                1,
                CompileStatus::UpToDate,
                Some(summary_a.clone()),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        view.update(cx, |v, _cx| {
            v.scroll_to_offset(ListOffset {
                item_ix: 22,
                offset_in_item: px(0.),
            });
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).scroll_offset().item_ix, 22);
    });

    // Switch to Workspace overview, scroll to item 12.
    let slice = WorkspaceProjectSlice {
        project_ix: 0,
        project_name: "ProjA".to_string(),
        project_root: proj_a_root.clone(),
        source_format: SourceFormat::IcuV2,
        source_locale: "en".to_string(),
        target_count: 1,
        compile_status: CompileStatus::UpToDate,
        summary: Some(summary_a.clone()),
    };
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_workspace(
                "Suite".to_string(),
                ws_root.clone(),
                vec![slice.clone()],
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        view.update(cx, |v, _cx| {
            v.scroll_to_offset(ListOffset {
                item_ix: 12,
                offset_in_item: px(0.),
            });
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).scroll_offset().item_ix, 12);
    });

    // Navigate back to ProjA -> restores saved scroll offset (22).
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_project(
                "ProjA".to_string(),
                proj_a_root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                1,
                CompileStatus::UpToDate,
                Some(summary_a),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).scroll_offset().item_ix, 22);
    });

    // Navigate back to Workspace -> restores saved scroll offset (12).
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_workspace("Suite".to_string(), ws_root, vec![slice], true, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).scroll_offset().item_ix, 12);
    });
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui_kit::test]
fn project_summary_documents_tab_renders_filters_and_opens_documents(cx: &mut TestAppContext) {
    use polyglot_gui::project_summary::SummaryTab;
    use polyglot_lib::{
        DocumentItemState, DocumentItemStatus, LocaleDocumentStatusSummary, PlainTextFormat,
        ProjectDocumentsStatusSummary, TranslationOrigin,
    };

    let (handle, view, _events) =
        open_view_window(cx, size(px(1280.), px(960.)), ProjectSummaryView::new);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let root = std::env::temp_dir().join(format!(
        "polyglot-summary-docs-tab-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let summary_with_docs = ProjectStatusSummary {
        source_locale: "en".to_string(),
        target_locales: vec!["fr".to_string()],
        total_messages: 0,
        total_translated: 0,
        total_protected: 0,
        total_missing_keys: 0,
        total_untranslated: 0,
        total_stale: 0,
        total_duplicate_keys: 0,
        total_extra_keys: 0,
        locales: Vec::new(),
        items: Vec::new(),
        extra_items: Vec::new(),
        duplicates: Vec::new(),
        documents: ProjectDocumentsStatusSummary {
            source_locale: "en".to_string(),
            total_source_documents: 2,
            locales: vec![
                LocaleDocumentStatusSummary {
                    locale: "en".to_string(),
                    is_source: true,
                    total_source_documents: 2,
                    translated_count: 2,
                    ..LocaleDocumentStatusSummary::default()
                },
                LocaleDocumentStatusSummary {
                    locale: "fr".to_string(),
                    is_source: false,
                    total_source_documents: 2,
                    translated_count: 1,
                    stale_count: 1,
                    items: vec![
                        DocumentItemStatus {
                            rel_path: "prompts/system.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Translated,
                            updated_at: Some(1_700_000_000_000),
                            origin: Some(TranslationOrigin::Ai),
                        },
                        DocumentItemStatus {
                            rel_path: "prompts/quick.md".to_string(),
                            format: PlainTextFormat::Markdown,
                            state: DocumentItemState::Stale,
                            updated_at: Some(1_699_000_000_000),
                            origin: Some(TranslationOrigin::Human),
                        },
                    ],
                    ..LocaleDocumentStatusSummary::default()
                },
            ],
        },
    };

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_project(
                "DocApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                1,
                CompileStatus::UpToDate,
                Some(summary_with_docs.clone()),
                true,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_tab(), SummaryTab::Messages);
    });

    // Switch to Documents tab and render stats, locale bars, filters and document rows.
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.set_active_tab(SummaryTab::Documents, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_tab(), SummaryTab::Documents);
    });

    // Exercise stat tiles, filter pills and clicking a document row.
    for id in [
        "stat-doc-coverage",
        "stat-doc-untranslated",
        "doc-filter-issues",
        "doc-filter-all",
        "summary-doc-item",
    ] {
        if let Some(b) = vcx.debug_bounds(id) {
            vcx.simulate_click(b.center(), Modifiers::none());
            vcx.update(|window, cx| window.render_frame(cx));
        }
    }

    // Switching to a project with zero documents automatically resets tab back to Messages.
    let empty_summary = ProjectStatusSummary {
        source_locale: "en".to_string(),
        target_locales: Vec::new(),
        total_messages: 0,
        total_translated: 0,
        total_protected: 0,
        total_missing_keys: 0,
        total_untranslated: 0,
        total_stale: 0,
        total_duplicate_keys: 0,
        total_extra_keys: 0,
        locales: Vec::new(),
        items: Vec::new(),
        extra_items: Vec::new(),
        duplicates: Vec::new(),
        documents: ProjectDocumentsStatusSummary::default(),
    };
    vcx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.sync_project(
                "EmptyApp".to_string(),
                root.clone(),
                SourceFormat::IcuV2,
                "en".to_string(),
                0,
                CompileStatus::UpToDate,
                Some(empty_summary),
                false,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert_eq!(view.read(cx).active_tab(), SummaryTab::Messages);
    });

    let _ = std::fs::remove_dir_all(&root);
}

#[gpui_kit::test]
fn message_status_badges_match_between_summary_and_message_editor(cx: &mut TestAppContext) {
    use polyglot_gui::{MessageStatusBadge, status_badge_style, summary_locale_badge_style};
    use polyglot_lib::{LocaleItemState, PreviewLocaleStatus, SpanInfo};

    cx.update(polyglot_gui::init_gui_kit);
    cx.update(|cx| {
        let span = SpanInfo::default();
        let pairs = [
            (
                LocaleItemState::Translated {
                    hash: 1,
                    span: span.clone(),
                    identical: false,
                },
                PreviewLocaleStatus::Translated,
                "Translated",
            ),
            (
                LocaleItemState::Protected {
                    hash: 2,
                    span: span.clone(),
                },
                PreviewLocaleStatus::Protected,
                "Protected",
            ),
            (
                LocaleItemState::Stale {
                    hash: 3,
                    span: span.clone(),
                },
                PreviewLocaleStatus::Stale,
                "Needs update",
            ),
            (
                LocaleItemState::Untranslated { hash: 4, span },
                PreviewLocaleStatus::Untranslated,
                "Untranslated",
            ),
            (
                LocaleItemState::Missing,
                PreviewLocaleStatus::Missing,
                "Missing",
            ),
        ];

        for (summary_state, preview_status, expected_editor_label) in pairs {
            let from_summary = MessageStatusBadge::from(&summary_state);
            let from_preview = MessageStatusBadge::from(preview_status);
            assert_eq!(from_summary, from_preview);

            let (editor_label, editor_color) = status_badge_style(from_preview, cx);
            let (summary_label, summary_color) = summary_locale_badge_style(from_summary, "fr", cx);
            assert_eq!(editor_label, expected_editor_label);
            assert_eq!(editor_color, summary_color);
            assert!(summary_label.contains("fr"));
        }

        let (source_label, _) = status_badge_style(MessageStatusBadge::Source, cx);
        assert_eq!(source_label, "Source");
    });
}
