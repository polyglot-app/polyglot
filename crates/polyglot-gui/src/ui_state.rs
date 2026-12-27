//! Formal visual UI state models, window screen state machine, unified overlay stack, and
//! persisted multi-window `ui_state.json` tree for `PolyglotStudio`.

use crate::history_panel::HistoryFilter;
use crate::notes_panel::NotesFilter;
use crate::project_summary::{DocumentSummaryFilter, SummaryFilter};
use gpui_kit::{Bounds, ListOffset, Point, Size, WeakFocusHandle, WindowBounds, px};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Current on-disk schema version for `ui_state.json`.
pub const UI_STATE_SCHEMA_VERSION: u32 = 1;

/// Maximum number of per-window UI state entries retained in `ui_state.json`.
pub const MAX_PERSISTED_WINDOWS: usize = 16;

/// Default logical width of the left project tree sidebar.
pub const DEFAULT_LEFT_SIDEBAR_WIDTH: f32 = 250.0;

/// Default logical width of the right Notes sidebar.
pub const DEFAULT_NOTES_PANEL_WIDTH: f32 = 320.0;

/// Default logical width of the right History & Time Travel sidebar.
pub const DEFAULT_HISTORY_PANEL_WIDTH: f32 = 320.0;

/// Default logical width of the right AI Assistant sidebar.
pub const DEFAULT_AI_PANEL_WIDTH: f32 = 340.0;

/// Default logical height of the bottom Diagnostics panel.
pub const DEFAULT_DIAGNOSTICS_HEIGHT: f32 = 200.0;

/// Standard width in logical pixels for host-managed extension overlay side panels.
pub const EXTENSION_SIDE_PANEL_WIDTH_PX: f32 = 340.0;

/// Duration of the ease-out slide-in animation for overlay side panels.
pub const SIDE_PANEL_OPEN_DURATION: Duration = Duration::from_millis(200);

/// Duration of the ease-out slide-out animation for overlay side panels.
pub const SIDE_PANEL_CLOSE_DURATION: Duration = Duration::from_millis(150);

/// Priority tier controlling deterministic paint order across all floating overlays
/// (higher tiers always render above lower tiers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OverlayTier {
    /// Right-hand floating overlay side panels (e.g., Pro People & Teams).
    SidePanel = 1,
    /// Centered modal dialogs and wizards (Import, Glossary, Project Action, History Diff, Pro Share).
    Modal = 2,
    /// Floating toolbar fuzzy-search dropdown.
    Dropdown = 3,
    /// Global Command Palette (always above side panels, modals, and dropdowns).
    CommandPalette = 4,
    /// Blocking progress overlays (archive export/import, sandbox download).
    Progress = 5,
}

impl OverlayTier {
    /// Returns the `deferred(...).with_priority(...)` paint priority for this overlay tier.
    pub fn deferred_priority(self) -> usize {
        7 + (self as usize)
    }
}

/// Typed identifier for every floating overlay managed by [`OverlayStack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayId {
    /// Toolbar FTS5 fuzzy-search dropdown.
    ToolbarSearch,
    /// Global Command Palette modal.
    CommandPalette,
    /// Multi-step Project Action modal (Add Language, Update Translations, etc.).
    ProjectActionModal,
    /// Project Import Wizard modal.
    ImportWizard,
    /// New Glossary Wizard modal.
    GlossaryWizard,
    /// History Diff comparison modal.
    HistoryDiffModal,
    /// Extension-owned right-hand overlay side panel (animated by host).
    ExtensionSidePanel(String),
    /// Extension-owned centered modal dialog (stacked above side panels).
    ExtensionModal(String),
}

impl OverlayId {
    /// Returns the canonical [`OverlayTier`] for this overlay.
    pub fn tier(&self) -> OverlayTier {
        match self {
            Self::ExtensionSidePanel(_) => OverlayTier::SidePanel,
            Self::ProjectActionModal
            | Self::ImportWizard
            | Self::GlossaryWizard
            | Self::HistoryDiffModal
            | Self::ExtensionModal(_) => OverlayTier::Modal,
            Self::ToolbarSearch => OverlayTier::Dropdown,
            Self::CommandPalette => OverlayTier::CommandPalette,
        }
    }

    /// Returns `true` if this overlay is rendered in a host-animated right-hand side panel.
    pub fn is_side_panel(&self) -> bool {
        matches!(self, Self::ExtensionSidePanel(_))
    }

    /// Returns the extension-defined overlay ID if this is an extension overlay.
    pub fn extension_id(&self) -> Option<&str> {
        match self {
            Self::ExtensionSidePanel(id) | Self::ExtensionModal(id) => Some(id.as_str()),
            _ => None,
        }
    }
}

/// Host-driven slide/fade animation state for [`OverlayTier::SidePanel`] overlays.
#[derive(Debug, Clone, Copy)]
pub struct OverlaySlideAnim {
    /// Timestamp when the current open or close transition started.
    pub started_at: Instant,
    /// `false` while sliding in, `true` while sliding out to unmount.
    pub closing: bool,
    /// Normalized starting progress (`0.0..=1.0`) so mid-flight reversals stay continuous.
    pub start_progress: f32,
}

impl OverlaySlideAnim {
    /// Starts a fresh slide-in animation from off-screen (`0.0 -> 1.0`).
    pub fn opening() -> Self {
        Self {
            started_at: Instant::now(),
            closing: false,
            start_progress: 0.0,
        }
    }

    /// Starts a fresh slide-out animation from fully open (`0.0 -> 1.0`).
    pub fn closing() -> Self {
        Self {
            started_at: Instant::now(),
            closing: true,
            start_progress: 0.0,
        }
    }

    /// Computes normalized open visibility (`0.0` = fully offscreen, `1.0` = fully open) at `now`.
    pub fn open_fraction(&self, now: Instant) -> (f32, bool) {
        let duration = if self.closing {
            SIDE_PANEL_CLOSE_DURATION
        } else {
            SIDE_PANEL_OPEN_DURATION
        };
        let elapsed = now.saturating_duration_since(self.started_at).as_secs_f32();
        let raw_t = (self.start_progress + elapsed / duration.as_secs_f32()).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - raw_t).powi(3);
        let visible = if self.closing { 1.0 - eased } else { eased };
        (visible, raw_t >= 1.0)
    }

    /// Samples `(right_offset_px, opacity, finished)` for a panel of `width_px` at `now`.
    pub fn sample(&self, width_px: f32, now: Instant) -> (f32, f32, bool) {
        let (visible, finished) = self.open_fraction(now);
        let right_offset = -width_px * (1.0 - visible);
        let opacity = 0.2 + 0.8 * visible;
        (right_offset, opacity, finished)
    }

    /// Reverses direction smoothly from the current visual fraction so rapid toggling never jumps.
    pub fn reverse(&self, now: Instant) -> Self {
        let (visible, _) = self.open_fraction(now);
        let next_closing = !self.closing;
        let next_start = if next_closing { 1.0 - visible } else { visible };
        Self {
            started_at: now,
            closing: next_closing,
            start_progress: next_start.clamp(0.0, 1.0),
        }
    }
}

/// Single active entry on [`OverlayStack`].
#[derive(Debug, Clone)]
pub struct OverlayEntry {
    /// Typed overlay identifier.
    pub id: OverlayId,
    /// Paint priority tier.
    pub tier: OverlayTier,
    /// Focus handle captured when this overlay opened, restored when it closes.
    pub return_focus: Option<WeakFocusHandle>,
    /// Active slide animation state for side-panel overlays.
    pub anim: Option<OverlaySlideAnim>,
}

/// Unified, z-ordered overlay stack shared by all CE modals/wizards/palettes and Pro extension
/// side panels & modals.
#[derive(Debug, Default)]
pub struct OverlayStack {
    entries: Vec<OverlayEntry>,
}

impl OverlayStack {
    /// Opens `id` on the stack (or reverses an in-flight close animation if already present).
    pub fn open(&mut self, id: OverlayId, return_focus: Option<WeakFocusHandle>) {
        if let Some(pos) = self.entries.iter().position(|e| e.id == id) {
            let mut entry = self.entries.remove(pos);
            if let Some(anim) = entry.anim
                && anim.closing
            {
                entry.anim = Some(anim.reverse(Instant::now()));
            }
            if entry.return_focus.is_none() {
                entry.return_focus = return_focus;
            }
            self.entries.push(entry);
            return;
        }
        let tier = id.tier();
        let anim = id.is_side_panel().then(OverlaySlideAnim::opening);
        self.entries.push(OverlayEntry {
            id,
            tier,
            return_focus,
            anim,
        });
    }

    /// Closes `id`. For [`OverlayId::ExtensionSidePanel`], initiates the smooth slide-out animation
    /// and returns `None` until the animation completes; for all other overlays, removes immediately
    /// and returns `Some(return_focus)`.
    pub fn close(&mut self, id: &OverlayId) -> Option<Option<WeakFocusHandle>> {
        let pos = self.entries.iter().position(|e| &e.id == id)?;
        if id.is_side_panel() {
            let entry = &mut self.entries[pos];
            match entry.anim {
                Some(anim) if anim.closing => return None,
                Some(anim) => entry.anim = Some(anim.reverse(Instant::now())),
                None => entry.anim = Some(OverlaySlideAnim::closing()),
            }
            return None;
        }
        let removed = self.entries.remove(pos);
        Some(removed.return_focus)
    }

    /// Immediately removes `id` without waiting for any close animation, returning its saved
    /// `return_focus` if present.
    pub fn close_immediately(&mut self, id: &OverlayId) -> Option<Option<WeakFocusHandle>> {
        let pos = self.entries.iter().position(|e| &e.id == id)?;
        Some(self.entries.remove(pos).return_focus)
    }

    /// Closes an extension overlay by its string ID (matching either `ExtensionModal` or
    /// `ExtensionSidePanel`). Returns `(removed_immediately, return_focus)`.
    pub fn close_extension_by_id(&mut self, ext_id: &str) -> (bool, Option<WeakFocusHandle>) {
        if let Some(focus) = self.close_immediately(&OverlayId::ExtensionModal(ext_id.to_string()))
        {
            return (true, focus);
        }
        let sp = OverlayId::ExtensionSidePanel(ext_id.to_string());
        if self.is_open(&sp) {
            let _ = self.close(&sp);
        }
        (false, None)
    }

    /// Immediately removes the topmost extension overlay (used by legacy `HostCommand::CloseModal`).
    pub fn close_topmost_extension(&mut self) -> Option<(String, Option<WeakFocusHandle>)> {
        let pos = self
            .entries
            .iter()
            .rposition(|e| e.id.extension_id().is_some())?;
        let removed = self.entries.remove(pos);
        let ext_id = removed.id.extension_id()?.to_string();
        Some((ext_id, removed.return_focus))
    }

    /// Returns `true` if `id` is currently open (and not animating closed).
    pub fn is_open(&self, id: &OverlayId) -> bool {
        self.entries
            .iter()
            .any(|e| &e.id == id && !e.anim.is_some_and(|a| a.closing))
    }

    /// Returns `true` if `id` is present on the stack (including while animating closed).
    pub fn is_present(&self, id: &OverlayId) -> bool {
        self.entries.iter().any(|e| &e.id == id)
    }

    /// Returns `true` if the stack has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the topmost open extension overlay ID, if any (ordered by tier, then recency).
    pub fn active_extension_id(&self) -> Option<&str> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.anim.is_some_and(|a| a.closing) && e.id.extension_id().is_some())
            .max_by_key(|(ix, e)| (e.tier, *ix))
            .and_then(|(_, e)| e.id.extension_id())
    }

    /// Returns the topmost open extension overlay [`OverlayId`] for Escape dismissal.
    pub fn topmost_open_extension_id(&self) -> Option<OverlayId> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.anim.is_some_and(|a| a.closing) && e.id.extension_id().is_some())
            .max_by_key(|(ix, e)| (e.tier, *ix))
            .map(|(_, e)| e.id.clone())
    }

    /// Returns active entries in deterministic paint order (`(OverlayTier, insertion_order)`).
    pub fn ordered_entries(&self) -> Vec<OverlayEntry> {
        let mut indexed: Vec<(usize, OverlayEntry)> =
            self.entries.iter().cloned().enumerate().collect();
        indexed.sort_by_key(|(ix, e)| (e.tier, *ix));
        indexed.into_iter().map(|(_, e)| e).collect()
    }

    /// Samples all side-panel animations at `now`, clearing settled open animations and removing
    /// finished closing animations.
    ///
    /// Returns `(still_animating, finished_closed_entries)`.
    pub fn advance_animations(
        &mut self,
        now: Instant,
    ) -> (bool, Vec<(OverlayId, Option<WeakFocusHandle>)>) {
        let mut still_animating = false;
        let mut finished_closed = Vec::new();
        let mut i = 0;
        while i < self.entries.len() {
            let Some(anim) = self.entries[i].anim else {
                i += 1;
                continue;
            };
            let (_, finished) = anim.open_fraction(now);
            if finished {
                if anim.closing {
                    let removed = self.entries.remove(i);
                    finished_closed.push((removed.id, removed.return_focus));
                    continue;
                }
                self.entries[i].anim = None;
            } else {
                still_animating = true;
            }
            i += 1;
        }
        (still_animating, finished_closed)
    }

    /// Removes all overlays and returns every removed [`OverlayId`] (used on screen transitions).
    pub fn clear_all(&mut self) -> Vec<OverlayId> {
        self.entries.drain(..).map(|e| e.id).collect()
    }
}

/// High-level screen mode of a studio window (CE-safe public enum exposed to extensions via
/// [`crate::StudioEvent::ScreenChanged`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenMode {
    /// Local SQLite database is missing or inaccessible; recovery screen is displayed.
    DatabaseMissing,
    /// Empty launch / welcome screen (no open projects or workspaces).
    Launch,
    /// Active localization studio shell with workspace panels and toolbar.
    #[default]
    Studio,
}

/// Internal per-window screen state carrying screen-specific transient state.
///
/// Keeping screen mode distinct from [`DockLayoutState`] guarantees that entering
/// [`WindowScreen::Launch`] never mutates or risks clobbering the user's saved panel visibility
/// and split geometry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum WindowScreen {
    /// Local SQLite database is missing on disk; optional error from the last reinit attempt.
    DatabaseMissing {
        /// Error message from the most recent failed re-initialization attempt, if any.
        error: Option<String>,
    },
    /// Launch / welcome screen shown when no projects or workspaces are open.
    Launch {
        /// Index into the rotating keyboard-shortcut launch tip banner.
        tip_index: usize,
    },
    /// Active studio shell.
    #[default]
    Studio,
}

impl WindowScreen {
    /// Returns the coarse [`ScreenMode`] corresponding to this screen state.
    pub fn mode(&self) -> ScreenMode {
        match self {
            Self::DatabaseMissing { .. } => ScreenMode::DatabaseMissing,
            Self::Launch { .. } => ScreenMode::Launch,
            Self::Studio => ScreenMode::Studio,
        }
    }

    /// Returns `true` when the database-missing recovery screen is active.
    pub fn is_database_missing(&self) -> bool {
        matches!(self, Self::DatabaseMissing { .. })
    }

    /// Returns `true` when the empty launch screen is active.
    pub fn is_launch(&self) -> bool {
        matches!(self, Self::Launch { .. })
    }

    /// Returns the launch tip index if on [`Self::Launch`], or `0` otherwise.
    pub fn launch_tip_index(&self) -> usize {
        match self {
            Self::Launch { tip_index } => *tip_index,
            _ => 0,
        }
    }

    /// Returns the database re-initialization error message if on [`Self::DatabaseMissing`].
    pub fn database_missing_error(&self) -> Option<&str> {
        match self {
            Self::DatabaseMissing { error } => error.as_deref(),
            _ => None,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_schema_version() -> u32 {
    UI_STATE_SCHEMA_VERSION
}

fn default_left_sidebar_width() -> f32 {
    DEFAULT_LEFT_SIDEBAR_WIDTH
}

fn default_notes_panel_width() -> f32 {
    DEFAULT_NOTES_PANEL_WIDTH
}

fn default_history_panel_width() -> f32 {
    DEFAULT_HISTORY_PANEL_WIDTH
}

fn default_ai_panel_width() -> f32 {
    DEFAULT_AI_PANEL_WIDTH
}

fn default_diagnostics_height() -> f32 {
    DEFAULT_DIAGNOSTICS_HEIGHT
}

fn clamp_finite(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default
    }
}

/// Docked panel visibility and split geometry for the [`ScreenMode::Studio`] shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockLayoutState {
    /// Whether the left project tree sidebar is visible.
    #[serde(default = "default_true")]
    pub show_sidebar: bool,
    /// Whether the center editor / summary pane is visible.
    #[serde(default = "default_true")]
    pub show_editor: bool,
    /// Whether the bottom diagnostics panel is visible.
    #[serde(default = "default_true")]
    pub show_diagnostics: bool,
    /// Whether the right-hand Notes sidebar is visible.
    #[serde(default)]
    pub show_notes: bool,
    /// Whether the right-hand History sidebar is visible.
    #[serde(default)]
    pub show_history: bool,
    /// Whether the right-hand AI Assistant sidebar is visible.
    #[serde(default = "default_true")]
    pub show_ai_chat: bool,
    /// Width of the left sidebar in logical pixels.
    #[serde(default = "default_left_sidebar_width")]
    pub left_sidebar_width: f32,
    /// Width of the Notes sidebar in logical pixels.
    #[serde(default = "default_notes_panel_width")]
    pub notes_panel_width: f32,
    /// Width of the History sidebar in logical pixels.
    #[serde(default = "default_history_panel_width")]
    pub history_panel_width: f32,
    /// Width of the AI Assistant sidebar in logical pixels.
    #[serde(default = "default_ai_panel_width")]
    pub ai_panel_width: f32,
    /// Height of the bottom diagnostics panel in logical pixels.
    #[serde(default = "default_diagnostics_height")]
    pub diagnostics_height: f32,
}

impl Default for DockLayoutState {
    fn default() -> Self {
        Self {
            show_sidebar: true,
            show_editor: true,
            show_diagnostics: true,
            show_notes: false,
            show_history: false,
            show_ai_chat: true,
            left_sidebar_width: DEFAULT_LEFT_SIDEBAR_WIDTH,
            notes_panel_width: DEFAULT_NOTES_PANEL_WIDTH,
            history_panel_width: DEFAULT_HISTORY_PANEL_WIDTH,
            ai_panel_width: DEFAULT_AI_PANEL_WIDTH,
            diagnostics_height: DEFAULT_DIAGNOSTICS_HEIGHT,
        }
    }
}

impl DockLayoutState {
    /// Returns a copy with all panel dimensions clamped to valid finite UI ranges.
    pub fn clamped(&self) -> Self {
        Self {
            show_sidebar: self.show_sidebar,
            show_editor: self.show_editor,
            show_diagnostics: self.show_diagnostics,
            show_notes: self.show_notes,
            show_history: self.show_history,
            show_ai_chat: self.show_ai_chat,
            left_sidebar_width: clamp_finite(
                self.left_sidebar_width,
                DEFAULT_LEFT_SIDEBAR_WIDTH,
                170.0,
                420.0,
            ),
            notes_panel_width: clamp_finite(
                self.notes_panel_width,
                DEFAULT_NOTES_PANEL_WIDTH,
                260.0,
                520.0,
            ),
            history_panel_width: clamp_finite(
                self.history_panel_width,
                DEFAULT_HISTORY_PANEL_WIDTH,
                260.0,
                520.0,
            ),
            ai_panel_width: clamp_finite(self.ai_panel_width, DEFAULT_AI_PANEL_WIDTH, 260.0, 560.0),
            diagnostics_height: clamp_finite(
                self.diagnostics_height,
                DEFAULT_DIAGNOSTICS_HEIGHT,
                110.0,
                460.0,
            ),
        }
    }

    /// Returns `true` when every docked studio panel is hidden.
    pub fn all_hidden(&self) -> bool {
        !self.show_sidebar
            && !self.show_editor
            && !self.show_diagnostics
            && !self.show_notes
            && !self.show_history
            && !self.show_ai_chat
    }
}

/// Persisted focused document inside an open project tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedActiveDocument {
    /// Project-wide translation status overview.
    ProjectSummary,
    /// Editable source file (`.mf2`) or `polyglot.toml`.
    Source {
        /// Path to the active source or configuration file.
        path: PathBuf,
    },
    /// Read-only compiled output asset identified stably by target ID and relative path.
    Output {
        /// Configured target identifier that produced the output file.
        target_id: String,
        /// Path of the output file relative to the target output directory.
        relative_path: PathBuf,
    },
    /// Open CAT glossary document identified by its stable glossary ID.
    Glossary {
        /// Stable identifier of the open glossary.
        glossary_id: String,
    },
}

/// Persisted main window bounds & maximized state.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedWindowBounds {
    /// Window horizontal origin in logical pixels.
    pub x: f32,
    /// Window vertical origin in logical pixels.
    pub y: f32,
    /// Window width in logical pixels.
    pub width: f32,
    /// Window height in logical pixels.
    pub height: f32,
    /// Whether the window was maximized or fullscreen.
    #[serde(default)]
    pub maximized: bool,
}

impl SavedWindowBounds {
    /// Creates a [`SavedWindowBounds`] from GPUI [`WindowBounds`].
    pub fn from_window_bounds(wb: WindowBounds) -> Self {
        let (bounds, maximized) = match wb {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
        };
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
            maximized,
        }
    }

    /// Converts these saved bounds back into GPUI [`WindowBounds`] if the dimensions are valid.
    pub fn to_window_bounds(self) -> Option<WindowBounds> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
            || self.width < 400.0
            || self.height < 300.0
        {
            return None;
        }
        let bounds = Bounds {
            origin: Point {
                x: px(self.x),
                y: px(self.y),
            },
            size: Size {
                width: px(self.width),
                height: px(self.height),
            },
        };
        if self.maximized {
            Some(WindowBounds::Maximized(bounds))
        } else {
            Some(WindowBounds::Windowed(bounds))
        }
    }
}

/// Serializable virtualized list scroll offset matching GPUI's [`ListOffset`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedListOffset {
    /// Topmost visible item index.
    pub item_ix: usize,
    /// Pixel offset within the topmost visible item.
    pub offset_in_item_px: f32,
}

impl SavedListOffset {
    /// Converts a GPUI [`ListOffset`] into a serializable [`SavedListOffset`].
    pub fn from_list_offset(offset: ListOffset) -> Self {
        let px_val = f32::from(offset.offset_in_item);
        Self {
            item_ix: offset.item_ix,
            offset_in_item_px: if px_val.is_finite() { px_val } else { 0.0 },
        }
    }

    /// Converts this [`SavedListOffset`] back into a GPUI [`ListOffset`].
    pub fn to_list_offset(self) -> ListOffset {
        let offset = if self.offset_in_item_px.is_finite() {
            self.offset_in_item_px
        } else {
            0.0
        };
        ListOffset {
            item_ix: self.item_ix,
            offset_in_item: px(offset),
        }
    }
}

/// Persisted visual state for a single open project tab.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectTabUiState {
    /// Project root directory containing `polyglot.toml`.
    pub root_dir: PathBuf,
    /// Last focused document (summary, source/config file, compiled output, or glossary).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_doc: Option<SavedActiveDocument>,
    /// Stable keys of expanded sidebar tree nodes belonging to this project.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tree_expanded_ids: BTreeSet<String>,
    /// Active message status filter in the Project Summary view.
    #[serde(default)]
    pub summary_filter: SummaryFilter,
    /// Active document status filter in the Project Summary view.
    #[serde(default)]
    pub summary_doc_filter: DocumentSummaryFilter,
    /// Scroll position of the Project Summary list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_scroll: Option<SavedListOffset>,
    /// Scroll position of the Glossary terms list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glossary_scroll: Option<SavedListOffset>,
    /// Last `(line, character)` cursor position in the raw source editor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor_cursor: Option<(usize, usize)>,
    /// Last selected locale filter in the History sidebar for this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_locale: Option<String>,
}

/// Persisted visual and session state for a single `PolyglotStudio` window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowUiState {
    /// Stable key identifying this window's workspace/project set (or `"primary"` when empty).
    pub window_key: String,
    /// Window position, dimensions, and maximized state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<SavedWindowBounds>,
    /// Coarse top-level screen mode.
    #[serde(default)]
    pub screen: ScreenMode,
    /// Docked panel visibility and split dimensions.
    #[serde(default)]
    pub dock: DockLayoutState,
    /// Open workspace root directories in display order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_workspaces: Vec<PathBuf>,
    /// Expanded workspace-level sidebar tree node keys (`ws:...`, `ws-gloss-root:...`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub workspace_tree_expanded_ids: BTreeSet<String>,
    /// Open project tabs in display order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<ProjectTabUiState>,
    /// Root directory of the currently focused project tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_project: Option<PathBuf>,
    /// Root directory of the workspace whose overview summary is currently focused, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_workspace_summary: Option<PathBuf>,
    /// Unsent draft text in the AI Assistant prompt input.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no_project_ai_draft: String,
    /// Active filter in the Notes sidebar.
    #[serde(default)]
    pub notes_filter: NotesFilter,
    /// Active filter in the History sidebar.
    #[serde(default)]
    pub history_filter: HistoryFilter,
    /// Whether the History sidebar only shows edited revisions.
    #[serde(default = "default_true")]
    pub history_edited_only: bool,
    /// Opaque extension-owned UI state keyed by extension namespace (e.g. `"extension"`).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub extensions: HashMap<String, serde_json::Value>,
}

impl Default for WindowUiState {
    fn default() -> Self {
        Self {
            window_key: "primary".to_string(),
            bounds: None,
            screen: ScreenMode::Studio,
            dock: DockLayoutState::default(),
            open_workspaces: Vec::new(),
            workspace_tree_expanded_ids: BTreeSet::new(),
            projects: Vec::new(),
            active_project: None,
            active_workspace_summary: None,
            no_project_ai_draft: String::new(),
            notes_filter: NotesFilter::All,
            history_filter: HistoryFilter::All,
            history_edited_only: true,
            extensions: HashMap::new(),
        }
    }
}

/// Computes a deterministic, human-readable window key from the window's open workspace and
/// project root directories (or `"primary"` if none are open).
pub fn compute_window_key(open_workspaces: &[PathBuf], project_roots: &[PathBuf]) -> String {
    let mut keys: Vec<String> = open_workspaces
        .iter()
        .chain(project_roots.iter())
        .map(|p| {
            p.canonicalize()
                .unwrap_or_else(|_| p.clone())
                .display()
                .to_string()
        })
        .collect();
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        "primary".to_string()
    } else {
        keys.join("|")
    }
}

fn ui_state_file_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Root serializable visual UI state tree persisted in `<polyglot_data_dir>/ui_state.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedUiState {
    /// Schema version (`UI_STATE_SCHEMA_VERSION`). Unknown future versions fall back to defaults.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Fallback dock layout applied to newly opened windows.
    #[serde(default)]
    pub default_layout: DockLayoutState,
    /// Most-recently-saved per-window UI states (most recent first).
    #[serde(default)]
    pub windows: Vec<WindowUiState>,
}

impl Default for PersistedUiState {
    fn default() -> Self {
        Self {
            schema_version: UI_STATE_SCHEMA_VERSION,
            default_layout: DockLayoutState::default(),
            windows: Vec::new(),
        }
    }
}

impl PersistedUiState {
    /// Resolves `<polyglot_data_dir>/ui_state.json` via [`polyglot_lib::resolve_storage_dir`].
    pub fn ui_state_path() -> Option<PathBuf> {
        polyglot_lib::resolve_storage_dir()
            .ok()
            .map(|dir| dir.join("ui_state.json"))
    }

    /// Loads `ui_state.json` from the default Polyglot data directory, falling back to defaults
    /// when missing, corrupt, or carrying an unsupported schema version.
    pub fn load() -> Self {
        let Some(path) = Self::ui_state_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    /// Loads `ui_state.json` from an explicit path, falling back to defaults on any read/parse
    /// error or unsupported schema version.
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(mut state) = serde_json::from_str::<PersistedUiState>(&raw) else {
            return Self::default();
        };
        if state.schema_version != UI_STATE_SCHEMA_VERSION {
            return Self::default();
        }
        state.default_layout = state.default_layout.clamped();
        for win in &mut state.windows {
            win.dock = win.dock.clamped();
        }
        state.windows.truncate(MAX_PERSISTED_WINDOWS);
        state
    }

    /// Returns the primary (most recently saved) window state, if any.
    pub fn primary_window(&self) -> Option<&WindowUiState> {
        self.windows.first()
    }

    /// Looks up a persisted window state by its stable `window_key`.
    pub fn window_for_key(&self, key: &str) -> Option<&WindowUiState> {
        self.windows.iter().find(|w| w.window_key == key)
    }

    /// Inserts or updates `window_state` at the front of `windows`, removing any superseded entry
    /// matching `previous_key` or `window_state.window_key`, and updates `default_layout`.
    pub fn upsert_window(&mut self, previous_key: Option<&str>, mut window_state: WindowUiState) {
        window_state.dock = window_state.dock.clamped();
        self.default_layout = window_state.dock.clone();
        self.windows.retain(|existing| {
            existing.window_key != window_state.window_key
                && previous_key.is_none_or(|prev| existing.window_key != prev)
        });
        self.windows.insert(0, window_state);
        self.windows.truncate(MAX_PERSISTED_WINDOWS);
    }

    /// Persists this state atomically as pretty JSON to `path`.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_name = format!("ui_state.{}.{nanos}.tmp", std::process::id());
        let tmp_path = path.with_file_name(tmp_name);
        std::fs::write(&tmp_path, json)?;
        if let Err(err) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(())
    }

    /// Atomically merges a single window's state into `path` under a process-wide mutex so
    /// concurrent saves from multiple windows never clobber one another.
    pub fn merge_and_save_window(
        path: &Path,
        previous_key: Option<&str>,
        window_state: WindowUiState,
    ) -> std::io::Result<()> {
        let _guard = ui_state_file_lock()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut persisted = Self::load_from(path);
        persisted.schema_version = UI_STATE_SCHEMA_VERSION;
        persisted.upsert_window(previous_key, window_state);
        persisted.save_to(path)
    }
}
