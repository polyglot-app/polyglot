//! Desktop GUI for the Polyglot localization studio built with `gpui-kit`.

mod ai;
/// Native application menu bar definitions, keyboard shortcuts and global action handlers.
pub mod app_menu;
/// Quick-open command palette modal and shortcut registry.
pub mod command_palette;
mod config_editor;
pub mod glossary_view;
pub mod glossary_wizard_modal;
mod highlighter;
mod i18n;
pub mod import_wizard_modal;
pub mod message_preview_modal;
/// Multi-step modal for project-scoped actions such as creating files, adding languages or adding targets.
pub mod project_action_modal;
mod project_summary;
/// Download and extraction helpers for Polyglot's built-in sandbox workspace.
pub mod sandbox;
/// Persisted GUI preferences, layout geometry and session state.
pub mod settings;
/// Main Polyglot studio window view and workspace orchestration.
pub mod studio_view;
/// Built-in color palettes and theme switching helpers.
pub mod themes;
pub mod toolbar_search;
mod workspace_config_editor;
mod workspace_model;

use gpui_kit::component::TitleBar;
use gpui_kit::component::tooltip::{Tooltip, TooltipDefaults};
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext as _, BorrowAppContext as _, Bounds, ElementId,
    Global, InteractiveElement as _, IntoElement, KeyBinding, NoAction, ParentElement as _, Point,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, TaskExt as _, Window,
    WindowBounds, WindowOptions, div, px,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
pub use studio_view::PolyglotStudio;
use tracing_subscriber::EnvFilter;

/// Base root `rem` size for the GUI window (GPUI default is `16px`).
/// Scales all `rems(...)`-based text and spacing utilities proportionally.
pub const UI_REM_SIZE_PX: f32 = 14.0;

/// Hover delay before tooltips appear across the GUI (up from the 500ms default).
pub const TOOLTIP_SHOW_DELAY: Duration = Duration::from_millis(900);

/// Builds a compact tooltip view slightly smaller than the default menu/body size.
pub fn text_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| {
        Tooltip::new(text.clone())
            .text_xs()
            .px_1p5()
            .build(window, cx)
    }
}

/// Wraps a control (such as a `Button` or `Switch`) with our compact, delayed tooltip.
pub fn with_tooltip(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    child: impl IntoElement,
) -> impl IntoElement {
    div()
        .id(id)
        .tooltip(text_tooltip(text))
        .tooltip_show_delay(TOOLTIP_SHOW_DELAY)
        .child(child)
}

#[cfg(debug_assertions)]
#[derive(Debug, Default, PartialEq)]
struct LaunchArgs {
    paths: Vec<PathBuf>,
    isolated: bool,
}

#[cfg(debug_assertions)]
fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut paths = Vec::new();
    let mut isolated = false;

    for arg in args.into_iter().map(Into::into) {
        match arg.as_str() {
            "--isolated" => isolated = true,
            _ if arg.starts_with("--") => {}
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    LaunchArgs { paths, isolated }
}

fn default_window_bounds(cx: &gpui_kit::App) -> WindowBounds {
    let bounds = Bounds::centered(
        None,
        Size {
            width: px(1320.),
            height: px(840.),
        },
        cx,
    );
    WindowBounds::Windowed(bounds)
}

fn default_startup(
    explicit_cli_paths: &[PathBuf],
    cx: &gpui_kit::App,
) -> (settings::GuiSettings, Vec<PathBuf>, WindowBounds) {
    let saved = settings::GuiSettings::load();
    let mut paths = explicit_cli_paths.to_vec();
    // Only auto-open ./polyglot.toml when the user has no saved session projects or workspaces.
    if paths.is_empty()
        && saved.session.open_projects.is_empty()
        && saved.session.open_workspaces.is_empty()
    {
        let cwd_toml = PathBuf::from("polyglot.toml");
        if cwd_toml.exists() {
            let abs = std::path::absolute(&cwd_toml).unwrap_or(cwd_toml);
            paths.push(abs);
        }
    }
    let bounds = saved
        .layout
        .window_bounds
        .and_then(|wb| wb.to_window_bounds())
        .unwrap_or_else(|| default_window_bounds(cx));
    (saved, paths, bounds)
}

/// Snapshot of an open window for rendering inside the native Window menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowMenuEntry {
    /// Numeric identifier of the open window.
    pub window_id: u64,
    /// Display title shown for the window in the menu.
    pub title: String,
    /// Whether this window is currently the active window.
    pub is_active: bool,
}

struct OpenWindowEntry {
    id: u64,
    handle: AnyWindowHandle,
    title: String,
    /// Canonical `polyglot.toml` paths of all workspaces and projects currently open in this window.
    owned_paths: HashSet<PathBuf>,
}

/// Process-wide RAII guard holding both exclusive in-memory AI write locks and cross-process
/// OS kernel [`polyglot_lib::ProjectBuildLock`]s for one or more canonical project
/// `polyglot.toml` paths. Automatically releases all held locks when dropped.
#[derive(Debug)]
pub struct ProjectLockGuard {
    owner_window_id: u64,
    keys: Vec<PathBuf>,
    _build_locks: Vec<polyglot_lib::ProjectBuildLock>,
}

impl Drop for ProjectLockGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = project_lock_table().lock() {
            for key in &self.keys {
                if map.get(key) == Some(&self.owner_window_id) {
                    map.remove(key);
                }
            }
        }
    }
}

fn project_lock_table() -> &'static Mutex<HashMap<PathBuf, u64>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Atomically acquires exclusive in-memory AI write locks and cross-process OS kernel
/// [`polyglot_lib::ProjectBuildLock`]s for all canonical project paths in `keys`.
///
/// All-or-nothing: if any path is already locked in memory or by another OS process (such as
/// `polyglot-cli`), no locks are kept and the first conflicting path is returned in `Err`.
/// Paths are sorted deterministically before acquiring kernel locks to prevent multi-project
/// lock-order deadlocks.
pub fn try_acquire_project_locks(
    owner_window_id: u64,
    keys: &[PathBuf],
) -> Result<ProjectLockGuard, PathBuf> {
    let mut map = project_lock_table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for key in keys {
        if map.contains_key(key) {
            return Err(key.clone());
        }
    }

    let mut unique: Vec<PathBuf> = keys.to_vec();
    unique.sort();
    unique.dedup();

    let mut build_locks = Vec::with_capacity(unique.len());
    for key in &unique {
        let (project_root, _) = polyglot_lib::resolve_config_path(key);
        match polyglot_lib::ProjectBuildLock::try_acquire(&project_root) {
            Ok(Some(lock)) => build_locks.push(lock),
            Ok(None) => return Err(key.clone()),
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    project = %project_root.display(),
                    "failed to acquire OS project build lock; continuing with in-memory lock only"
                );
            }
        }
    }

    for key in &unique {
        map.insert(key.clone(), owner_window_id);
    }
    Ok(ProjectLockGuard {
        owner_window_id,
        keys: unique,
        _build_locks: build_locks,
    })
}

/// Returns `true` if `canonical_config_path` is currently locked by any window's active AI run.
pub fn is_project_locked_globally(canonical_config_path: &Path) -> bool {
    project_lock_table()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains_key(canonical_config_path)
}

/// Application-wide registry of open `PolyglotStudio` windows for the Window menu and
/// Switch Window command.
#[derive(Default)]
pub struct WindowRegistry {
    windows: Vec<OpenWindowEntry>,
    active_window_id: Option<u64>,
    isolated_mode: bool,
}

impl Global for WindowRegistry {}

pub(crate) fn register_window(handle: AnyWindowHandle, title: String, cx: &mut App) {
    let id = handle.window_id().as_u64();
    if !cx.has_global::<WindowRegistry>() {
        cx.set_global(WindowRegistry::default());
    }
    cx.update_global::<WindowRegistry, _>(|reg, _| {
        if let Some(existing) = reg.windows.iter_mut().find(|w| w.id == id) {
            existing.title = title;
        } else {
            reg.windows.push(OpenWindowEntry {
                id,
                handle,
                title,
                owned_paths: HashSet::new(),
            });
        }
        reg.active_window_id = Some(id);
    });
}

pub(crate) fn unregister_window(window_id: u64, cx: &mut App) {
    if !cx.has_global::<WindowRegistry>() {
        return;
    }
    cx.update_global::<WindowRegistry, _>(|reg, _| {
        reg.windows.retain(|w| w.id != window_id);
        if reg.active_window_id == Some(window_id) {
            reg.active_window_id = reg.windows.last().map(|w| w.id);
        }
    });
}

pub(crate) fn set_window_title_in_registry(window_id: u64, title: String, cx: &mut App) {
    if !cx.has_global::<WindowRegistry>() {
        return;
    }
    cx.update_global::<WindowRegistry, _>(|reg, _| {
        if let Some(existing) = reg.windows.iter_mut().find(|w| w.id == window_id) {
            existing.title = title;
        }
    });
}

pub(crate) fn set_active_window_in_registry(window_id: u64, cx: &mut App) {
    if !cx.has_global::<WindowRegistry>() {
        return;
    }
    cx.update_global::<WindowRegistry, _>(|reg, _| {
        if reg.windows.iter().any(|w| w.id == window_id) {
            reg.active_window_id = Some(window_id);
        }
    });
}

/// Updates the set of canonical workspace/project `polyglot.toml` paths owned by `window_id`.
pub(crate) fn set_window_owned_paths(window_id: u64, paths: HashSet<PathBuf>, cx: &mut App) {
    if !cx.has_global::<WindowRegistry>() {
        return;
    }
    cx.update_global::<WindowRegistry, _>(|reg, _| {
        if let Some(existing) = reg.windows.iter_mut().find(|w| w.id == window_id) {
            existing.owned_paths = paths;
        }
    });
}

/// Returns `(owner_window_id, conflicting_path)` if any OTHER open window already owns one of `paths`.
pub(crate) fn find_window_owning_any_path(
    exclude_window_id: u64,
    paths: &[PathBuf],
    cx: &App,
) -> Option<(u64, PathBuf)> {
    let reg = cx.try_global::<WindowRegistry>()?;
    for entry in &reg.windows {
        if entry.id == exclude_window_id {
            continue;
        }
        for path in paths {
            if entry.owned_paths.contains(path) {
                return Some((entry.id, path.clone()));
            }
        }
    }
    None
}

/// Returns the list of currently open windows for the native Window menu.
pub fn window_menu_entries(cx: &App) -> Vec<WindowMenuEntry> {
    let Some(reg) = cx.try_global::<WindowRegistry>() else {
        return Vec::new();
    };
    reg.windows
        .iter()
        .map(|w| WindowMenuEntry {
            window_id: w.id,
            title: w.title.clone(),
            is_active: reg.active_window_id == Some(w.id),
        })
        .collect()
}

/// Activates and focuses the open window with `window_id`, if it still exists.
pub fn focus_window_by_id(window_id: u64, cx: &mut App) {
    let handle = cx
        .try_global::<WindowRegistry>()
        .and_then(|reg| reg.windows.iter().find(|w| w.id == window_id))
        .map(|w| w.handle);
    if let Some(handle) = handle {
        set_active_window_in_registry(window_id, cx);
        let _ = handle.update(cx, |_, window, _| {
            window.activate_window();
        });
    }
}

/// Cycles focus to the next open `PolyglotStudio` window.
pub fn switch_to_next_window(cx: &mut App) {
    let next_id = cx.try_global::<WindowRegistry>().and_then(|reg| {
        if reg.windows.len() < 2 {
            return None;
        }
        let cur_ix = reg
            .active_window_id
            .and_then(|id| reg.windows.iter().position(|w| w.id == id))
            .unwrap_or(0);
        let next_ix = (cur_ix + 1) % reg.windows.len();
        Some(reg.windows[next_ix].id)
    });
    if let Some(id) = next_id {
        focus_window_by_id(id, cx);
    }
}

/// Opens a new empty `PolyglotStudio` window (starting at the launch screen) cascaded slightly
/// from existing windows.
pub fn open_new_studio_window(cx: &mut App) {
    let (count, isolated_mode) = cx
        .try_global::<WindowRegistry>()
        .map(|r| (r.windows.len(), r.isolated_mode))
        .unwrap_or((0, false));

    let offset = px(((count % 6) as f32) * 28.0);
    let mut bounds = Bounds::centered(
        None,
        Size {
            width: px(1320.),
            height: px(840.),
        },
        cx,
    );
    bounds.origin = Point {
        x: bounds.origin.x + offset,
        y: bounds.origin.y + offset,
    };

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(Size {
            width: px(900.),
            height: px(580.),
        }),
        ..TitleBar::window_options()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        #[cfg(debug_assertions)]
        if isolated_mode {
            return cx.new(|cx| PolyglotStudio::new_isolated(Vec::new(), window, cx));
        }
        let _ = isolated_mode;
        cx.new(|cx| PolyglotStudio::new_empty_window(window, cx))
    })
    .detach_and_log_err(cx);
}

/// Initializes `gpui-kit` and installs Polyglot's dialog accessibility keybindings.
///
/// Unbinds `gpui-base`'s `Dialog` `"enter" -> Confirm` keybinding so pressing Return on any
/// keyboard-focused button inside a dialog invokes that focused button's `on_click` action
/// via GPUI's native keyboard activation instead of being swallowed by the dialog's `Confirm`
/// action (while preserving `Escape` -> `Cancel` to dismiss dialogs).
pub fn init_gui_kit(cx: &mut App) {
    gpui_kit::init(cx);
    cx.bind_keys([KeyBinding::new("enter", NoAction, Some("Dialog"))]);
}

/// Launches the Polyglot desktop GUI application and opens the initial studio window.
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_target(false)
        .init();

    #[cfg(debug_assertions)]
    let (explicit_cli_paths, isolated) = {
        let launch = parse_launch_args(std::env::args().skip(1));
        (launch.paths, launch.isolated)
    };
    #[cfg(not(debug_assertions))]
    let explicit_cli_paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            init_gui_kit(cx);
            cx.set_global(TooltipDefaults::new().with_show_delay(TOOLTIP_SHOW_DELAY));
            #[cfg(debug_assertions)]
            cx.set_global(WindowRegistry {
                isolated_mode: isolated,
                ..WindowRegistry::default()
            });
            #[cfg(not(debug_assertions))]
            cx.set_global(WindowRegistry::default());

            #[cfg(debug_assertions)]
            let (saved_settings, startup_paths, window_bounds) = if isolated {
                (
                    settings::GuiSettings::default(),
                    explicit_cli_paths.clone(),
                    default_window_bounds(cx),
                )
            } else {
                default_startup(&explicit_cli_paths, cx)
            };

            #[cfg(not(debug_assertions))]
            let (saved_settings, startup_paths, window_bounds) =
                default_startup(&explicit_cli_paths, cx);

            app_menu::init_app_menu(
                saved_settings.layout.show_diagnostics,
                saved_settings.layout.show_ai_chat,
                &saved_settings.recent_projects,
                cx,
            );
            saved_settings.theme.apply(saved_settings.palette, None, cx);

            let options = WindowOptions {
                window_bounds: Some(window_bounds),
                window_min_size: Some(Size {
                    width: px(900.),
                    height: px(580.),
                }),
                ..TitleBar::window_options()
            };

            let initial = startup_paths;
            gpui_kit::open_window(options, cx, move |window, cx| {
                #[cfg(debug_assertions)]
                if isolated {
                    return cx.new(|cx| PolyglotStudio::new_isolated(initial, window, cx));
                }
                cx.new(|cx| PolyglotStudio::new(initial, window, cx))
            })
            .detach_and_log_err(cx);
        });
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn parses_isolated_flag() {
        let parsed = parse_launch_args(["--isolated", "/tmp/my_project"]);
        assert!(parsed.isolated);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
    }

    #[test]
    fn normal_launch_leaves_isolated_false() {
        let parsed = parse_launch_args(["/tmp/my_project"]);
        assert_eq!(parsed.paths, vec![PathBuf::from("/tmp/my_project")]);
        assert!(!parsed.isolated);
    }

    #[test]
    fn project_lock_registry_is_atomic_and_releases_on_drop() {
        let p_a = PathBuf::from("/tmp/polyglot-lock-test-a/polyglot.toml");
        let p_b = PathBuf::from("/tmp/polyglot-lock-test-b/polyglot.toml");
        let p_c = PathBuf::from("/tmp/polyglot-lock-test-c/polyglot.toml");

        let guard1 = try_acquire_project_locks(1, &[p_a.clone(), p_b.clone()])
            .expect("initial workspace lock should succeed");
        assert!(is_project_locked_globally(&p_a));
        assert!(is_project_locked_globally(&p_b));
        assert!(!is_project_locked_globally(&p_c));

        // Attempting to lock an overlapping set [p_c, p_b] from window 2 must fail atomically
        // without leaving p_c locked.
        let err = try_acquire_project_locks(2, &[p_c.clone(), p_b.clone()])
            .expect_err("overlapping lock must fail");
        assert_eq!(err, p_b);
        assert!(
            !is_project_locked_globally(&p_c),
            "atomic all-or-nothing acquisition must not leave p_c locked"
        );

        // Dropping guard1 releases both p_a and p_b immediately (both in-memory and OS locks).
        let (root_a, _) = polyglot_lib::resolve_config_path(&p_a);
        assert!(
            polyglot_lib::ProjectBuildLock::try_acquire(&root_a)
                .unwrap()
                .is_none(),
            "OS build lock must be held while ProjectLockGuard is alive"
        );
        drop(guard1);
        assert!(!is_project_locked_globally(&p_a));
        assert!(!is_project_locked_globally(&p_b));
        assert!(
            polyglot_lib::ProjectBuildLock::try_acquire(&root_a)
                .unwrap()
                .is_some(),
            "OS build lock must be released when ProjectLockGuard is dropped"
        );

        let _guard2 = try_acquire_project_locks(2, &[p_c.clone(), p_b.clone()])
            .expect("lock should succeed after previous guard is dropped");
        assert!(is_project_locked_globally(&p_b));
        assert!(is_project_locked_globally(&p_c));
    }
}
