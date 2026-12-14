use crate::i18n::{keys, t};
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType};

gpui_kit::actions!(
    polyglot,
    [
        OpenProject,
        NewSampleProject,
        CloseProjectTab,
        BuildProject,
        OpenSettings,
        ToggleDiagnosticsPanel,
        ToggleAiChatPanel,
        NextProjectTab,
        PrevProjectTab,
        MinimizeWindow,
        ZoomWindow,
        HideApp,
        HideOthers,
        ShowAll,
        Quit,
    ]
);

/// Registers global keyboard shortcuts, app-level menu handlers, and the native macOS menu bar.
pub fn init_app_menu(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-o", OpenProject, None),
        KeyBinding::new("cmd-n", NewSampleProject, None),
        KeyBinding::new("cmd-w", CloseProjectTab, None),
        KeyBinding::new("cmd-b", BuildProject, None),
        KeyBinding::new("cmd-shift-d", ToggleDiagnosticsPanel, None),
        KeyBinding::new("cmd-shift-a", ToggleAiChatPanel, None),
        KeyBinding::new("cmd-shift-]", NextProjectTab, None),
        KeyBinding::new("cmd-shift-[", PrevProjectTab, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);

    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| cx.quit());

    set_app_menus(true, true, cx);
}

/// Builds and installs the native application menu bar, keeping View checkmarks in sync.
pub fn set_app_menus(show_diagnostics: bool, show_ai_chat: bool, cx: &mut App) {
    cx.set_menus(vec![
        Menu::new(t(keys::MENU_APP_NAME)).items([
            MenuItem::action(t(keys::MENU_SETTINGS), OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu(t(keys::MENU_SERVICES), SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(t(keys::MENU_HIDE_APP), HideApp),
            MenuItem::action(t(keys::MENU_HIDE_OTHERS), HideOthers),
            MenuItem::action(t(keys::MENU_SHOW_ALL), ShowAll),
            MenuItem::separator(),
            MenuItem::action(t(keys::MENU_QUIT), Quit),
        ]),
        Menu::new(t(keys::MENU_FILE)).items([
            MenuItem::action(t(keys::MENU_NEW_SAMPLE_PROJECT), NewSampleProject),
            MenuItem::action(t(keys::MENU_OPEN_PROJECT), OpenProject),
            MenuItem::separator(),
            MenuItem::action(t(keys::MENU_CLOSE_PROJECT_TAB), CloseProjectTab),
        ]),
        Menu::new(t(keys::MENU_EDIT)).items([
            MenuItem::os_action(t(keys::MENU_UNDO), Undo, OsAction::Undo),
            MenuItem::os_action(t(keys::MENU_REDO), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t(keys::MENU_CUT), Cut, OsAction::Cut),
            MenuItem::os_action(t(keys::MENU_COPY), Copy, OsAction::Copy),
            MenuItem::os_action(t(keys::MENU_PASTE), Paste, OsAction::Paste),
            MenuItem::os_action(t(keys::MENU_SELECT_ALL), SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(t(keys::MENU_PROJECT)).items([
            MenuItem::action(t(keys::MENU_BUILD_ALL_TARGETS), BuildProject),
            MenuItem::separator(),
            MenuItem::action(t(keys::MENU_NEXT_PROJECT_TAB), NextProjectTab),
            MenuItem::action(t(keys::MENU_PREV_PROJECT_TAB), PrevProjectTab),
        ]),
        Menu::new(t(keys::MENU_VIEW)).items([
            MenuItem::action(t(keys::MENU_VIEW_DIAGNOSTICS), ToggleDiagnosticsPanel)
                .checked(show_diagnostics),
            MenuItem::action(t(keys::MENU_VIEW_AI_ASSISTANT), ToggleAiChatPanel)
                .checked(show_ai_chat),
        ]),
        Menu::new(t(keys::MENU_WINDOW)).items([
            MenuItem::action(t(keys::MENU_MINIMIZE), MinimizeWindow),
            MenuItem::action(t(keys::MENU_ZOOM), ZoomWindow),
        ]),
    ]);
}
