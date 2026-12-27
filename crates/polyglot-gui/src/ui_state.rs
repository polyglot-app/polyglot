//! Formal visual UI state models, window screen state machine, and unified overlay stack for
//! `PolyglotStudio`.

use crate::settings::SavedLayoutState;
use gpui_kit::WeakFocusHandle;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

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

/// Docked panel visibility and split geometry for the [`ScreenMode::Studio`] shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockLayoutState {
    /// Whether the left project tree sidebar is visible.
    pub show_sidebar: bool,
    /// Whether the center editor / summary pane is visible.
    pub show_editor: bool,
    /// Whether the bottom diagnostics panel is visible.
    pub show_diagnostics: bool,
    /// Whether the right-hand Notes sidebar is visible.
    pub show_notes: bool,
    /// Whether the right-hand History sidebar is visible.
    pub show_history: bool,
    /// Whether the right-hand AI Assistant sidebar is visible.
    pub show_ai_chat: bool,
    /// Width of the left sidebar in logical pixels.
    pub left_sidebar_width: f32,
    /// Width of the Notes sidebar in logical pixels.
    pub notes_panel_width: f32,
    /// Width of the History sidebar in logical pixels.
    pub history_panel_width: f32,
    /// Width of the AI Assistant sidebar in logical pixels.
    pub ai_panel_width: f32,
    /// Height of the bottom diagnostics panel in logical pixels.
    pub diagnostics_height: f32,
}

impl DockLayoutState {
    /// Constructs a [`DockLayoutState`] from a persisted [`SavedLayoutState`] and fallback sizes.
    pub fn from_saved(
        saved: &SavedLayoutState,
        default_left: f32,
        default_notes: f32,
        default_history: f32,
        default_ai: f32,
        default_diagnostics: f32,
    ) -> Self {
        Self {
            show_sidebar: saved.show_sidebar,
            show_editor: saved.show_editor,
            show_diagnostics: saved.show_diagnostics,
            show_notes: saved.show_notes,
            show_history: saved.show_history,
            show_ai_chat: saved.show_ai_chat,
            left_sidebar_width: saved.left_sidebar_width.unwrap_or(default_left),
            notes_panel_width: saved.notes_panel_width.unwrap_or(default_notes),
            history_panel_width: saved.history_panel_width.unwrap_or(default_history),
            ai_panel_width: saved.ai_panel_width.unwrap_or(default_ai),
            diagnostics_height: saved.diagnostics_height.unwrap_or(default_diagnostics),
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

    /// Writes this dock layout into a [`SavedLayoutState`].
    pub fn write_to_saved(&self, target: &mut SavedLayoutState) {
        target.show_sidebar = self.show_sidebar;
        target.show_editor = self.show_editor;
        target.show_diagnostics = self.show_diagnostics;
        target.show_notes = self.show_notes;
        target.show_history = self.show_history;
        target.show_ai_chat = self.show_ai_chat;
        target.left_sidebar_width = Some(self.left_sidebar_width);
        target.notes_panel_width = Some(self.notes_panel_width);
        target.history_panel_width = Some(self.history_panel_width);
        target.ai_panel_width = Some(self.ai_panel_width);
        target.diagnostics_height = Some(self.diagnostics_height);
    }
}
