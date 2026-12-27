//! Targeted headless GPUI integration tests covering dialogs, context menus, settings tabs,
//! glossary/term workflows, AI chat streaming events, editor actions, and watcher edge cases.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, IntoElement, ParentElement as _, TestAppContext,
    VisualTestContext, Window, WindowHandle, div, px, size,
};
use polyglot_gui::ai::agent::{AgentEvent, TokenUsage};
use polyglot_gui::ai::providers::{ModelChoice, ProviderInfo, ProviderModels};
use polyglot_gui::ai::tools::ToolUiEffect;
use polyglot_gui::app_menu::OpenRecentProject;
use polyglot_gui::project_action_modal::ProjectActionKind;
use polyglot_gui::sandbox::SandboxProgress;
use polyglot_gui::settings::GuiSettings;
use polyglot_gui::{
    AppBrand, DockLayoutState, ExtensionSettingsTab, PolyglotStudio, StudioExtension,
    install_extension,
};
use polyglot_lib::{
    GlossaryKind, GlossaryScope, GlossaryTermUpsert, TargetFormat, TranslationStore,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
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
            "polyglot-cov-boost-{prefix}-{}-{id}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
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

fn create_mf2_project(root: &Path, name: &str) -> PathBuf {
    let en_dir = root.join("locales/en");
    let fr_dir = root.join("locales/fr");
    let sub_dir = en_dir.join("nested");
    std::fs::create_dir_all(&sub_dir).expect("create nested dir");
    std::fs::create_dir_all(&fr_dir).expect("create fr dir");
    std::fs::write(
        en_dir.join("ui.mf2"),
        "hello = Hello World\nbye = Goodbye\ncart = Shopping Cart\n",
    )
    .expect("write en/ui.mf2");
    std::fs::write(sub_dir.join("deep.mf2"), "deep = Deep message\n").expect("write deep.mf2");
    std::fs::write(fr_dir.join("ui.mf2"), "hello = Bonjour\n").expect("write fr/ui.mf2");

    let cfg = root.join("polyglot.toml");
    std::fs::write(
        &cfg,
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
    cfg
}

fn create_workspace(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let a = create_mf2_project(&root.join("app-a"), "app-a");
    let b = create_mf2_project(&root.join("app-b"), "app-b");
    let ws = root.join("polyglot.toml");
    std::fs::write(
        &ws,
        r#"version = 1

[workspace]
name = "boost-workspace"
members = ["app-a", "app-b"]
"#,
    )
    .expect("write workspace toml");
    (ws, a, b)
}

fn open_studio(
    cx: &mut TestAppContext,
    dock: DockLayoutState,
    initial_paths: Vec<PathBuf>,
) -> (WindowHandle<Root>, Entity<PolyglotStudio>) {
    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        polyglot_gui::app_menu::init_app_menu(dock.show_diagnostics, dock.show_ai_chat, &[], cx);
    });
    let mut studio = None;
    let window = cx.open_window(
        size(px(1440.), px(900.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| {
                PolyglotStudio::new_isolated_with_layout(
                    GuiSettings::default(),
                    dock,
                    initial_paths,
                    window,
                    cx,
                )
            });
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    (window, studio.expect("studio created"))
}

fn settle(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.render_frame(cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.render_frame(cx));
}

#[gpui_kit::test]
fn dialogs_full_lifecycle_file_folder_locale_target_and_info(cx: &mut TestAppContext) {
    let dir = TempDir::new("dialogs");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace(dir.path());
    let app_a_root = app_a_cfg.parent().unwrap().to_path_buf();

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
    });
    settle(&mut vcx);

    // 1. Project Info & Workspace Info dialogs + close buttons.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_project_info_dialog_for_test(0, window, cx)
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("project-info-close-btn", cx));
    settle(&mut vcx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_workspace_info_dialog_for_test(0, window, cx)
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("workspace-info-close-btn", cx));
    settle(&mut vcx);

    // 2. New File dialog (render + invalid submit error + valid submit).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_new_file_dialog_for_test(0, "en".to_string(), None, window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_new_locale_file_for_test(0, "en", None, "", Some("mf2"), window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_new_locale_file_for_test(0, "en", None, "extra", Some("mf2"), window, cx);
        });
    });
    settle(&mut vcx);
    let created_file = app_a_root.join("locales/en/extra.mf2");
    assert!(created_file.is_file());

    // 3. Rename File dialog (error + valid rename while active).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_rename_file_dialog_for_test(
                0,
                "en".to_string(),
                created_file.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_rename_locale_file_for_test(0, "en", &created_file, "", window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_rename_locale_file_for_test(
                0,
                "en",
                &created_file,
                "extra_renamed.mf2",
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    let renamed_file = app_a_root.join("locales/en/extra_renamed.mf2");
    assert!(renamed_file.is_file());

    // 4. Delete File dialog + confirm button.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_file_dialog_for_test(
                0,
                "en".to_string(),
                renamed_file.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("delete-file-confirm-btn", cx));
    settle(&mut vcx);
    assert!(!renamed_file.exists());

    // 5. New Folder dialog (error + valid folder).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_new_folder_dialog_for_test(0, "en".to_string(), None, window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_new_locale_folder_for_test(0, "en", None, "", window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_new_locale_folder_for_test(0, "en", None, "sub_folder", window, cx);
        });
    });
    settle(&mut vcx);
    let created_folder = app_a_root.join("locales/en/sub_folder");
    assert!(created_folder.is_dir());

    // 6. Rename Folder dialog (error + valid rename).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_rename_folder_dialog_for_test(
                0,
                "en".to_string(),
                created_folder.clone(),
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_rename_locale_folder_for_test(0, "en", &created_folder, "", window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.submit_rename_locale_folder_for_test(
                0,
                "en",
                &created_folder,
                "sub_renamed",
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    let renamed_folder = app_a_root.join("locales/en/sub_renamed");
    assert!(renamed_folder.is_dir());

    // 7. Delete Folder dialog + confirm button.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_folder_dialog_for_test(0, renamed_folder.clone(), window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("delete-folder-confirm-btn", cx));
    settle(&mut vcx);
    assert!(!renamed_folder.exists());

    // 8. Delete Target Locale dialog + confirm button (source locale "en" is no-op).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_locale_dialog_for_test(0, "en".to_string(), window, cx);
            s.open_delete_locale_dialog_for_test(0, "fr".to_string(), window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("delete-locale-confirm-btn", cx));
    settle(&mut vcx);
    assert!(!app_a_root.join("locales/fr").exists());

    // 9. Remove Output Target dialog + confirm button.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_remove_target_dialog_for_test(
                0,
                "CSV".to_string(),
                vec!["web-csv".to_string()],
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("remove-target-confirm-btn", cx));
    settle(&mut vcx);
    let toml_after = std::fs::read_to_string(&app_a_cfg).unwrap();
    assert!(!toml_after.contains("web-csv"));
}

#[gpui_kit::test]
fn context_menus_build_for_all_tree_nodes_and_tabs(cx: &mut TestAppContext) {
    let dir = TempDir::new("ctx-menus");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace(dir.path());
    let app_a_root = app_a_cfg.parent().unwrap().to_path_buf();
    let ws_root = dir.path().to_path_buf();

    // Seed project + workspace glossaries in the isolated data dir so glossary tree nodes exist.
    if let Ok(mut store) = TranslationStore::open_default()
        && let Ok(cfg) = polyglot_lib::PolyglotConfig::load(&app_a_cfg)
        && let Ok(proj_rec) = store.sync_project_config(&app_a_root, &cfg)
    {
        let _ = store.create_glossary_with_workspace(
            "App Glossary",
            GlossaryKind::Terminology,
            "en",
            Some("App terms"),
            false,
            None,
            Some(proj_rec.id),
        );
        let _ = store.create_glossary_with_workspace(
            "Workspace Brand",
            GlossaryKind::Protected,
            "en",
            Some("Shared brand"),
            false,
            Some(&ws_root),
            None,
        );
    }

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
    });
    settle(&mut vcx);

    vcx.update(|window, cx| {
        let built = PolyglotStudio::build_all_context_menus_for_test(studio.clone(), window, cx);
        assert!(
            built >= 10,
            "expected menus for tabs + workspace + projects + locales + folders + files + outputs, got {built}"
        );
    });
}

struct SettingsExtFixture;

impl StudioExtension for SettingsExtFixture {
    fn settings_tabs(&self) -> Vec<ExtensionSettingsTab> {
        vec![ExtensionSettingsTab {
            id: "pro-sync-test".to_string(),
            label: "Pro Sync".to_string(),
            tooltip: Some("Pro Sync test tab".to_string()),
        }]
    }

    fn render_settings_tab(
        &self,
        tab_id: &str,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        (tab_id == "pro-sync-test").then(|| {
            div()
                .child("Custom extension settings tab")
                .into_any_element()
        })
    }
}

#[gpui_kit::test]
fn settings_dialog_all_tabs_local_providers_profile_and_extension_tab(cx: &mut TestAppContext) {
    let dir = TempDir::new("settings-all");
    let cfg = create_mf2_project(dir.path(), "settings-app");

    cx.update(|cx| {
        polyglot_gui::init_gui_kit(cx);
        install_extension(AppBrand::default(), Box::new(SettingsExtFixture), cx);
        polyglot_gui::app_menu::init_app_menu(true, true, &[], cx);
    });

    let mut studio = None;
    let handle = cx.open_window(
        size(px(1440.), px(2200.)),
        |window: &mut Window, cx: &mut gpui_kit::Context<Root>| {
            let view = cx.new(|cx| {
                PolyglotStudio::new_isolated_with_layout(
                    GuiSettings::default(),
                    DockLayoutState::default(),
                    vec![cfg],
                    window,
                    cx,
                )
            });
            studio = Some(view.clone());
            Root::new(view, window, cx)
        },
    );
    let studio = studio.unwrap();
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    settle(&mut vcx);

    // Tab 0: General (toggle switches).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(0, window, cx));
    });
    settle(&mut vcx);
    for id in [
        "settings-general-auto-new-lang-switch",
        "settings-general-auto-translate-editor-switch",
        "settings-general-auto-manage-loanwords-switch",
        "settings-general-prefer-message-editor-switch",
        "settings-general-auto-save-on-leave-switch",
        "settings-general-spellcheck-switch",
    ] {
        vcx.update(|window, cx| {
            if window.try_find(id).is_some_and(|el| el.visible()) {
                window.click(id, cx);
            }
        });
        settle(&mut vcx);
    }
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);

    // Tab 1: Appearance (font size + palettes).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(1, window, cx));
    });
    settle(&mut vcx);
    for id in [
        "settings-font-size-inc-btn",
        "settings-font-size-dec-btn",
        "settings-font-size-reset-btn",
    ] {
        vcx.update(|window, cx| {
            if window.try_find(id).is_some_and(|el| el.visible()) {
                window.click(id, cx);
            }
        });
        settle(&mut vcx);
    }
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);

    // Tab 2: AI Providers (cloud provider expand, show more, local providers, open prompts).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(2, window, cx));
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find(("ai-provider-key-header", 0usize))
            .is_some_and(|el| el.visible())
        {
            window.click(("ai-provider-key-header", 0usize), cx);
        }
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find("settings-ai-show-more-btn")
            .is_some_and(|el| el.visible())
        {
            window.click("settings-ai-show-more-btn", cx);
        }
    });
    settle(&mut vcx);
    for ix in 0usize..4 {
        vcx.update(|window, cx| {
            if window
                .try_find(("ai-local-provider-header", ix))
                .is_some_and(|el| el.visible())
            {
                window.click(("ai-local-provider-header", ix), cx);
            }
        });
        settle(&mut vcx);
    }
    vcx.update(|window, cx| {
        if window
            .try_find("ai-local-enable-switch-vllm")
            .is_some_and(|el| el.visible())
        {
            window.click("ai-local-enable-switch-vllm", cx);
        }
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find("ai-local-save-btn-vllm")
            .is_some_and(|el| el.visible())
        {
            window.click("ai-local-save-btn-vllm", cx);
        }
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find("settings-ai-open-prompts-btn")
            .is_some_and(|el| el.visible())
        {
            window.click("settings-ai-open-prompts-btn", cx);
        }
    });
    settle(&mut vcx);

    // Tab 3: Custom extension tab.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(3, window, cx));
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
}

#[gpui_kit::test]
fn glossary_crud_term_editor_and_protected_terms_workflow(cx: &mut TestAppContext) {
    let dir = TempDir::new("glossary-crud");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace(dir.path());
    let app_a_root = app_a_cfg.parent().unwrap().to_path_buf();
    let ws_root = dir.path().to_path_buf();

    let mut store = TranslationStore::open_default().expect("open isolated default db");
    let app_a_config = polyglot_lib::PolyglotConfig::load(&app_a_cfg).unwrap();
    let proj_rec = store
        .sync_project_config(&app_a_root, &app_a_config)
        .unwrap();
    let proj_gloss = store
        .create_glossary_with_workspace(
            "App Terminology",
            GlossaryKind::Terminology,
            "en",
            Some("UI terms"),
            false,
            None,
            Some(proj_rec.id),
        )
        .unwrap();
    let ws_gloss = store
        .create_glossary_with_workspace(
            "Workspace Brand",
            GlossaryKind::Protected,
            "en",
            Some("Brand"),
            false,
            Some(&ws_root),
            None,
        )
        .unwrap();
    let mut term = GlossaryTermUpsert {
        term: "Polyglot".to_string(),
        ..GlossaryTermUpsert::default()
    };
    term.translations
        .insert("fr".to_string(), "Polyglot".to_string());
    let saved_terms = store
        .upsert_glossary_terms(&proj_gloss.id, &[term], None)
        .unwrap();
    let saved_term = saved_terms.into_iter().next().unwrap();
    drop(store);

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
        });
    });
    settle(&mut vcx);

    // Open project glossary + term editor + workspace glossary.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_glossary_by_id_for_test(0, &proj_gloss.id, cx);
            s.open_term_editor(&proj_gloss.id, &saved_term.id, window, cx);
        });
    });
    settle(&mut vcx);
    assert!(vcx.update(|_, cx| studio.read(cx).is_term_editor_panel_open()));

    // Open delete-terms confirmation dialog and confirm deletion.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_terms_dialog(
                proj_gloss.id.clone(),
                "App Terminology".to_string(),
                vec![saved_term.term.clone()],
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("delete-terms-confirm-btn", cx));
    settle(&mut vcx);

    // Add message to protected glossary + open workspace glossary + glossary wizard + delete dialog + confirm.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.add_message_to_protected_glossary_for_test(Some(0), "hello", "Polyglot", window, cx);
            s.set_entry_approved_identical_for_test(Some(0), "hello", "fr", true, window, cx);
            s.mark_entry_up_to_date_for_test(Some(0), "hello", "fr", window, cx);
            s.open_workspace_glossary_for_test(0, &ws_gloss.id, cx);
            s.open_glossary_wizard_for_test(0, GlossaryScope::Workspace, window, cx);
        });
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.confirm_delete_glossary_for_test(proj_gloss.id.clone(), window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("delete-glossary-confirm-btn", cx));
    settle(&mut vcx);
}

#[gpui_kit::test]
fn ai_chat_streaming_events_tool_effects_catalog_and_usage_formatting(cx: &mut TestAppContext) {
    let dir = TempDir::new("ai-events");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace(dir.path());
    let app_a_en = app_a_cfg.parent().unwrap().join("locales/en/ui.mf2");

    let dock = DockLayoutState {
        show_ai_chat: true,
        show_diagnostics: false,
        ..DockLayoutState::default()
    };
    let (handle, studio) = open_studio(cx, dock, vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.compile_all_projects_sync(window, cx);
            s.open_editor_file(&app_a_en, window, cx);
        });
    });
    settle(&mut vcx);

    let (badge, tip, tip_empty) = PolyglotStudio::format_usage_helpers_for_test();
    assert!(badge.is_some());
    assert!(!tip.is_empty());
    assert!(!tip_empty.is_empty());

    // Apply model catalog & inspect active AI scope.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.apply_model_catalog_for_test(
                vec![
                    ProviderModels {
                        provider: ProviderInfo {
                            kind: genai::adapter::AdapterKind::OpenAI,
                            label: "OpenAI".to_string(),
                            key_env: Some("OPENAI_API_KEY"),
                        },
                        models: vec![
                            ModelChoice {
                                provider_label: "OpenAI".to_string(),
                                model: "gpt-4o".to_string(),
                                spec: "openai::gpt-4o".to_string(),
                            },
                            ModelChoice {
                                provider_label: "OpenAI".to_string(),
                                model: "gpt-4o-mini".to_string(),
                                spec: "openai::gpt-4o-mini".to_string(),
                            },
                        ],
                        error: None,
                    },
                    ProviderModels {
                        provider: ProviderInfo {
                            kind: genai::adapter::AdapterKind::Ollama,
                            label: "Ollama".to_string(),
                            key_env: None,
                        },
                        models: vec![ModelChoice {
                            provider_label: "Ollama".to_string(),
                            model: "llama3.2".to_string(),
                            spec: "ollama::llama3.2".to_string(),
                        }],
                        error: None,
                    },
                ],
                window,
                cx,
            );
            let (has_prompt, has_target, key_count) = s.build_ai_scope_summary_for_test();
            assert!(has_prompt && has_target && key_count >= 1);
        });
    });
    settle(&mut vcx);

    // Drive full streaming AgentEvent sequence including tool calls, usage, notices, and errors.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.drive_ai_turn_events_for_test(
                vec![
                    AgentEvent::StreamStarted,
                    AgentEvent::TextDelta("Translating missing French keys…".to_string()),
                    AgentEvent::ToolCallDetected {
                        call_id: "call-1".to_string(),
                        name: "upsert_translations".to_string(),
                    },
                    AgentEvent::ToolStarted {
                        call_id: "call-1".to_string(),
                        name: "upsert_translations".to_string(),
                        summary: "Updating fr/ui.mf2".to_string(),
                    },
                    AgentEvent::ToolFinished {
                        call_id: "call-1".to_string(),
                        name: "upsert_translations".to_string(),
                        summary: "Updated 1 key".to_string(),
                        ok: true,
                        detail: Some("bye = Au revoir".to_string()),
                        ui_effect: Some(ToolUiEffect::ProjectFilesChanged {
                            config_path: app_a_cfg.clone(),
                            modified_path: Some(app_a_en.clone()),
                        }),
                    },
                    AgentEvent::ToolStarted {
                        call_id: "call-2".to_string(),
                        name: "compile_project".to_string(),
                        summary: "Compiling".to_string(),
                    },
                    AgentEvent::UsageReported(TokenUsage {
                        input_tokens: 500,
                        output_tokens: 150,
                        cached_tokens: 50,
                        reasoning_tokens: 20,
                    }),
                    AgentEvent::RoundLimitReached,
                    AgentEvent::Failed("mock timeout".to_string()),
                    AgentEvent::TurnFinished,
                ],
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);

    // Finish session (aborts running call-2) and clear chat.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.finish_ai_session_for_test(true, window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.clear_chat_for_test(window, cx);
        });
    });
    settle(&mut vcx);
}

#[gpui_kit::test]
fn editor_locales_targets_watchers_missing_projects_and_session_edges(cx: &mut TestAppContext) {
    let dir = TempDir::new("editor-watch");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace(dir.path());
    let app_a_root = app_a_cfg.parent().unwrap().to_path_buf();
    let app_a_en = app_a_root.join("locales/en/ui.mf2");
    let new_proj_dir = dir.path().join("scaffolded-proj");
    std::fs::create_dir_all(&new_proj_dir).unwrap();

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
    });
    settle(&mut vcx);

    // Add target locale to single project, add locale to workspace, add output target.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.add_target_locale_for_test(0, "es".to_string(), window, cx);
            s.add_target_locale_to_workspace_for_test(0, "ja".to_string(), window, cx);
            s.add_output_target_for_test(0, TargetFormat::AndroidXml, window, cx);
        });
    });
    settle(&mut vcx);
    assert!(app_a_root.join("locales/es").is_dir());
    assert!(app_a_root.join("locales/ja").is_dir());

    // Simulate watched path batch for an external file edit.
    std::fs::write(&app_a_en, "hello = Hello Updated\nbye = Goodbye\n").unwrap();
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_editor_file(&app_a_en, window, cx);
            s.handle_watched_paths_batch_for_test(vec![app_a_en.clone()], window, cx);
        });
    });
    settle(&mut vcx);

    // Temporarily move project config away to exercise missing-project detection & render,
    // then restore it to exercise restore_reappeared_project.
    let backup_cfg = app_a_root.join("polyglot.toml.bak");
    std::fs::rename(&app_a_cfg, &backup_cfg).unwrap();
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            assert!(s.check_missing_projects(window, cx));
        });
    });
    settle(&mut vcx);
    std::fs::rename(&backup_cfg, &app_a_cfg).unwrap();
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            assert!(s.check_missing_projects(window, cx));
        });
    });
    settle(&mut vcx);

    // Scaffold a brand new project directory via handle_new_project_dir.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.handle_new_project_dir_for_test(&new_proj_dir, window, cx);
        });
    });
    settle(&mut vcx);
    assert!(new_proj_dir.join("polyglot.toml").is_file());

    // Open a non-existent recent project to exercise error dialog & recent removal.
    vcx.dispatch_action(OpenRecentProject {
        path: dir.path().join("does-not-exist"),
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);

    // Close workspace & close other tabs.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.close_workspace_for_test(0, window, cx);
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.close_other_project_tabs(0, window, cx);
        });
    });
    settle(&mut vcx);
}

#[gpui_kit::test]
fn settings_public_setters_profile_languages_and_provider_keys(cx: &mut TestAppContext) {
    let dir = TempDir::new("settings-setters");
    let cfg = create_mf2_project(dir.path(), "setters-app");

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    settle(&mut vcx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_auto_translate_new_language(false, cx);
            s.set_auto_translate_message_editor(true, cx);
            s.set_auto_manage_terminology_loanwords(true, cx);
            assert!(s.auto_manage_terminology_loanwords());
            s.set_profile_username("Test Translator", cx);
            s.add_profile_language("fr", window, cx);
            s.add_profile_language("de", window, cx);
            s.remove_profile_language("de", window, cx);
            s.set_prefer_message_editor(false, cx);
            s.set_auto_save_on_leave(false, cx);
            s.set_spellcheck_enabled(false, cx);
            s.set_ai_max_tool_rounds(64, cx);
            s.set_ai_transcript_logging(false, cx);
            s.set_ai_transcript_retention_days(14, cx);
            s.apply_base_font_size(16, window, cx);
        });
    });
    settle(&mut vcx);

    // Open AI Providers tab, expand first provider, click save (empty -> error notice).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(2, window, cx));
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find(("ai-provider-key-header", 0usize))
            .is_some_and(|el| el.visible())
        {
            window.click(("ai-provider-key-header", 0usize), cx);
        }
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find(("save-key-btn", 0usize))
            .is_some_and(|el| el.visible())
        {
            window.click(("save-key-btn", 0usize), cx);
        }
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
}

#[gpui_kit::test]
fn modals_batch_delete_messages_project_actions_and_import_wizard(cx: &mut TestAppContext) {
    let dir = TempDir::new("modals-batch");
    let (ws_cfg, app_a_cfg, _app_b_cfg) = create_workspace(dir.path());
    let app_a_en = app_a_cfg.parent().unwrap().join("locales/en/ui.mf2");

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![ws_cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
    });
    settle(&mut vcx);

    // Batch-delete multiple messages across project files via confirmation dialog.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_delete_messages_dialog(
                vec![(Some(0), "bye".to_string()), (Some(0), "cart".to_string())],
                window,
                cx,
            );
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| window.click("delete-messages-confirm-btn", cx));
    settle(&mut vcx);
    let en_after = std::fs::read_to_string(&app_a_en).unwrap();
    assert!(!en_after.contains("bye ="));
    assert!(!en_after.contains("cart ="));

    // Open every ProjectActionModal kind and dismiss cleanly.
    for kind in [
        ProjectActionKind::AddLanguage,
        ProjectActionKind::AddTarget,
        ProjectActionKind::NewSourceFile,
        ProjectActionKind::SyncMissingKeys,
        ProjectActionKind::RemoveStaleKeys,
        ProjectActionKind::EnforceProtectedTerms,
        ProjectActionKind::UpdateTranslations,
    ] {
        vcx.update(|window, cx| {
            studio.update(cx, |s, cx| {
                s.open_project_action_modal_for_project(kind, 0, window, cx);
            });
        });
        settle(&mut vcx);
        vcx.simulate_keystrokes("escape");
        settle(&mut vcx);
    }

    // Open and dismiss the Import Wizard modal.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_import_wizard(window, cx));
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
}

#[gpui_kit::test]
fn sandbox_progress_states_on_launch_and_studio_screens(cx: &mut TestAppContext) {
    let dir = TempDir::new("sandbox-prog");
    let cfg = create_mf2_project(dir.path(), "sb-app");

    // 1. Launch screen inline sandbox progress bar (Downloading with total, without total, Extracting).
    let (handle_empty, studio_empty) = open_studio(cx, DockLayoutState::default(), Vec::new());
    let mut vcx_empty = VisualTestContext::from_window(handle_empty.into(), cx);
    for prog in [
        SandboxProgress::Downloading {
            downloaded: 45_000,
            total: Some(130_000),
        },
        SandboxProgress::Downloading {
            downloaded: 45_000,
            total: None,
        },
        SandboxProgress::Extracting {
            current: 6,
            total: 12,
        },
        SandboxProgress::Idle,
    ] {
        vcx_empty.update(|_, cx| {
            studio_empty.update(cx, |s, cx| s.set_sandbox_progress_for_test(prog, cx));
        });
        settle(&mut vcx_empty);
    }

    // 2. Studio screen sandbox progress overlay.
    let (handle_studio, studio) = open_studio(cx, DockLayoutState::default(), vec![cfg]);
    let mut vcx_studio = VisualTestContext::from_window(handle_studio.into(), cx);
    vcx_studio.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.set_sandbox_progress_for_test(
                SandboxProgress::Downloading {
                    downloaded: 65_000,
                    total: Some(130_000),
                },
                cx,
            );
        });
    });
    settle(&mut vcx_studio);
    vcx_studio.update(|_, cx| {
        studio.update(cx, |s, cx| {
            s.set_sandbox_progress_for_test(SandboxProgress::Idle, cx);
        });
    });
    settle(&mut vcx_studio);
}

#[gpui_kit::test]
fn toolbar_search_navigation_and_activation_across_synced_db(cx: &mut TestAppContext) {
    let dir = TempDir::new("tb-search");
    let cfg = create_mf2_project(dir.path(), "search-app");
    let root = dir.path().to_path_buf();

    // Sync project messages into the isolated default SQLite DB so FTS5 search returns hits.
    if let Ok(mut store) = TranslationStore::open_default()
        && let Ok(loaded) = polyglot_lib::PolyglotConfig::load(&cfg)
    {
        let _ = store.sync_project_from_disk(&root, &loaded);
    }

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
    });
    settle(&mut vcx);

    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.focus_toolbar_search(window, cx);
            s.open_toolbar_search_with_query("Hello", window, cx);
        });
    });
    settle(&mut vcx);
    vcx.simulate_keystrokes("down");
    settle(&mut vcx);
    vcx.simulate_keystrokes("up");
    settle(&mut vcx);
    vcx.simulate_keystrokes("enter");
    settle(&mut vcx);
    vcx.simulate_keystrokes("escape");
    settle(&mut vcx);
}

#[gpui_kit::test]
fn project_ops_stale_sync_protected_format_and_unsaved_editor_guard(cx: &mut TestAppContext) {
    let dir = TempDir::new("proj-ops-guard");
    let cfg = create_mf2_project(dir.path(), "ops-app");
    let en_file = dir.path().join("locales/en/ui.mf2");
    let fr_file = dir.path().join("locales/fr/ui.mf2");
    // Add a stale key in French so remove_stale_keys has work to do alongside missing keys.
    std::fs::write(&fr_file, "hello = Bonjour\nstale_extra = Obsolète\n").unwrap();

    let (handle, studio) = open_studio(cx, DockLayoutState::default(), vec![cfg]);
    let mut vcx = VisualTestContext::from_window(handle.into(), cx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.compile_all_projects_sync(window, cx));
    });
    settle(&mut vcx);

    // Run project maintenance ops (remove stale, sync missing, enforce protected, format, build).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.run_project_ops_for_test(0, window, cx));
    });
    settle(&mut vcx);

    // Exercise unsaved source editor confirmation dialog (Save and Discard paths).
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_auto_save_on_leave(false, cx);
            s.open_editor_file(&en_file, window, cx);
            s.source_editor().update(cx, |ed, cx| {
                ed.set_value("hello = Edited Unsaved\n", window, cx);
            });
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.guard_unsaved_source_editor(window, cx, |_, _, _| {});
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find("unsaved-file-discard-btn")
            .is_some_and(|el| el.visible())
        {
            window.click("unsaved-file-discard-btn", cx);
        }
    });
    settle(&mut vcx);

    // Repeat with Save button path.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.open_editor_file(&en_file, window, cx);
            s.source_editor().update(cx, |ed, cx| {
                ed.set_value("hello = Saved Via Dialog\n", window, cx);
            });
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.guard_unsaved_source_editor(window, cx, |_, _, _| {});
        });
    });
    settle(&mut vcx);
    vcx.update(|window, cx| {
        if window
            .try_find("unsaved-file-save-btn")
            .is_some_and(|el| el.visible())
        {
            window.click("unsaved-file-save-btn", cx);
        }
    });
    settle(&mut vcx);
}
