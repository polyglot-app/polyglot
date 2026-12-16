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

    // 1. Sidebar status bar hint is visible on launch; command palette starts closed.
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        let hint = window.find("sidebar-command-palette-hint");
        assert!(
            hint.visible(),
            "sidebar command palette hint should be visible"
        );
        assert!(hint.bounds().size.width > px(0.));
        assert!(hint.bounds().size.height > px(0.));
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

    // 3. Arrow Down + Return selects the second command ("add-translation") and closes the palette.
    cx.simulate_keystrokes(handle.into(), "down enter");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(
            !studio.read(cx).is_command_palette_open(),
            "pressing Enter should close the command palette"
        );
        assert_eq!(
            studio.read(cx).last_selected_command_id(cx),
            Some("add-translation")
        );
    })
    .expect("select command frame should succeed");

    // 4. Re-open, type a filter query, verify filtering, then press Escape to close immediately.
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
                .find("command-palette-item-add-translation")
                .visible()
        );
    })
    .expect("filtered command palette frame should succeed");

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
