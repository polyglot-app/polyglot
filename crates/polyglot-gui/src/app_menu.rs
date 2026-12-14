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
        ToggleOutputPanel,
        ToggleDiagnosticsPanel,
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
        KeyBinding::new("cmd-shift-o", ToggleOutputPanel, None),
        KeyBinding::new("cmd-shift-d", ToggleDiagnosticsPanel, None),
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
pub fn set_app_menus(show_output: bool, show_diagnostics: bool, cx: &mut App) {
    cx.set_menus(vec![
        Menu::new("Polyglot").items([
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Polyglot", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Polyglot", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("New Sample Project", NewSampleProject),
            MenuItem::action("Open Project…", OpenProject),
            MenuItem::separator(),
            MenuItem::action("Close Project Tab", CloseProjectTab),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Project").items([
            MenuItem::action("Build All Targets", BuildProject),
            MenuItem::separator(),
            MenuItem::action("Next Project Tab", NextProjectTab),
            MenuItem::action("Previous Project Tab", PrevProjectTab),
        ]),
        Menu::new("View").items([
            MenuItem::action("Compiled Output", ToggleOutputPanel).checked(show_output),
            MenuItem::action("Diagnostics & Warnings", ToggleDiagnosticsPanel)
                .checked(show_diagnostics),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", MinimizeWindow),
            MenuItem::action("Zoom", ZoomWindow),
        ]),
    ]);
}
