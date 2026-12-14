use gpui_kit::component::{Theme, ThemeMode};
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

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::System => "Follow macOS / OS appearance automatically.",
            Self::Light => "Always use the light color theme.",
            Self::Dark => "Always use the dark color theme.",
        }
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

    /// Applies this preference to the GPUI Component global [`Theme`].
    pub fn apply(self, window: Option<&mut Window>, cx: &mut App) {
        match self {
            Self::System => Theme::sync_system_appearance(window, cx),
            Self::Light => Theme::change(ThemeMode::Light, window, cx),
            Self::Dark => Theme::change(ThemeMode::Dark, window, cx),
        }
    }
}

/// Persistent desktop GUI preferences stored locally.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuiSettings {
    #[serde(default)]
    pub theme: ThemePreference,
}

impl GuiSettings {
    /// Resolves `$HOME/.config/polyglot/gui_settings.conf` when available.
    pub fn config_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)?;
        Some(home.join(".config").join("polyglot").join("gui_settings.conf"))
    }

    /// Loads saved GUI settings or returns defaults (`ThemePreference::System`).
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
            if let Some((k, v)) = line.split_once('=')
                && k.trim() == "theme"
            {
                settings.theme = match v.trim() {
                    "light" => ThemePreference::Light,
                    "dark" => ThemePreference::Dark,
                    _ => ThemePreference::System,
                };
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
        let val = match self.theme {
            ThemePreference::System => "system",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        };
        std::fs::write(path, format!("theme={val}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_system_and_round_trips_json() {
        let settings = GuiSettings::default();
        assert_eq!(settings.theme, ThemePreference::System);

        let dir = std::env::temp_dir().join(format!(
            "polyglot-settings-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("gui_settings.conf");

        let dark = GuiSettings {
            theme: ThemePreference::Dark,
        };
        dark.save_to(&path).unwrap();
        let loaded = GuiSettings::load_from(&path);
        assert_eq!(loaded, dark);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
