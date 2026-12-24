//! Polyglot command_palette.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, point, px, size};
use polyglot_gui::command_palette::{COMMAND_PALETTE_SHORTCUT, mock_commands};
use polyglot_gui::project_action_modal::ProjectActionKind;

#[gpui_kit::test]
fn command_palette_opens_centered_filters_navigates_and_dismisses(cx: &mut TestAppContext) {
    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, Vec::new());

    // 1. Sidebar footer & launch tip are visible on launch; command palette starts closed.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(
            window.try_find("sidebar-command-palette-hint").is_none(),
            "permanent sidebar command palette hint should be removed"
        );
        let footer = window.find("sidebar-upgrade-pro");
        assert!(footer.visible(), "sidebar upgrade footer should be visible");
        assert!(footer.bounds().size.width > px(0.));
        assert!(footer.bounds().size.height > px(0.));
        let tip = window.find("launch-tip");
        assert!(tip.visible(), "launch screen tip should be visible");
        assert!(!studio.read(cx).is_command_palette_open());
    })
    .expect("initial render frame should succeed");

    // 2. Pressing Cmd+P / Ctrl+P (secondary-p) opens the centered modal command palette.
    cx.simulate_keystrokes(handle.into(), COMMAND_PALETTE_SHORTCUT);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(studio.read(cx).is_command_palette_open());
        let panel = window.find("command-palette-panel");
        assert!(panel.visible(), "command palette panel should be visible");

        let bounds = panel.bounds();
        let panel_center_x = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
        let panel_center_y = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
        assert!(
            (panel_center_x - 640.0).abs() < 4.0,
            "panel should be horizontally centered (got center_x={panel_center_x})"
        );
        assert!(
            (panel_center_y - 400.0).abs() < 4.0,
            "panel should be vertically centered (got center_y={panel_center_y})"
        );

        assert_eq!(
            studio.read(cx).command_palette_filtered_count(cx),
            mock_commands().len()
        );
    })
    .expect("open command palette frame should succeed");

    // 3. Arrow Down + Return selects the second command ("new-glossary") and closes the palette.
    cx.simulate_keystrokes(handle.into(), "down enter");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(
            !studio.read(cx).is_command_palette_open(),
            "pressing Enter should close the command palette"
        );
        assert_eq!(
            studio.read(cx).last_selected_command_id(cx),
            Some("new-glossary")
        );
    })
    .expect("select command frame should succeed");

    // 4. Re-open, type a filter query matching the AI Assistant "Translate" command, verify it is
    //    visible but disabled (cannot be activated when no AI keys/model are configured), then
    //    press Escape to close immediately.
    cx.simulate_keystrokes(handle.into(), COMMAND_PALETTE_SHORTCUT);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_command_palette_open());
    })
    .expect("re-open command palette frame should succeed");

    cx.simulate_input(handle.into(), "translation");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        assert_eq!(studio.read(cx).command_palette_filtered_count(cx), 1);
        assert!(
            window
                .find("command-palette-item-update-translations")
                .visible()
        );
    })
    .expect("filtered command palette frame should succeed");

    // Pressing Enter while the only matching command is a disabled AI Assistant item must not
    // activate it or close the palette.
    cx.simulate_keystrokes(handle.into(), "enter");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            studio.read(cx).is_command_palette_open(),
            "disabled AI Assistant item must not activate on Enter"
        );
        assert_eq!(
            studio.read(cx).last_selected_command_id(cx),
            Some("new-glossary")
        );
    })
    .expect("disabled AI command frame should succeed");

    // Escape closes the modal immediately even when filter text is present.
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(
            !studio.read(cx).is_command_palette_open(),
            "pressing Escape should close the command palette even with non-empty filter"
        );
    })
    .expect("escape close frame should succeed");

    // 5. Re-open and click the modal backdrop outside the centered panel to dismiss.
    cx.simulate_keystrokes(handle.into(), COMMAND_PALETTE_SHORTCUT);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_command_palette_open());
    })
    .expect("re-open before backdrop click should succeed");

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.simulate_click(point(px(20.), px(20.)), Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_command_palette_open(),
            "clicking on the modal background should dismiss the command palette"
        );
    });

    // 6. Executing View commands from the palette toggles diagnostics and AI assistant panels.
    let initial_diagnostics = vcx.read(|cx| studio.read(cx).is_diagnostics_visible());
    let initial_ai = vcx.read(|cx| studio.read(cx).is_ai_chat_visible());

    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("diagnostics");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_command_palette_open());
        assert_eq!(
            studio.read(cx).is_diagnostics_visible(),
            !initial_diagnostics,
            "selecting Toggle diagnostics panel should toggle diagnostics visibility"
        );
    });

    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("ai assistant");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_command_palette_open());
        assert_eq!(
            studio.read(cx).is_ai_chat_visible(),
            !initial_ai,
            "selecting Toggle AI assistant should toggle AI chat panel visibility"
        );
    });

    // 7. Selecting New source file with no open projects shows the centered empty-state modal.
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("new source file");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        let panel = window.find("project-action-panel");
        assert!(panel.visible());
        assert!(window.find("project-action-empty").visible());

        let bounds = panel.bounds();
        let center_x = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
        let center_y = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
        assert!((center_x - 640.0).abs() < 4.0);
        assert!((center_y - 400.0).abs() < 4.0);
    });

    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });
}

struct TempTestDir(std::path::PathBuf);

impl TempTestDir {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "polyglot-gui-{name}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[gpui_kit::test]
fn project_action_modals_select_project_then_create_file_and_add_target(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("project-action-modals");
    let config_path = dir.path().join("polyglot.toml");
    let src_dir = dir.path().join("locales").join("en");
    std::fs::create_dir_all(&src_dir).expect("create locales/en");
    std::fs::write(src_dir.join("ui.mf2"), "hello = Hello\n").expect("write ui.mf2");
    std::fs::write(
        &config_path,
        r#"
version = 1

[project]
name = "demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en"]
source_dir = "locales"
strict = false
"#,
    )
    .expect("write polyglot.toml");

    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, vec![config_path.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 1);
    });

    // 1. Open Add Target via Command Palette -> Step 1 select project -> Step 2 add CSV target.
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("add target");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        assert!(window.find("project-action-project-0").visible());
    });

    // Press Enter to pick project 0 and enter the Add Target step.
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        assert!(window.find("project-action-add-target-body").visible());
    });

    vcx.simulate_input("csv");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    let updated_toml = std::fs::read_to_string(&config_path).expect("read polyglot.toml");
    assert!(
        updated_toml.contains("format = \"csv\""),
        "polyglot.toml should contain added csv target:\n{updated_toml}"
    );

    // 2. Open New Source File via Command Palette -> Step 1 select project -> Step 2 create file.
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("new source file");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
    });

    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        assert!(window.find("project-action-new-file-body").visible());
    });

    vcx.simulate_input("errors");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    assert!(
        src_dir.join("errors.mf2").exists(),
        "errors.mf2 should be created in locales/en"
    );

    // 3. Open Add Language via Command Palette -> Step 1 select project -> Step 2 add French ("fr").
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("add language");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
    });

    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        assert!(window.find("project-action-add-language-body").visible());
    });

    vcx.simulate_input("french");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    let updated_toml = std::fs::read_to_string(&config_path).expect("read polyglot.toml");
    assert!(
        updated_toml.contains("\"fr\""),
        "polyglot.toml should contain added French locale:\n{updated_toml}"
    );

    // 4. Context-menu direct open skips Step 1 (project picker) for both Add Language & Add Target.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_project_action_modal_for_project(ProjectActionKind::AddLanguage, 0, window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        assert!(window.find("project-action-add-language-body").visible());
    });

    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_project_action_modal_for_project(ProjectActionKind::AddTarget, 0, window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        assert!(window.find("project-action-add-target-body").visible());
    });
}

struct TempPreviewProject(std::path::PathBuf);

impl TempPreviewProject {
    fn create() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "polyglot-preview-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(root.join("locales/en")).expect("create en dir");
        std::fs::create_dir_all(root.join("locales/fr")).expect("create fr dir");
        std::fs::create_dir_all(root.join("locales/de")).expect("create de dir");

        std::fs::write(
            root.join("polyglot.toml"),
            r#"version = 1

[project]
name = "PreviewDemo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "de"]
source_dir = "locales"
"#,
        )
        .expect("write polyglot.toml");

        std::fs::write(
            root.join("locales/en/ui.mf2"),
            r#"
greeting = Hello, {$name}!
items-count =
    .input {$count :number}
    .match $count
    one {{{$count :number} item for {$name}}}
    *   {{{$count :number} items for {$name}}}
"#,
        )
        .expect("write en/ui.mf2");

        std::fs::write(
            root.join("locales/fr/ui.mf2"),
            r#"
greeting = Bonjour, {$name} !
items-count =
    .input {$count :number}
    .match $count
    one {{{$count :number} élément pour {$name}}}
    *   {{{$count :number} éléments pour {$name}}}
"#,
        )
        .expect("write fr/ui.mf2");

        std::fs::write(
            root.join("locales/de/ui.mf2"),
            r#"
greeting = Hallo, {$name}!
"#,
        )
        .expect("write de/ui.mf2");

        Self(root)
    }
}

impl Drop for TempPreviewProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[gpui_kit::test]
fn message_editor_panel_renders_defaults_toggles_schema_and_dismisses(cx: &mut TestAppContext) {
    let project = TempPreviewProject::create();
    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, vec![project.0.clone()]);

    // 1. Open message preview modal for `items-count`.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_message_editor(None, "items-count", window, cx);
        });
        window.render_frame(cx);

        assert!(studio.read(cx).is_message_editor_panel_open());
        assert!(
            window.find("message-preview-panel").visible(),
            "message preview panel should be visible"
        );

        // Schema form must be collapsed (hidden) by default, while the toggle header is visible.
        let modal = studio.read(cx).message_editor_panel();
        assert!(
            !modal.read(cx).is_schema_expanded(),
            "schema form should be collapsed by default"
        );
        assert!(
            window.find("message-preview-schema-toggle").visible(),
            "schema toggle header should be visible when collapsed"
        );
        // Virtualized locale rows must render with non-zero height inside the modal list.
        let list_bounds = window.find("message-preview-locale-list").bounds();
        assert!(
            list_bounds.size.height > px(0.),
            "locale list container must have definite non-zero height"
        );
        let row0_bounds = window.find(("message-preview-locale-row", 0usize)).bounds();
        let row1_bounds = window.find(("message-preview-locale-row", 1usize)).bounds();
        assert!(
            row0_bounds.size.height > px(0.) && row1_bounds.size.height > px(0.),
            "rendered locale preview rows must have non-zero height"
        );

        // Sensible defaults should be applied immediately across all locales.
        let previews = modal.read(cx).rendered_previews();
        assert_eq!(previews.len(), 3);
        assert_eq!(
            previews[0],
            (
                "en".to_string(),
                polyglot_lib::PreviewLocaleStatus::Source,
                Some("3 items for Alex".to_string())
            )
        );
        assert_eq!(
            previews[1],
            (
                "fr".to_string(),
                polyglot_lib::PreviewLocaleStatus::Translated,
                Some("3 éléments pour Alex".to_string())
            )
        );
        assert_eq!(
            previews[2],
            (
                "de".to_string(),
                polyglot_lib::PreviewLocaleStatus::Missing,
                None
            )
        );
    })
    .expect("open message preview modal frame should succeed");

    // 2. Expand the collapsible schema form and experiment with variable values.
    cx.update_window(handle.into(), |_, window, cx| {
        let modal = studio.read(cx).message_editor_panel();
        modal.update(cx, |m, cx| {
            m.toggle_schema(cx);
        });
        window.render_frame(cx);

        assert!(modal.read(cx).is_schema_expanded());
        assert!(
            window.find("message-preview-schema-body").visible(),
            "schema body should be visible after expanding"
        );

        modal.update(cx, |m, cx| {
            m.set_variable_value("count", "1".to_string(), window, cx);
            m.set_variable_value("name", "Sam".to_string(), window, cx);
        });
        window.render_frame(cx);

        let previews = modal.read(cx).rendered_previews();
        assert_eq!(previews[0].2.as_deref(), Some("1 item for Sam"));
        assert_eq!(previews[1].2.as_deref(), Some("1 élément pour Sam"));
        assert_eq!(previews[2].2, None);

        // Reset defaults brings back sensible defaults.
        modal.update(cx, |m, cx| {
            m.reset_defaults(window, cx);
        });
        window.render_frame(cx);
        let reset_previews = modal.read(cx).rendered_previews();
        assert_eq!(reset_previews[0].2.as_deref(), Some("3 items for Alex"));

        // 2b. Click-to-edit a target locale row (value-only).
        modal.update(cx, |m, cx| {
            m.start_editing_locale("de", window, cx);
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), Some("de"));
        modal.update(cx, |m, cx| {
            m.set_editing_value("Hallo {$name} ({$role})".to_string(), window, cx);
        });
    })
    .expect("schema toggle and inline edit start frame should succeed");

    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert!(
            modal.read(cx).variable_values().contains_key("role"),
            "adding a new variable in an edited message should immediately update variables"
        );
        modal.update(cx, |m, cx| {
            m.set_editing_value("Hallo {$name}".to_string(), window, cx);
        });
    })
    .expect("inline variable add frame should succeed");

    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert!(
            !modal.read(cx).variable_values().contains_key("role"),
            "removing a variable from an edited message should remove it from variables"
        );
        assert!(modal.read(cx).has_unsaved_changes());
        modal.update(cx, |m, cx| {
            m.save_editing(window, cx);
        });
        window.render_frame(cx);
        assert_eq!(modal.read(cx).editing_locale(), None);
        assert!(!modal.read(cx).has_unsaved_changes());
        let updated_previews = modal.read(cx).rendered_previews();
        assert_eq!(updated_previews[2].2.as_deref(), Some("Hallo Alex"));
    })
    .expect("inline variable remove and save frame should succeed");

    // 3. Pressing Escape dismisses the modal.
    cx.simulate_keystrokes(handle.into(), "escape");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_message_editor_panel_open(),
            "pressing Escape should close the message preview modal"
        );
    })
    .expect("escape close frame should succeed");

    // 4. Re-open on first message (`greeting`) -> Next message advances to `items-count`
    //    (auto-saving unsaved edits) where Next message becomes disabled; unsaved edits on close
    //    trigger the confirmation dialog instead of closing silently.
    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_message_editor(None, "greeting", window, cx);
        });
        window.render_frame(cx);

        assert!(studio.read(cx).is_message_editor_panel_open());
        let modal = studio.read(cx).message_editor_panel();
        assert!(
            !modal.read(cx).is_schema_expanded(),
            "re-opening should reset schema form to collapsed"
        );
        assert!(
            !modal.read(cx).has_prev_message(),
            "first message should not show Previous button"
        );
        assert!(
            modal.read(cx).has_next_message(),
            "greeting should have a following message (items-count)"
        );
        modal.update(cx, |m, cx| {
            m.start_editing_locale("de", window, cx);
            m.set_editing_value("Hallo, {$name}!".to_string(), window, cx);
            m.request_next_message(window, cx);
        });
    })
    .expect("next message frame should succeed");

    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert_eq!(modal.read(cx).current_key(), Some("items-count"));
        assert!(
            modal.read(cx).has_prev_message(),
            "second message should show Previous button"
        );
        assert!(
            !modal.read(cx).has_next_message(),
            "last message in project should disable Next"
        );
        // Move back via Previous -> returns to greeting, then advance again to items-count.
        modal.update(cx, |m, cx| {
            m.request_prev_message(window, cx);
        });
    })
    .expect("prev message frame should succeed");

    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert_eq!(modal.read(cx).current_key(), Some("greeting"));
        assert!(!modal.read(cx).has_prev_message());
        modal.update(cx, |m, cx| {
            m.request_next_message(window, cx);
        });
    })
    .expect("re-advance to items-count frame should succeed");

    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert_eq!(modal.read(cx).current_key(), Some("items-count"));
        // Introduce unsaved changes and attempt to close -> dialog keeps panel open.
        modal.update(cx, |m, cx| {
            m.start_editing_locale("de", window, cx);
            m.set_editing_value("Unsaved draft".to_string(), window, cx);
            m.close(cx);
        });
    })
    .expect("unsaved close guard frame should succeed");

    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            studio.read(cx).is_message_editor_panel_open(),
            "closing with unsaved edits should open confirmation dialog and keep panel open"
        );
        // Discard unsaved edits and close cleanly.
        let modal = studio.read(cx).message_editor_panel();
        modal.update(cx, |m, cx| {
            m.discard_unsaved_changes(cx);
            m.close(cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_message_editor_panel_open(),
            "closing after discarding unsaved edits should dismiss the panel"
        );
    });

    // 5. Summary filter integration: empty filter shows empty-filter notice, and switching to a
    //    filter that excludes the currently open message auto-saves unsaved edits and closes.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_active_project_summary(window, cx);
            s.open_message_editor(None, "greeting", window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_message_editor_panel_open());

        // Set a filter with zero matches (Untranslated) -> empty-filter notice shown.
        let summary = studio.read(cx).project_summary();
        summary.update(cx, |view, cx| {
            view.set_message_filter(
                polyglot_gui::project_summary::SummaryFilter::Untranslated,
                cx,
            );
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert!(
            modal.read(cx).is_empty_filter_notice(),
            "empty active filter should display the adjust-filters notice in the message editor"
        );
        assert!(!modal.read(cx).has_prev_message());
        assert!(!modal.read(cx).has_next_message());

        // Clear filter -> restores first matching message; then make an unsaved edit on
        // `greeting` and filter to `Missing` (which excludes `greeting` after `de` was saved)
        // or `Translated` -> if excluded, editor auto-saves and closes.
        let summary = studio.read(cx).project_summary();
        summary.update(cx, |view, cx| {
            view.set_message_filter(polyglot_gui::project_summary::SummaryFilter::All, cx);
            view.set_locale_filter(Some("fr".to_string()), cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        assert!(!modal.read(cx).is_empty_filter_notice());
        assert!(studio.read(cx).is_message_editor_panel_open());
        // With locale filter "fr", only source ("en") and "fr" should be visible in the editor.
        let visible_locales: Vec<String> = modal
            .read(cx)
            .rendered_previews()
            .into_iter()
            .map(|(loc, _, _)| loc)
            .collect();
        assert_eq!(visible_locales, vec!["en", "fr"]);

        // Clearing the locale filter restores all locales ("en", "fr", "de").
        let summary = studio.read(cx).project_summary();
        summary.update(cx, |view, cx| {
            view.set_locale_filter(None, cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let modal = studio.read(cx).message_editor_panel();
        let all_locales: Vec<String> = modal
            .read(cx)
            .rendered_previews()
            .into_iter()
            .map(|(loc, _, _)| loc)
            .collect();
        assert_eq!(all_locales, vec!["en", "fr", "de"]);

        // Make an unsaved edit on `greeting`, then apply a filter ("items-count") that excludes
        // `greeting` -> panel stays open, auto-saves the edit and focuses the first matching key.
        modal.update(cx, |m, cx| {
            m.start_editing_locale("fr", window, cx);
            m.set_editing_value("Salut, {$name}!".to_string(), window, cx);
        });
        assert!(modal.read(cx).has_unsaved_changes());
        let summary = studio.read(cx).project_summary();
        summary.update(cx, |view, cx| {
            view.set_search_query("items-count".to_string(), window, cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            studio.read(cx).is_message_editor_panel_open(),
            "filtering out the currently edited message should keep the editor panel open"
        );
        let panel = studio.read(cx).message_editor_panel();
        assert_eq!(
            panel.read(cx).current_key(),
            Some("items-count"),
            "editor should focus the first message matching the new active filter"
        );
        assert!(!panel.read(cx).has_unsaved_changes());
        assert!(!panel.read(cx).has_prev_message());
        assert!(!panel.read(cx).has_next_message());

        // 6. Toggle auto_translate_message_editor setting, exercise UndoTranslation (both
        //    restoring an existing value and removing a previously missing target) and
        //    CancelTranslation end-to-end through StudioView.
        studio.update(cx, |s, cx| {
            s.set_auto_translate_message_editor(true, cx);
            s.set_auto_translate_message_editor(false, cx);
        });
        panel.update(cx, |p, cx| {
            p.set_undo_ai_translation(
                Some(polyglot_gui::message_editor_panel::UndoAiTranslation {
                    project_ix: None,
                    key: "items-count".to_string(),
                    previous_targets: vec![
                        ("fr".to_string(), Some("1 élément pour {$name}".to_string())),
                        ("de".to_string(), None),
                    ],
                }),
                cx,
            );
            p.request_undo_translation(cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(!panel.read(cx).is_translating_current());
        assert!(!panel.read(cx).can_undo_ai_translation());
        panel.update(cx, |p, cx| {
            p.request_cancel_translation(cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(!panel.read(cx).is_translating_current());
    });
}

#[gpui_kit::test]
fn auto_translate_setting_controls_ai_panel_visibility_on_add_language(cx: &mut TestAppContext) {
    let project = TempPreviewProject::create();
    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, vec![project.0.clone()]);

    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Default setting is enabled; hide AI chat, add Spanish -> AI chat is shown automatically.
    vcx.update(|window, cx| {
        assert!(
            studio.read(cx).auto_translate_new_language(),
            "auto_translate_new_language should be enabled by default"
        );
        studio.update(cx, |s, cx| {
            s.set_ai_chat_visible(false, cx);
            s.open_project_action_modal_for_project(ProjectActionKind::AddLanguage, 0, window, cx);
        });
        window.render_frame(cx);
        assert!(!studio.read(cx).is_ai_chat_visible());
    });

    vcx.simulate_input("spanish");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            studio.read(cx).is_ai_chat_visible(),
            "adding a language with auto-translate enabled must show the AI assistant panel"
        );
    });
    assert!(
        project.0.join("locales/es/ui.mf2").exists(),
        "seeded target locale file should exist"
    );

    // 2. Disable auto-translate, hide AI chat, add Italian -> AI chat stays hidden, files still copied.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_auto_translate_new_language(false, cx);
            s.set_ai_chat_visible(false, cx);
            s.open_project_action_modal_for_project(ProjectActionKind::AddLanguage, 0, window, cx);
        });
        window.render_frame(cx);
        assert!(!studio.read(cx).is_ai_chat_visible());
    });

    vcx.simulate_input("italian");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_ai_chat_visible(),
            "adding a language with auto-translate disabled should keep AI assistant hidden"
        );
    });
    assert!(
        project.0.join("locales/it/ui.mf2").exists(),
        "seeded target locale file should still be created when auto-translate is disabled"
    );
}

#[gpui_kit::test]
fn focused_button_in_dialog_activates_on_enter_key(cx: &mut TestAppContext) {
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use gpui_kit::component::h_flex;
    use gpui_kit::{KeyDownEvent, KeyUpEvent, Keystroke, ParentElement as _, Styled as _};
    use std::cell::Cell;
    use std::rc::Rc;

    let win_size = size(px(1280.), px(800.));
    let (handle, _studio) = common::open_studio_window(cx, win_size, Vec::new());

    let cancel_clicks = Rc::new(Cell::new(0usize));
    let confirm_clicks = Rc::new(Cell::new(0usize));
    let confirm_focus = cx.update(|cx| cx.focus_handle());

    let cancel_clicks_c = cancel_clicks.clone();
    let confirm_clicks_c = confirm_clicks.clone();
    let confirm_focus_c = confirm_focus.clone();

    cx.update_window(handle.into(), |_, window, cx| {
        window.open_dialog(cx, move |dialog, _window, _cx| {
            let cancel_clicks = cancel_clicks_c.clone();
            let confirm_clicks = confirm_clicks_c.clone();
            let confirm_focus = confirm_focus_c.clone();
            dialog.title("Keyboard Activation Test").footer(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("test-dialog-cancel-btn")
                            .accessibility_id("test.dialog.cancel")
                            .label("Cancel")
                            .on_click(move |_, window, cx| {
                                cancel_clicks.set(cancel_clicks.get() + 1);
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("test-dialog-confirm-btn")
                            .accessibility_id("test.dialog.confirm")
                            .track_focus(&confirm_focus)
                            .primary()
                            .label("Confirm Action")
                            .on_click(move |_, window, cx| {
                                confirm_clicks.set(confirm_clicks.get() + 1);
                                window.close_dialog(cx);
                            }),
                    ),
            )
        });
        window.render_frame(cx);
        confirm_focus.focus(window, cx);
        window.render_frame(cx);
    })
    .expect("open dialog and focus button should succeed");

    // Pressing Return on the focused Confirm button must execute its on_click handler
    // (not be swallowed by Dialog's default Confirm action).
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, _| {
        assert!(
            confirm_focus.is_focused(window),
            "confirm button should hold focus before pressing Return"
        );
    });
    let enter = Keystroke::parse("enter").expect("parse enter keystroke");
    vcx.simulate_event(KeyDownEvent {
        keystroke: enter.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    vcx.simulate_event(KeyUpEvent { keystroke: enter });
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            confirm_clicks.get(),
            1,
            "pressing Return on a focused dialog button must invoke its on_click handler"
        );
        assert_eq!(cancel_clicks.get(), 0);
        assert!(
            !window.has_active_dialog(cx),
            "dialog should close after button action runs"
        );
    });

    // Also verify Escape still dismisses a dialog cleanly.
    vcx.update(|window, cx| {
        window.open_dialog(cx, |dialog, _window, _cx| dialog.title("Escape Test"));
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
    });

    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "pressing Escape must still dismiss dialogs"
        );
    });
}

#[gpui_kit::test]
fn import_wizard_scans_mixed_fixture_and_creates_open_project(cx: &mut TestAppContext) {
    let fixture_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/codec/mixed")
        .canonicalize()
        .expect("fixtures/codec/mixed must exist");

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dest_root = std::env::temp_dir().join(format!(
        "polyglot-gui-import-test-{}-{nanos}",
        std::process::id()
    ));
    let _cleanup = TempPreviewProject(dest_root.clone());

    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, Vec::new());

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_import_wizard(window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_import_wizard_open());
        assert!(window.find("import-wizard-step-folder").visible());

        let wizard = studio.read(cx).import_wizard();
        wizard.update(cx, |w, cx| {
            w.load_source_folder(&fixture_dir, window, cx);
        });
        window.render_frame(cx);

        assert!(window.find("import-wizard-step-review").visible());
        assert_eq!(wizard.read(cx).discovered_file_count(), 8);
        assert_eq!(wizard.read(cx).selected_file_count(), 8);
        assert_eq!(wizard.read(cx).selected_source_locale(), Some("en"));
        assert!(
            wizard.read(cx).project_name(cx).is_empty(),
            "project name must NOT be prefilled from source folder"
        );

        wizard.update(cx, |w, cx| {
            w.set_dest_folder(dest_root.clone(), cx);
            // Importing with an empty project name must be a no-op.
            w.execute_import(cx);
        });
        assert!(
            !dest_root.join("polyglot.toml").exists(),
            "import must not write directly into parent destination folder"
        );

        wizard.update(cx, |w, cx| {
            w.set_project_name("imported-project", window, cx);
            assert_eq!(
                w.resolved_project_dir(cx),
                Some(dest_root.join("imported-project"))
            );
            w.execute_import(cx);
        });
    })
    .expect("import wizard execution should succeed");

    // Flush emitted `ImportCompleted` event and verify wizard closed & project opened.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_import_wizard_open(),
            "wizard should close after import completes"
        );
        assert_eq!(
            studio.read(cx).open_project_count(),
            1,
            "newly imported project should open in PolyglotStudio"
        );
    })
    .expect("post-import frame should succeed");

    let project_dir = dest_root.join("imported-project");
    assert!(
        !dest_root.join("polyglot.toml").exists(),
        "parent destination folder must not receive polyglot.toml directly"
    );
    assert!(project_dir.join("polyglot.toml").exists());
    assert!(project_dir.join("locales/en/strings.mf2").exists());
    assert!(project_dir.join("locales/fr/strings.mf2").exists());
    assert!(project_dir.join("locales/en/localizable.mf2").exists());
    assert!(project_dir.join("locales/en/app.mf2").exists());
    assert!(project_dir.join("locales/en/messages.mf2").exists());
    let strings_en = std::fs::read_to_string(project_dir.join("locales/en/strings.mf2"))
        .expect("read strings.mf2");
    assert!(strings_en.contains("# Greeting shown on the Android home screen"));
}

#[gpui_kit::test]
fn import_wizard_resolves_duplicate_key_conflicts_interactively(cx: &mut TestAppContext) {
    let fixture_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/codec/conflicts")
        .canonicalize()
        .expect("fixtures/codec/conflicts must exist");

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dest_root = std::env::temp_dir().join(format!(
        "polyglot-gui-conflicts-test-{}-{nanos}",
        std::process::id()
    ));
    let _cleanup = TempPreviewProject(dest_root.clone());

    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, Vec::new());

    cx.update_window(handle.into(), |_, window, cx| {
        studio.update(cx, |s, cx| {
            s.open_import_wizard(window, cx);
        });
        window.render_frame(cx);

        let wizard = studio.read(cx).import_wizard();
        wizard.update(cx, |w, cx| {
            w.load_source_folder(&fixture_dir, window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("import-wizard-step-review").visible());
        assert_eq!(wizard.read(cx).discovered_file_count(), 6);

        // Advancing from Review detects duplicates and opens the conflict resolver step.
        wizard.update(cx, |w, cx| {
            w.advance_from_review(cx);
        });
        window.render_frame(cx);
        assert!(
            window.find("import-wizard-step-duplicates").visible(),
            "conflict resolver step should appear when duplicates exist"
        );
        assert_eq!(wizard.read(cx).duplicate_count(), 3);
        assert_eq!(wizard.read(cx).conflicting_duplicate_count(), 2);

        // Choose per-key overrides: keep iOS ("Done") for `cta-save`, prefix `welcome`, dedup `common-cancel`.
        wizard.update(cx, |w, cx| {
            w.set_key_resolution(
                "cta-save".to_string(),
                polyglot_lib::KeyConflictResolution::KeepStem("localizable".to_string()),
                cx,
            );
            w.set_key_resolution(
                "welcome".to_string(),
                polyglot_lib::KeyConflictResolution::PrefixWithStem,
                cx,
            );
            w.set_dest_folder(dest_root.clone(), cx);
            w.set_project_name("resolved-conflicts", window, cx);
            w.execute_import(cx);
        });
    })
    .expect("conflict resolution import should succeed");

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_import_wizard_open());
        assert_eq!(studio.read(cx).open_project_count(), 1);
    })
    .expect("post-import frame should succeed");

    let project_dir = dest_root.join("resolved-conflicts");
    let cfg_path = project_dir.join("polyglot.toml");
    assert!(cfg_path.exists());
    let (_, _, report) =
        polyglot_lib::compile_project(&cfg_path, None).expect("compile resolved project");
    assert_eq!(
        report.error_count(),
        0,
        "resolved project should compile with 0 errors"
    );

    let ios_en = std::fs::read_to_string(project_dir.join("locales/en/localizable.mf2"))
        .expect("read localizable.mf2");
    assert!(ios_en.contains("cta-save = Done"));
    assert!(ios_en.contains("localizable.welcome ="));

    let android_en = std::fs::read_to_string(project_dir.join("locales/en/strings.mf2"))
        .expect("read strings.mf2");
    assert!(!android_en.contains("cta-save ="));
    assert!(android_en.contains("strings.welcome ="));
}

#[gpui_kit::test]
fn delete_summary_message_removes_multiline_declaration_and_recompiles_outputs(
    cx: &mut TestAppContext,
) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "polyglot-gui-delete-msg-{}-{nanos}",
        std::process::id()
    ));
    let _cleanup = TempPreviewProject(root.clone());

    std::fs::create_dir_all(root.join("locales/en")).expect("create en dir");
    std::fs::create_dir_all(root.join("locales/fr")).expect("create fr dir");
    std::fs::write(
        root.join("polyglot.toml"),
        concat!(
            "version = 1\n\n",
            "[project]\n",
            "name = \"DeleteMsgTest\"\n",
            "source_format = \"icu_v2\"\n",
            "source_locale = \"en\"\n",
            "locales = [\"en\", \"fr\"]\n",
            "source_dir = \"locales\"\n\n",
            "[[targets]]\n",
            "id = \"icu_v1\"\n",
            "format = \"icu_v1\"\n",
            "output = \"build/icu_v1\"\n",
        ),
    )
    .expect("write polyglot.toml");

    std::fs::write(
        root.join("locales/en/messages.mf2"),
        concat!(
            "# Welcome greeting\n",
            "welcome = Hello, {$name}!\n\n",
            "# Multiline plural count\n",
            "items-count =\n",
            "    .input {$count :number}\n",
            "    .match $count\n",
            "    one {{{$count} item}}\n",
            "    *   {{{$count} items}}\n",
        ),
    )
    .expect("write en messages.mf2");

    std::fs::write(
        root.join("locales/fr/messages.mf2"),
        concat!(
            "# Welcome greeting\n",
            "welcome = Bonjour, {$name} !\n\n",
            "# Multiline plural count\n",
            "items-count =\n",
            "    .input {$count :number}\n",
            "    .match $count\n",
            "    one {{{$count} élément}}\n",
            "    *   {{{$count} éléments}}\n",
        ),
    )
    .expect("write fr messages.mf2");

    let win_size = size(px(1280.), px(800.));
    let (handle, studio) = common::open_studio_window(cx, win_size, vec![root.clone()]);

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        studio.update(cx, |s, cx| {
            s.delete_summary_message(None, "items-count", window, cx);
        });
        window.render_frame(cx);
    })
    .expect("delete_summary_message should succeed");

    // Verify multiline declaration and attached comment were removed across all language files.
    let en_after =
        std::fs::read_to_string(root.join("locales/en/messages.mf2")).expect("read en mf2");
    assert!(en_after.contains("welcome = Hello, {$name}!"));
    assert!(!en_after.contains("items-count"));
    assert!(!en_after.contains(".input"));
    assert!(!en_after.contains(".match"));

    let fr_after =
        std::fs::read_to_string(root.join("locales/fr/messages.mf2")).expect("read fr mf2");
    assert!(fr_after.contains("welcome = Bonjour, {$name} !"));
    assert!(!fr_after.contains("items-count"));
    assert!(!fr_after.contains(".match"));

    // Wait briefly for the scheduled re-compile (10ms debounce) to write updated build outputs.
    for _ in 0..30 {
        cx.run_until_parked();
        if let Ok(en_out) = std::fs::read_to_string(root.join("build/icu_v1/en.json"))
            && en_out.contains("welcome")
            && !en_out.contains("items-count")
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    let en_out =
        std::fs::read_to_string(root.join("build/icu_v1/en.json")).expect("read compiled en.json");
    assert!(en_out.contains("welcome"));
    assert!(
        !en_out.contains("items-count"),
        "recompiled output must no longer contain deleted message"
    );
}

#[gpui_kit::test]
fn multi_window_registry_opens_new_window_and_switches_focus(cx: &mut TestAppContext) {
    let win_size = size(px(1280.), px(800.));
    let (_handle1, _studio1) = common::open_studio_window(cx, win_size, Vec::new());

    cx.update(|cx| {
        let entries = polyglot_gui::window_menu_entries(cx);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].is_active);

        polyglot_gui::open_new_studio_window(cx);
    });
    cx.run_until_parked();

    cx.update(|cx| {
        let entries = polyglot_gui::window_menu_entries(cx);
        assert_eq!(
            entries.len(),
            2,
            "opening a new window should register a second window"
        );
        let first_id = entries[0].window_id;
        let second_id = entries[1].window_id;
        assert_ne!(first_id, second_id);

        // Switching window cycles active window in the registry.
        let before_active = entries.iter().find(|e| e.is_active).map(|e| e.window_id);
        polyglot_gui::switch_to_next_window(cx);
        let after_entries = polyglot_gui::window_menu_entries(cx);
        let after_active = after_entries
            .iter()
            .find(|e| e.is_active)
            .map(|e| e.window_id);
        assert_ne!(
            before_active, after_active,
            "switch_to_next_window should activate the other window"
        );
    });
}

#[gpui_kit::test]
fn command_palette_add_language_supports_workspace_tree_and_single_project(
    cx: &mut TestAppContext,
) {
    let dir = TempTestDir::new("cmd-palette-ws-add-lang");
    let ws_root = dir.path().join("my-ws");
    let app_a = ws_root.join("app-a");
    let app_b = ws_root.join("app-b");
    let standalone = dir.path().join("standalone");

    for (proj_dir, name) in [
        (&app_a, "App A"),
        (&app_b, "App B"),
        (&standalone, "Standalone"),
    ] {
        std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
        std::fs::write(
            proj_dir.join("polyglot.toml"),
            format!(
                "version = 1\n\n[project]\nname = \"{name}\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n"
            ),
        )
        .unwrap();
        std::fs::write(proj_dir.join("locales/en/messages.mf2"), "hello = Hello\n").unwrap();
    }

    std::fs::write(
        ws_root.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = [\"app-a\", \"app-b\"]\n",
    )
    .unwrap();

    let (handle, studio) = common::open_studio_window(
        cx,
        size(px(1280.), px(800.)),
        vec![ws_root.clone(), standalone.clone()],
    );
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Disable auto-translate so adding a language only creates files synchronously without AI.
    vcx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.set_auto_translate_new_language(false, cx);
        });
    });

    // 1. Open Add Language via Command Palette -> verify workspace + nested projects + standalone.
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("add language");
    vcx.simulate_keystrokes("enter");
    let mut ws_row_center = point(px(0.), px(0.));
    let mut app_a_row_center = point(px(0.), px(0.));
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
        assert!(
            studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
        let ws_row = window.find("project-action-project-0");
        assert!(
            ws_row.visible(),
            "workspace row should be visible in Add Language picker"
        );
        let app_a_row = window.find("project-action-project-1");
        assert!(
            app_a_row.visible(),
            "nested workspace member project row should be visible"
        );
        assert!(
            window.find("project-action-project-3").visible(),
            "standalone project row should be visible"
        );
        ws_row_center = ws_row.bounds().center();
        app_a_row_center = app_a_row.bounds().center();
    });

    // Click the workspace row (pos 0) to add French ("fr") to the entire workspace.
    vcx.simulate_click(ws_row_center, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx),
            "clicking workspace row should advance to language picker"
        );
    });

    vcx.simulate_input("french");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    assert!(
        app_a.join("locales/fr/messages.mf2").exists(),
        "App A in workspace should receive fr"
    );
    assert!(
        app_b.join("locales/fr/messages.mf2").exists(),
        "App B in workspace should receive fr"
    );
    assert!(
        !standalone.join("locales/fr/messages.mf2").exists(),
        "Standalone project outside workspace should not receive fr"
    );

    // 2. Open Add Language again and click only App A (pos 1) -> add German ("de").
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("add language");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx)
        );
    });
    vcx.simulate_click(app_a_row_center, Modifiers::default());
    vcx.simulate_input("german");
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    assert!(
        app_a.join("locales/de/messages.mf2").exists(),
        "App A should receive de"
    );
    assert!(
        !app_b.join("locales/de/messages.mf2").exists(),
        "App B should NOT receive de when only App A was selected"
    );
}

#[gpui_kit::test]
fn multi_window_prevents_opening_duplicate_workspace_or_member_project(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("multi-window-single-owner");
    let ws_root = dir.path().join("ws");
    let app_a = ws_root.join("app-a");
    let app_b = ws_root.join("app-b");
    let other = dir.path().join("other");

    for (proj_dir, name) in [(&app_a, "App A"), (&app_b, "App B"), (&other, "Other")] {
        std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
        std::fs::write(
            proj_dir.join("polyglot.toml"),
            format!(
                "version = 1\n\n[project]\nname = \"{name}\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n"
            ),
        )
        .unwrap();
        std::fs::write(proj_dir.join("locales/en/messages.mf2"), "hi = Hi\n").unwrap();
    }
    std::fs::write(
        ws_root.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"Suite\"\nmembers = [\"app-a\", \"app-b\"]\n",
    )
    .unwrap();

    let win_size = size(px(1280.), px(800.));
    let (_handle1, studio1) = common::open_studio_window(cx, win_size, vec![ws_root.clone()]);
    let (handle2, studio2) = common::open_studio_window(cx, win_size, Vec::new());

    cx.update_window(handle2.into(), |_, window, cx| {
        assert_eq!(studio1.read(cx).open_project_count(), 2);
        assert_eq!(studio2.read(cx).open_project_count(), 0);

        // Attempting to open a member project of Window 1's workspace focuses Window 1 instead.
        studio2.update(cx, |s, cx| {
            s.open_project_path(&app_a, window, cx).unwrap();
        });
        assert_eq!(
            studio2.read(cx).open_project_count(),
            0,
            "Window 2 must not open a member project already owned by Window 1"
        );

        // Attempting to open the workspace itself also redirects to Window 1.
        studio2.update(cx, |s, cx| {
            s.open_project_path(&ws_root, window, cx).unwrap();
        });
        assert_eq!(
            studio2.read(cx).open_project_count(),
            0,
            "Window 2 must not open a workspace already owned by Window 1"
        );

        // Opening an unrelated project in Window 2 succeeds normally.
        studio2.update(cx, |s, cx| {
            s.open_project_path(&other, window, cx).unwrap();
        });
        assert_eq!(
            studio2.read(cx).open_project_count(),
            1,
            "Window 2 should be able to open an unrelated standalone project"
        );
    })
    .expect("multi-window ownership check should succeed");
}

#[gpui_kit::test]
fn moved_project_folder_shows_warning_icon_prunes_tree_and_displays_missing_view(
    cx: &mut TestAppContext,
) {
    let dir = TempTestDir::new("moved-project-folder");
    let proj_dir = dir.path().join("my-app");
    let moved_dir = dir.path().join("my-app-moved");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"MyApp\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/en/messages.mf2"), "hello = Hello\n").unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir.clone()]);

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        // Move the project folder on disk while it is open.
        std::fs::rename(&proj_dir, &moved_dir).unwrap();

        let detected = studio.update(cx, |s, cx| s.check_missing_projects(window, cx));
        assert!(detected, "moved project should be detected as missing");

        window.render_frame(cx);
        assert!(
            window.find("editor-missing-project").visible(),
            "main view should display missing project message"
        );

        // Move the project folder back into place -> automatically detected and restored.
        std::fs::rename(&moved_dir, &proj_dir).unwrap();
        let restored = studio.update(cx, |s, cx| s.check_missing_projects(window, cx));
        assert!(
            restored,
            "moved-back project should be detected and restored"
        );
        window.render_frame(cx);
    })
    .expect("missing project check should succeed");
}

#[gpui_kit::test]
fn deleting_sqlite_database_closes_projects_and_offers_reinitialize(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("deleted-sqlite-db");
    let proj_dir = dir.path().join("my-app");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"MyApp\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/en/messages.mf2"), "hello = Hello\n").unwrap();

    let db_dir = dir.path().join("app-data");
    let db_path = db_dir.join("polyglot.db");
    let store = polyglot_lib::TranslationStore::open_at(&db_path)
        .expect("initial SQLite store should open");
    drop(store);
    assert!(db_path.is_file(), "initial database file should exist");

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let mut reinit_btn_center = point(px(0.), px(0.));
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.watch_database_at(db_path.clone(), window, cx));
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 1);

        // Delete the SQLite database file while the app is running.
        std::fs::remove_file(&db_path).unwrap();

        let detected = studio.update(cx, |s, cx| s.check_database_deleted(window, cx));
        assert!(detected, "deleted database file should be detected");
        assert_eq!(
            studio.read(cx).open_project_count(),
            0,
            "all open projects should be closed when database is deleted"
        );

        // Calling again before re-initialization should not re-trigger the dialog.
        let duplicate = studio.update(cx, |s, cx| s.check_database_deleted(window, cx));
        assert!(!duplicate, "deletion should not trigger duplicate dialogs");

        window.render_frame(cx);
        assert!(
            window.find("database-missing-screen").visible(),
            "database-missing screen should overtake the entire window"
        );
        assert!(
            window.try_find("empty-open-btn").is_none(),
            "launch screen chrome must not be rendered while database is missing"
        );
        assert!(
            window.try_find("sidebar-upgrade-pro").is_none(),
            "sidebar chrome must not be rendered while database is missing"
        );
        assert!(
            window.try_find("toolbar-search-box").is_none(),
            "toolbar chrome must not be rendered while database is missing"
        );
        let reinit_btn = window.find("db-deleted-reinit-btn");
        assert!(
            reinit_btn.visible(),
            "Re-initialize Database button should be visible"
        );
        reinit_btn_center = reinit_btn.bounds().center();
    });

    // Click Re-initialize Database and confirm the SQLite file is recreated and normal UI returns.
    vcx.simulate_click(reinit_btn_center, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            db_path.is_file(),
            "clicking Re-initialize Database should recreate polyglot.db"
        );
        assert!(
            window.try_find("database-missing-screen").is_none(),
            "database-missing screen should clear after re-initialization"
        );
        assert!(
            window.find("empty-open-btn").visible(),
            "normal empty launch screen should return after re-initialization"
        );

        // Now delete the entire database directory and verify full-screen takeover + recovery again.
        std::fs::remove_dir_all(&db_dir).unwrap();
        let detected_dir_removal = studio.update(cx, |s, cx| s.check_database_deleted(window, cx));
        assert!(
            detected_dir_removal,
            "deleting the database folder should be detected after re-initialization"
        );
        window.render_frame(cx);
        assert!(window.find("database-missing-screen").visible());
        assert!(window.try_find("empty-open-btn").is_none());
        let reinit_btn = window.find("db-deleted-reinit-btn");
        assert!(reinit_btn.visible());
        reinit_btn_center = reinit_btn.bounds().center();
    });

    vcx.simulate_click(reinit_btn_center, Modifiers::default());
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            db_path.is_file(),
            "clicking Re-initialize Database should recreate missing database folder and file"
        );
        assert!(window.try_find("database-missing-screen").is_none());
        assert!(window.find("empty-open-btn").visible());
    });
}

#[gpui_kit::test]
fn scrolling_toolbar_search_results_does_not_scroll_underlying_ai_chat(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("search-scroll-isolation");
    let proj_dir = dir.path().join("my-app");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"MyApp\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
    )
    .unwrap();
    let mut mf2 = String::new();
    for i in 0..30 {
        mf2.push_str(&format!(
            "greeting_{i:02} = Hello world message number {i}\n"
        ));
    }
    std::fs::write(proj_dir.join("locales/en/messages.mf2"), mf2).unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let mut dropdown_center = point(px(0.), px(0.));
    let mut ai_scroll_before = (0usize, 0.0f32);
    let mut search_scroll_before = (0usize, 0.0f32);

    vcx.update(|window, cx| {
        let mut entries = Vec::new();
        for i in 0..25 {
            entries.push(polyglot_gui::studio_view::AiChatEntryFixture::User {
                content: format!(
                    "User question {i} with enough text to make the AI chat scrollable"
                ),
            });
            entries.push(polyglot_gui::studio_view::AiChatEntryFixture::Assistant {
                provider_label: "Test".to_string(),
                content: format!(
                    "Assistant reply {i} with details about translation keys and locales"
                ),
            });
        }
        studio.update(cx, |s, cx| {
            s.set_ai_chat_visible(true, cx);
            s.load_ai_chat_state(
                polyglot_gui::studio_view::AiChatStateFixture {
                    groups: Vec::new(),
                    selected_model: String::new(),
                    entries,
                },
                window,
                cx,
            );
            s.open_toolbar_search_with_query("Hello", window, cx);
        });
        window.render_frame(cx);

        let dropdown = window.find("toolbar-search-dropdown");
        assert!(
            dropdown.visible(),
            "toolbar search dropdown should be visible"
        );
        dropdown_center = dropdown.bounds().center();
        ai_scroll_before = studio.read(cx).ai_chat_scroll_top();
        search_scroll_before = studio.read(cx).toolbar_search_scroll_top();
    });

    // Scroll down over the search results dropdown (which overlaps the AI chat panel on the right).
    vcx.simulate_event(gpui_kit::ScrollEvent {
        position: dropdown_center,
        delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(-180.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui_kit::TouchPhase::Moved,
        ..Default::default()
    });

    // Also scroll up (which would scroll AI chat upward if events leaked through).
    vcx.simulate_event(gpui_kit::ScrollEvent {
        position: dropdown_center,
        delta: gpui_kit::ScrollDelta::Pixels(point(px(0.), px(60.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui_kit::TouchPhase::Moved,
        ..Default::default()
    });

    vcx.update(|window, cx| {
        window.render_frame(cx);
        let ai_scroll_after = studio.read(cx).ai_chat_scroll_top();
        let search_scroll_after = studio.read(cx).toolbar_search_scroll_top();
        assert_ne!(
            search_scroll_after, search_scroll_before,
            "scrolling over toolbar search dropdown should scroll the search results"
        );
        assert_eq!(
            ai_scroll_after, ai_scroll_before,
            "scrolling over toolbar search dropdown must not scroll the underlying AI chat view"
        );
    });
}

#[gpui_kit::test]
fn opening_project_syncs_database_asynchronously_with_progress_indicator(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("async-db-sync");
    let proj_dir = dir.path().join("my-app");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"MyApp\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
    )
    .unwrap();
    std::fs::write(
        proj_dir.join("locales/en/messages.mf2"),
        "hello = Hello async DB\n",
    )
    .unwrap();

    let db_path = dir.path().join("app-data").join("polyglot.db");
    let (handle, studio) = common::open_studio_window(cx, size(px(1280.), px(800.)), Vec::new());
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.open_project_path(&proj_dir, window, cx)
                .expect("project should open immediately without blocking");
        });
        assert!(
            studio.read(cx).is_db_syncing(),
            "opening a project should start background DB indexing immediately"
        );
        window.render_frame(cx);
        assert!(
            window.find("toolbar-db-sync").visible(),
            "toolbar DB indexing progress indicator should be visible while syncing"
        );
    });

    // Advance background tasks until the async DB sync finishes.
    vcx.run_until_parked();

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_db_syncing(),
            "DB indexing should finish asynchronously"
        );
        assert!(
            window.try_find("toolbar-db-sync").is_none(),
            "toolbar DB indexing indicator should hide once syncing finishes"
        );
    });

    // Verify the project was actually indexed into the SQLite database.
    let store = polyglot_lib::TranslationStore::open_at(&db_path)
        .expect("temp SQLite store should open after async sync");
    let proj_record = store
        .get_project_by_root(&proj_dir)
        .expect("project lookup should succeed");
    assert!(
        proj_record.is_some(),
        "background sync should have indexed the project into SQLite"
    );
}

#[gpui_kit::test]
fn manage_database_closes_tabs_purges_db_and_reopening_reinitializes_db(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("manage-db-roundtrip");
    let ws_dir = dir.path().join("my-workspace");
    let proj_a = ws_dir.join("app-a");
    let proj_b = ws_dir.join("app-b");
    std::fs::create_dir_all(proj_a.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_b.join("locales/en")).unwrap();
    std::fs::write(
        ws_dir.join("polyglot.toml"),
        "version = 1\n\n[workspace]\nname = \"My Workspace\"\nmembers = [\"app-a\", \"app-b\"]\n",
    )
    .unwrap();
    std::fs::write(
        proj_a.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"App A\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
    )
    .unwrap();
    std::fs::write(
        proj_b.join("polyglot.toml"),
        "version = 1\n\n[project]\nname = \"App B\"\nsource_format = \"icu_v2\"\nsource_locale = \"en\"\nlocales = [\"en\"]\nsource_dir = \"locales\"\n",
    )
    .unwrap();
    std::fs::write(proj_a.join("locales/en/ui.mf2"), "hello = Hello A\n").unwrap();
    std::fs::write(proj_b.join("locales/en/ui.mf2"), "hello = Hello B\n").unwrap();
    std::fs::create_dir_all(ws_dir.join("glossaries")).unwrap();
    std::fs::write(
        ws_dir.join("glossaries/brands.json"),
        "{\n  \"schema_version\": 1,\n  \"name\": \"Brands\",\n  \"kind\": \"protected\",\n  \"source_locale\": \"en\",\n  \"terms\": [{ \"term\": \"Polyglot\" }]\n}\n",
    )
    .unwrap();

    let db_path = dir.path().join("app-data").join("polyglot.db");
    let (handle, studio) = common::open_studio_window(cx, size(px(1280.), px(800.)), Vec::new());
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Open workspace and wait for background DB initialization.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.open_project_path(&ws_dir, window, cx)
                .expect("workspace should open");
        });
    });
    vcx.run_until_parked();

    {
        let store =
            polyglot_lib::TranslationStore::open_at(&db_path).expect("SQLite store should open");
        assert!(store.get_project_by_root(&proj_a).unwrap().is_some());
        assert!(store.get_project_by_root(&proj_b).unwrap().is_some());
        assert_eq!(
            store.list_glossaries_for_workspace(&ws_dir).unwrap().len(),
            1
        );
    }

    // 2. Open Manage Database modal via Command Palette, select workspace and confirm.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.toggle_command_palette(window, cx);
        });
        window.render_frame(cx);
    });
    vcx.simulate_input("manage database");
    vcx.simulate_keystrokes("enter");
    let mut ws_row_center = point(px(0.), px(0.));
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            studio.read(cx).is_project_action_modal_open(),
            "Manage database should open the project/workspace selection modal"
        );
        ws_row_center = window.find("project-action-project-0").bounds().center();
    });
    vcx.simulate_click(ws_row_center, Modifiers::default());
    let mut confirm_center = point(px(0.), px(0.));
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio
                .read(cx)
                .is_project_action_modal_selecting_project(cx),
            "selecting workspace should advance to the Manage Database confirmation step"
        );
        let confirm_btn = window.find("manage-database-confirm-btn");
        assert!(confirm_btn.visible());
        confirm_center = confirm_btn.bounds().center();
    });
    vcx.simulate_click(confirm_center, Modifiers::default());
    vcx.run_until_parked();

    // 3. Verify all workspace tabs were closed, DB rows were purged and source files remain on disk.
    vcx.update(|_window, cx| {
        assert_eq!(
            studio.read(cx).open_project_count(),
            0,
            "purging workspace DB data must close all open tabs for that workspace"
        );
    });
    {
        let store = polyglot_lib::TranslationStore::open_at(&db_path)
            .expect("SQLite store should open after purge");
        assert!(store.get_project_by_root(&proj_a).unwrap().is_none());
        assert!(store.get_project_by_root(&proj_b).unwrap().is_none());
    }
    assert!(proj_a.join("locales/en/ui.mf2").is_file());
    assert!(proj_b.join("locales/en/ui.mf2").is_file());
    assert!(ws_dir.join("glossaries/brands.json").is_file());

    // 4. Re-opening the workspace must re-initialize the SQLite DB for all member projects.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_project_path(&ws_dir, window, cx)
                .expect("re-opening workspace should succeed");
        });
    });
    vcx.run_until_parked();

    let store = polyglot_lib::TranslationStore::open_at(&db_path)
        .expect("SQLite store should open after re-open");
    assert!(
        store.get_project_by_root(&proj_a).unwrap().is_some(),
        "re-opening workspace should re-initialize App A in SQLite"
    );
    assert!(
        store.get_project_by_root(&proj_b).unwrap().is_some(),
        "re-opening workspace should re-initialize App B in SQLite"
    );
    assert_eq!(
        store.list_glossaries_for_workspace(&ws_dir).unwrap().len(),
        1,
        "re-opening workspace should restore materialized workspace glossaries from disk"
    );
}

struct StaticToolChat(serde_json::Value);

impl polyglot_gui::ai::quick_translate::SingleShotChat for StaticToolChat {
    fn exec_tool_call<'a>(
        &'a self,
        _model_spec: &'a str,
        _chat_req: genai::chat::ChatRequest,
        _options: &'a genai::chat::ChatOptions,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = anyhow::Result<polyglot_gui::ai::quick_translate::SingleShotResponse>,
                > + Send
                + 'a,
        >,
    > {
        let args = self.0.clone();
        Box::pin(async move {
            Ok(polyglot_gui::ai::quick_translate::SingleShotResponse {
                tool_calls: vec![genai::chat::ToolCall {
                    call_id: "call_test".to_string(),
                    fn_name: polyglot_gui::ai::quick_translate::SUBMIT_TRANSLATIONS_TOOL_NAME
                        .to_string(),
                    fn_arguments: args,
                    thought_signatures: None,
                }],
                text: None,
            })
        })
    }
}

#[gpui_kit::test]
fn background_message_translation_updates_editor_and_summary_views(cx: &mut TestAppContext) {
    let base = std::env::temp_dir().join(format!(
        "polyglot-bg-translate-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let proj_dir = base.join("demo");
    let db_path = base.join("polyglot.db");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/fr")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/pt-BR")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Translate Refresh Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "pt-br"]
source_dir = "locales"
"#,
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/en/ui.mf2"), "menu-file = File\n").unwrap();
    // `fr` has the exact English text -> Untranslated; `pt-BR` is missing the key -> Missing.
    std::fs::write(proj_dir.join("locales/fr/ui.mf2"), "menu-file = File\n\n").unwrap();
    std::fs::write(proj_dir.join("locales/pt-BR/ui.mf2"), "").unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
        });
    });
    vcx.run_until_parked();

    // Open the Message editor on `menu-file` and verify initial Untranslated / Missing states.
    vcx.update(|window, cx| {
        window.render_frame(cx);
        studio.update(cx, |s, cx| {
            s.open_message_editor(None, "menu-file", window, cx);
        });
    });
    vcx.run_until_parked();

    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        let previews = panel.read(cx).rendered_previews();
        assert_eq!(
            previews,
            vec![
                (
                    "en".to_string(),
                    polyglot_lib::PreviewLocaleStatus::Source,
                    Some("File".to_string()),
                ),
                (
                    "fr".to_string(),
                    polyglot_lib::PreviewLocaleStatus::Untranslated,
                    Some("File".to_string()),
                ),
                (
                    "pt-BR".to_string(),
                    polyglot_lib::PreviewLocaleStatus::Missing,
                    None,
                ),
            ],
            "initial editor snapshot should show fr Untranslated and pt-BR Missing"
        );

        // Editing source inline should immediately reclassify target Untranslated status,
        // and cancelling inline edit should restore it.
        panel.update(cx, |p, cx| {
            p.start_editing_locale("en", window, cx);
            p.set_editing_value("File menu".to_string(), window, cx);
        });
        let mid_previews = panel.read(cx).rendered_previews();
        assert_eq!(
            mid_previews[1].1,
            polyglot_lib::PreviewLocaleStatus::Translated,
            "editing source away from fr text should update fr status tag immediately"
        );
        panel.update(cx, |p, cx| {
            p.cancel_inline_edit(window, cx);
        });

        let chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "Fichier", "pt-BR": "Arquivo" }
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "menu-file".to_string(),
                vec!["fr".to_string(), "pt-BR".to_string()],
                "openai::gpt-4o-mini".to_string(),
                chat,
                window,
                cx,
            );
        });
    });

    // Wait for tokio + background executor + compile tasks to finish.
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        vcx.run_until_parked();
    }

    let fr_disk = std::fs::read_to_string(proj_dir.join("locales/fr/ui.mf2")).unwrap();
    let pt_disk = std::fs::read_to_string(proj_dir.join("locales/pt-BR/ui.mf2")).unwrap();
    assert!(
        fr_disk.contains("Fichier"),
        "expected fr file on disk to contain Fichier, got: {fr_disk:?}"
    );
    assert!(
        pt_disk.contains("Arquivo"),
        "expected pt-BR file on disk to contain Arquivo, got: {pt_disk:?}"
    );

    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(
            !panel.read(cx).is_translating_current(),
            "translation banner should clear after save completes"
        );
        assert!(
            panel.read(cx).translation_error().is_none(),
            "unexpected translation error: {:?}",
            panel.read(cx).translation_error()
        );
        assert!(
            panel.read(cx).can_undo_ai_translation(),
            "Undo button should be available after AI translation saves"
        );
        let previews = panel.read(cx).rendered_previews();
        assert_eq!(
            previews,
            vec![
                (
                    "en".to_string(),
                    polyglot_lib::PreviewLocaleStatus::Source,
                    Some("File".to_string()),
                ),
                (
                    "fr".to_string(),
                    polyglot_lib::PreviewLocaleStatus::Translated,
                    Some("Fichier".to_string()),
                ),
                (
                    "pt-BR".to_string(),
                    polyglot_lib::PreviewLocaleStatus::Translated,
                    Some("Arquivo".to_string()),
                ),
            ],
            "MessageEditorPanel must update both text and status tags after translation saves"
        );
        assert!(
            window
                .find(("message-preview-locale-row", 1usize))
                .visible(),
            "updated fr row should be rendered in MessageEditorPanel"
        );
        assert!(
            window
                .find(("message-preview-locale-row", 2usize))
                .visible(),
            "updated pt-BR row should be rendered in MessageEditorPanel"
        );

        let summary_view = studio.read(cx).project_summary();
        let summary_items = summary_view
            .read(cx)
            .status_summary()
            .expect("project status summary should be populated");
        let item = summary_items
            .items
            .iter()
            .find(|i| i.key == "menu-file")
            .expect("menu-file should be in summary");
        let fr_status = item.locales.get("fr").expect("fr status");
        assert!(
            matches!(
                fr_status.state,
                polyglot_lib::LocaleItemState::Translated { .. }
            ),
            "summary fr state should be Translated, got: {:?}",
            fr_status.state
        );
        assert_eq!(fr_status.preview.as_deref(), Some("Fichier"));
        let pt_status = item.locales.get("pt-BR").expect("pt-BR status");
        assert!(
            matches!(
                pt_status.state,
                polyglot_lib::LocaleItemState::Translated { .. }
            ),
            "summary pt-BR state should be Translated, got: {:?}",
            pt_status.state
        );
        assert_eq!(pt_status.preview.as_deref(), Some("Arquivo"));
    });

    // No-op / echoed translation must not rewrite disk or show Undo, and must surface an error.
    let fr_before_noop = std::fs::read_to_string(proj_dir.join("locales/fr/ui.mf2")).unwrap();
    vcx.update(|window, cx| {
        let echo_chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "Fichier" }
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "menu-file".to_string(),
                vec!["fr".to_string()],
                "openai::gpt-4o-mini".to_string(),
                echo_chat,
                window,
                cx,
            );
        });
    });
    for _ in 0..15 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        vcx.run_until_parked();
    }
    assert_eq!(
        std::fs::read_to_string(proj_dir.join("locales/fr/ui.mf2")).unwrap(),
        fr_before_noop,
        "unchanged translation must not rewrite disk file"
    );
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(!panel.read(cx).can_undo_ai_translation());
        let err = panel
            .read(cx)
            .translation_error()
            .expect("unchanged translation must surface an error banner");
        assert!(err.contains("Unchanged"), "got: {err}");
    });

    // Partial failure: one locale succeeds while another is omitted -> updates valid locale AND surfaces warning.
    vcx.update(|window, cx| {
        let partial_chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "Menu Fichier" }
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "menu-file".to_string(),
                vec!["fr".to_string(), "pt-BR".to_string()],
                "openai::gpt-4o-mini".to_string(),
                partial_chat,
                window,
                cx,
            );
        });
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        vcx.run_until_parked();
    }
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(panel.read(cx).can_undo_ai_translation());
        let warn_msg = panel
            .read(cx)
            .translation_error()
            .expect("partial failure should surface omitted locale warning");
        assert!(warn_msg.contains("pt-BR"), "got: {warn_msg}");
        let previews = panel.read(cx).rendered_previews();
        assert_eq!(previews[1].2.as_deref(), Some("Menu Fichier"));
    });

    // Naturally identical cognate flagged via `identical_locales`: shows calm info notice instead of error.
    vcx.update(|window, cx| {
        let identical_chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "File" },
            "identical_locales": ["fr"]
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "menu-file".to_string(),
                vec!["fr".to_string()],
                "openai::gpt-4o-mini".to_string(),
                identical_chat,
                window,
                cx,
            );
        });
    });
    for _ in 0..15 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        vcx.run_until_parked();
    }
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(
            panel.read(cx).translation_error().is_none(),
            "cognate flagged in identical_locales should not show an error banner"
        );
        let notice = panel
            .read(cx)
            .translation_notice()
            .expect("cognate flagged in identical_locales should show an info notice");
        assert!(notice.contains("fr"), "got: {notice}");
    });
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui_kit::test]
fn summary_multi_select_shift_ctrl_cmd_a_and_batch_actions(cx: &mut TestAppContext) {
    use gpui_kit::Focusable as _;

    let base = std::env::temp_dir().join(format!(
        "polyglot-summary-multiselect-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let proj_dir = base.join("demo");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/fr")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Multi Select Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )
    .unwrap();
    std::fs::write(
        proj_dir.join("locales/en/ui.mf2"),
        "alpha = Alpha\nbeta = Beta\ngamma = Gamma\ndelta = Delta\n",
    )
    .unwrap();
    std::fs::write(
        proj_dir.join("locales/fr/ui.mf2"),
        "alpha = Alpha\nbeta = Beta\ngamma = Gamma\ndelta = Delta\n",
    )
    .unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    for _ in 0..20 {
        vcx.background_executor
            .advance_clock(std::time::Duration::from_millis(50));
        vcx.run_until_parked();
        let ready = vcx.update(|_, cx| {
            !studio
                .read(cx)
                .project_summary()
                .read(cx)
                .filtered_message_targets()
                .is_empty()
        });
        if ready {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    vcx.update(|window, cx| {
        window.render_frame(cx);
        let summary = studio.read(cx).project_summary();

        // 1. Plain click selects one item and opens Message editor.
        summary.update(cx, |s, cx| {
            s.handle_message_row_click(None, "alpha".to_string(), Modifiers::none(), window, cx);
        });
        assert_eq!(summary.read(cx).selected_message_count(), 1);
        assert!(summary.read(cx).is_message_selected(None, "alpha"));

        // 2. Shift-click selects contiguous range alpha..=gamma (3 items).
        summary.update(cx, |s, cx| {
            s.handle_message_row_click(None, "gamma".to_string(), Modifiers::shift(), window, cx);
        });
        assert_eq!(summary.read(cx).selected_message_count(), 3);
        assert!(summary.read(cx).is_message_selected(None, "alpha"));
        assert!(summary.read(cx).is_message_selected(None, "beta"));
        assert!(summary.read(cx).is_message_selected(None, "gamma"));
        assert!(!summary.read(cx).is_message_selected(None, "delta"));

        // 3. Ctrl-click deselects beta and selects delta.
        summary.update(cx, |s, cx| {
            s.handle_message_row_click(None, "beta".to_string(), Modifiers::control(), window, cx);
            s.handle_message_row_click(None, "delta".to_string(), Modifiers::control(), window, cx);
        });
        assert_eq!(summary.read(cx).selected_message_count(), 3);
        assert!(!summary.read(cx).is_message_selected(None, "beta"));
        assert!(summary.read(cx).is_message_selected(None, "delta"));
    });

    // Let EditMessage finish opening the panel, then focus the summary view and trigger Cmd/Ctrl+A.
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        let summary = studio.read(cx).project_summary();
        let focus = summary.read(cx).focus_handle(cx);
        focus.focus(window, cx);
        window.render_frame(cx);
    });

    vcx.simulate_keystrokes("secondary-a");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let summary = studio.read(cx).project_summary();
        assert_eq!(
            summary.read(cx).selected_message_count(),
            4,
            "Cmd/Ctrl+A should select all visible messages in summary view"
        );
    });

    // 5. Escape clears multi-selection.
    vcx.simulate_keystrokes("escape");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let summary = studio.read(cx).project_summary();
        assert_eq!(summary.read(cx).selected_message_count(), 0);

        // 6. Batch DoNotTranslateMany adds multiple terms to Protected Terms glossary.
        summary.update(cx, |_, cx| {
            cx.emit(
                polyglot_gui::project_summary::ProjectSummaryEvent::DoNotTranslateMany {
                    items: vec![
                        (None, "alpha".to_string(), "Alpha".to_string()),
                        (None, "beta".to_string(), "Beta".to_string()),
                    ],
                },
            );
        });

        // 7. Opening the multi-delete confirmation dialog must NOT delete files until accepted.
        studio.update(cx, |s, cx| {
            s.open_delete_messages_dialog(
                vec![(None, "gamma".to_string()), (None, "delta".to_string())],
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });

    let en_before_confirm = std::fs::read_to_string(proj_dir.join("locales/en/ui.mf2")).unwrap();
    assert!(en_before_confirm.contains("gamma = Gamma"));
    assert!(en_before_confirm.contains("delta = Delta"));

    // Confirm deletion via delete_summary_messages and verify both keys are removed across all locales.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.delete_summary_messages(
                vec![(0, "gamma".to_string()), (0, "delta".to_string())],
                window,
                cx,
            );
        });
    });
    vcx.run_until_parked();

    let en_after = std::fs::read_to_string(proj_dir.join("locales/en/ui.mf2")).unwrap();
    let fr_after = std::fs::read_to_string(proj_dir.join("locales/fr/ui.mf2")).unwrap();
    assert!(!en_after.contains("gamma"));
    assert!(!en_after.contains("delta"));
    assert!(!fr_after.contains("gamma"));
    assert!(!fr_after.contains("delta"));
    assert!(en_after.contains("alpha = Alpha"));
    assert!(en_after.contains("beta = Beta"));

    let _ = std::fs::remove_dir_all(&base);
}

#[gpui_kit::test]
fn message_editor_auto_translate_advances_to_next_untranslated_or_shows_empty_filter(
    cx: &mut TestAppContext,
) {
    let base = std::env::temp_dir().join(format!(
        "polyglot_untranslated_advance_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let proj_dir = base.join("project");
    let db_path = base.join("translations.sqlite");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/fr")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        r#"version = 1

[project]
name = "Untranslated Advance Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "icu_v1"
format = "icu_v1"
output = "build/icu_v1"
"#,
    )
    .unwrap();
    std::fs::write(
        proj_dir.join("locales/en/ui.mf2"),
        "alpha = Alpha\nbeta = Beta\ngamma = Gamma\n",
    )
    .unwrap();
    // All three keys match English -> Untranslated in `fr`.
    std::fs::write(
        proj_dir.join("locales/fr/ui.mf2"),
        "alpha = Alpha\nbeta = Beta\ngamma = Gamma\n",
    )
    .unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
        });
    });
    for _ in 0..10 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        vcx.run_until_parked();
    }

    // Open the summary view, advance the compile debounce timer, activate the Untranslated
    // filter and open the middle message (`beta`).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_active_project_summary(window, cx);
        });
    });
    vcx.background_executor
        .advance_clock(std::time::Duration::from_millis(50));
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let summary = studio.read(cx).project_summary();
        summary.update(cx, |view, cx| {
            view.set_message_filter(
                polyglot_gui::project_summary::SummaryFilter::Untranslated,
                cx,
            );
        });
        studio.update(cx, |s, cx| {
            s.open_message_editor(None, "beta", window, cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let targets: Vec<String> = studio
            .read(cx)
            .project_summary()
            .read(cx)
            .filtered_message_targets()
            .into_iter()
            .map(|(_, k)| k)
            .collect();
        assert_eq!(targets, vec!["alpha", "beta", "gamma"]);
        assert_eq!(
            studio
                .read(cx)
                .message_editor_panel()
                .read(cx)
                .current_key(),
            Some("beta")
        );
    });

    // Auto-translate `beta`: it disappears from Untranslated and should advance to `gamma`
    // (the next message), NOT jump back to `alpha` (the first message).
    vcx.update(|window, cx| {
        let chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "Bêta" }
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "beta".to_string(),
                vec!["fr".to_string()],
                "openai::gpt-4o-mini".to_string(),
                chat,
                window,
                cx,
            );
        });
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        vcx.run_until_parked();
    }
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(!panel.read(cx).is_empty_filter_notice());
        assert_eq!(
            panel.read(cx).current_key(),
            Some("gamma"),
            "after auto-translating `beta`, editor should advance to next untranslated key `gamma`"
        );
    });

    // Auto-translate `gamma` (the last item in the Untranslated filter): no next message is
    // available after `gamma`, so the editor should show the adjust-filters CTA instead of
    // jumping back to `alpha`.
    vcx.update(|window, cx| {
        let chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "Gamma traduit" }
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "gamma".to_string(),
                vec!["fr".to_string()],
                "openai::gpt-4o-mini".to_string(),
                chat,
                window,
                cx,
            );
        });
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        vcx.run_until_parked();
    }
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(
            panel.read(cx).is_empty_filter_notice(),
            "when no next untranslated message is available, editor should show adjust-filters CTA"
        );
    });

    // Open the sole remaining untranslated message (`alpha`) and auto-translate it: the filter
    // becomes completely empty and the adjust-filters CTA is shown.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_message_editor(None, "alpha", window, cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        let chat = std::sync::Arc::new(StaticToolChat(serde_json::json!({
            "translations": { "fr": "Alpha traduit" }
        })));
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "alpha".to_string(),
                vec!["fr".to_string()],
                "openai::gpt-4o-mini".to_string(),
                chat,
                window,
                cx,
            );
        });
    });
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        vcx.run_until_parked();
    }
    vcx.update(|window, cx| {
        window.render_frame(cx);
        let panel = studio.read(cx).message_editor_panel();
        assert!(
            panel.read(cx).is_empty_filter_notice(),
            "when all untranslated messages are translated, editor should show adjust-filters CTA"
        );
    });

    let _ = std::fs::remove_dir_all(&base);
}

#[gpui_kit::test]
fn message_editor_auto_translate_locks_editor_mutes_watcher_and_disables_ai_assistant(
    cx: &mut TestAppContext,
) {
    struct GatedToolChat {
        gate: std::sync::Arc<tokio::sync::Notify>,
        payload: serde_json::Value,
    }

    impl polyglot_gui::ai::quick_translate::SingleShotChat for GatedToolChat {
        fn exec_tool_call<'a>(
            &'a self,
            _model_spec: &'a str,
            _chat_req: genai::chat::ChatRequest,
            _options: &'a genai::chat::ChatOptions,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<
                        Output = anyhow::Result<
                            polyglot_gui::ai::quick_translate::SingleShotResponse,
                        >,
                    > + Send
                    + 'a,
            >,
        > {
            let gate = self.gate.clone();
            let args = self.payload.clone();
            Box::pin(async move {
                gate.notified().await;
                Ok(polyglot_gui::ai::quick_translate::SingleShotResponse {
                    tool_calls: vec![genai::chat::ToolCall {
                        call_id: "call_gated".to_string(),
                        fn_name: polyglot_gui::ai::quick_translate::SUBMIT_TRANSLATIONS_TOOL_NAME
                            .to_string(),
                        fn_arguments: args,
                        thought_signatures: None,
                    }],
                    text: None,
                })
            })
        }
    }

    let base = std::env::temp_dir().join(format!(
        "polyglot_auto_translate_lock_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let proj_dir = base.join("project");
    let config_path = proj_dir.join("polyglot.toml");
    let db_path = base.join("translations.sqlite");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/fr")).unwrap();
    std::fs::write(
        &config_path,
        r#"version = 1

[project]
name = "Auto-Translate Lock Demo"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"

[[targets]]
id = "icu_v1"
format = "icu_v1"
output = "build/icu_v1"
"#,
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/en/ui.mf2"), "hello = Hello\n").unwrap();
    std::fs::write(proj_dir.join("locales/fr/ui.mf2"), "hello = Hello\n").unwrap();

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(800.)), vec![proj_dir.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.watch_database_at(db_path.clone(), window, cx);
            s.open_active_project_summary(window, cx);
            s.open_message_editor(None, "hello", window, cx);
        });
    });
    vcx.background_executor
        .advance_clock(std::time::Duration::from_millis(50));
    vcx.run_until_parked();

    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let chat = std::sync::Arc::new(GatedToolChat {
        gate: gate.clone(),
        payload: serde_json::json!({ "translations": { "fr": "Bonjour" } }),
    });

    // Start gated auto-translation and verify locks + visual indicators + AI assistant disabled.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.trigger_background_message_translation_with_chat(
                None,
                "hello".to_string(),
                vec!["fr".to_string()],
                "openai::gpt-4o-mini".to_string(),
                chat,
                window,
                cx,
            );
        });
        window.render_frame(cx);
        let s = studio.read(cx);
        assert!(s.debug_is_message_editor_translating());
        assert!(
            s.debug_is_active_project_ai_locked(),
            "direct file editing must be locked while message-editor auto-translation is running"
        );
        assert!(
            s.debug_is_project_watch_muted(&config_path),
            "file watcher must be muted while message-editor auto-translation is running"
        );
        assert!(
            window.find("toolbar-ai-editing").visible(),
            "toolbar AI editing badge should be visible during message-editor auto-translation"
        );
        assert!(
            window.find("ai-control-banner-stop-btn").visible(),
            "editor AI control banner should be visible during message-editor auto-translation"
        );
    });

    // Attempting to submit an AI assistant prompt while auto-translating must be ignored.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.debug_submit_ai_prompt("Translate everything".to_string(), window, cx);
        });
        assert!(
            !studio.read(cx).debug_is_ai_chat_streaming(),
            "AI assistant must remain disabled while message-editor auto-translation is running"
        );
    });

    // Release the gate and wait until auto-translation finishes saving.
    gate.notify_one();
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        vcx.run_until_parked();
        let done = vcx.read(|cx| !studio.read(cx).debug_is_message_editor_translating());
        if done {
            break;
        }
    }

    vcx.update(|window, cx| {
        window.render_frame(cx);
        let s = studio.read(cx);
        assert!(!s.debug_is_message_editor_translating());
        assert!(
            !s.debug_is_active_project_ai_locked(),
            "direct file editing lock must be released once auto-translation completes"
        );
        assert!(
            s.debug_is_project_watch_muted(&config_path),
            "post-save FSEvents grace window should remain active briefly after auto-translation"
        );
        assert!(
            window.try_find("toolbar-ai-editing").is_none(),
            "toolbar AI editing badge should clear once auto-translation completes"
        );
        assert!(
            window.try_find("ai-control-banner-stop-btn").is_none(),
            "editor AI control banner should clear once auto-translation completes"
        );
    });

    let _ = std::fs::remove_dir_all(&base);
}

#[gpui_kit::test]
fn glossary_term_editor_split_multi_select_and_batch_delete(cx: &mut TestAppContext) {
    let Ok(mut store) = polyglot_lib::TranslationStore::open_default() else {
        return;
    };

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("polyglot-term-editor-{nanos}"));
    let locales_en = base.join("locales/en");
    let locales_fr = base.join("locales/fr");
    std::fs::create_dir_all(&locales_en).unwrap();
    std::fs::create_dir_all(&locales_fr).unwrap();
    std::fs::write(
        base.join("polyglot.toml"),
        r#"version = 1

[project]
name = "TermEditorTest"
source_locale = "en"
target_locales = ["fr"]
source_dir = "locales"
source_format = "icu_v2"
"#,
    )
    .unwrap();
    std::fs::write(locales_en.join("app.mf2"), "hello = Hello\n").unwrap();
    std::fs::write(locales_fr.join("app.mf2"), "hello = Bonjour\n").unwrap();

    let cfg_path = base.join("polyglot.toml");
    let cfg = polyglot_lib::PolyglotConfig::load(&cfg_path).unwrap();
    let proj = store.sync_project_config(&base, &cfg).unwrap();
    let glossary = store
        .create_glossary_with_workspace(
            &format!("SplitGlossary-{nanos}"),
            polyglot_lib::GlossaryKind::Terminology,
            "en",
            Some("UI terms"),
            false,
            None,
            Some(proj.id),
        )
        .unwrap();
    let terms = store
        .upsert_glossary_terms(
            &glossary.id,
            &[
                polyglot_lib::GlossaryTermUpsert {
                    term: "Alpha".to_string(),
                    definition: Some("First term".to_string()),
                    ..polyglot_lib::GlossaryTermUpsert::default()
                },
                polyglot_lib::GlossaryTermUpsert {
                    term: "Beta".to_string(),
                    definition: Some("Second term".to_string()),
                    ..polyglot_lib::GlossaryTermUpsert::default()
                },
                polyglot_lib::GlossaryTermUpsert {
                    term: "Gamma".to_string(),
                    definition: Some("Third term".to_string()),
                    ..polyglot_lib::GlossaryTermUpsert::default()
                },
            ],
            None,
        )
        .unwrap();
    assert_eq!(terms.len(), 3);

    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(820.)), vec![cfg_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    let glossary_id = glossary.id.clone();

    // Open glossary document in the studio.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_glossary_by_id_for_test(0, &glossary_id, cx);
        });
        window.render_frame(cx);
    });

    let gv = vcx.update(|_, cx| studio.read(cx).glossary_view());
    let panel = vcx.update(|_, cx| studio.read(cx).term_editor_panel());

    let visible_ids: Vec<String> = vcx.update(|_, cx| {
        gv.read(cx)
            .visible_terms()
            .iter()
            .map(|t| t.id.clone())
            .collect()
    });
    assert_eq!(visible_ids.len(), 3);

    // 1. Plain click opens the Term editor split pane on the first term.
    vcx.update(|window, cx| {
        gv.update(cx, |v, cx| {
            v.handle_term_row_click(visible_ids[0].clone(), Modifiers::none(), window, cx);
        });
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_term_editor_panel_open());
        assert_eq!(
            panel.read(cx).current_term_id(),
            Some(visible_ids[0].as_str())
        );
        assert!(window.find("term-editor-panel").visible());
    });

    // 2. Edit definition in Term editor and Save -> persists to store and clears dirty flag.
    vcx.update(|window, cx| {
        let def_input = panel.read(cx).definition_input();
        def_input.update(cx, |i, cx| {
            i.set_value("Updated first term", window, cx);
        });
        assert!(panel.read(cx).has_unsaved_changes(cx));
        panel.update(cx, |p, cx| p.trigger_save(cx));
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!panel.read(cx).has_unsaved_changes(cx));
        let alpha = gv
            .read(cx)
            .visible_terms()
            .iter()
            .find(|t| t.term == "Alpha")
            .expect("Alpha term present");
        assert_eq!(alpha.definition.as_deref(), Some("Updated first term"));
    });

    // 3. Next button moves Term editor to Beta and updates GlossaryView selection.
    vcx.update(|_, cx| {
        panel.update(cx, |p, cx| p.trigger_next(cx));
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(panel.read(cx).current_term_name(), Some("Beta"));
        assert_eq!(gv.read(cx).selected_term_ids().len(), 1);
        assert!(gv.read(cx).selected_term_ids().contains(&visible_ids[1]));
    });

    // 4. Shift-click selects range [Beta..Gamma]; Ctrl/Cmd-click toggles Alpha; Cmd+A selects all.
    vcx.update(|window, cx| {
        gv.update(cx, |v, cx| {
            v.handle_term_row_click(visible_ids[2].clone(), Modifiers::shift(), window, cx);
        });
        assert_eq!(gv.read(cx).selected_term_ids().len(), 2);
        assert!(gv.read(cx).selected_term_ids().contains(&visible_ids[1]));
        assert!(gv.read(cx).selected_term_ids().contains(&visible_ids[2]));

        gv.update(cx, |v, cx| {
            v.handle_term_row_click(visible_ids[0].clone(), Modifiers::control(), window, cx);
        });
        assert_eq!(gv.read(cx).selected_term_ids().len(), 3);

        gv.update(cx, |v, cx| v.clear_term_selection(cx));
        assert!(gv.read(cx).selected_term_ids().is_empty());

        let focus = gpui_kit::Focusable::focus_handle(gv.read(cx), cx);
        focus.focus(window, cx);
        window.render_frame(cx);
    });
    vcx.simulate_keystrokes("secondary-a");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            gv.read(cx).selected_term_ids().len(),
            3,
            "Cmd/Ctrl+A should select all visible glossary terms"
        );
    });

    // 5. Multi-term delete confirmation dialog: Cancel keeps all terms; Confirm deletes Beta & Gamma
    //    and closes the Term editor since Beta was open in it.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_terms_dialog(
                glossary_id.clone(),
                glossary.name.clone(),
                vec!["Beta".to_string(), "Gamma".to_string()],
                window,
                cx,
            );
        });
        window.render_frame(cx);
        assert!(window.find("delete-terms-cancel-btn").visible());
        assert!(window.find("delete-terms-confirm-btn").visible());
    });
    let cancel_pt =
        vcx.update(|window, _| window.find("delete-terms-cancel-btn").bounds().center());
    vcx.simulate_click(cancel_pt, Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|_, cx| {
        assert_eq!(gv.read(cx).visible_terms().len(), 3);
    });

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_terms_dialog(
                glossary_id.clone(),
                glossary.name.clone(),
                vec!["Beta".to_string(), "Gamma".to_string()],
                window,
                cx,
            );
        });
        window.render_frame(cx);
    });
    let confirm_pt =
        vcx.update(|window, _| window.find("delete-terms-confirm-btn").bounds().center());
    vcx.simulate_click(confirm_pt, Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio.read(cx).is_term_editor_panel_open(),
            "Term editor should close when its open term is deleted"
        );
        let remaining: Vec<String> = gv
            .read(cx)
            .visible_terms()
            .iter()
            .map(|t| t.term.clone())
            .collect();
        assert_eq!(remaining, vec!["Alpha".to_string()]);
    });

    let _ = store.delete_glossary(&glossary_id);
    let _ = store.delete_workspace_data(&base);
    let _ = std::fs::remove_dir_all(&base);
}

#[gpui_kit::test]
fn archive_export_and_import_modal_progress_flow(cx: &mut TestAppContext) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("polyglot-gui-archive-{nanos}"));
    let proj_dir = base.join("source-proj");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("build/web")).unwrap();
    std::fs::write(
        proj_dir.join("polyglot.toml"),
        r#"version = 1

[project]
name = "ArchiveGuiDemo"
source_locale = "en"
target_locales = ["fr"]
source_dir = "locales"
source_format = "icu_v2"

[[targets]]
id = "web"
format = "i18next"
output = "build/web"
"#,
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/en/ui.mf2"), "hello = Hello\n").unwrap();
    std::fs::write(proj_dir.join("locales/en/notes.md"), "# Notes\n").unwrap();
    std::fs::write(proj_dir.join("build/web/compiled.json"), "{}").unwrap();

    let cfg_path = proj_dir.join("polyglot.toml");
    let (handle, studio) =
        common::open_studio_window(cx, size(px(1280.), px(820.)), vec![cfg_path.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let archive_zip = base.join("exported.zip");
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.start_export_archive(cfg_path.clone(), archive_zip.clone(), window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_archive_operation_busy());
        assert!(window.find("archive-progress-overlay").visible());
    });

    for _ in 0..40 {
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(15));
        let busy = vcx.update(|window, cx| {
            window.render_frame(cx);
            studio.read(cx).is_archive_operation_busy()
        });
        if !busy {
            break;
        }
    }
    assert!(archive_zip.is_file());

    let import_dest = base.join("imported-proj");
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.start_import_archive(archive_zip.clone(), import_dest.clone(), false, window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_archive_operation_busy());
        assert!(window.find("archive-progress-overlay").visible());
    });

    for _ in 0..40 {
        vcx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(15));
        let busy = vcx.update(|window, cx| {
            window.render_frame(cx);
            studio.read(cx).is_archive_operation_busy()
        });
        if !busy {
            break;
        }
    }

    assert!(import_dest.join("polyglot.toml").is_file());
    assert!(import_dest.join("locales/en/ui.mf2").is_file());
    assert!(import_dest.join("locales/en/notes.md").is_file());
    assert!(!import_dest.join("build").exists());

    let _ = std::fs::remove_dir_all(&base);
}
