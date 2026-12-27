//! Formal visual UI state models and window screen state machine for `PolyglotStudio`.

use crate::settings::SavedLayoutState;
use serde::{Deserialize, Serialize};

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
