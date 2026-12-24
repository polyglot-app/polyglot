//! Headless GPUI integration tests covering end-to-end `PolyglotStudio` user flows.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, Window,
    WindowHandle, base::Root, point, px, size,
};
use polyglot_gui::PolyglotStudio;
use polyglot_gui::app_menu::{
    BuildProject, ClearRecentProjects, CloseProjectTab, EnforceProtectedTerms, FocusSearch,
    NewGlossary, NextProjectTab, OpenAbout, OpenRecentProject, OpenSettings, PrevProjectTab,
    RemoveStaleKeys, ShowProject, SyncMissingKeys, ToggleAiChatPanel, ToggleDiagnosticsPanel,
    ToggleEditor, ToggleSidebar,
};
use polyglot_gui::command_palette::COMMAND_PALETTE_SHORTCUT;
use polyglot_gui::settings::{ConfigEditorMode, GuiSettings, SavedLayoutState, ThemePreference};
use polyglot_gui::studio_view::{
    AiChatEntryFixture, AiChatStateFixture, AiModelFixture, AiModelGroupFixture,
    build_workspace_info_snapshot, db_watch_target_set, format_build_notification_summary,
    format_compile_duration, forward_db_watched_event,
};
use polyglot_gui::themes::ThemePalette;
use polyglot_gui::workspace_model::WorkspaceModel;
use polyglot_lib::{GlossaryKind, GlossaryTermUpsert, TranslationStore};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempTestDir(PathBuf);

impl TempTestDir {
    fn new(name: &str) -> Self {
        let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "polyglot-studio-test-{name}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open_studio_with_settings(
    cx: &mut TestAppContext,
    settings: GuiSettings,
    initial_paths: Vec<PathBuf>,
) -> (WindowHandle<Root>, Entity<PolyglotStudio>) {
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(
            settings.layout.show_diagnostics,
            settings.layout.show_ai_chat,
            &settings.recent_projects,
            cx,
        );
    });
    let mut studio = None;
    let window = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| {
                PolyglotStudio::new_isolated_with_settings(settings, initial_paths, window, cx)
            });
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    (window, studio.expect("window builder must create studio"))
}

fn create_mf2_project(root: &Path, name: &str, include_extra_issues: bool) -> PathBuf {
    let en_dir = root.join("locales").join("en");
    let fr_dir = root.join("locales").join("fr");
    std::fs::create_dir_all(&en_dir).expect("create en dir");
    std::fs::create_dir_all(&fr_dir).expect("create fr dir");

    let en_content = if include_extra_issues {
        "hello = Hello World\nbye = Goodbye\ncart = Shopping Cart\n"
    } else {
        "hello = Hello World\ncart = Shopping Cart\n"
    };
    std::fs::write(en_dir.join("ui.mf2"), en_content).expect("write en/ui.mf2");

    let fr_content = if include_extra_issues {
        "hello = Bonjour le monde\nobsolete_key = Ancienne cle\n"
    } else {
        "hello = Bonjour le monde\ncart = Panier\n"
    };
    std::fs::write(fr_dir.join("ui.mf2"), fr_content).expect("write fr/ui.mf2");

    let config_path = root.join("polyglot.toml");
    std::fs::write(
        &config_path,
        format!(
            r#"version = 1

[project]
name = "{name}"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
strict = false

[[targets]]
id = "web-i18next"
format = "i18next"
output = "build/i18next"

[[targets]]
id = "web-csv"
format = "csv"
output = "build/csv"
"#
        ),
    )
    .expect("write polyglot.toml");
    config_path
}

fn create_ftl_project(root: &Path, name: &str, broken_syntax: bool) -> PathBuf {
    let en_dir = root.join("locales").join("en");
    let de_dir = root.join("locales").join("de");
    std::fs::create_dir_all(&en_dir).expect("create en dir");
    std::fs::create_dir_all(&de_dir).expect("create de dir");

    let en_mf2 = if broken_syntax {
        "welcome = Welcome\nbroken_msg = {{$unterminated\n"
    } else {
        "welcome = Welcome to Polyglot\ncheckout = Proceed to Checkout\n"
    };
    std::fs::write(en_dir.join("app.mf2"), en_mf2).expect("write en/app.mf2");
    std::fs::write(
        de_dir.join("app.mf2"),
        "welcome = Willkommen bei Polyglot\ncheckout = Zur Kasse\n",
    )
    .expect("write de/app.mf2");

    let config_path = root.join("polyglot.toml");
    std::fs::write(
        &config_path,
        format!(
            r#"version = 1

[project]
name = "{name}"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "de"]
source_dir = "locales"
strict = false

[[targets]]
id = "app-i18next"
format = "i18next"
output = "build/i18next"
"#
        ),
    )
    .expect("write mf2 polyglot.toml");
    config_path
}

fn create_workspace_fixture(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let app_a_root = root.join("app-a");
    let app_b_root = root.join("app-b");
    let app_a_cfg = create_mf2_project(&app_a_root, "app-a", false);
    let app_b_cfg = create_ftl_project(&app_b_root, "app-b", false);

    let ws_cfg = root.join("polyglot.toml");
    std::fs::write(
        &ws_cfg,
        r#"version = 1

[workspace]
name = "demo-workspace"
members = ["app-a", "app-b"]
"#,
    )
    .expect("write workspace polyglot.toml");
    (ws_cfg, app_a_cfg, app_b_cfg)
}

fn render_and_settle(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
}

#[gpui_kit::test]
fn empty_studio_welcome_recents_about_and_panel_toggles(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("empty-welcome");
    let proj_cfg = create_mf2_project(dir.path(), "recent-app", false);

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_diagnostics: true,
            show_ai_chat: true,
            ..SavedLayoutState::default()
        },
        recent_projects: vec![proj_cfg.clone()],
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, Vec::new());
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 0);
        assert!(studio.read(cx).is_diagnostics_visible());
        assert!(studio.read(cx).is_ai_chat_visible());
        assert!(window.find("empty-open-btn").visible());
        assert!(window.find("empty-new-btn").visible());
        assert!(window.find("empty-import-btn").visible());
    });

    // Open About dialog via app menu action and dismiss with Escape.
    vcx.dispatch_action(OpenAbout);
    render_and_settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);

    // Toggle sidebar, editor, diagnostics and AI chat panels via menu actions.
    vcx.dispatch_action(ToggleSidebar);
    vcx.dispatch_action(ToggleEditor);
    vcx.dispatch_action(ToggleDiagnosticsPanel);
    vcx.dispatch_action(ToggleAiChatPanel);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_sidebar_visible());
        assert!(!studio.read(cx).is_editor_visible());
        assert!(!studio.read(cx).is_diagnostics_visible());
        assert!(!studio.read(cx).is_ai_chat_visible());
        assert!(studio.read(cx).all_panels_hidden());
        assert!(window.find("empty-open-btn").visible());
        assert!(window.try_find("toolbar-search-box").is_none());
        assert!(window.try_find("toolbar-toggle-ai-assistant").is_none());
    });

    vcx.dispatch_action(ToggleSidebar);
    vcx.dispatch_action(ToggleEditor);
    vcx.dispatch_action(ToggleDiagnosticsPanel);
    vcx.dispatch_action(ToggleAiChatPanel);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_sidebar_visible());
        assert!(studio.read(cx).is_editor_visible());
        assert!(studio.read(cx).is_diagnostics_visible());
        assert!(studio.read(cx).is_ai_chat_visible());
        assert!(!studio.read(cx).all_panels_hidden());
    });

    // Clear recent projects, then open a recent project via action, then close its tab.
    vcx.dispatch_action(ClearRecentProjects);
    render_and_settle(&mut vcx);

    vcx.dispatch_action(OpenRecentProject {
        path: proj_cfg.clone(),
    });
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).open_project_count(), 1);
    });

    vcx.dispatch_action(CloseProjectTab);
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).open_project_count(), 0);
    });
}

#[gpui_kit::test]
fn workspace_and_multi_project_tabs_summary_and_config_editors(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("workspace-tabs");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace_fixture(dir.path());

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_diagnostics: true,
            show_ai_chat: false,
            ..SavedLayoutState::default()
        },
        config_editor_mode: ConfigEditorMode::Gui,
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
        });
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 2);
        assert!(window.find("sidebar-upgrade-pro").visible());
        assert!(window.find(("close-proj-tab", 0usize)).visible());
        assert!(window.find(("close-proj-tab", 1usize)).visible());
    });

    // Cycle project tabs with NextProjectTab and PrevProjectTab actions.
    vcx.dispatch_action(NextProjectTab);
    render_and_settle(&mut vcx);
    vcx.dispatch_action(PrevProjectTab);
    render_and_settle(&mut vcx);

    // Open active project summary via ShowProject action and helper.
    vcx.dispatch_action(ShowProject);
    render_and_settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_active_project_summary(window, cx);
        });
        window.render_frame(cx);
    });

    // Open polyglot.toml in GUI mode, then close via header button.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_editor_file(&app_a_cfg, window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("project-config-close-btn").visible());
    });

    let close_btn_center =
        vcx.update(|window, _cx| window.find("project-config-close-btn").bounds().center());
    vcx.simulate_click(close_btn_center, Modifiers::default());
    render_and_settle(&mut vcx);

    // Right-click a project tab to exercise the tab context menu, then close other tabs.
    let tab_1_pos = vcx.update(|window, _cx| {
        let close_bounds = window.find(("close-proj-tab", 1usize)).bounds();
        point(close_bounds.origin.x - px(20.), close_bounds.center().y)
    });
    vcx.simulate_mouse_down(tab_1_pos, MouseButton::Right, Modifiers::default());
    vcx.simulate_mouse_up(tab_1_pos, MouseButton::Right, Modifiers::default());
    render_and_settle(&mut vcx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.close_other_project_tabs(1, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 1);
    });
}

#[gpui_kit::test]
fn toml_config_editor_renders_and_closes(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("toml-config-editor");
    let app_cfg = create_mf2_project(dir.path(), "toml-app", false);
    let toml_settings = GuiSettings {
        config_editor_mode: ConfigEditorMode::Toml,
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, toml_settings, vec![app_cfg.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
            s.open_editor_file(&app_cfg, window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("project-config-close-btn").visible());
    });

    let close_btn_center =
        vcx.update(|window, _| window.find("project-config-close-btn").bounds().center());
    vcx.simulate_click(close_btn_center, Modifiers::default());
    render_and_settle(&mut vcx);
}

#[gpui_kit::test]
fn source_editor_diagnostics_build_format_and_key_maintenance(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("editor-diagnostics");
    let mf2_root = dir.path().join("mf2-app");
    let ftl_root = dir.path().join("ftl-broken");
    let mf2_cfg = create_mf2_project(&mf2_root, "mf2-app", true);
    let ftl_cfg = create_ftl_project(&ftl_root, "ftl-broken", true);

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_diagnostics: true,
            show_ai_chat: false,
            ..SavedLayoutState::default()
        },
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![mf2_cfg, ftl_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    let en_mf2 = mf2_root.join("locales/en/ui.mf2");
    let broken_ftl = ftl_root.join("locales/en/app.ftl");

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
            s.open_editor_file(&en_mf2, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 2);
        assert!(window.find("close-diagnostics-btn").visible());
    });

    // Switch to the broken FTL project and open its broken source file so error diagnostics render.
    vcx.dispatch_action(NextProjectTab);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_editor_file(&broken_ftl, window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("close-diagnostics-btn").visible());
    });

    // Switch back to mf2-app and trigger BuildProject action.
    vcx.dispatch_action(PrevProjectTab);
    vcx.dispatch_action(BuildProject);
    render_and_settle(&mut vcx);

    // Format project files via Command Palette ("format").
    vcx.simulate_keystrokes(COMMAND_PALETTE_SHORTCUT);
    vcx.simulate_input("format");
    vcx.simulate_keystrokes("enter");
    render_and_settle(&mut vcx);

    // Sync missing keys via action -> Step 1 select project 0 -> Step 2 click confirm.
    vcx.dispatch_action(SyncMissingKeys);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
    });
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("sync-keys-confirm-btn").visible());
    });
    let sync_confirm =
        vcx.update(|window, _| window.find("sync-keys-confirm-btn").bounds().center());
    vcx.simulate_click(sync_confirm, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    // Remove stale keys via action -> Step 1 select project 0 -> Step 2 click confirm.
    vcx.dispatch_action(RemoveStaleKeys);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
    });
    vcx.simulate_keystrokes("enter");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.find("remove-stale-confirm-btn").visible());
    });
    let stale_confirm =
        vcx.update(|window, _| window.find("remove-stale-confirm-btn").bounds().center());
    vcx.simulate_click(stale_confirm, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert!(!studio.read(cx).is_project_action_modal_open());
    });

    // Enforce Protected Terms via action -> Step 1 select project 0 -> Step 2 confirm or dismiss.
    vcx.dispatch_action(EnforceProtectedTerms);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).is_project_action_modal_open());
    });
    vcx.simulate_keystrokes("enter");
    let enforce_confirm = vcx.update(|window, cx| {
        window.render_frame(cx);
        window
            .try_find("enforce-protected-confirm-btn")
            .map(|el| el.bounds().center())
    });
    if let Some(center) = enforce_confirm {
        vcx.simulate_click(center, Modifiers::default());
    } else {
        vcx.simulate_keystrokes("escape");
    }
    render_and_settle(&mut vcx);
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_project_action_modal_open());
    });
}

#[gpui_kit::test]
fn invalid_project_config_renders_error_banner_in_toml_editor(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("invalid-config");
    let cfg_path = dir.path().join("polyglot.toml");
    std::fs::write(&cfg_path, "version = 1\n[project\nbroken_toml = \n")
        .expect("write broken polyglot.toml");

    let (handle, studio) =
        open_studio_with_settings(cx, GuiSettings::default(), vec![cfg_path.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_editor_file(&cfg_path, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 1);
        assert!(window.find(("tree-config-error-warn", 0usize)).visible());
    });
}

#[gpui_kit::test]
fn glossary_view_fixture_and_glossary_wizard_flow(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("glossary-flow");
    let cfg_path = create_mf2_project(dir.path(), "shop", false);

    let mut store = TranslationStore::open_in_memory().expect("open translation store");
    let glossary = store
        .create_glossary(
            "Shop Terminology",
            GlossaryKind::Terminology,
            "en",
            Some("Storefront glossary"),
            false,
            None,
        )
        .expect("create glossary");
    let mut upsert = GlossaryTermUpsert {
        term: "checkout".to_string(),
        ..GlossaryTermUpsert::default()
    };
    upsert
        .translations
        .insert("fr".to_string(), "commande".to_string());
    let terms = store
        .upsert_glossary_terms(&glossary.id, &[upsert], None)
        .expect("upsert glossary terms");
    let glossary = store
        .get_glossary(&glossary.id)
        .expect("get glossary")
        .unwrap_or(glossary);

    let (handle, studio) = open_studio_with_settings(cx, GuiSettings::default(), vec![cfg_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
            s.open_glossary_fixture(glossary, terms, cx);
        });
        window.render_frame(cx);
    });

    // Open New Glossary wizard via menu action, render it, and dismiss with Escape.
    vcx.dispatch_action(NewGlossary);
    render_and_settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
}

#[gpui_kit::test]
fn toolbar_search_popover_empty_no_results_results_and_navigation(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("toolbar-search");
    let cfg_path = create_mf2_project(dir.path(), "search-app", false);

    // 1. Empty studio search shows no-projects state.
    let (empty_handle, empty_studio) =
        open_studio_with_settings(cx, GuiSettings::default(), Vec::new());
    let mut empty_vcx = VisualTestContext::from_window(empty_handle.into(), cx);
    empty_vcx.update(|window, cx| {
        empty_studio.update(cx, |s, cx| {
            s.open_toolbar_search_with_query("hello", window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("toolbar-search-dropdown").visible());
    });
    empty_vcx.simulate_keystrokes("escape");
    render_and_settle(&mut empty_vcx);

    // 2. Compiled project search exercises no-results, matching results, keyboard nav, and clear.
    let (handle, studio) = open_studio_with_settings(cx, GuiSettings::default(), vec![cfg_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
            s.open_toolbar_search_with_query("zzzz_unmatched_query", window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("toolbar-search-dropdown").visible());
    });

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_toolbar_search_with_query("cart", window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("toolbar-search-dropdown").visible());
    });

    vcx.simulate_keystrokes("down up enter");
    render_and_settle(&mut vcx);

    // FocusSearch action and clear button click.
    vcx.dispatch_action(FocusSearch);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_toolbar_search_with_query("hello", window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("toolbar-search-clear-btn").visible());
    });
    let clear_center =
        vcx.update(|window, _| window.find("toolbar-search-clear-btn").bounds().center());
    vcx.simulate_click(clear_center, Modifiers::default());
    render_and_settle(&mut vcx);
}

#[gpui_kit::test]
fn settings_dialog_general_appearance_and_ai_providers_tabs(cx: &mut TestAppContext) {
    let settings = GuiSettings {
        theme: ThemePreference::Dark,
        palette: ThemePalette::Polyglot,
        auto_translate_new_language: false,
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, Vec::new());
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Open Settings via menu action (General tab).
    vcx.dispatch_action(OpenSettings);
    render_and_settle(&mut vcx);

    // Toggle auto-translate setting and exercise max tool rounds clamping.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_auto_translate_new_language(true, cx);
            s.set_ai_max_tool_rounds(0, cx);
            s.set_ai_max_tool_rounds(999, cx);
            s.set_ai_max_tool_rounds(16, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).auto_translate_new_language());
    });

    // Open Appearance tab (index 1) and verify theme/palette UI renders.
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_settings(1, window, cx);
        });
        window.render_frame(cx);
    });

    // Open AI Providers tab (index 2) and render provider rows + search input.
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_settings(2, window, cx);
        });
        window.render_frame(cx);
    });

    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
}

#[gpui_kit::test]
fn ai_chat_panel_no_keys_rich_transcript_and_visibility(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("ai-chat");
    let cfg_path = create_mf2_project(dir.path(), "ai-demo", false);

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_ai_chat: true,
            show_diagnostics: false,
            ..SavedLayoutState::default()
        },
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![cfg_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // 1. Render AI panel in no-keys state first.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_ai_chat_visible());
    });

    // 2. Load a rich AI chat state covering User, all 4 ToolCall statuses, Assistant, and Notices.
    let fixture = AiChatStateFixture {
        selected_model: "openai/gpt-4.1".to_string(),
        groups: vec![AiModelGroupFixture {
            title: "OpenAI".to_string(),
            items: vec![AiModelFixture {
                provider_label: "OpenAI".to_string(),
                model: "gpt-4.1".to_string(),
                spec: "openai/gpt-4.1".to_string(),
            }],
        }],
        entries: vec![
            AiChatEntryFixture::User {
                content: "Translate checkout strings to French".to_string(),
            },
            AiChatEntryFixture::ToolCall {
                call_id: "call-1".to_string(),
                name: "read_file".to_string(),
                summary: "Reading locales/en/ui.mf2".to_string(),
                status: "preparing".to_string(),
                detail: None,
            },
            AiChatEntryFixture::ToolCall {
                call_id: "call-2".to_string(),
                name: "search_project".to_string(),
                summary: "Searching for cart keys".to_string(),
                status: "running".to_string(),
                detail: Some("Query: cart".to_string()),
            },
            AiChatEntryFixture::ToolCall {
                call_id: "call-3".to_string(),
                name: "edit_file".to_string(),
                summary: "Updated locales/fr/ui.mf2".to_string(),
                status: "done".to_string(),
                detail: Some("Wrote 2 keys".to_string()),
            },
            AiChatEntryFixture::ToolCall {
                call_id: "call-4".to_string(),
                name: "compile_project".to_string(),
                summary: "Validation failed".to_string(),
                status: "error".to_string(),
                detail: Some("Syntax error on line 2".to_string()),
            },
            AiChatEntryFixture::Assistant {
                provider_label: "OpenAI".to_string(),
                content: "Updated `locales/fr/ui.mf2` with French translations.".to_string(),
            },
            AiChatEntryFixture::Notice {
                is_error: false,
                content: "Project recompiled cleanly.".to_string(),
            },
            AiChatEntryFixture::Notice {
                is_error: true,
                content: "Rate limit warning.".to_string(),
            },
        ],
    };

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.load_ai_chat_state(fixture, window, cx);
        });
        window.render_frame(cx);
        assert_eq!(
            studio.read(cx).last_ai_user_prompt(),
            Some("Translate checkout strings to French")
        );
        let _ = studio.read(cx).ai_chat_scroll_top();
        let _ = studio.read(cx).toolbar_search_scroll_top();
    });

    // Toggle AI chat visibility via public setter.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_ai_chat_visible(false, cx);
        });
        window.render_frame(cx);
        assert!(!studio.read(cx).is_ai_chat_visible());
        studio.update(cx, |s, cx| {
            s.set_ai_chat_visible(true, cx);
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_ai_chat_visible());
    });
}

#[test]
fn public_studio_helpers_and_workspace_info_snapshot() {
    assert_eq!(format_compile_duration(Duration::from_millis(42)), "42 ms");
    assert_eq!(
        format_compile_duration(Duration::from_millis(1_500)),
        "1.50 s"
    );

    let summary = format_build_notification_summary(2, 1, 3, Duration::from_millis(250));
    assert!(summary.contains("250 ms"));

    // Exercise build_workspace_info_snapshot on a real workspace model.
    let dir = TempTestDir::new("ws-snapshot");
    let (ws_cfg, _, _) = create_workspace_fixture(dir.path());
    let mut model = WorkspaceModel::new();
    model.open_path(&ws_cfg).expect("open workspace in model");

    assert!(build_workspace_info_snapshot(&model, 99).is_none());
    let snap = build_workspace_info_snapshot(&model, 0).expect("workspace snapshot");
    assert_eq!(snap.name, "demo-workspace");
    assert_eq!(snap.projects.len(), 2);
    assert_eq!(snap.projects[0].name, "app-a");
    assert_eq!(snap.projects[1].name, "app-b");
    assert!(!snap.projects[0].output_formats.is_empty());

    // Exercise db_watch_target_set and forward_db_watched_event.
    let db_path = dir.path().join("data").join("polyglot.db");
    let targets = db_watch_target_set(&db_path);
    assert!(targets.contains(&db_path));

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let access_ev = notify::Event {
        kind: notify::EventKind::Access(notify::event::AccessKind::Read),
        paths: vec![db_path.clone()],
        attrs: Default::default(),
    };
    forward_db_watched_event(Ok(access_ev), &targets, &tx);
    assert!(rx.try_recv().is_err());

    let unrelated_ev = notify::Event {
        kind: notify::EventKind::Modify(notify::event::ModifyKind::Data(
            notify::event::DataChange::Content,
        )),
        paths: vec![dir.path().join("other.txt")],
        attrs: Default::default(),
    };
    forward_db_watched_event(Ok(unrelated_ev), &targets, &tx);
    assert!(rx.try_recv().is_err());

    let relevant_ev = notify::Event {
        kind: notify::EventKind::Remove(notify::event::RemoveKind::File),
        paths: vec![db_path],
        attrs: Default::default(),
    };
    forward_db_watched_event(Ok(relevant_ev), &targets, &tx);
    assert!(rx.try_recv().is_ok());
}

#[gpui_kit::test]
fn sidebar_tree_clicks_context_menus_workspace_overview_and_output_files(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("sidebar-tree-nav");
    let (ws_cfg, _, _) = create_workspace_fixture(dir.path());

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_diagnostics: true,
            show_ai_chat: false,
            ..SavedLayoutState::default()
        },
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
        });
        window.render_frame(cx);
        assert_eq!(studio.read(cx).open_project_count(), 2);
    });

    // Click workspace root row (first tree row at top of sidebar) to open Workspace Overview.
    let footer_bounds = vcx.update(|window, _| window.find("sidebar-upgrade-pro").bounds());
    let sidebar_x = footer_bounds.origin.x + px(80.);

    // Click row 0 (Workspace root) -> opens Workspace Summary.
    vcx.simulate_click(point(sidebar_x, px(52.)), Modifiers::default());
    render_and_settle(&mut vcx);

    // If summary-config-btn is visible on Workspace Summary, click it to open Workspace Config Editor.
    let ws_cfg_btn = vcx.update(|window, _| {
        window
            .try_find("summary-config-btn")
            .map(|el| el.bounds().center())
    });
    if let Some(center) = ws_cfg_btn {
        vcx.simulate_click(center, Modifiers::default());
        render_and_settle(&mut vcx);
    }

    // Walk down sidebar rows with left clicks (expanding folders, opening files and outputs)
    // and right clicks (exercising build_tree_context_menu for workspace, project, locale, file, output).
    for row in 0..10 {
        let y = px(52. + (row as f32) * 26.0);
        let pos = point(sidebar_x, y);
        vcx.simulate_click(pos, Modifiers::default());
        render_and_settle(&mut vcx);

        vcx.simulate_mouse_down(pos, MouseButton::Right, Modifiers::default());
        vcx.simulate_mouse_up(pos, MouseButton::Right, Modifiers::default());
        render_and_settle(&mut vcx);
        vcx.simulate_keystrokes("escape");
        render_and_settle(&mut vcx);
    }
}

#[gpui_kit::test]
fn settings_dialog_interactive_switch_palette_and_ai_provider_expansion(cx: &mut TestAppContext) {
    let settings = GuiSettings {
        theme: ThemePreference::Dark,
        palette: ThemePalette::Polyglot,
        auto_translate_new_language: false,
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, Vec::new());
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // Tab 0 (General): toggle auto-translate switch via click.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(0, window, cx));
        window.render_frame(cx);
        assert!(!studio.read(cx).auto_translate_new_language());
    });
    let switch_center = vcx.update(|window, _| {
        window
            .try_find("settings-general-auto-new-lang-switch")
            .map(|el| el.bounds().center())
    });
    if let Some(center) = switch_center {
        vcx.simulate_click(center, Modifiers::default());
        render_and_settle(&mut vcx);
        vcx.update(|_, cx| {
            assert!(studio.read(cx).auto_translate_new_language());
        });
    }

    // Tab 1 (Appearance): click palette rows to exercise apply_theme_palette.
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(1, window, cx));
        window.render_frame(cx);
    });
    for palette_ix in [1usize, 2usize] {
        let opt_center = vcx.update(|window, _| {
            window
                .try_find(("palette-opt", palette_ix))
                .map(|el| el.bounds().center())
        });
        if let Some(center) = opt_center {
            vcx.simulate_click(center, Modifiers::default());
            render_and_settle(&mut vcx);
        }
    }

    // Tab 2 (AI Providers): expand provider row, click Save on empty key, then collapse.
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(2, window, cx));
        window.render_frame(cx);
    });
    let header_center = vcx.update(|window, _| {
        window
            .try_find(("ai-provider-key-header", 0usize))
            .map(|el| el.bounds().center())
    });
    if let Some(center) = header_center {
        vcx.simulate_click(center, Modifiers::default());
        render_and_settle(&mut vcx);

        let save_center = vcx.update(|window, _| {
            window
                .try_find(("save-key-btn", 0usize))
                .map(|el| el.bounds().center())
        });
        if let Some(save_pos) = save_center {
            vcx.simulate_click(save_pos, Modifiers::default());
            render_and_settle(&mut vcx);
        }

        vcx.simulate_click(center, Modifiers::default());
        render_and_settle(&mut vcx);
    }

    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);
}

#[gpui_kit::test]
fn ai_chat_buttons_configure_keys_clear_chat_and_quick_prompts(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("ai-chat-buttons");
    let cfg_path = create_mf2_project(dir.path(), "ai-btns", false);

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_ai_chat: true,
            show_diagnostics: false,
            ..SavedLayoutState::default()
        },
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![cfg_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
        window.render_frame(cx);
        assert!(window.find("no-keys-configure-btn").visible());
        assert!(window.find("no-keys-refresh-btn").visible());
    });

    // Click "Configure API Keys" -> opens Settings dialog, then dismiss with Escape.
    let cfg_btn = vcx.update(|window, _| window.find("no-keys-configure-btn").bounds().center());
    vcx.simulate_click(cfg_btn, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    render_and_settle(&mut vcx);

    // Click "Refresh Models" button in no-keys panel.
    let refresh_btn = vcx.update(|window, _| window.find("no-keys-refresh-btn").bounds().center());
    vcx.simulate_click(refresh_btn, Modifiers::default());
    render_and_settle(&mut vcx);

    // Load empty chat with a model so quick prompts render.
    let empty_chat = AiChatStateFixture {
        selected_model: "openai/gpt-4.1".to_string(),
        groups: vec![AiModelGroupFixture {
            title: "OpenAI".to_string(),
            items: vec![AiModelFixture {
                provider_label: "OpenAI".to_string(),
                model: "gpt-4.1".to_string(),
                spec: "openai/gpt-4.1".to_string(),
            }],
        }],
        entries: Vec::new(),
    };
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.load_ai_chat_state(empty_chat, window, cx));
        window.render_frame(cx);
        assert!(window.find("ai-open-keys-btn").visible());
        assert!(window.find("ai-refresh-models-btn").visible());
        assert!(window.find("chat-send-btn").visible());
        assert!(window.find("close-ai-chat-btn").visible());
    });

    // Load non-empty chat, then click Clear Chat button and verify transcript clears.
    let populated_chat = AiChatStateFixture {
        selected_model: "openai/gpt-4.1".to_string(),
        groups: vec![AiModelGroupFixture {
            title: "OpenAI".to_string(),
            items: vec![AiModelFixture {
                provider_label: "OpenAI".to_string(),
                model: "gpt-4.1".to_string(),
                spec: "openai/gpt-4.1".to_string(),
            }],
        }],
        entries: vec![AiChatEntryFixture::User {
            content: "Audit translations".to_string(),
        }],
    };
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.load_ai_chat_state(populated_chat, window, cx));
        window.render_frame(cx);
        assert_eq!(
            studio.read(cx).last_ai_user_prompt(),
            Some("Audit translations")
        );
        assert!(window.find("clear-ai-chat-btn").visible());
    });

    let clear_btn = vcx.update(|window, _| window.find("clear-ai-chat-btn").bounds().center());
    vcx.simulate_click(clear_btn, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).last_ai_user_prompt(), None);
    });

    // Click panel close button on AI chat header.
    let close_ai = vcx.update(|window, _| window.find("close-ai-chat-btn").bounds().center());
    vcx.simulate_click(close_ai, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert!(!studio.read(cx).is_ai_chat_visible());
    });
}

#[gpui_kit::test]
fn delete_message_dialog_cancel_confirm_and_diagnostics_close(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("delete-msg-dialog");
    let cfg_path = create_mf2_project(dir.path(), "del-app", false);
    let en_mf2 = dir.path().join("locales/en/ui.mf2");

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_diagnostics: true,
            show_ai_chat: false,
            ..SavedLayoutState::default()
        },
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![cfg_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
            s.open_delete_message_dialog(Some(0), "cart".to_string(), window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("delete-message-cancel-btn").visible());
        assert!(window.find("delete-message-confirm-btn").visible());
    });

    // Cancel first -> message remains on disk.
    let cancel_pos =
        vcx.update(|window, _| window.find("delete-message-cancel-btn").bounds().center());
    vcx.simulate_click(cancel_pos, Modifiers::default());
    render_and_settle(&mut vcx);
    assert!(
        std::fs::read_to_string(&en_mf2)
            .expect("read en/ui.mf2")
            .contains("cart =")
    );

    // Re-open and confirm -> message is deleted from disk.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_message_dialog(Some(0), "cart".to_string(), window, cx);
        });
        window.render_frame(cx);
        assert!(window.find("delete-message-confirm-btn").visible());
    });
    let confirm_pos =
        vcx.update(|window, _| window.find("delete-message-confirm-btn").bounds().center());
    vcx.simulate_click(confirm_pos, Modifiers::default());
    render_and_settle(&mut vcx);
    assert!(
        !std::fs::read_to_string(&en_mf2)
            .expect("read en/ui.mf2")
            .contains("cart =")
    );

    // Close diagnostics panel via its header close button.
    let close_diag = vcx.update(|window, _| window.find("close-diagnostics-btn").bounds().center());
    vcx.simulate_click(close_diag, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert!(!studio.read(cx).is_diagnostics_visible());
    });
}

#[gpui_kit::test]
fn many_project_tabs_overflow_menu_and_close_button(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("many-tabs");
    let mut paths = Vec::new();
    for i in 0..8 {
        let p_root = dir.path().join(format!("project-number-{i:02}"));
        paths.push(create_mf2_project(
            &p_root,
            &format!("project-number-{i:02}"),
            false,
        ));
    }

    let (handle, studio) = open_studio_with_settings(cx, GuiSettings::default(), paths);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).open_project_count(), 8);
    });

    // Click overflow button if tab bar overflowed, then dismiss.
    let overflow_btn = vcx.update(|window, _| {
        window
            .try_find("overflow-project-tabs-btn")
            .map(|el| el.bounds().center())
    });
    if let Some(center) = overflow_btn {
        vcx.simulate_click(center, Modifiers::default());
        render_and_settle(&mut vcx);
        vcx.simulate_keystrokes("escape");
        render_and_settle(&mut vcx);
    }

    // Cycle tabs and close the active tab via CloseProjectTab action.
    vcx.dispatch_action(NextProjectTab);
    render_and_settle(&mut vcx);
    vcx.dispatch_action(CloseProjectTab);
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).open_project_count(), 7);
    });
}

#[gpui_kit::test]
fn diagnostics_panel_jumps_to_primary_and_related_definitions(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("diag-jump-def");
    let config_path = create_mf2_project(dir.path(), "DiagJumpProject", true);
    let en_file = dir.path().join("locales/en/ui.mf2");
    let mut settings = GuiSettings::default();
    settings.layout.show_diagnostics = true;

    let (handle, studio) = open_studio_with_settings(cx, settings, vec![config_path.clone()]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    render_and_settle(&mut vcx);

    // Trigger a build so W013 (MissingLocaleMessage) diagnostics are populated with related spans.
    vcx.dispatch_action(BuildProject);
    render_and_settle(&mut vcx);

    let missing_diag = vcx.update(|_, cx| {
        studio
            .read(cx)
            .active_diagnostics()
            .into_iter()
            .find(|d| d.code == polyglot_lib::WarningCode::MissingLocaleMessage)
            .expect("expected MissingLocaleMessage diagnostic")
    });
    assert!(missing_diag.primary_span().is_none());
    assert_eq!(missing_diag.related.len(), 1);

    // With prefer_message_editor enabled (the default), jumping to a MissingLocaleMessage
    // diagnostic opens the corresponding Project Summary view and split Message Editor.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.jump_to_diagnostic(&missing_diag, window, cx);
        });
    });
    render_and_settle(&mut vcx);

    vcx.update(|_, cx| {
        let s = studio.read(cx);
        assert!(s.is_message_editor_panel_open());
        assert_eq!(s.active_file(), None);
        assert!(s.message_editor_panel().read(cx).current_key().is_some());
    });

    // When prefer_message_editor is disabled, jumping to the same diagnostic opens the raw
    // source file in the text editor instead.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_prefer_message_editor(false, cx);
            s.jump_to_diagnostic(&missing_diag, window, cx);
        });
    });
    render_and_settle(&mut vcx);

    vcx.update(|_, cx| {
        let active_file = studio
            .read(cx)
            .active_file()
            .expect("active file after jump_to_diagnostic");
        assert_eq!(active_file, en_file.as_path());
    });

    // Re-enable prefer_message_editor and verify polyglot.toml still falls back to raw TOML.
    vcx.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.set_prefer_message_editor(true, cx);
            s.set_editor_visible(false, cx);
        });
        assert!(!studio.read(cx).is_editor_visible());
    });
    let toml_span = polyglot_lib::SpanInfo {
        file: Some(config_path.clone()),
        line: Some(1),
        column: Some(1),
        byte_range: None,
    };
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.jump_to_span(&toml_span, window, cx);
        });
    });
    render_and_settle(&mut vcx);

    vcx.update(|_, cx| {
        assert!(studio.read(cx).is_editor_visible());
        assert_eq!(studio.read(cx).active_file(), Some(config_path.as_path()));
    });
}

#[gpui_kit::test]
fn diagnostics_panel_groups_multi_locale_warnings_and_toggles_expansion(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("diag-groups");
    let root = dir.path().join("MultiLocaleProj");
    for loc in ["en", "fr", "de"] {
        std::fs::create_dir_all(root.join("locales").join(loc)).expect("create locale dir");
    }
    std::fs::write(
        root.join("locales/en/ui.mf2"),
        "# Greeting comment\nhello = Hello\n# New key missing in fr and de\nonly_en = Only in English\n",
    )
    .expect("write en/ui.mf2");
    std::fs::write(
        root.join("locales/fr/ui.mf2"),
        "# Commentaire\nhello = Bonjour\n",
    )
    .expect("write fr/ui.mf2");
    std::fs::write(
        root.join("locales/de/ui.mf2"),
        "# Kommentar\nhello = Hallo\n",
    )
    .expect("write de/ui.mf2");

    let config_path = root.join("polyglot.toml");
    std::fs::write(
        &config_path,
        r#"version = 1

[project]
name = "MultiLocaleProj"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr", "de"]

[[targets]]
id = "next"
format = "next_intl"
output = "build/next"
include_comments = true

[[targets]]
id = "i18next"
format = "i18next"
output = "build/i18next"
include_comments = true
"#,
    )
    .expect("write polyglot.toml");

    let settings = GuiSettings {
        layout: SavedLayoutState {
            show_diagnostics: true,
            show_ai_chat: false,
            ..SavedLayoutState::default()
        },
        ..GuiSettings::default()
    };
    let (handle, studio) = open_studio_with_settings(cx, settings, vec![config_path]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
        });
        window.render_frame(cx);
    });

    let missing_group_key = vcx.update(|_, cx| {
        let diags = studio.read(cx).active_diagnostics();
        let w013_count = diags
            .iter()
            .filter(|d| d.code == polyglot_lib::WarningCode::MissingLocaleMessage)
            .count();
        // 1 missing key across 2 target locales (fr, de) — NOT duplicated across the 2 targets.
        assert_eq!(w013_count, 2);
        let first_w013 = diags
            .iter()
            .find(|d| d.code == polyglot_lib::WarningCode::MissingLocaleMessage)
            .expect("W013 diagnostic");
        polyglot_gui::diagnostics_groups::diagnostic_group_key(first_w013)
    });

    vcx.update(|window, cx| {
        assert!(
            !studio
                .read(cx)
                .is_diagnostic_group_expanded(&missing_group_key)
        );
        studio.update(cx, |s, cx| {
            s.toggle_diagnostic_group(missing_group_key.clone(), cx);
        });
        window.render_frame(cx);
        assert!(
            studio
                .read(cx)
                .is_diagnostic_group_expanded(&missing_group_key)
        );

        studio.update(cx, |s, cx| {
            s.toggle_diagnostic_group(missing_group_key.clone(), cx);
        });
        window.render_frame(cx);
        assert!(
            !studio
                .read(cx)
                .is_diagnostic_group_expanded(&missing_group_key)
        );
    });
}

#[gpui_kit::test]
fn new_empty_window_shows_only_launch_screen_and_restores_panels_on_open(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("new-empty-win");
    let config_path = create_mf2_project(dir.path(), "LaunchRestoreProj", false);

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(false, false, &[], cx);
    });
    let mut studio = None;
    let handle = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| PolyglotStudio::new_isolated_empty_window(window, cx));
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let studio = studio.expect("studio entity created");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(studio.read(cx).all_panels_hidden());
        assert!(window.find("empty-open-btn").visible());
        assert!(window.try_find("toolbar-search-box").is_none());
        assert!(window.try_find("toolbar-toggle-ai-assistant").is_none());
    });

    // Opening a project restores the workspace panels and toolbar.
    vcx.update(|window, cx| {
        studio
            .update(cx, |s, cx| s.open_project_path(&config_path, window, cx))
            .expect("open project from launch screen");
    });
    render_and_settle(&mut vcx);

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).all_panels_hidden());
        assert!(studio.read(cx).is_sidebar_visible());
        assert!(studio.read(cx).is_editor_visible());
        assert!(window.try_find("toolbar-toggle-ai-assistant").is_some());
    });

    // Clicking the toolbar AI assistant button toggles the AI assistant sidebar.
    let was_ai_visible = vcx.update(|_, cx| studio.read(cx).is_ai_chat_visible());
    let btn_center = vcx.update(|window, cx| {
        window.render_frame(cx);
        window.find("toolbar-toggle-ai-assistant").bounds().center()
    });
    vcx.simulate_click(btn_center, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).is_ai_chat_visible(), !was_ai_visible);
    });
    vcx.simulate_click(btn_center, Modifiers::default());
    render_and_settle(&mut vcx);
    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).is_ai_chat_visible(), was_ai_visible);
    });
}

#[gpui_kit::test]
fn ai_prompts_editor_visual_markdown_quick_prompts_and_reset(cx: &mut TestAppContext) {
    use polyglot_gui::ai::prompts_store::SystemPromptMode;
    use polyglot_gui::prompts_editor::{PromptsEditorMode, PromptsEditorTab};

    let tmp = TempTestDir::new("ai-prompts-editor");
    let proj_cfg = create_mf2_project(tmp.path(), "prompts-app", false);
    let (window, view) = open_studio_with_settings(cx, GuiSettings::default(), vec![proj_cfg]);

    // Open the AI Prompts editor from the studio and verify Visual System Prompt tab.
    let _ = window.update(cx, |_, window, cx| {
        view.update(cx, |s, cx| {
            s.open_prompts_editor(PromptsEditorTab::System, window, cx);
        });
    });
    cx.run_until_parked();

    let editor = view.read_with(cx, |s, _| {
        assert!(s.is_prompts_editor_open());
        s.prompts_editor()
    });

    // Switch System Prompt mode to Replace and toggle preview.
    let _ = window.update(cx, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            assert_eq!(ed.active_tab(), PromptsEditorTab::System);
            assert_eq!(ed.mode(), PromptsEditorMode::Visual);
            ed.set_system_mode(SystemPromptMode::Replace, window, cx);
            ed.toggle_preview(cx);
        });
    });
    cx.run_until_parked();

    editor.read_with(cx, |ed, _| {
        assert_eq!(ed.system_mode(), SystemPromptMode::Replace);
        assert!(ed.is_preview_visible());
    });

    // Toggle to Raw Markdown mode and verify frontmatter reflects Replace mode.
    let _ = window.update(cx, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            ed.set_mode(PromptsEditorMode::Markdown, window, cx);
        });
    });
    cx.run_until_parked();

    let sys_md = editor.read_with(cx, |ed, cx| {
        assert_eq!(ed.mode(), PromptsEditorMode::Markdown);
        ed.current_markdown_for_tab(PromptsEditorTab::System, cx)
    });
    assert!(sys_md.contains("mode: replace"));

    // Switch to Quick Prompts tab in Visual mode, add, reorder and delete a quick prompt.
    let _ = window.update(cx, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            ed.set_active_tab(PromptsEditorTab::QuickPrompts, window, cx);
            ed.set_mode(PromptsEditorMode::Visual, window, cx);
        });
    });
    cx.run_until_parked();

    let initial_count = editor.read_with(cx, |ed, _| ed.quick_prompt_count());
    assert_eq!(initial_count, 5);

    let _ = window.update(cx, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            ed.add_quick_prompt(window, cx);
            ed.move_quick_prompt(1, -1, window, cx);
            ed.delete_quick_prompt(0, window, cx);
        });
    });
    cx.run_until_parked();

    editor.read_with(cx, |ed, _| {
        assert_eq!(ed.quick_prompt_count(), 5);
    });

    // Reset both prompt files to built-in defaults and close the editor.
    let _ = window.update(cx, |_, window, cx| {
        view.update(cx, |s, cx| {
            s.reset_ai_prompt_file(PromptsEditorTab::System, window, cx);
            s.reset_ai_prompt_file(PromptsEditorTab::QuickPrompts, window, cx);
            s.close_prompts_editor(cx);
        });
    });
    cx.run_until_parked();

    view.read_with(cx, |s, _| {
        assert!(!s.is_prompts_editor_open());
        assert_eq!(s.effective_quick_prompts_list().len(), 5);
    });
    editor.read_with(cx, |ed, _| {
        assert_eq!(ed.system_mode(), SystemPromptMode::Append);
    });
}

#[gpui_kit::test]
fn nested_source_folders_and_plain_text_files_workflow(cx: &mut TestAppContext) {
    use polyglot_gui::project_action_modal::{ProjectActionKind, new_source_file_extensions};
    use polyglot_gui::workspace_model::{TreeNodeKind, WorkspaceModel, normalize_folder_name};

    assert!(normalize_folder_name("prompts").is_ok());
    assert!(normalize_folder_name("").is_err());
    assert!(normalize_folder_name("a/b").is_err());
    assert!(normalize_folder_name("../bad").is_err());
    assert!(new_source_file_extensions("mf2").contains(&"md"));
    assert!(new_source_file_extensions("ftl").contains(&"txt"));

    let tmp = TempTestDir::new("nested-folders-and-md");
    let proj_cfg = create_mf2_project(tmp.path(), "nested-app", false);

    // Exercise WorkspaceModel folder + plain-text file CRUD and hierarchical tree building.
    let mut model = WorkspaceModel::new();
    let _ = model.open_path(&proj_cfg).expect("open project");

    let prompts_dir = model
        .create_locale_folder(0, "en", None, "prompts")
        .expect("create prompts folder");
    assert!(prompts_dir.is_dir());

    let md_path = model
        .create_locale_file_in(0, "en", Some(&prompts_dir), "system", "md")
        .expect("create system.md");
    assert!(md_path.ends_with("locales/en/prompts/system.md"));

    // Rename plain-text file preserves .md extension.
    let renamed_md = model
        .rename_locale_file(0, "en", &md_path, "assistant")
        .expect("rename system.md");
    assert!(renamed_md.ends_with("locales/en/prompts/assistant.md"));

    // Tree descriptors contain a SourceFolder node for `prompts` with `assistant.md` inside.
    let tree = model.build_tree_descriptors();
    let has_folder = model.node_lookup.values().any(|k| {
        matches!(
            k,
            TreeNodeKind::SourceFolder { locale, rel_path, .. }
            if locale == "en" && rel_path == std::path::Path::new("prompts")
        )
    });
    assert!(has_folder, "expected SourceFolder in tree: {tree:?}");

    // Rename and delete folder.
    let renamed_dir = model
        .rename_locale_folder(0, "en", &prompts_dir, "ai-prompts")
        .expect("rename folder");
    assert!(renamed_dir.is_dir());
    let _ = model
        .delete_locale_folder(0, &renamed_dir)
        .expect("delete folder");
    assert!(!renamed_dir.exists());

    // Headless Studio flow: open ProjectActionModal for NewFolder and NewSourceFile (.md).
    let (window, view) = open_studio_with_settings(cx, GuiSettings::default(), vec![proj_cfg]);
    let _ = window.update(cx, |_, window, cx| {
        view.update(cx, |s, cx| {
            s.open_project_action_modal_for_project(ProjectActionKind::NewFolder, 0, window, cx);
        });
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.is_project_action_modal_open()));

    let _ = window.update(cx, |_, window, cx| {
        view.update(cx, |s, cx| {
            s.open_project_action_modal_for_project(
                ProjectActionKind::NewSourceFile,
                0,
                window,
                cx,
            );
        });
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |s, _| s.is_project_action_modal_open()));
}

#[gpui_kit::test]
fn clicking_project_tab_stops_mouse_down_propagation_and_switches_tab(cx: &mut TestAppContext) {
    let dir = TempTestDir::new("tab-click-windows-titlebar");
    let proj_a = create_mf2_project(&dir.path().join("alpha"), "Alpha", false);
    let proj_b = create_mf2_project(&dir.path().join("beta"), "Beta", false);

    let (handle, studio) =
        open_studio_with_settings(cx, GuiSettings::default(), vec![proj_a, proj_b]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    render_and_settle(&mut vcx);

    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).open_project_count(), 2);
        assert_eq!(studio.read(cx).active_project_index(), Some(1));
    });

    let tab0_center = vcx
        .update(|window, _| {
            window
                .try_find(("project-tab", 0usize))
                .map(|el| el.bounds().center())
        })
        .expect("first project tab should be rendered");

    // Dispatch MouseDown directly so we can assert `propagate == false` (required on Windows
    // so `WM_NCLBUTTONDOWN(HTCAPTION)` inside TitleBar does not swallow `WM_NCLBUTTONUP`).
    let down_result = vcx.update(|window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: tab0_center,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        )
    });
    assert!(
        !down_result.propagate,
        "project tab MouseDown must stop propagation inside TitleBar"
    );
    assert!(
        down_result.default_prevented,
        "project tab MouseDown must prevent default TitleBar window drag"
    );

    vcx.update(|window, cx| {
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: tab0_center,
                modifiers: Modifiers::default(),
                click_count: 1,
            }),
            cx,
        );
    });
    render_and_settle(&mut vcx);

    vcx.update(|_, cx| {
        assert_eq!(studio.read(cx).active_project_index(), Some(0));
    });
}

#[gpui_kit::test]
fn sandbox_progress_modal_suppressed_on_launch_screen_only(cx: &mut TestAppContext) {
    use polyglot_gui::sandbox::SandboxProgress;

    let tmp = TempTestDir::new("sandbox-progress-overlay");
    let config_path = create_mf2_project(tmp.path(), "sandbox-prog-app", false);

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(false, false, &[], cx);
    });
    let mut studio: Option<Entity<PolyglotStudio>> = None;
    let handle = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| PolyglotStudio::new_isolated_empty_window(window, cx));
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let studio = studio.expect("studio entity created");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    // On the launch screen, sandbox progress renders inline without the modal overlay.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_sandbox_progress_for_test(
                SandboxProgress::Downloading {
                    downloaded: 50,
                    total: Some(100),
                },
                cx,
            );
        });
        window.render_frame(cx);
        assert!(studio.read(cx).is_launch_view_visible());
        assert!(window.find("empty-sandbox-cancel-btn").visible());
        assert!(window.try_find("archive-progress-overlay").is_none());
    });

    // Once a project is open (launch view hidden), sandbox progress shows the modal overlay.
    vcx.update(|window, cx| {
        studio
            .update(cx, |s, cx| s.open_project_path(&config_path, window, cx))
            .expect("open project");
    });
    render_and_settle(&mut vcx);

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(!studio.read(cx).is_launch_view_visible());
        assert!(window.find("archive-progress-overlay").visible());
        assert!(window.try_find("empty-sandbox-cancel-btn").is_none());
    });

    // Clearing progress hides the modal overlay.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_sandbox_progress_for_test(SandboxProgress::Idle, cx);
        });
        window.render_frame(cx);
        assert!(window.try_find("archive-progress-overlay").is_none());
    });
}

#[gpui_kit::test]
fn delete_sandbox_removes_directory_and_notifies_without_confirmation(cx: &mut TestAppContext) {
    use polyglot_gui::sandbox::default_sandbox;

    let tmp = TempTestDir::new("sandbox-delete");
    let sandbox_dir = tmp.path().join("todo");
    std::fs::create_dir_all(&sandbox_dir).expect("create fake sandbox dir");
    let config_path = create_mf2_project(&sandbox_dir, "TodoSandbox", false);
    assert!(config_path.is_file());

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(false, false, &[], cx);
    });
    let mut studio: Option<Entity<PolyglotStudio>> = None;
    let handle = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| PolyglotStudio::new_isolated_empty_window(window, cx));
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let studio = studio.expect("studio entity created");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.delete_sandbox_at_dir_for_test(default_sandbox(), sandbox_dir.clone(), window, cx);
        });
        window.render_frame(cx);
    });

    assert!(
        !sandbox_dir.exists(),
        "sandbox directory should be deleted from disk immediately without a confirmation dialog"
    );
}

#[gpui_kit::test]
fn accept_as_translated_and_loanword_glossary_setting_workflow(cx: &mut TestAppContext) {
    let tmp = TempTestDir::new("approved-identical-gui");
    let proj_dir = tmp.path().join("loanword-app");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/fr")).unwrap();
    let cfg_path = proj_dir.join("polyglot.toml");
    std::fs::write(
        &cfg_path,
        r#"version = 1

[project]
name = "LoanwordApp"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/en/ui.mf2"), "services = Services\n").unwrap();
    std::fs::write(proj_dir.join("locales/fr/ui.mf2"), "services = Services\n").unwrap();

    // Prompt builder includes glossary management instructions only when enabled.
    let prompt_off = polyglot_gui::ai::prompts_store::build_translate_all_prompt(false);
    let prompt_on = polyglot_gui::ai::prompts_store::build_translate_all_prompt(true);
    assert!(prompt_off.contains("approved_identical"));
    assert!(!prompt_off.contains("upsert_glossary_terms"));
    assert!(prompt_on.contains("upsert_glossary_terms"));

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(false, false, &[], cx);
    });
    let mut studio: Option<Entity<PolyglotStudio>> = None;
    let handle = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view =
                cx.new(|cx| PolyglotStudio::new_isolated(vec![cfg_path.clone()], window, cx));
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let studio = studio.expect("studio entity created");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    render_and_settle(&mut vcx);

    // Default setting is false; toggling persists in studio state.
    vcx.update(|_, cx| {
        assert!(!studio.read(cx).auto_manage_terminology_loanwords());
        studio.update(cx, |s, cx| {
            s.set_auto_manage_terminology_loanwords(true, cx);
        });
        assert!(studio.read(cx).auto_manage_terminology_loanwords());
        studio.update(cx, |s, cx| {
            s.set_auto_manage_terminology_loanwords(false, cx);
        });
        assert!(!studio.read(cx).auto_manage_terminology_loanwords());
    });

    // Accept `fr` as translated -> materializes `glossaries/terminology.json` on disk.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_entry_approved_identical_for_test(Some(0), "services", "fr", true, window, cx);
        });
        window.render_frame(cx);
    });
    assert!(
        proj_dir.join("glossaries/terminology.json").is_file(),
        "manual Accept as translated should materialize plain loan word to glossaries/terminology.json"
    );

    // Mark as untranslated -> revokes approval and removes the identical mapping from disk glossary.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_entry_approved_identical_for_test(Some(0), "services", "fr", false, window, cx);
        });
        window.render_frame(cx);
    });
    let disk_json = std::fs::read_to_string(proj_dir.join("glossaries/terminology.json")).unwrap();
    assert!(
        !disk_json.contains("\"Services\""),
        "Mark as untranslated should remove the identical loan word mapping: {disk_json}"
    );
}

#[gpui_kit::test]
fn update_translations_action_opens_scope_modal_and_syncs_before_ai(cx: &mut TestAppContext) {
    use polyglot_gui::app_menu::UpdateTranslations;

    let prompt_off = polyglot_gui::ai::prompts_store::build_update_translations_prompt(false);
    let prompt_on = polyglot_gui::ai::prompts_store::build_update_translations_prompt(true);
    assert!(prompt_off.contains("already been synchronized"));
    assert!(prompt_off.contains("approved_identical"));
    assert!(!prompt_off.contains("upsert_glossary_terms"));
    assert!(prompt_on.contains("upsert_glossary_terms"));

    let tmp = TempTestDir::new("update-translations-flow");
    let proj_dir = tmp.path().join("sync-before-ai");
    std::fs::create_dir_all(proj_dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(proj_dir.join("locales/fr")).unwrap();
    let cfg_path = proj_dir.join("polyglot.toml");
    std::fs::write(
        &cfg_path,
        r#"version = 1

[project]
name = "SyncBeforeAi"
source_format = "icu_v2"
source_locale = "en"
locales = ["en", "fr"]
source_dir = "locales"
"#,
    )
    .unwrap();
    std::fs::write(
        proj_dir.join("locales/en/ui.mf2"),
        "hello = Hello\nmissing-key = Needs sync\n",
    )
    .unwrap();
    std::fs::write(proj_dir.join("locales/fr/ui.mf2"), "hello = Bonjour\n").unwrap();

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(false, false, &[], cx);
    });
    let mut studio: Option<Entity<PolyglotStudio>> = None;
    let handle = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view =
                cx.new(|cx| PolyglotStudio::new_isolated(vec![cfg_path.clone()], window, cx));
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let studio = studio.expect("studio entity created");
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    render_and_settle(&mut vcx);

    vcx.update(|_, cx| {
        studio.update(cx, |s, cx| s.set_ai_chat_visible(false, cx));
    });
    render_and_settle(&mut vcx);

    // Dispatch UpdateTranslations action (same as Translate menu item / primary+alt+t).
    vcx.dispatch_action(UpdateTranslations);
    render_and_settle(&mut vcx);

    // Step 1: select the scope in ProjectActionModal.
    let project_row_center = vcx.update(|window, cx| {
        window.render_frame(cx);
        window.find("project-action-project-0").bounds().center()
    });
    vcx.simulate_click(project_row_center, Modifiers::default());
    render_and_settle(&mut vcx);

    // Step 2: confirmation step shows sync + AI update details.
    let confirm_center = vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .find("project-action-update-translations-step")
                .visible()
        );
        window
            .find("update-translations-confirm-btn")
            .bounds()
            .center()
    });

    // Confirming runs deterministic key sync and opens the AI assistant sidebar.
    vcx.simulate_click(confirm_center, Modifiers::default());
    render_and_settle(&mut vcx);

    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find("project-action-update-translations-step")
                .is_none()
        );
        assert!(
            studio.read(cx).is_ai_chat_visible(),
            "AI assistant sidebar should open after deterministic key sync completes"
        );
    });

    let fr_after = std::fs::read_to_string(proj_dir.join("locales/fr/ui.mf2")).unwrap();
    assert!(
        fr_after.contains("missing-key"),
        "missing key should be deterministically synced to disk before AI translates: {fr_after}"
    );
}
