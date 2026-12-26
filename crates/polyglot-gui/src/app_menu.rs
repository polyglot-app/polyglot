use crate::command_palette::{
    ADD_LANGUAGE_SHORTCUT, ADD_TARGET_SHORTCUT, BUILD_PROJECT_SHORTCUT, CLOSE_PROJECT_TAB_SHORTCUT,
    CLOSE_WINDOW_SHORTCUT, COMMAND_PALETTE_SHORTCUT, ENFORCE_PROTECTED_TERMS_SHORTCUT,
    FOCUS_SEARCH_SHORTCUT, IMPORT_GLOSSARY_SHORTCUT, IMPORT_PROJECT_SHORTCUT,
    NEW_GLOSSARY_SHORTCUT, NEW_PROJECT_SHORTCUT, NEW_SOURCE_FILE_SHORTCUT, NEW_WINDOW_SHORTCUT,
    NEXT_PROJECT_TAB_SHORTCUT, OPEN_PROJECT_SHORTCUT, OPEN_SETTINGS_SHORTCUT,
    PREV_PROJECT_TAB_SHORTCUT, REMOVE_STALE_KEYS_SHORTCUT, SAVE_FILE_SHORTCUT,
    SHOW_PROJECT_SHORTCUT, SWITCH_WINDOW_SHORTCUT, SYNC_MISSING_KEYS_SHORTCUT,
    TOGGLE_AI_ASSISTANT_SHORTCUT, TOGGLE_DIAGNOSTICS_SHORTCUT, TOGGLE_EDITOR_SHORTCUT,
    TOGGLE_HISTORY_PANEL_SHORTCUT, TOGGLE_NOTES_PANEL_SHORTCUT, TOGGLE_SIDEBAR_SHORTCUT,
    UPDATE_TRANSLATIONS_SHORTCUT,
};
use crate::i18n::{keys, t};
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{Action, App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};
use std::path::{Path, PathBuf};

gpui_kit::actions!(
    polyglot,
    [
        /// Opens a new empty studio window.
        NewWindow,
        /// Cycles focus to the next open studio window.
        SwitchWindow,
        /// Opens a project or workspace from disk.
        OpenProject,
        /// Creates a new Polyglot project.
        NewProject,
        /// Opens the project import wizard.
        ImportProject,
        /// Exports the active project or workspace to a source-only ZIP archive.
        ExportArchive,
        /// Imports a Polyglot ZIP archive into a destination folder and opens it.
        ImportArchive,
        /// Saves unsaved changes in the active text editor file.
        SaveFile,
        /// Opens or downloads the built-in sandbox workspace.
        OpenSandbox,
        /// Closes the active project tab.
        CloseProjectTab,
        /// Closes the active studio window.
        CloseWindow,
        /// Clears the list of recently opened projects.
        ClearRecentProjects,
        /// Placeholder disabled action shown when no recent projects exist.
        NoRecentProjects,
        /// Builds all configured targets for the active project.
        BuildProject,
        /// Reveals the active project summary view.
        ShowProject,
        /// Opens the modal to create a new source file.
        NewSourceFile,
        /// Opens the modal to add a new target language.
        AddLanguage,
        /// Opens the modal to sync keys and update translations with the AI assistant.
        UpdateTranslations,
        /// Opens the wizard to create a new glossary.
        NewGlossary,
        /// Opens the wizard to import an existing glossary.
        ImportGlossary,
        /// Enforces protected glossary terms across translations.
        EnforceProtectedTerms,
        /// Synchronizes missing translation keys from the source locale.
        SyncMissingKeys,
        /// Removes stale translation keys no longer present in the source locale.
        RemoveStaleKeys,
        /// Opens the modal to add a new output target.
        AddTarget,
        /// Opens the About Polyglot dialog.
        OpenAbout,
        /// Opens the application settings dialog.
        OpenSettings,
        /// Focuses the toolbar search input.
        FocusSearch,
        /// Toggles the command palette modal.
        ToggleCommandPalette,
        /// Toggles the left project tree sidebar visibility.
        ToggleSidebar,
        /// Toggles the center editor pane visibility.
        ToggleEditor,
        /// Toggles the diagnostics panel visibility.
        ToggleDiagnosticsPanel,
        /// Toggles the right-hand Notes browser panel visibility.
        ToggleNotesPanel,
        /// Toggles the History & Time Travel panel visibility.
        ToggleHistoryPanel,
        /// Toggles the AI assistant chat panel visibility.
        ToggleAiChatPanel,
        /// Switches to the next open project tab.
        NextProjectTab,
        /// Switches to the previous open project tab.
        PrevProjectTab,
        /// Minimizes the active studio window.
        MinimizeWindow,
        /// Toggles window zoom for the active studio window.
        ZoomWindow,
        /// Hides the Polyglot application.
        HideApp,
        /// Hides all other running applications.
        HideOthers,
        /// Unhides all hidden applications.
        ShowAll,
        /// Quits the Polyglot application.
        Quit,
    ]
);

/// Opens a specific project from the File → Open Recent submenu.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = polyglot, no_json)]
pub struct OpenRecentProject {
    /// Path to the recent project directory or configuration file.
    pub path: PathBuf,
}

/// Focuses a specific open window from the Window menu.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = polyglot, no_json)]
pub struct FocusWindow {
    /// Numeric identifier of the window to activate.
    pub window_id: u64,
}

/// Dispatches an action registered by a [`crate::StudioExtension`] in the native menu bar.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = polyglot, no_json)]
pub struct ExtensionMenuAction {
    /// Stable identifier of the extension action to trigger.
    pub action_id: String,
}

/// Registers global keyboard shortcuts, app-level menu handlers, and the native macOS menu bar.
pub fn init_app_menu(
    show_diagnostics: bool,
    show_ai_chat: bool,
    recent_projects: &[PathBuf],
    cx: &mut App,
) {
    cx.bind_keys([
        KeyBinding::new(NEW_WINDOW_SHORTCUT, NewWindow, None),
        KeyBinding::new(SWITCH_WINDOW_SHORTCUT, SwitchWindow, None),
        KeyBinding::new(OPEN_SETTINGS_SHORTCUT, OpenSettings, None),
        KeyBinding::new(OPEN_PROJECT_SHORTCUT, OpenProject, None),
        KeyBinding::new(NEW_PROJECT_SHORTCUT, NewProject, None),
        KeyBinding::new(IMPORT_PROJECT_SHORTCUT, ImportProject, None),
        KeyBinding::new(SAVE_FILE_SHORTCUT, SaveFile, None),
        KeyBinding::new(CLOSE_PROJECT_TAB_SHORTCUT, CloseProjectTab, None),
        KeyBinding::new(CLOSE_WINDOW_SHORTCUT, CloseWindow, None),
        KeyBinding::new(BUILD_PROJECT_SHORTCUT, BuildProject, None),
        KeyBinding::new(SHOW_PROJECT_SHORTCUT, ShowProject, None),
        KeyBinding::new(NEW_SOURCE_FILE_SHORTCUT, NewSourceFile, None),
        KeyBinding::new(ADD_LANGUAGE_SHORTCUT, AddLanguage, None),
        KeyBinding::new(UPDATE_TRANSLATIONS_SHORTCUT, UpdateTranslations, None),
        KeyBinding::new(NEW_GLOSSARY_SHORTCUT, NewGlossary, None),
        KeyBinding::new(IMPORT_GLOSSARY_SHORTCUT, ImportGlossary, None),
        KeyBinding::new(
            ENFORCE_PROTECTED_TERMS_SHORTCUT,
            EnforceProtectedTerms,
            None,
        ),
        KeyBinding::new(SYNC_MISSING_KEYS_SHORTCUT, SyncMissingKeys, None),
        KeyBinding::new(REMOVE_STALE_KEYS_SHORTCUT, RemoveStaleKeys, None),
        KeyBinding::new(ADD_TARGET_SHORTCUT, AddTarget, None),
        KeyBinding::new(FOCUS_SEARCH_SHORTCUT, FocusSearch, None),
        KeyBinding::new(COMMAND_PALETTE_SHORTCUT, ToggleCommandPalette, None),
        KeyBinding::new(TOGGLE_SIDEBAR_SHORTCUT, ToggleSidebar, None),
        KeyBinding::new(TOGGLE_EDITOR_SHORTCUT, ToggleEditor, None),
        KeyBinding::new(TOGGLE_DIAGNOSTICS_SHORTCUT, ToggleDiagnosticsPanel, None),
        KeyBinding::new(TOGGLE_NOTES_PANEL_SHORTCUT, ToggleNotesPanel, None),
        KeyBinding::new(TOGGLE_HISTORY_PANEL_SHORTCUT, ToggleHistoryPanel, None),
        KeyBinding::new(TOGGLE_AI_ASSISTANT_SHORTCUT, ToggleAiChatPanel, None),
        KeyBinding::new(NEXT_PROJECT_TAB_SHORTCUT, NextProjectTab, None),
        KeyBinding::new(PREV_PROJECT_TAB_SHORTCUT, PrevProjectTab, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);

    let ext_bindings: Vec<KeyBinding> = crate::extension::active_extension(cx)
        .command_palette_items()
        .into_iter()
        .filter_map(|cmd| {
            let shortcut = cmd.shortcut?;
            if shortcut.trim().is_empty() {
                return None;
            }
            let static_shortcut: &'static str = Box::leak(shortcut.into_boxed_str());
            Some(KeyBinding::new(
                static_shortcut,
                ExtensionMenuAction { action_id: cmd.id },
                None,
            ))
        })
        .collect();
    if !ext_bindings.is_empty() {
        cx.bind_keys(ext_bindings);
    }

    cx.on_action(|_: &NewWindow, cx| crate::open_new_studio_window(cx));
    cx.on_action(|_: &SwitchWindow, cx| crate::switch_to_next_window(cx));
    cx.on_action(|act: &FocusWindow, cx| crate::focus_window_by_id(act.window_id, cx));
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());

    set_app_menus(show_diagnostics, show_ai_chat, recent_projects, cx);
}

/// Builds and installs the native application menu bar, keeping View checkmarks and recent
/// projects in sync.
pub fn set_app_menus(
    show_diagnostics: bool,
    show_ai_chat: bool,
    recent_projects: &[PathBuf],
    cx: &mut App,
) {
    set_app_menus_with_history(show_diagnostics, false, show_ai_chat, recent_projects, cx);
}

/// Visibility state for the toggleable View menu panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuPanelVisibility {
    /// Whether the left project tree sidebar is visible.
    pub show_sidebar: bool,
    /// Whether the center editor pane is visible.
    pub show_editor: bool,
    /// Whether the diagnostics panel is visible.
    pub show_diagnostics: bool,
    /// Whether the right-hand Notes panel is visible.
    pub show_notes: bool,
    /// Whether the History & Time Travel panel is visible.
    pub show_history: bool,
    /// Whether the AI assistant panel is visible.
    pub show_ai_chat: bool,
}

/// Builds and installs the native application menu bar with explicit History panel checkmark state.
pub fn set_app_menus_with_history(
    show_diagnostics: bool,
    show_history: bool,
    show_ai_chat: bool,
    recent_projects: &[PathBuf],
    cx: &mut App,
) {
    set_app_menus_with_panels(
        MenuPanelVisibility {
            show_sidebar: true,
            show_editor: true,
            show_diagnostics,
            show_notes: false,
            show_history,
            show_ai_chat,
        },
        recent_projects,
        cx,
    );
}

/// Builds and installs the native application menu bar with explicit visibility checkmarks for
/// Sidebar, Editor, Diagnostics, History and AI Assistant panels.
pub fn set_app_menus_with_panels(
    panels: MenuPanelVisibility,
    recent_projects: &[PathBuf],
    cx: &mut App,
) {
    let recent_items = if recent_projects.is_empty() {
        vec![MenuItem::action(t(keys::MENU_NO_RECENT_PROJECTS), NoRecentProjects).disabled(true)]
    } else {
        let mut items: Vec<MenuItem> = recent_projects
            .iter()
            .map(|path| {
                MenuItem::action(
                    format_recent_project_label(path),
                    OpenRecentProject { path: path.clone() },
                )
            })
            .collect();
        items.push(MenuItem::separator());
        items.push(MenuItem::action(
            t(keys::MENU_CLEAR_RECENTS),
            ClearRecentProjects,
        ));
        items
    };

    let brand = crate::extension::active_brand(cx);
    let base_name = brand
        .product_name
        .clone()
        .unwrap_or_else(|| t(keys::MENU_APP_NAME));
    let edition = brand
        .edition_label
        .clone()
        .or_else(|| crate::edition_label().map(str::to_owned))
        .unwrap_or_else(|| "CE".to_string());
    let app_name = if base_name.ends_with(&edition) {
        base_name
    } else {
        format!("{base_name} {edition}")
    };
    let ext_items = crate::extension::active_extension(cx).app_menu_items();

    let append_ext = |mut items: Vec<MenuItem>, target: crate::ExtensionMenuTarget| {
        let matching: Vec<_> = ext_items
            .iter()
            .filter(|item| item.menu == target)
            .collect();
        if !matching.is_empty() {
            items.push(MenuItem::separator());
            for item in matching {
                items.push(MenuItem::action(
                    item.label.clone(),
                    ExtensionMenuAction {
                        action_id: item.action_id.clone(),
                    },
                ));
            }
        }
        items
    };

    cx.set_menus(vec![
        Menu::new(app_name).items(append_ext(
            vec![
                MenuItem::action(t(keys::MENU_ABOUT), OpenAbout),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_SETTINGS), OpenSettings),
                MenuItem::separator(),
                MenuItem::os_submenu(t(keys::MENU_SERVICES), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_HIDE_APP), HideApp),
                MenuItem::action(t(keys::MENU_HIDE_OTHERS), HideOthers),
                MenuItem::action(t(keys::MENU_SHOW_ALL), ShowAll),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_QUIT), Quit),
            ],
            crate::ExtensionMenuTarget::App,
        )),
        Menu::new(t(keys::MENU_FILE)).items(append_ext(
            vec![
                MenuItem::action(t(keys::MENU_NEW_PROJECT), NewProject),
                MenuItem::action(t(keys::MENU_OPEN_PROJECT), OpenProject),
                MenuItem::submenu(Menu::new(t(keys::MENU_OPEN_RECENT)).items(recent_items)),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_IMPORT_PROJECT), ImportProject),
                MenuItem::submenu(Menu::new(t(keys::MENU_ARCHIVE)).items([
                    MenuItem::action(t(keys::MENU_EXPORT_ARCHIVE), ExportArchive),
                    MenuItem::action(t(keys::MENU_IMPORT_ARCHIVE), ImportArchive),
                ])),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_SAVE), SaveFile),
                MenuItem::action(t(keys::MENU_CLOSE_PROJECT_TAB), CloseProjectTab),
                MenuItem::action(t(keys::MENU_CLOSE_WINDOW), CloseWindow),
            ],
            crate::ExtensionMenuTarget::File,
        )),
        Menu::new(t(keys::MENU_EDIT)).items([
            MenuItem::os_action(t(keys::MENU_UNDO), Undo, OsAction::Undo),
            MenuItem::os_action(t(keys::MENU_REDO), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t(keys::MENU_CUT), Cut, OsAction::Cut),
            MenuItem::os_action(t(keys::MENU_COPY), Copy, OsAction::Copy),
            MenuItem::os_action(t(keys::MENU_PASTE), Paste, OsAction::Paste),
            MenuItem::os_action(t(keys::MENU_SELECT_ALL), SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action(t(keys::MENU_FIND_IN_PROJECTS), FocusSearch),
        ]),
        Menu::new(t(keys::MENU_PROJECT)).items(append_ext(
            vec![
                MenuItem::action(t(keys::MENU_BUILD_ALL_TARGETS), BuildProject),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_NEXT_PROJECT_TAB), NextProjectTab),
                MenuItem::action(t(keys::MENU_PREV_PROJECT_TAB), PrevProjectTab),
            ],
            crate::ExtensionMenuTarget::Project,
        )),
        Menu::new(t(keys::MENU_TRANSLATE)).items(append_ext(
            vec![
                MenuItem::action(t(keys::MENU_ADD_LANGUAGE), AddLanguage),
                MenuItem::action(t(keys::MENU_UPDATE_TRANSLATIONS), UpdateTranslations),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_NEW_GLOSSARY), NewGlossary),
                MenuItem::action(t(keys::MENU_IMPORT_GLOSSARY), ImportGlossary),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_ENFORCE_PROTECTED_TERMS), EnforceProtectedTerms),
                MenuItem::action(t(keys::MENU_SYNC_MISSING_KEYS), SyncMissingKeys),
                MenuItem::action(t(keys::MENU_REMOVE_STALE_KEYS), RemoveStaleKeys),
            ],
            crate::ExtensionMenuTarget::Translate,
        )),
        Menu::new(t(keys::MENU_VIEW)).items(append_ext(
            vec![
                MenuItem::action(t(keys::MENU_VIEW_COMMAND_PALETTE), ToggleCommandPalette),
                MenuItem::separator(),
                MenuItem::action(t(keys::MENU_VIEW_SIDEBAR), ToggleSidebar)
                    .checked(panels.show_sidebar),
                MenuItem::action(t(keys::MENU_VIEW_EDITOR), ToggleEditor)
                    .checked(panels.show_editor),
                MenuItem::action(t(keys::MENU_VIEW_DIAGNOSTICS), ToggleDiagnosticsPanel)
                    .checked(panels.show_diagnostics),
                MenuItem::action(t(keys::MENU_VIEW_NOTES), ToggleNotesPanel)
                    .checked(panels.show_notes),
                MenuItem::action(t(keys::MENU_VIEW_HISTORY), ToggleHistoryPanel)
                    .checked(panels.show_history),
                MenuItem::action(t(keys::MENU_VIEW_AI_ASSISTANT), ToggleAiChatPanel)
                    .checked(panels.show_ai_chat),
            ],
            crate::ExtensionMenuTarget::View,
        )),
        Menu::new(t(keys::MENU_WINDOW)).items(build_window_menu_items(cx)),
    ]);
}

fn build_window_menu_items(cx: &App) -> Vec<MenuItem> {
    let windows = crate::window_menu_entries(cx);
    #[cfg_attr(target_os = "macos", allow(unused_mut))]
    let mut items = vec![
        MenuItem::action(t(keys::MENU_MINIMIZE), MinimizeWindow),
        MenuItem::action(t(keys::MENU_ZOOM), ZoomWindow),
        MenuItem::separator(),
        MenuItem::action(t(keys::MENU_NEW_WINDOW), NewWindow),
        MenuItem::action(t(keys::MENU_SWITCH_WINDOW), SwitchWindow).disabled(windows.len() < 2),
    ];
    // On macOS, AppKit automatically populates the "Window" menu with all open windows and
    // native window icons; only append our manual list on non-macOS platforms.
    #[cfg(not(target_os = "macos"))]
    if !windows.is_empty() {
        items.push(MenuItem::separator());
        for win in windows {
            items.push(
                MenuItem::action(
                    win.title,
                    FocusWindow {
                        window_id: win.window_id,
                    },
                )
                .checked(win.is_active),
            );
        }
    }
    items
}

/// Formats a recent project path for the File → Open Recent submenu (e.g. `my-app — ~/work/my-app`).
fn format_recent_project_label(path: &Path) -> String {
    let display_path = abbreviate_home(path);
    match path.file_name().and_then(|n| n.to_str()) {
        Some(name) if !name.is_empty() && name != display_path => {
            format!("{name} — {display_path}")
        }
        _ => display_path,
    }
}

pub(crate) fn abbreviate_home(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        && let Ok(rel) = path.strip_prefix(&home)
    {
        return if rel.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rel.display())
        };
    }
    path.display().to_string()
}
