use crate::i18n::{keys, t};
use crate::themes::{ThemePalette, apply_palette_and_mode};
pub use crate::ui_state::{SavedActiveDocument, SavedWindowBounds};
use gpui_kit::component::ThemeMode;
use gpui_kit::{App, Window};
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

/// Default base font size (in logical pixels) used for root `rem` scaling.
pub const DEFAULT_BASE_FONT_SIZE: u16 = 14;
/// Minimum user-configurable base font size in logical pixels.
pub const MIN_BASE_FONT_SIZE: u16 = 12;
/// Maximum user-configurable base font size in logical pixels.
pub const MAX_BASE_FONT_SIZE: u16 = 22;

/// Clamps a user-configured base font size into [`MIN_BASE_FONT_SIZE`]..=[`MAX_BASE_FONT_SIZE`].
pub fn clamp_base_font_size(size: u16) -> u16 {
    size.clamp(MIN_BASE_FONT_SIZE, MAX_BASE_FONT_SIZE)
}

fn default_base_font_size() -> u16 {
    DEFAULT_BASE_FONT_SIZE
}

/// Maximum number of recent project paths remembered in GUI settings.
pub const MAX_RECENT_PROJECTS: usize = 10;

/// Supported local inference server backends configurable on demand in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalProviderKind {
    /// Local or network Ollama daemon (`http://<host>:<port>/`).
    Ollama,
    /// LM Studio OpenAI-compatible server (`http://<host>:<port>/v1/`).
    LmStudio,
    /// `llama.cpp` (`llama-server`) OpenAI-compatible server (`http://<host>:<port>/v1/`).
    LlamaCpp,
    /// vLLM OpenAI-compatible server (`http://<host>:<port>/v1/`).
    Vllm,
}

impl LocalProviderKind {
    /// All supported local inference server backends in display order.
    pub const ALL: [Self; 4] = [Self::Ollama, Self::LmStudio, Self::LlamaCpp, Self::Vllm];

    /// Stable lowercase namespace/slug used in `genai` model specs and accessibility IDs.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::LmStudio => "lm_studio",
            Self::LlamaCpp => "llama_cpp",
            Self::Vllm => "vllm",
        }
    }

    /// Resolves a [`LocalProviderKind`] from its lowercase namespace slug.
    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "ollama" => Some(Self::Ollama),
            "lm_studio" => Some(Self::LmStudio),
            "llama_cpp" => Some(Self::LlamaCpp),
            "vllm" => Some(Self::Vllm),
            _ => None,
        }
    }

    /// Human-friendly display label for this local provider.
    pub fn display_label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::LmStudio => "LM Studio",
            Self::LlamaCpp => "llama.cpp",
            Self::Vllm => "vLLM",
        }
    }

    /// Default hostname (`"localhost"`).
    pub fn default_host(self) -> &'static str {
        "localhost"
    }

    /// Default TCP port for this local provider.
    pub fn default_port(self) -> u16 {
        match self {
            Self::Ollama => 11434,
            Self::LmStudio => 1234,
            Self::LlamaCpp => 8080,
            Self::Vllm => 8000,
        }
    }

    /// Underlying `genai` wire protocol adapter for this local provider.
    pub fn adapter_kind(self) -> genai::adapter::AdapterKind {
        match self {
            Self::Ollama => genai::adapter::AdapterKind::Ollama,
            Self::LmStudio | Self::LlamaCpp | Self::Vllm => genai::adapter::AdapterKind::OpenAI,
        }
    }

    /// Returns `true` when this provider uses an OpenAI-compatible `/v1/` base path.
    pub fn uses_openai_v1_path(self) -> bool {
        !matches!(self, Self::Ollama)
    }
}

/// Persisted connection settings for a single local AI inference server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalProviderConfig {
    /// Which local inference server backend this entry configures.
    pub kind: LocalProviderKind,
    /// Whether this local server is enabled and included in AI model discovery.
    #[serde(default)]
    pub enabled: bool,
    /// Hostname, LAN IP or explicit `http(s)://` base host (defaults to `"localhost"`).
    pub host: String,
    /// TCP port number for the local or network server.
    pub port: u16,
}

impl LocalProviderConfig {
    /// Returns the default disabled configuration for `kind`.
    pub fn default_for(kind: LocalProviderKind) -> Self {
        Self {
            kind,
            enabled: false,
            host: kind.default_host().to_string(),
            port: kind.default_port(),
        }
    }

    /// Returns the normalized host string (falling back to `"localhost"` if blank).
    pub fn effective_host(&self) -> &str {
        let trimmed = self.host.trim();
        if trimmed.is_empty() {
            self.kind.default_host()
        } else {
            trimmed
        }
    }

    /// Formats a compact `host:port` display label for the Settings row.
    pub fn display_address(&self) -> String {
        let host = self.effective_host().trim_end_matches('/');
        if host.starts_with("http://") || host.starts_with("https://") {
            let without_scheme = host
                .strip_prefix("http://")
                .or_else(|| host.strip_prefix("https://"))
                .unwrap_or(host);
            let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
            if authority_has_port(authority) {
                return host.to_string();
            }
            return format!("{host}:{}", self.port);
        }
        format!("{host}:{}", self.port)
    }

    /// Builds the normalized base URL expected by `genai::resolver::Endpoint`:
    /// - Ollama: `http://<host>:<port>/`
    /// - OpenAI-compatible (LM Studio, llama.cpp, vLLM): `http://<host>:<port>/v1/`
    pub fn endpoint_url(&self) -> String {
        let raw_host = self.effective_host().trim_end_matches('/');
        let (scheme, rest) = if let Some(after) = raw_host.strip_prefix("https://") {
            ("https", after)
        } else if let Some(after) = raw_host.strip_prefix("http://") {
            ("http", after)
        } else {
            ("http", raw_host)
        };

        let (authority, path) = match rest.split_once('/') {
            Some((a, p)) => (a, p.trim_matches('/')),
            None => (rest, ""),
        };

        let authority_with_port = if authority_has_port(authority) {
            authority.to_string()
        } else if authority.contains(':') && !authority.starts_with('[') {
            // Bare IPv6 address such as `::1`
            format!("[{authority}]:{}", self.port)
        } else {
            format!("{authority}:{}", self.port)
        };

        let base = if path.is_empty() {
            format!("{scheme}://{authority_with_port}")
        } else {
            format!("{scheme}://{authority_with_port}/{path}")
        };

        if self.kind.uses_openai_v1_path() {
            if base.ends_with("/v1") {
                format!("{base}/")
            } else {
                format!("{base}/v1/")
            }
        } else {
            format!("{base}/")
        }
    }
}

fn authority_has_port(authority: &str) -> bool {
    if let Some(after_bracket) = authority.strip_prefix('[') {
        after_bracket
            .split_once("]:")
            .is_some_and(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
    } else if authority.matches(':').count() == 1 {
        authority
            .split_once(':')
            .is_some_and(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
    } else {
        false
    }
}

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

fn default_true() -> bool {
    true
}

fn default_ai_max_tool_rounds() -> usize {
    crate::ai::MAX_TOOL_ROUNDS
}

fn default_ai_transcript_retention_days() -> u32 {
    crate::ai::transcript::DEFAULT_TRANSCRIPT_RETENTION_DAYS
}

fn default_profile_username() -> String {
    polyglot_lib::detect_os_display_name()
}

fn default_profile_languages() -> Vec<String> {
    polyglot_lib::detect_os_locale()
        .map(str::to_string)
        .into_iter()
        .collect()
}

/// Persisted user profile preferences synchronized with the SQLite/Automerge `PersonDoc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfileSettings {
    /// Display name / username (defaults to OS display name via `whoami`).
    #[serde(default = "default_profile_username")]
    pub username: String,
    /// Optional email address (persisted for future Pro peer identity; not shown in CE Settings UI).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Canonical BCP 47 language tags the user knows (defaults to detected OS locale when available).
    #[serde(default = "default_profile_languages")]
    pub languages: Vec<String>,
}

impl Default for UserProfileSettings {
    fn default() -> Self {
        Self {
            username: default_profile_username(),
            email: None,
            languages: default_profile_languages(),
        }
    }
}

/// Persistent desktop GUI user preferences stored locally in `gui_settings.json`
/// (never stores secrets, API keys, or window/session layout state).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuiSettings {
    /// Selected light, dark or system appearance mode.
    #[serde(default)]
    pub theme: ThemePreference,
    /// Selected color palette family.
    #[serde(default)]
    pub palette: ThemePalette,
    /// Base UI font size in logical pixels used for root `rem` scaling (`12..=22`, default `14`).
    #[serde(default = "default_base_font_size")]
    pub base_font_size: u16,
    /// Local user profile (username, optional email and known languages).
    #[serde(default)]
    pub profile: UserProfileSettings,
    /// Last selected `genai` namespaced model specification (`"provider::model"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_model: Option<String>,
    /// Whether adding a new language automatically sends a translation prompt to the AI assistant.
    #[serde(default = "default_true")]
    pub auto_translate_new_language: bool,
    /// Whether saving a modified source language in the Message editor automatically
    /// AI-translates all target languages in the background.
    #[serde(default)]
    pub auto_translate_message_editor: bool,
    /// Whether AI translation workflows automatically manage terminology glossaries for loan
    /// words and accept naturally identical target translations.
    #[serde(default)]
    pub auto_manage_terminology_loanwords: bool,
    /// Whether jumping to a message definition prefers opening the Message Editor
    /// (with the project summary split view) over the raw text editor.
    #[serde(default = "default_true")]
    pub prefer_message_editor: bool,
    /// Whether unsaved file edits in the raw text editor are automatically saved when
    /// navigating away (default `true`); when `false`, a confirmation dialog is shown.
    #[serde(default = "default_true")]
    pub auto_save_on_leave: bool,
    /// Whether native OS spell checking is enabled in the Message Editor.
    #[serde(default = "default_true")]
    pub spellcheck_enabled: bool,
    /// Words accepted via "Learn Spelling" in the Message Editor (stored lowercase).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub learned_spellcheck_words: Vec<String>,
    /// Maximum number of AI tool-call rounds permitted per user turn.
    #[serde(default = "default_ai_max_tool_rounds")]
    pub ai_max_tool_rounds: usize,
    /// Whether prompts and responses from AI models are recorded to daily JSONL transcript logs.
    #[serde(default = "default_true")]
    pub ai_transcript_logging: bool,
    /// Number of days to retain daily AI transcript logs (`0` keeps them indefinitely).
    #[serde(default = "default_ai_transcript_retention_days")]
    pub ai_transcript_retention_days: u32,
    /// User-configured local AI inference servers (Ollama, LM Studio, llama.cpp, vLLM).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_ai_providers: Vec<LocalProviderConfig>,
    /// Last selected editing mode for `polyglot.toml` (GUI vs TOML source).
    #[serde(default)]
    pub config_editor_mode: ConfigEditorMode,
    /// Most-recently-opened project root directories (newest first).
    #[serde(default)]
    pub recent_projects: Vec<PathBuf>,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::default(),
            palette: ThemePalette::default(),
            base_font_size: DEFAULT_BASE_FONT_SIZE,
            profile: UserProfileSettings::default(),
            ai_model: None,
            auto_translate_new_language: true,
            auto_translate_message_editor: false,
            auto_manage_terminology_loanwords: false,
            prefer_message_editor: true,
            auto_save_on_leave: true,
            spellcheck_enabled: true,
            learned_spellcheck_words: Vec::new(),
            ai_max_tool_rounds: crate::ai::MAX_TOOL_ROUNDS,
            ai_transcript_logging: true,
            ai_transcript_retention_days: crate::ai::transcript::DEFAULT_TRANSCRIPT_RETENTION_DAYS,
            local_ai_providers: Vec::new(),
            config_editor_mode: ConfigEditorMode::default(),
            recent_projects: Vec::new(),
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
                settings.base_font_size = clamp_base_font_size(settings.base_font_size);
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

    /// Returns the effective [`LocalProviderConfig`] for `kind` (saved entry or defaults).
    pub fn local_provider_config(&self, kind: LocalProviderKind) -> LocalProviderConfig {
        self.local_ai_providers
            .iter()
            .find(|cfg| cfg.kind == kind)
            .cloned()
            .unwrap_or_else(|| LocalProviderConfig::default_for(kind))
    }

    /// Returns all supported local provider configs in display order.
    pub fn all_local_provider_configs(&self) -> Vec<LocalProviderConfig> {
        LocalProviderKind::ALL
            .iter()
            .map(|&kind| self.local_provider_config(kind))
            .collect()
    }

    /// Returns only local provider configs that the user has explicitly enabled.
    pub fn enabled_local_providers(&self) -> Vec<LocalProviderConfig> {
        self.all_local_provider_configs()
            .into_iter()
            .filter(|cfg| cfg.enabled)
            .collect()
    }

    /// Updates or inserts the persisted [`LocalProviderConfig`] for `config.kind`.
    pub fn set_local_provider_config(&mut self, config: LocalProviderConfig) {
        if let Some(existing) = self
            .local_ai_providers
            .iter_mut()
            .find(|c| c.kind == config.kind)
        {
            *existing = config;
        } else {
            self.local_ai_providers.push(config);
        }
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
