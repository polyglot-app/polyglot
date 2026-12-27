//! Extension traits, branding metadata and host-command bridge for commercial or custom
//! editions of Polyglot Studio (such as Polyglot Pro).

use crate::command_palette::CommandGroup;
use gpui_kit::assets::IconName;
use gpui_kit::{AnyElement, App, Global, Window};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Product branding and About-dialog metadata supplied to [`crate::run_with_extension`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppBrand {
    /// Display name of the application (defaults to the localized `"Polyglot"` string when `None`).
    pub product_name: Option<String>,
    /// Optional edition badge shown beside the app name in the About dialog (e.g. `"Pro"`).
    pub edition_label: Option<String>,
    /// Optional PNG bytes overriding the default application icon in the About dialog.
    pub icon_png: Option<Arc<[u8]>>,
    /// Optional tagline shown in the About dialog (defaults to the localized OSS tagline when `None`).
    pub tagline: Option<String>,
}

impl Default for AppBrand {
    fn default() -> Self {
        Self {
            product_name: None,
            edition_label: crate::edition_label().map(str::to_owned),
            icon_png: None,
            tagline: None,
        }
    }
}

impl AppBrand {
    /// Creates a new default [`AppBrand`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets a custom product name (e.g. `"Polyglot Pro"`).
    pub fn with_product_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        if !name.trim().is_empty() {
            self.product_name = Some(name);
        }
        self
    }

    /// Sets an edition badge label shown in the About dialog (e.g. `"Pro"`).
    pub fn with_edition_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            self.edition_label = Some(trimmed.to_string());
        }
        self
    }

    /// Sets custom PNG icon bytes displayed in the About dialog.
    pub fn with_icon_png(mut self, bytes: impl Into<Arc<[u8]>>) -> Self {
        self.icon_png = Some(bytes.into());
        self
    }

    /// Sets a custom tagline displayed in the About dialog.
    pub fn with_tagline(mut self, tagline: impl Into<String>) -> Self {
        let tagline = tagline.into();
        if !tagline.trim().is_empty() {
            self.tagline = Some(tagline);
        }
        self
    }
}

/// Severity level for toast notifications pushed by a [`StudioExtension`] via [`StudioHost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    /// Informational notification.
    Info,
    /// Success confirmation notification.
    Success,
    /// Warning notification.
    Warning,
    /// Error notification.
    Error,
}

/// Visual presentation slot for an extension-owned floating overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionOverlaySlot {
    /// Right-hand overlay side panel (animated slide-in/slide-out managed by the studio host).
    SidePanel,
    /// Centered modal dialog stacked above side panels.
    Modal,
}

/// Asynchronous commands pushed from a [`StudioExtension`] back to a `PolyglotStudio` window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostCommand {
    /// Displays a toast notification in the studio window.
    Notify {
        /// Notification severity styling.
        kind: NotificationKind,
        /// Optional notification title.
        title: Option<String>,
        /// Notification body text.
        message: String,
    },
    /// Requests that the studio reload an open project from disk/database after remote sync.
    ReloadProject {
        /// Root directory of the project to reload.
        root_dir: PathBuf,
        /// Optional list of keys touched by the remote sync so dirty editor buffers for unrelated
        /// keys are preserved cleanly.
        touched_keys: Option<Vec<String>>,
    },
    /// Opens the extension's modal host slot with the given identifier.
    OpenModal {
        /// Extension-defined modal identifier passed to [`StudioExtension::render_modal`].
        modal_id: String,
    },
    /// Closes the topmost open extension overlay, if any.
    CloseModal,
    /// Opens an extension overlay in the requested [`ExtensionOverlaySlot`].
    OpenOverlay {
        /// Stable extension-defined overlay identifier.
        id: String,
        /// Visual presentation slot (`SidePanel` or `Modal`).
        slot: ExtensionOverlaySlot,
    },
    /// Closes a specific extension overlay (playing the host slide-out animation for `SidePanel`).
    CloseOverlay {
        /// Identifier of the overlay to close.
        id: String,
    },
    /// Requests a UI re-render (for example after sync status or presence state changes).
    RefreshUi,
}

/// Cloneable command channel allowing a [`StudioExtension`] (including background tasks) to push
/// updates, notifications and modal requests back to its attached `PolyglotStudio` window.
#[derive(Clone, Debug)]
pub struct StudioHost {
    tx: mpsc::UnboundedSender<HostCommand>,
}

impl StudioHost {
    /// Creates a new [`StudioHost`] paired with its receiving channel.
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<HostCommand>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }

    /// Sends a raw [`HostCommand`] to the studio window. Returns `false` if the window closed.
    pub fn send(&self, command: HostCommand) -> bool {
        self.tx.send(command).is_ok()
    }

    /// Displays a toast notification in the studio window.
    pub fn notify(
        &self,
        kind: NotificationKind,
        title: Option<String>,
        message: impl Into<String>,
    ) -> bool {
        self.send(HostCommand::Notify {
            kind,
            title,
            message: message.into(),
        })
    }

    /// Requests that the studio reload an open project after remote changes were applied.
    pub fn reload_project(&self, root_dir: impl Into<PathBuf>) -> bool {
        self.send(HostCommand::ReloadProject {
            root_dir: root_dir.into(),
            touched_keys: None,
        })
    }

    /// Requests a targeted reload of `root_dir` naming the keys touched by remote sync so
    /// unrelated unsaved editor buffers remain undisturbed.
    pub fn reload_project_keys(
        &self,
        root_dir: impl Into<PathBuf>,
        touched_keys: Vec<String>,
    ) -> bool {
        self.send(HostCommand::ReloadProject {
            root_dir: root_dir.into(),
            touched_keys: Some(touched_keys),
        })
    }

    /// Opens the extension modal identified by `modal_id`.
    pub fn open_modal(&self, modal_id: impl Into<String>) -> bool {
        self.send(HostCommand::OpenModal {
            modal_id: modal_id.into(),
        })
    }

    /// Closes the active extension modal.
    pub fn close_modal(&self) -> bool {
        self.send(HostCommand::CloseModal)
    }

    /// Opens an extension overlay in the specified [`ExtensionOverlaySlot`].
    pub fn open_overlay(&self, id: impl Into<String>, slot: ExtensionOverlaySlot) -> bool {
        self.send(HostCommand::OpenOverlay {
            id: id.into(),
            slot,
        })
    }

    /// Opens an extension overlay in the host-animated right-hand [`ExtensionOverlaySlot::SidePanel`].
    pub fn open_side_panel(&self, id: impl Into<String>) -> bool {
        self.open_overlay(id, ExtensionOverlaySlot::SidePanel)
    }

    /// Closes the specific extension overlay identified by `id`.
    pub fn close_overlay(&self, id: impl Into<String>) -> bool {
        self.send(HostCommand::CloseOverlay { id: id.into() })
    }

    /// Triggers a UI re-render in the attached studio window.
    pub fn refresh_ui(&self) -> bool {
        self.send(HostCommand::RefreshUi)
    }
}

/// Lifecycle and domain events emitted by `PolyglotStudio` to the active [`StudioExtension`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StudioEvent {
    /// Emitted when a project is opened in a studio window.
    ProjectOpened {
        /// Project root directory.
        root_dir: PathBuf,
        /// Path to the project's `polyglot.toml`.
        config_path: PathBuf,
        /// Display name of the project.
        name: String,
    },
    /// Emitted when a project tab or workspace member project is closed.
    ProjectClosed {
        /// Project root directory.
        root_dir: PathBuf,
        /// Path to the project's `polyglot.toml`.
        config_path: PathBuf,
    },
    /// Emitted after local project changes have been synchronized into the Automerge/SQLite store.
    LocalCommitRecorded {
        /// Project root directory.
        root_dir: PathBuf,
        /// Path to the project's `polyglot.toml`.
        config_path: PathBuf,
    },
    /// Emitted when the user invokes an extension command palette entry or native app menu item.
    ActionTriggered {
        /// Stable identifier of the triggered action.
        action_id: String,
    },
    /// Emitted when a `polyglot://` deep link is received on cold or warm launch.
    DeepLink(crate::deep_link::DeepLink),
    /// Emitted after the local user updates their profile in Settings (username, email, or languages).
    ProfileUpdated {
        /// Updated local user display name.
        display_name: String,
        /// Optional updated email address.
        email: Option<String>,
        /// Updated BCP 47 language tags.
        languages: Vec<String>,
    },
    /// Emitted whenever the window transitions between top-level screen modes
    /// (for example `Studio` → `Launch` when closing the last project, or `DatabaseMissing`).
    ScreenChanged {
        /// Newly active top-level screen mode.
        mode: crate::ui_state::ScreenMode,
    },
    /// Emitted whenever the studio host dismisses an extension overlay (via Escape, screen
    /// transition, or completion of a host-managed side-panel close animation).
    OverlayClosed {
        /// Identifier of the dismissed overlay.
        id: String,
    },
}

/// Query passed to [`StudioExtension::search_extension_documents`] when the user types in the
/// toolbar FTS5 search bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSearchQuery {
    /// Trimmed user search text.
    pub query: String,
    /// Root directories of all currently open, configured projects in the active window.
    pub project_roots: Vec<PathBuf>,
    /// Maximum number of hits requested from the extension.
    pub limit: usize,
}

/// Search hit returned by a [`StudioExtension`] (for example from a Pro trigram FTS5 index such
/// as `discussions_fts`) and merged into the toolbar search dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSearchHit {
    /// Opaque extension-defined identifier passed back to [`StudioExtension::on_search_hit_selected`].
    pub id: String,
    /// Optional owning project root directory.
    pub project_root: Option<PathBuf>,
    /// Short localized category badge (e.g. `"Discussion"`).
    pub badge_label: String,
    /// Primary title or entry key shown in bold.
    pub title: String,
    /// Compact snippet shown beside the title.
    pub snippet: String,
    /// Optional locale tag badge.
    pub locale: Option<String>,
    /// Leading icon rendered in the search row.
    pub icon: IconName,
}

/// Coarse category of a sidebar tree row passed to [`StudioExtension::render_sidebar_badge`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarRowKind {
    /// Workspace root node.
    Workspace,
    /// Project root node.
    Project,
    /// Locale folder node.
    Locale,
    /// Localization source file node.
    SourceFile,
    /// Glossary node.
    Glossary,
    /// Compiled output node.
    Output,
}

/// Metadata describing a sidebar tree row when querying extension badges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarRowContext {
    /// Tree node identifier.
    pub node_id: String,
    /// Coarse node category.
    pub kind: SidebarRowKind,
    /// Owning project or workspace root directory, when applicable.
    pub root_dir: Option<PathBuf>,
    /// Locale tag for locale or source-file rows, when applicable.
    pub locale: Option<String>,
}

/// Descriptor for an extra tab injected into the Settings dialog by a [`StudioExtension`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionSettingsTab {
    /// Stable tab identifier passed back to [`StudioExtension::render_settings_tab`].
    pub id: String,
    /// Localized tab label.
    pub label: String,
    /// Optional localized tooltip shown when hovering the tab.
    pub tooltip: Option<String>,
}

/// Descriptor for an extra command injected into the command palette by a [`StudioExtension`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCommand {
    /// Stable action identifier emitted via [`StudioEvent::ActionTriggered`].
    pub id: String,
    /// Visual section grouping in the command palette.
    pub group: CommandGroup,
    /// Localized display label.
    pub label: String,
    /// Additional search keywords matched during filtering.
    pub keywords: Vec<String>,
    /// Optional GPUI shortcut string displayed beside the command.
    pub shortcut: Option<String>,
    /// Leading icon rendered in the command row.
    pub icon: IconName,
}

/// Native top-level application menu into which an [`ExtensionMenuItem`] can be appended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionMenuTarget {
    /// Application menu (`Polyglot` / `Polyglot Pro`).
    App,
    /// File menu.
    File,
    /// Project menu.
    Project,
    /// Translate menu.
    Translate,
    /// View menu.
    View,
}

/// Descriptor for an extra native application menu item registered by a [`StudioExtension`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionMenuItem {
    /// Stable action identifier emitted via [`StudioEvent::ActionTriggered`].
    pub action_id: String,
    /// Localized menu item label.
    pub label: String,
    /// Target top-level menu.
    pub menu: ExtensionMenuTarget,
}

/// Controls what is rendered in the left sidebar footer.
pub enum SidebarFooterSlot {
    /// Render the default Community Edition "Upgrade to Pro" link.
    Default,
    /// Hide the slot completely (for example when a Pro license is active).
    Hidden,
    /// Render a custom element supplied by the extension.
    Custom(AnyElement),
}

/// Extension point implemented by proprietary or custom shells (such as Polyglot Pro) to hook
/// into `polyglot-gui` without forking the open-source UI.
pub trait StudioExtension: Send + Sync + 'static {
    /// Called once when a studio window attaches to the extension, providing a [`StudioHost`]
    /// handle for pushing commands back to the GUI.
    fn on_attach(&self, _host: StudioHost) {}

    /// Called when the studio emits a lifecycle or user-action [`StudioEvent`].
    fn on_event(&self, _event: StudioEvent) {}

    /// Optional status widget rendered in the top toolbar/title-bar status area.
    fn render_toolbar_status(&self, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        None
    }

    /// Optional trailing badge rendered on a sidebar project tree row.
    fn render_sidebar_badge(
        &self,
        _row: &SidebarRowContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// Optional footer element rendered at the bottom of the left sidebar.
    ///
    /// Defaults to [`SidebarFooterSlot::Default`] (the Community Edition "Upgrade to Pro" link).
    fn render_sidebar_footer(&self, _window: &mut Window, _cx: &mut App) -> SidebarFooterSlot {
        SidebarFooterSlot::Default
    }

    /// Extra settings tabs appended to the Settings dialog.
    fn settings_tabs(&self) -> Vec<ExtensionSettingsTab> {
        Vec::new()
    }

    /// Renders the body for an extra settings tab previously returned by [`Self::settings_tabs`].
    fn render_settings_tab(
        &self,
        _tab_id: &str,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// Optional extra element rendered inside the Profile section of Settings → General
    /// (for example a profile photo picker and preview).
    fn render_settings_profile_extra(
        &self,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// Optional extra element rendered on the Launch screen directly below the main CTA buttons
    /// (for example a People & Teams / connected peers card).
    fn render_launch_extra(&self, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        None
    }

    /// Extra commands appended to the command palette.
    fn command_palette_items(&self) -> Vec<ExtensionCommand> {
        Vec::new()
    }

    /// Extra items appended to native application menus.
    fn app_menu_items(&self) -> Vec<ExtensionMenuItem> {
        Vec::new()
    }

    /// Renders an active modal or floating panel requested via [`HostCommand::OpenModal`].
    fn render_modal(
        &self,
        _modal_id: &str,
        _host: &StudioHost,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        None
    }

    /// Renders an active overlay requested via [`HostCommand::OpenOverlay`] (or `OpenModal`).
    ///
    /// Defaults to delegating to [`Self::render_modal`].
    fn render_overlay(
        &self,
        overlay_id: &str,
        _slot: ExtensionOverlaySlot,
        host: &StudioHost,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        self.render_modal(overlay_id, host, window, cx)
    }

    /// Queries extension-owned FTS5 indexes (such as Pro threaded discussions) so results appear
    /// alongside `polyglot.db` hits in the toolbar fuzzy search dropdown.
    fn search_extension_documents(&self, _query: &ExtensionSearchQuery) -> Vec<ExtensionSearchHit> {
        Vec::new()
    }

    /// Captures optional lightweight extension UI state to persist in `ui_state.json`.
    fn save_ui_state(&self) -> Option<serde_json::Value> {
        None
    }

    /// Restores extension UI state previously returned by [`Self::save_ui_state`].
    fn restore_ui_state(&self, _state: serde_json::Value) {}

    /// Invoked when the user selects an [`ExtensionSearchHit`] from the toolbar search dropdown.
    fn on_search_hit_selected(&self, _hit: &ExtensionSearchHit, _host: &StudioHost) {}
}

/// Default no-op [`StudioExtension`] used by the open-source Community Edition.
#[derive(Default, Debug)]
pub struct NoopExtension;

impl StudioExtension for NoopExtension {}

/// Application-wide GPUI global holding the active [`AppBrand`] and [`StudioExtension`].
pub struct ExtensionRegistry {
    brand: Arc<AppBrand>,
    extension: Arc<dyn StudioExtension>,
}

impl Global for ExtensionRegistry {}

impl ExtensionRegistry {
    /// Creates a new [`ExtensionRegistry`] from a brand and boxed extension.
    pub fn new(brand: AppBrand, extension: Box<dyn StudioExtension>) -> Self {
        Self {
            brand: Arc::new(brand),
            extension: Arc::from(extension),
        }
    }

    /// Returns the active [`AppBrand`].
    pub fn brand(&self) -> &Arc<AppBrand> {
        &self.brand
    }

    /// Returns the active [`StudioExtension`].
    pub fn extension(&self) -> &Arc<dyn StudioExtension> {
        &self.extension
    }
}

/// Installs `brand` and `extension` as the active [`ExtensionRegistry`] on `cx`.
pub fn install_extension(brand: AppBrand, extension: Box<dyn StudioExtension>, cx: &mut App) {
    cx.set_global(ExtensionRegistry::new(brand, extension));
}

/// Returns the active [`AppBrand`] from `cx`, falling back to [`AppBrand::default`].
pub fn active_brand(cx: &App) -> Arc<AppBrand> {
    cx.try_global::<ExtensionRegistry>()
        .map(|reg| Arc::clone(reg.brand()))
        .unwrap_or_else(|| Arc::new(AppBrand::default()))
}

/// Returns the active [`StudioExtension`] from `cx`, falling back to [`NoopExtension`].
pub fn active_extension(cx: &App) -> Arc<dyn StudioExtension> {
    cx.try_global::<ExtensionRegistry>()
        .map(|reg| Arc::clone(reg.extension()))
        .unwrap_or_else(|| Arc::new(NoopExtension))
}
