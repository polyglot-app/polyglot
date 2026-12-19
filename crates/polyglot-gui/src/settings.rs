use crate::i18n::{keys, t};
use crate::themes::{ThemePalette, apply_palette_and_mode};
use gpui_kit::component::ThemeMode;
use gpui_kit::{App, Bounds, Point, Size, Window, WindowBounds, px};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// User-selectable GUI appearance mode. Defaults to [`ThemePreference::System`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    /// Follows the operating system light or dark appearance.
    #[default]
    System,
    /// Forces light mode regardless of the system appearance.
    Light,
    /// Forces dark mode regardless of the system appearance.
    Dark,
}

impl ThemePreference {
    /// All supported appearance preferences in display order.
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// Returns the stable serialized slug for this appearance preference.
    pub fn slug(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Returns the localized display label for this appearance preference.
    pub fn label(self) -> String {
        let key = match self {
            Self::System => keys::THEME_SYSTEM_LABEL,
            Self::Light => keys::THEME_LIGHT_LABEL,
            Self::Dark => keys::THEME_DARK_LABEL,
        };
        t(key)
    }

    /// Returns the localized description for this appearance preference.
    pub fn description(self) -> String {
        let key = match self {
            Self::System => keys::THEME_SYSTEM_DESC,
            Self::Light => keys::THEME_LIGHT_DESC,
            Self::Dark => keys::THEME_DARK_DESC,
        };
        t(key)
    }

    /// Returns the zero-based index of this preference in [`Self::ALL`].
    pub fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

    /// Converts a zero-based index into a [`ThemePreference`], defaulting to [`Self::System`].
    pub fn from_index(ix: usize) -> Self {
        match ix {
            1 => Self::Light,
            2 => Self::Dark,
            _ => Self::System,
        }
    }

    /// Applies both the palette and this appearance mode to the GPUI Component [`Theme`].
    pub fn apply(self, palette: ThemePalette, window: Option<&mut Window>, cx: &mut App) {
        let forced = match self {
            Self::System => None,
            Self::Light => Some(ThemeMode::Light),
            Self::Dark => Some(ThemeMode::Dark),
        };
        apply_palette_and_mode(palette, forced, window, cx);
    }
}

/// Maximum number of recent project paths remembered in GUI settings.
pub const MAX_RECENT_PROJECTS: usize = 10;

/// Editing mode for `polyglot.toml` in the center editor pane. Defaults to [`ConfigEditorMode::Gui`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigEditorMode {
    /// Structured form-based configuration editor.
    #[default]
    Gui,
    /// Raw TOML text editor.
    Toml,
}

/// Persisted focused document inside an open project tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedActiveDocument {
    /// Project-wide translation status overview.
    ProjectSummary,
    /// Editable source file (`.mf2`, `.ftl`) or `polyglot.toml`.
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
}

/// Persisted state for a single open project tab in the GUI session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedProjectSession {
    /// Project root directory containing `polyglot.toml`.
    pub root_dir: PathBuf,
    /// Last focused document (source/config file or compiled output asset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_doc: Option<SavedActiveDocument>,
    /// Unsent draft prompt typed in the AI Assistant input for this project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ai_draft_prompt: String,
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

fn default_true() -> bool {
    true
}

fn default_ai_max_tool_rounds() -> usize {
    crate::ai::MAX_TOOL_ROUNDS
}

/// Persisted panel visibility, split sizes, and window geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedLayoutState {
    /// Whether the bottom diagnostics panel is visible.
    #[serde(default = "default_true")]
    pub show_diagnostics: bool,
    /// Whether the right AI chat panel is visible.
    #[serde(default = "default_true")]
    pub show_ai_chat: bool,
    /// Saved width of the left sidebar in logical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_sidebar_width: Option<f32>,
    /// Saved width of the right AI panel in logical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_panel_width: Option<f32>,
    /// Saved height of the bottom diagnostics panel in logical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics_height: Option<f32>,
    /// Saved main window position, size and maximized state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_bounds: Option<SavedWindowBounds>,
}

impl Default for SavedLayoutState {
    fn default() -> Self {
        Self {
            show_diagnostics: true,
            show_ai_chat: true,
            left_sidebar_width: None,
            ai_panel_width: None,
            diagnostics_height: None,
            window_bounds: None,
        }
    }
}

/// Persisted workspace session (open workspaces, projects, focused documents, and unsent AI drafts).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWorkspaceSession {
    /// Open workspace root directories in display order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_workspaces: Vec<PathBuf>,
    /// Open project tabs in display order.
    #[serde(default)]
    pub open_projects: Vec<SavedProjectSession>,
    /// Root directory of the active project tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_project: Option<PathBuf>,
    /// Unsent AI Assistant draft when no project is open.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub no_project_ai_draft: String,
}

/// Persistent desktop GUI preferences and workspace session stored locally
/// (never stores secrets or API keys).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuiSettings {
    /// Selected light, dark or system appearance mode.
    #[serde(default)]
    pub theme: ThemePreference,
    /// Selected color palette family.
    #[serde(default)]
    pub palette: ThemePalette,
    /// Last selected `genai` namespaced model specification (`"provider::model"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_model: Option<String>,
    /// Whether adding a new language automatically sends a translation prompt to the AI assistant.
    #[serde(default = "default_true")]
    pub auto_translate_new_language: bool,
    /// Maximum number of AI tool-call rounds permitted per user turn.
    #[serde(default = "default_ai_max_tool_rounds")]
    pub ai_max_tool_rounds: usize,
    /// Last selected editing mode for `polyglot.toml` (GUI vs TOML source).
    #[serde(default)]
    pub config_editor_mode: ConfigEditorMode,
    /// Most-recently-opened project root directories (newest first).
    #[serde(default)]
    pub recent_projects: Vec<PathBuf>,
    /// Saved panel visibility, split widths/heights, and window bounds.
    #[serde(default)]
    pub layout: SavedLayoutState,
    /// Saved open projects, active document per project, and unsent AI drafts.
    #[serde(default)]
    pub session: SavedWorkspaceSession,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::default(),
            palette: ThemePalette::default(),
            ai_model: None,
            auto_translate_new_language: true,
            ai_max_tool_rounds: crate::ai::MAX_TOOL_ROUNDS,
            config_editor_mode: ConfigEditorMode::default(),
            recent_projects: Vec::new(),
            layout: SavedLayoutState::default(),
            session: SavedWorkspaceSession::default(),
        }
    }
}

impl GuiSettings {
    /// Resolves `$HOME/.config/polyglot/gui_settings.json` when available.
    pub fn config_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)?;
        Some(
            home.join(".config")
                .join("polyglot")
                .join("gui_settings.json"),
        )
    }

    fn legacy_conf_path() -> Option<PathBuf> {
        Self::config_path().map(|p| p.with_file_name("gui_settings.conf"))
    }

    /// Loads saved GUI settings & session or returns defaults (`System` + `Polyglot`).
    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        if path.exists() {
            return Self::load_from(&path);
        }
        if let Some(legacy) = Self::legacy_conf_path()
            && legacy.exists()
        {
            return Self::load_from(&legacy);
        }
        Self::default()
    }

    /// Loads settings from a specific path (JSON or legacy `key=value` conf), falling back to
    /// defaults on read/parse error.
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let trimmed = raw.trim_start();
        if trimmed.starts_with('{') {
            if let Ok(mut settings) = serde_json::from_str::<GuiSettings>(trimmed) {
                settings.recent_projects.truncate(MAX_RECENT_PROJECTS);
                settings.ai_max_tool_rounds =
                    crate::ai::clamp_tool_rounds(settings.ai_max_tool_rounds);
                return settings;
            }
            return Self::default();
        }
        Self::parse_legacy_conf(&raw)
    }

    fn parse_legacy_conf(raw: &str) -> Self {
        let mut settings = Self::default();
        for line in raw.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            match k.trim() {
                "theme" | "mode" => {
                    settings.theme = match v.trim() {
                        "light" => ThemePreference::Light,
                        "dark" => ThemePreference::Dark,
                        _ => ThemePreference::System,
                    };
                }
                "palette" => {
                    settings.palette = ThemePalette::from_slug(v);
                }
                "ai_model" => {
                    let trimmed = v.trim();
                    settings.ai_model = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
                "config_editor_mode" => {
                    settings.config_editor_mode = match v.trim() {
                        "toml" => ConfigEditorMode::Toml,
                        _ => ConfigEditorMode::Gui,
                    };
                }
                "recent_project" => {
                    let trimmed = v.trim();
                    if !trimmed.is_empty() {
                        settings.push_recent_project_if_room(PathBuf::from(trimmed));
                    }
                }
                _ => {}
            }
        }
        settings
    }

    fn push_recent_project_if_room(&mut self, path: PathBuf) {
        if self.recent_projects.len() < MAX_RECENT_PROJECTS && !self.recent_projects.contains(&path)
        {
            self.recent_projects.push(path);
        }
    }

    /// Persists settings to the default user config path.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    /// Records a recently opened project directory at the front of `recent_projects`
    /// (deduplicated and capped at [`MAX_RECENT_PROJECTS`]).
    pub fn record_recent_project(&mut self, root_dir: &Path) {
        let normalized = root_dir
            .canonicalize()
            .unwrap_or_else(|_| root_dir.to_path_buf());
        self.recent_projects.retain(|existing| {
            let existing_norm = existing.canonicalize().unwrap_or_else(|_| existing.clone());
            existing_norm != normalized && existing != root_dir
        });
        self.recent_projects.insert(0, normalized);
        self.recent_projects.truncate(MAX_RECENT_PROJECTS);
    }

    /// Removes a path from `recent_projects` (e.g. if the project folder no longer exists).
    pub fn remove_recent_project(&mut self, path: &Path) {
        let target = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.recent_projects.retain(|existing| {
            let existing_norm = existing.canonicalize().unwrap_or_else(|_| existing.clone());
            existing_norm != target && existing != path
        });
    }

    /// Clears all remembered recent projects.
    pub fn clear_recent_projects(&mut self) {
        self.recent_projects.clear();
    }

    /// Persists settings atomically as pretty JSON to an explicit path.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        let tmp_path = path.with_extension("json.tmp");
        std::fs::write(&tmp_path, json)?;
        std::fs::rename(&tmp_path, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_system_and_polyglot_and_round_trips() {
        let settings = GuiSettings::default();
        assert_eq!(settings.theme, ThemePreference::System);
        assert_eq!(settings.palette, ThemePalette::Polyglot);
        assert!(settings.layout.show_diagnostics);
        assert!(settings.layout.show_ai_chat);
        assert!(settings.session.open_projects.is_empty());

        let dir = std::env::temp_dir().join(format!(
            "polyglot-settings-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("gui_settings.json");

        let custom = GuiSettings {
            theme: ThemePreference::Dark,
            palette: ThemePalette::Catppuccin,
            ai_model: Some("anthropic::claude-sonnet-4-5".to_string()),
            auto_translate_new_language: false,
            ai_max_tool_rounds: 128,
            config_editor_mode: ConfigEditorMode::Toml,
            recent_projects: vec![PathBuf::from("/tmp/alpha"), PathBuf::from("/tmp/beta")],
            layout: SavedLayoutState {
                show_diagnostics: false,
                show_ai_chat: true,
                left_sidebar_width: Some(280.0),
                ai_panel_width: Some(390.0),
                diagnostics_height: Some(220.0),
                window_bounds: Some(SavedWindowBounds {
                    x: 120.0,
                    y: 80.0,
                    width: 1440.0,
                    height: 900.0,
                    maximized: false,
                }),
            },
            session: SavedWorkspaceSession {
                open_workspaces: vec![PathBuf::from("/tmp/mono")],
                open_projects: vec![
                    SavedProjectSession {
                        root_dir: PathBuf::from("/tmp/alpha"),
                        active_doc: Some(SavedActiveDocument::Source {
                            path: PathBuf::from("/tmp/alpha/locales/en/ui.mf2"),
                        }),
                        ai_draft_prompt: "Translate missing keys into French:\n- greeting"
                            .to_string(),
                    },
                    SavedProjectSession {
                        root_dir: PathBuf::from("/tmp/beta"),
                        active_doc: Some(SavedActiveDocument::Output {
                            target_id: "apple".to_string(),
                            relative_path: PathBuf::from("Localizable.xcstrings"),
                        }),
                        ai_draft_prompt: String::new(),
                    },
                    SavedProjectSession {
                        root_dir: PathBuf::from("/tmp/gamma"),
                        active_doc: Some(SavedActiveDocument::ProjectSummary),
                        ai_draft_prompt: String::new(),
                    },
                ],
                active_project: Some(PathBuf::from("/tmp/beta")),
                no_project_ai_draft: String::new(),
            },
        };
        custom.save_to(&path).unwrap();

        let loaded = GuiSettings::load_from(&path);
        assert_eq!(loaded, custom);

        // Verify legacy gui_settings.conf still loads cleanly.
        let legacy_path = dir.join("gui_settings.conf");
        std::fs::write(
            &legacy_path,
            "theme=light\npalette=nord\nconfig_editor_mode=toml\nai_model=openai::gpt-4o\nrecent_project=/tmp/legacy\n",
        )
        .unwrap();
        let legacy = GuiSettings::load_from(&legacy_path);
        assert_eq!(legacy.theme, ThemePreference::Light);
        assert_eq!(legacy.palette, ThemePalette::Nord);
        assert_eq!(legacy.config_editor_mode, ConfigEditorMode::Toml);
        assert_eq!(legacy.ai_model.as_deref(), Some("openai::gpt-4o"));
        assert_eq!(legacy.recent_projects, vec![PathBuf::from("/tmp/legacy")]);
        assert!(legacy.auto_translate_new_language);
        assert!(GuiSettings::default().auto_translate_new_language);
        assert_eq!(legacy.ai_max_tool_rounds, crate::ai::MAX_TOOL_ROUNDS);
        assert_eq!(
            GuiSettings::default().ai_max_tool_rounds,
            crate::ai::MAX_TOOL_ROUNDS
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
