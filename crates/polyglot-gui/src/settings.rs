use crate::i18n::{keys, t};
use crate::themes::{ThemePalette, apply_palette_and_mode};
use gpui_kit::component::ThemeMode;
use gpui_kit::{App, Window};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// User-selectable GUI appearance mode. Defaults to [`ThemePreference::System`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label(self) -> String {
        let key = match self {
            Self::System => keys::THEME_SYSTEM_LABEL,
            Self::Light => keys::THEME_LIGHT_LABEL,
            Self::Dark => keys::THEME_DARK_LABEL,
        };
        t(key)
    }

    pub fn description(self) -> String {
        let key = match self {
            Self::System => keys::THEME_SYSTEM_DESC,
            Self::Light => keys::THEME_LIGHT_DESC,
            Self::Dark => keys::THEME_DARK_DESC,
        };
        t(key)
    }

    pub fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Light => 1,
            Self::Dark => 2,
        }
    }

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

/// Persistent desktop GUI preferences stored locally (never stores secrets or API keys).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuiSettings {
    #[serde(default)]
    pub theme: ThemePreference,
    #[serde(default)]
    pub palette: ThemePalette,
    /// Last selected `genai` namespaced model specification (`"provider::model"`).
    #[serde(default)]
    pub ai_model: Option<String>,
}

impl GuiSettings {
    /// Resolves `$HOME/.config/polyglot/gui_settings.conf` when available.
    pub fn config_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)?;
        Some(
            home.join(".config")
                .join("polyglot")
                .join("gui_settings.conf"),
        )
    }

    /// Loads saved GUI settings or returns defaults (`System` + `TokyoNight`).
    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        Self::load_from(&path)
    }

    /// Loads settings from a specific path, falling back to defaults on error.
    pub fn load_from(path: &std::path::Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut settings = Self::default();
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once('=') {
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
                    _ => {}
                }
            }
        }
        settings
    }

    /// Persists settings to the default user config path.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::config_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    /// Persists settings to an explicit path.
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mode_val = match self.theme {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        };
        let mut out = format!("theme={mode_val}\npalette={}\n", self.palette.slug());
        if let Some(model) = self.ai_model.as_deref().filter(|m| !m.trim().is_empty()) {
            out.push_str(&format!("ai_model={}\n", model.trim()));
        }
        std::fs::write(path, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_system_and_tokyo_night_and_round_trips() {
        let settings = GuiSettings::default();
        assert_eq!(settings.theme, ThemePreference::System);
        assert_eq!(settings.palette, ThemePalette::TokyoNight);

        let dir = std::env::temp_dir().join(format!(
            "polyglot-settings-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("gui_settings.conf");

        let custom = GuiSettings {
            theme: ThemePreference::Dark,
            palette: ThemePalette::Catppuccin,
            ai_model: Some("anthropic::claude-sonnet-4-5".to_string()),
        };
        custom.save_to(&path).unwrap();
        let loaded = GuiSettings::load_from(&path);
        assert_eq!(loaded, custom);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
