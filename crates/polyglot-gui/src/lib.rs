//! Desktop GUI for the Polyglot localization studio built with `gpui-kit`.

#[doc(hidden)]
pub mod ai;
/// Native application menu bar definitions, keyboard shortcuts and global action handlers.
pub mod app_menu;
/// Quick-open command palette modal and shortcut registry.
pub mod command_palette;
#[doc(hidden)]
pub mod config_editor;
/// Custom `polyglot://` deep-link URL parsing and stub dispatch.
pub mod deep_link;
/// Pure diagnostic grouping and row-flattening helpers for the Diagnostics panel.
pub mod diagnostics_groups;
/// File-editor locale notes gutter provider, `.mf2` line index and split-rail types.
pub mod editor_notes;
/// Extension traits, branding metadata and host-command bridge for commercial editions.
pub mod extension;
/// CAT glossary management view.
pub mod glossary_view;
/// Modal wizard for creating and editing glossaries.
pub mod glossary_wizard_modal;
#[doc(hidden)]
pub mod highlighter;
/// Centered modal dialog comparing a historical revision against the current version.
pub mod history_diff_modal;
/// Right-hand History & Time Travel sidebar operating at the locale or glossary level.
pub mod history_panel;
#[doc(hidden)]
pub mod i18n;
/// Multi-step modal wizard for importing external localization files.
pub mod import_wizard_modal;
/// Cross-platform daily rolling file logging and retention cleanup.
pub mod logging;
/// Live message preview modal with interactive variable inputs.
pub mod message_editor_panel;
/// Right-hand Notes browser sidebar for jumping to message and document locale notes.
pub mod notes_panel;
/// Shared consistent-height title bar for all docked panels and split editors.
pub mod panel_title_bar;
/// Multi-step modal for project-scoped actions such as creating files, adding languages or adding targets.
pub mod project_action_modal;
#[doc(hidden)]
pub mod project_summary;
/// Center-pane dual-mode editor for customizable AI system and quick prompts.
pub mod prompts_editor;
/// Download and extraction helpers for Polyglot's built-in sandbox workspace.
pub mod sandbox;
/// Generic in-memory scroll position store for virtualized list views.
pub mod scroll_memory;
/// Persisted GUI preferences, layout geometry and session state.
pub mod settings;
/// Syntax-aware, Protected-Terms-aware spell checking for the Message Editor.
pub mod spellcheck;
/// Main Polyglot studio window view and workspace orchestration.
pub mod studio_view;
/// Docked split panel for editing CAT glossary terms.
pub mod term_editor_panel;
/// Built-in color palettes and theme switching helpers.
pub mod themes;
/// Unified toolbar FTS5 search popover and result grouping.
pub mod toolbar_search;
/// Formal visual UI state models and window screen state machine.
pub mod ui_state;
#[doc(hidden)]
pub mod workspace_config_editor;
#[doc(hidden)]
pub mod workspace_model;

/// Re-export of `gpui_kit` so downstream extension crates (such as Polyglot Pro) always share
/// the exact same GPUI types without duplicating the dependency.
pub use gpui_kit;
pub use panel_title_bar::{PANEL_TITLE_BAR_HEIGHT_REMS, PanelTitleBar};
pub use ui_state::{
    DEFAULT_AI_PANEL_WIDTH, DEFAULT_DIAGNOSTICS_HEIGHT, DEFAULT_HISTORY_PANEL_WIDTH,
    DEFAULT_LEFT_SIDEBAR_WIDTH, DEFAULT_NOTES_PANEL_WIDTH, DockLayoutState,
    EXTENSION_SIDE_PANEL_WIDTH_PX, OverlayEntry, OverlayId, OverlaySlideAnim, OverlayStack,
    OverlayTier, PersistedUiState, ProjectTabUiState, SavedActiveDocument, SavedListOffset,
    SavedWindowBounds, ScreenMode, UI_STATE_SCHEMA_VERSION, WindowScreen, WindowUiState,
    compute_window_key,
};

pub use extension::{
    AppBrand, ExtensionCommand, ExtensionMenuItem, ExtensionMenuTarget, ExtensionOverlaySlot,
    ExtensionSearchHit, ExtensionSearchQuery, ExtensionSettingsTab, HostCommand, NoopExtension,
    NotificationKind, SidebarFooterSlot, SidebarRowContext, SidebarRowKind, StudioEvent,
    StudioExtension, StudioHost, active_extension, install_extension,
};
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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
pub use studio_view::PolyglotStudio;

/// Base root `rem` size for the GUI window (GPUI default is `16px`).
/// Scales all `rems(...)`-based text and spacing utilities proportionally.
pub const UI_REM_SIZE_PX: f32 = 14.0;

/// Hover delay before tooltips appear across the GUI (up from the 500ms default).
pub const TOOLTIP_SHOW_DELAY: Duration = Duration::from_millis(900);

static EDITION_LABEL: OnceLock<String> = OnceLock::new();

/// Sets an optional edition badge label (for example `"Pro"`) displayed in the About dialog.
///
/// Subsequent calls after the label has already been set are ignored.
pub fn set_edition_label(label: impl Into<String>) {
    let label = label.into();
    let trimmed = label.trim();
    if !trimmed.is_empty() {
        let _ = EDITION_LABEL.set(trimmed.to_string());
    }
}

/// Returns the configured edition badge label for the About dialog, if any.
pub fn edition_label() -> Option<&'static str> {
    EDITION_LABEL.get().map(String::as_str)
}

static HIDE_SIDEBAR_CTA: AtomicBool = AtomicBool::new(false);

/// Target URL opened by the default Community Edition sidebar footer CTA ("Upgrade to Pro").
///
/// Points to `staging.polyglotstudio.app` in debug builds and to `polyglotstudio.app` in
/// release builds.
#[cfg(debug_assertions)]
pub const SIDEBAR_CTA_URL: &str = "https://staging.polyglotstudio.app/upgrade/";

/// Target URL opened by the default Community Edition sidebar footer CTA ("Upgrade to Pro").
///
/// Points to `staging.polyglotstudio.app` in debug builds and to `polyglotstudio.app` in
/// release builds.
#[cfg(not(debug_assertions))]
pub const SIDEBAR_CTA_URL: &str = "https://polyglotstudio.app/upgrade/";

/// Hides the default Community Edition sidebar footer CTA ("Upgrade to Pro") at the bottom of
/// the project tree.
///
/// Commercial shells (such as Polyglot Pro) can call this at startup — or override
/// [`StudioExtension::render_sidebar_footer`] to return [`SidebarFooterSlot::Hidden`] — to
/// suppress the default upgrade link without affecting custom extension footers.
pub fn hide_sidebar_cta() {
    set_sidebar_cta_hidden(true);
}

/// Sets whether the default Community Edition sidebar footer CTA is hidden.
pub fn set_sidebar_cta_hidden(hidden: bool) {
    HIDE_SIDEBAR_CTA.store(hidden, Ordering::Relaxed);
}

/// Returns `true` when [`hide_sidebar_cta`] (or [`set_sidebar_cta_hidden(true)`]) has been
/// called to suppress the default sidebar footer CTA.
pub fn is_sidebar_cta_hidden() -> bool {
    HIDE_SIDEBAR_CTA.load(Ordering::Relaxed)
}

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

/// Unified translation status badge kind shared between the Summary list view
/// and the Message Editor so labels and colors never drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageStatusBadge {
    /// Entry belongs to the project's source locale.
    Source,
    /// Target locale has a valid translation (or an approved identical loan word).
    Translated,
    /// Source text matches an active Protected Term and the target keeps it verbatim.
    Protected,
    /// Source message changed after this target locale was translated.
    Stale,
    /// Target entry is empty or unapproved-identical to the source text.
    Untranslated,
    /// Key is absent in this target locale.
    Missing,
}

impl From<&polyglot_lib::LocaleItemState> for MessageStatusBadge {
    fn from(state: &polyglot_lib::LocaleItemState) -> Self {
        match state {
            polyglot_lib::LocaleItemState::Translated { .. } => Self::Translated,
            polyglot_lib::LocaleItemState::Protected { .. } => Self::Protected,
            polyglot_lib::LocaleItemState::Stale { .. } => Self::Stale,
            polyglot_lib::LocaleItemState::Untranslated { .. } => Self::Untranslated,
            polyglot_lib::LocaleItemState::Missing => Self::Missing,
        }
    }
}

impl From<polyglot_lib::PreviewLocaleStatus> for MessageStatusBadge {
    fn from(status: polyglot_lib::PreviewLocaleStatus) -> Self {
        match status {
            polyglot_lib::PreviewLocaleStatus::Source => Self::Source,
            polyglot_lib::PreviewLocaleStatus::Translated => Self::Translated,
            polyglot_lib::PreviewLocaleStatus::Protected => Self::Protected,
            polyglot_lib::PreviewLocaleStatus::Stale => Self::Stale,
            polyglot_lib::PreviewLocaleStatus::Untranslated => Self::Untranslated,
            polyglot_lib::PreviewLocaleStatus::Missing => Self::Missing,
        }
    }
}

/// Returns the canonical `(label, color)` for a message status badge in the Message Editor.
pub fn status_badge_style(badge: MessageStatusBadge, cx: &App) -> (String, gpui_kit::Hsla) {
    use gpui_kit::component::ActiveTheme as _;
    match badge {
        MessageStatusBadge::Source => (
            i18n::t(i18n::keys::PREVIEW_MODAL_STATUS_SOURCE),
            cx.theme().primary,
        ),
        MessageStatusBadge::Translated => (
            i18n::t(i18n::keys::PREVIEW_MODAL_STATUS_TRANSLATED),
            cx.theme().success,
        ),
        MessageStatusBadge::Protected => (
            i18n::t(i18n::keys::PREVIEW_MODAL_STATUS_PROTECTED),
            cx.theme().info,
        ),
        MessageStatusBadge::Stale => (
            i18n::t(i18n::keys::PREVIEW_MODAL_STATUS_NEEDS_UPDATE),
            cx.theme().warning,
        ),
        MessageStatusBadge::Untranslated => (
            i18n::t(i18n::keys::PREVIEW_MODAL_STATUS_UNTRANSLATED),
            cx.theme().warning,
        ),
        MessageStatusBadge::Missing => (
            i18n::t(i18n::keys::PREVIEW_MODAL_STATUS_MISSING),
            cx.theme().danger,
        ),
    }
}

/// Returns the canonical `(label, color)` for a locale status chip in the Summary list view,
/// sharing the exact same color mapping as [`status_badge_style`].
pub fn summary_locale_badge_style(
    badge: MessageStatusBadge,
    locale: &str,
    cx: &App,
) -> (String, gpui_kit::Hsla) {
    let (_, color) = status_badge_style(badge, cx);
    let key = match badge {
        MessageStatusBadge::Source | MessageStatusBadge::Translated => {
            i18n::keys::SUMMARY_BADGE_TRANSLATED
        }
        MessageStatusBadge::Protected => i18n::keys::SUMMARY_BADGE_PROTECTED,
        MessageStatusBadge::Stale => i18n::keys::SUMMARY_BADGE_NEEDS_UPDATE,
        MessageStatusBadge::Untranslated => i18n::keys::SUMMARY_BADGE_UNTRANSLATED,
        MessageStatusBadge::Missing => i18n::keys::SUMMARY_BADGE_MISSING,
    };
    (i18n::tf(key, &[("locale", locale.into())]), color)
}

/// Renders a compact, consistently styled status pill shared by the Summary list view
/// and the Message Editor.
pub fn status_chip(label: String, color: gpui_kit::Hsla, cx: &App) -> impl IntoElement {
    use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
    div()
        .px_1p5()
        .py(gpui_kit::px(1.))
        .rounded(cx.theme().radius * 0.75)
        .border_1()
        .border_color(color.opacity(0.4))
        .bg(color.opacity(0.12))
        .text_xs()
        .font_medium()
        .text_color(color)
        .child(SharedString::from(label))
}

/// Parsed debug-build CLI launch arguments.
#[cfg(debug_assertions)]
#[doc(hidden)]
#[derive(Debug, Default, PartialEq)]
pub struct LaunchArgs {
    /// Positional project or workspace paths passed on the command line.
    pub paths: Vec<PathBuf>,
    /// `polyglot://` deep-link URLs passed on the command line (Windows/Linux launches).
    pub deep_links: Vec<String>,
    /// Whether `--isolated` mode was requested.
    pub isolated: bool,
}

/// Parses debug-build CLI launch arguments into [`LaunchArgs`].
#[cfg(debug_assertions)]
#[doc(hidden)]
pub fn parse_launch_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut paths = Vec::new();
    let mut deep_links = Vec::new();
    let mut isolated = false;

    for arg in args.into_iter().map(Into::into) {
        match arg.as_str() {
            "--isolated" => isolated = true,
            _ if arg.starts_with("--") => {}
            _ if deep_link::is_deep_link_url(&arg) => deep_links.push(arg),
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    LaunchArgs {
        paths,
        deep_links,
        isolated,
    }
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
) -> (
    settings::GuiSettings,
    PersistedUiState,
    Vec<PathBuf>,
    WindowBounds,
) {
    let saved_settings = settings::GuiSettings::load();
    let saved_ui = PersistedUiState::load();
    let primary = saved_ui.primary_window();
    let mut paths = explicit_cli_paths.to_vec();
    // Only auto-open ./polyglot.toml when the user has no saved session projects or workspaces.
    let has_saved_session =
        primary.is_some_and(|w| !w.projects.is_empty() || !w.open_workspaces.is_empty());
    if paths.is_empty() && !has_saved_session {
        let cwd_toml = PathBuf::from("polyglot.toml");
        if cwd_toml.exists() {
            let abs = std::path::absolute(&cwd_toml).unwrap_or(cwd_toml);
            paths.push(abs);
        }
    }
    let bounds = primary
        .and_then(|w| w.bounds)
        .and_then(|wb| wb.to_window_bounds())
        .unwrap_or_else(|| default_window_bounds(cx));
    (saved_settings, saved_ui, paths, bounds)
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
        let tx = project_lock_release_tx();
        for key in &self.keys {
            let _ = tx.send(key.clone());
        }
    }
}

fn project_lock_release_tx() -> &'static tokio::sync::broadcast::Sender<PathBuf> {
    static TX: OnceLock<tokio::sync::broadcast::Sender<PathBuf>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, _) = tokio::sync::broadcast::channel(64);
        tx
    })
}

/// Subscribes to notifications emitted whenever a [`ProjectLockGuard`] drops and releases its
/// canonical project `polyglot.toml` path(s).
pub fn subscribe_project_lock_released() -> tokio::sync::broadcast::Receiver<PathBuf> {
    project_lock_release_tx().subscribe()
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

/// Enables or disables isolated mode for subsequent [`open_new_studio_window`] calls
/// (used by headless tests so new windows do not spawn OS filesystem watchers or touch
/// the user's real SQLite database).
#[cfg(debug_assertions)]
pub fn set_window_registry_isolated(isolated: bool, cx: &mut App) {
    if cx.has_global::<WindowRegistry>() {
        cx.global_mut::<WindowRegistry>().isolated_mode = isolated;
    } else {
        cx.set_global(WindowRegistry {
            isolated_mode: isolated,
            ..WindowRegistry::default()
        });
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
            return cx.new(|cx| PolyglotStudio::new_isolated_empty_window(window, cx));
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
    run_with_extension(AppBrand::default(), Box::new(NoopExtension));
}

/// Launches the Polyglot desktop GUI application with custom product branding and a
/// [`StudioExtension`] implementation.
pub fn run_with_extension(brand: AppBrand, ext: Box<dyn StudioExtension>) {
    let _log_guard = logging::init_logging();

    #[cfg(debug_assertions)]
    let (explicit_cli_paths, cli_deep_links, isolated) = {
        let launch = parse_launch_args(std::env::args().skip(1));
        (launch.paths, launch.deep_links, launch.isolated)
    };
    #[cfg(not(debug_assertions))]
    let (explicit_cli_paths, cli_deep_links) = {
        let mut paths = Vec::new();
        let mut deep_links = Vec::new();
        for arg in std::env::args_os().skip(1) {
            if let Some(text) = arg.to_str()
                && deep_link::is_deep_link_url(text)
            {
                deep_links.push(text.to_string());
                continue;
            }
            paths.push(PathBuf::from(arg));
        }
        (paths, deep_links)
    };

    if !cli_deep_links.is_empty() {
        deep_link::handle_deep_links(&cli_deep_links);
    }

    let app = gpui_kit::application().with_assets(gpui_kit::assets::AllAssets);
    app.on_open_urls(|urls| {
        deep_link::handle_deep_links(&urls);
    });
    app.run(move |cx| {
        init_gui_kit(cx);
        install_extension(brand, ext, cx);
        for link in deep_link::take_pending_deep_links() {
            active_extension(cx).on_event(StudioEvent::DeepLink(link));
        }
        cx.set_global(TooltipDefaults::new().with_show_delay(TOOLTIP_SHOW_DELAY));
        #[cfg(debug_assertions)]
        cx.set_global(WindowRegistry {
            isolated_mode: isolated,
            ..WindowRegistry::default()
        });
        #[cfg(not(debug_assertions))]
        cx.set_global(WindowRegistry::default());

        #[cfg(debug_assertions)]
        let (saved_settings, saved_ui, startup_paths, window_bounds) = if isolated {
            (
                settings::GuiSettings::default(),
                PersistedUiState::default(),
                explicit_cli_paths.clone(),
                default_window_bounds(cx),
            )
        } else {
            default_startup(&explicit_cli_paths, cx)
        };

        #[cfg(not(debug_assertions))]
        let (saved_settings, saved_ui, startup_paths, window_bounds) =
            default_startup(&explicit_cli_paths, cx);

        let initial_dock = saved_ui
            .primary_window()
            .map(|w| &w.dock)
            .unwrap_or(&saved_ui.default_layout);
        app_menu::init_app_menu(
            initial_dock.show_diagnostics,
            initial_dock.show_ai_chat,
            &saved_settings.recent_projects,
            cx,
        );
        saved_settings.theme.apply(saved_settings.palette, None, cx);
        themes::apply_base_font_size(saved_settings.base_font_size, None, cx);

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
