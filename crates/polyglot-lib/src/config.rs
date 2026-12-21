use crate::error::PolyglotError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use unic_langid::LanguageIdentifier;

/// Default directory name for materialized on-disk glossary files.
pub const DEFAULT_GLOSSARIES_DIR: &str = "glossaries";

/// Root configuration loaded from `polyglot.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolyglotConfig {
    /// Configuration schema version (currently `1`).
    #[serde(default = "default_version")]
    pub version: u32,
    /// Project metadata and source discovery settings.
    pub project: ProjectConfig,
    /// Output targets to compile.
    #[serde(default)]
    pub targets: Vec<TargetConfig>,
}

/// Source localization format parsed by Polyglot.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SourceFormat {
    /// ICU MessageFormat v2 (`.mf2`).
    #[default]
    IcuV2,
    /// Project Fluent (`.ftl`).
    Fluent,
}

impl SourceFormat {
    /// Human-readable display label for CLI/GUI output.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::IcuV2 => "ICU MessageFormat v2 (.mf2)",
            Self::Fluent => "Fluent (.ftl)",
        }
    }

    /// File extensions discovered for this source format.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::IcuV2 => &["mf2"],
            Self::Fluent => &["ftl"],
        }
    }

    /// Default include globs when `project.include` is omitted in `polyglot.toml`.
    pub fn default_include(self) -> Vec<String> {
        match self {
            Self::IcuV2 => vec!["**/*.mf2".to_string()],
            Self::Fluent => vec!["**/*.ftl".to_string()],
        }
    }
}

/// Project-level localization metadata and source discovery settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectConfig {
    /// Human-readable project name.
    pub name: String,
    /// Source localization file format.
    #[serde(default)]
    pub source_format: SourceFormat,
    /// Primary source locale identifier (BCP-47).
    pub source_locale: String,
    /// All configured locale identifiers (BCP-47).
    #[serde(default)]
    pub locales: Vec<String>,
    /// Root directory containing locale source files.
    #[serde(default = "default_source_dir")]
    pub source_dir: PathBuf,
    /// Optional directory containing materialized project glossary JSON files (defaults to `glossaries`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glossaries_dir: Option<PathBuf>,
    /// Optional glob patterns restricting discovered source files.
    #[serde(default)]
    pub include: Vec<String>,
    /// Whether compiler warnings should be treated as build errors.
    #[serde(default)]
    pub strict: bool,
}

impl ProjectConfig {
    /// Returns explicit `include` globs or defaults derived from [`Self::source_format`].
    pub fn effective_include(&self) -> Vec<String> {
        if self.include.is_empty() {
            self.source_format.default_include()
        } else {
            self.include.clone()
        }
    }

    /// Returns the configured project glossaries directory or the default (`glossaries`).
    pub fn effective_glossaries_dir(&self) -> PathBuf {
        self.glossaries_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_GLOSSARIES_DIR))
    }
}

/// Output target definition in `polyglot.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TargetConfig {
    /// Unique identifier for this target.
    pub id: String,
    /// Output format to emit.
    pub format: TargetFormat,
    /// Output file or directory path relative to the project root.
    pub output: PathBuf,
    /// Plural formatting strategy used by Android XML targets.
    #[serde(default)]
    pub plural_style: AndroidPluralStyle,
    /// Whether to emit translator comments in supported target formats.
    #[serde(default = "default_true")]
    pub include_comments: bool,
}

/// Supported target output formats.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TargetFormat {
    /// Project Fluent (`.ftl`).
    Fluent,
    /// Generated Rust key constants (`.rs`).
    RustKeys,
    /// Apple String Catalog (`.xcstrings`).
    AppleXcstrings,
    /// Apple `.strings` and `.stringsdict` files.
    AppleStrings,
    /// Apple Xcode Localization Catalog (`.xcloc`).
    AppleXcloc,
    /// Apple Property List (`.plist`).
    ApplePlist,
    /// Android `strings.xml` resources.
    AndroidXml,
    /// Flutter Application Resource Bundle (`.arb`).
    FlutterArb,
    /// Comma-separated values (`.csv`).
    Csv,
    /// Tab-separated values (`.tsv`).
    Tsv,
    /// ICU MessageFormat v1.
    IcuV1,
    /// ICU MessageFormat v2.
    IcuV2,
    /// i18next JSON (`.json`).
    I18next,
    /// next-intl JSON (`.json`).
    NextIntl,
    /// GNU gettext portable object (`.po`).
    GettextPo,
    /// XLIFF 1.2 (`.xlf`).
    XliffV1,
    /// XLIFF 2.0 (`.xlf`).
    XliffV2,
    /// XLIFF 2.1 (`.xlf`).
    XliffV21,
    /// XLIFF 2.2 (`.xlf`).
    XliffV22,
    /// Qt Linguist ID-based translation source (`.ts`).
    QtTsId,
    /// Qt Linguist context-based translation source (`.ts`).
    QtTsContext,
    /// Windows RESJSON (`.resjson`).
    WindowsResjson,
    /// Windows Resource Compiler script (`.rc`).
    WindowsRc,
    /// WiX Localization XML (`.wxl`).
    WixWxl,
    /// WPF XAML resource dictionary (`.xaml`).
    WpfXaml,
    /// .NET XML resource file (`.resx`).
    DotnetResx,
    /// Windows UWP/WinUI XML resource file (`.resw`).
    WindowsResw,
    /// Mozilla DTD (`.dtd`).
    MozillaDtd,
    /// Go `go-i18n` JSON (`.json`).
    GoI18nJson,
    /// Go `go-i18n` TOML (`.toml`).
    GoI18nToml,
    /// JetBrains Compose Multiplatform XML resources.
    ComposeResources,
    /// Vue I18n JSON (`.json`).
    VueI18nJson,
    /// Vue I18n YAML (`.yaml`).
    VueI18nYaml,
    /// Java `.properties` resource bundles.
    JavaProperties,
    /// Generic YAML key-value files (`.yaml`/`.yml`).
    Yaml,
    /// Ruby on Rails i18n YAML (`.yml`).
    RubyI18n,
    /// PHP associative array files (`.php`).
    PhpArray,
    /// Laravel JSON translation files (`.json`).
    LaravelJson,
    /// GNU gettext portable object template (`.pot`).
    GettextPot,
    /// Generic TOML key-value files (`.toml`).
    Toml,
    /// Chrome Extension `messages.json`.
    ChromeJson,
    /// React Intl JSON (`.json`).
    ReactIntlJson,
    /// Angular Translate JSON (`.json`).
    AngularTranslateJson,
    /// Nette NEON (`.neon`).
    NetteNeon,
    /// Pass-through localized plain-text documents (`.md`, `.mdx`, `.txt`, `.rst`, `.adoc`).
    Documents,
}

/// Supported plain-text source document formats that live alongside `.mf2`/`.ftl` catalogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlainTextFormat {
    /// Markdown document (`.md`).
    Markdown,
    /// MDX document (`.mdx`).
    Mdx,
    /// Plain text document (`.txt`).
    PlainText,
    /// reStructuredText document (`.rst`).
    RestructuredText,
    /// AsciiDoc document (`.adoc`).
    AsciiDoc,
}

impl PlainTextFormat {
    /// All supported plain-text source formats in display order.
    pub const ALL: &'static [Self] = &[
        Self::Markdown,
        Self::Mdx,
        Self::PlainText,
        Self::RestructuredText,
        Self::AsciiDoc,
    ];

    /// Lowercase file extensions (without leading dot) recognized as plain-text source documents.
    pub const ALL_EXTENSIONS: &'static [&'static str] = &["md", "mdx", "txt", "rst", "adoc"];

    /// Detects a [`PlainTextFormat`] from a file extension (case-insensitive, with or without dot).
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "mdx" => Some(Self::Mdx),
            "txt" => Some(Self::PlainText),
            "rst" => Some(Self::RestructuredText),
            "adoc" | "asciidoc" => Some(Self::AsciiDoc),
            _ => None,
        }
    }

    /// Detects a [`PlainTextFormat`] from a filesystem path's extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|e| e.to_str())
            .and_then(Self::from_extension)
    }

    /// Returns `true` when `path` has a supported plain-text source document extension.
    pub fn is_plain_text_path(path: &Path) -> bool {
        Self::from_path(path).is_some()
    }

    /// Canonical lowercase extension without leading dot.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Mdx => "mdx",
            Self::PlainText => "txt",
            Self::RestructuredText => "rst",
            Self::AsciiDoc => "adoc",
        }
    }

    /// Stable Automerge / SQLite kind tag for this format.
    pub fn tag(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Mdx => "mdx",
            Self::PlainText => "text",
            Self::RestructuredText => "rst",
            Self::AsciiDoc => "asciidoc",
        }
    }

    /// Parses a stored Automerge / SQLite kind tag back into [`PlainTextFormat`].
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "markdown" | "md" => Some(Self::Markdown),
            "mdx" => Some(Self::Mdx),
            "text" | "txt" | "plain_text" => Some(Self::PlainText),
            "rst" | "restructured_text" => Some(Self::RestructuredText),
            "asciidoc" | "adoc" => Some(Self::AsciiDoc),
            _ => None,
        }
    }

    /// Human-readable display label for CLI/GUI controls.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown (.md)",
            Self::Mdx => "MDX (.mdx)",
            Self::PlainText => "Plain Text (.txt)",
            Self::RestructuredText => "reStructuredText (.rst)",
            Self::AsciiDoc => "AsciiDoc (.adoc)",
        }
    }
}

impl TargetFormat {
    /// All supported target formats in display order.
    pub const ALL: &'static [Self] = &[
        Self::AppleXcstrings,
        Self::AppleStrings,
        Self::AppleXcloc,
        Self::ApplePlist,
        Self::AndroidXml,
        Self::FlutterArb,
        Self::Fluent,
        Self::RustKeys,
        Self::IcuV2,
        Self::IcuV1,
        Self::I18next,
        Self::NextIntl,
        Self::GettextPo,
        Self::GettextPot,
        Self::XliffV1,
        Self::XliffV2,
        Self::XliffV21,
        Self::XliffV22,
        Self::QtTsId,
        Self::QtTsContext,
        Self::WindowsResjson,
        Self::WindowsRc,
        Self::WixWxl,
        Self::WpfXaml,
        Self::DotnetResx,
        Self::WindowsResw,
        Self::MozillaDtd,
        Self::GoI18nJson,
        Self::GoI18nToml,
        Self::ComposeResources,
        Self::VueI18nJson,
        Self::VueI18nYaml,
        Self::JavaProperties,
        Self::Yaml,
        Self::RubyI18n,
        Self::PhpArray,
        Self::LaravelJson,
        Self::Toml,
        Self::ChromeJson,
        Self::ReactIntlJson,
        Self::AngularTranslateJson,
        Self::NetteNeon,
        Self::Csv,
        Self::Tsv,
        Self::Documents,
    ];

    /// Returns `true` if this target format carries localization messages that can be imported
    /// back into Polyglot IR (`RustKeys` and `Documents` are not structured message imports).
    pub fn is_importable(self) -> bool {
        !matches!(self, Self::RustKeys | Self::Documents)
    }

    /// Human-readable display label for CLI/GUI output.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fluent => "Fluent (.ftl)",
            Self::RustKeys => "Rust Keys (.rs)",
            Self::AppleXcstrings => "Apple String Catalog (.xcstrings)",
            Self::AppleStrings => "Apple Strings (.strings/.stringsdict)",
            Self::AppleXcloc => "Apple Xcode Catalog (.xcloc)",
            Self::ApplePlist => "Apple Property List (.plist)",
            Self::AndroidXml => "Android XML (strings.xml)",
            Self::FlutterArb => "Flutter ARB (.arb)",
            Self::Csv => "CSV (.csv)",
            Self::Tsv => "TSV (.tsv)",
            Self::IcuV1 => "ICU MessageFormat v1",
            Self::IcuV2 => "ICU MessageFormat v2",
            Self::I18next => "i18next (.json)",
            Self::NextIntl => "next-intl (.json)",
            Self::GettextPo => "GNU gettext (.po)",
            Self::GettextPot => "GNU gettext Template (.pot)",
            Self::XliffV1 => "XLIFF 1.2 (.xlf)",
            Self::XliffV2 => "XLIFF 2.0 (.xlf)",
            Self::XliffV21 => "XLIFF 2.1 (.xlf)",
            Self::XliffV22 => "XLIFF 2.2 (.xlf)",
            Self::QtTsId => "Qt Linguist ID-based (.ts)",
            Self::QtTsContext => "Qt Linguist Context-based (.ts)",
            Self::WindowsResjson => "Windows RESJSON (.resjson)",
            Self::WindowsRc => "Windows RC (.rc)",
            Self::WixWxl => "WiX Localization (.wxl)",
            Self::WpfXaml => "WPF XAML (.xaml)",
            Self::DotnetResx => ".NET RESX (.resx)",
            Self::WindowsResw => "Windows RESW (.resw)",
            Self::MozillaDtd => "Mozilla DTD (.dtd)",
            Self::GoI18nJson => "Go go-i18n (.json)",
            Self::GoI18nToml => "Go go-i18n (.toml)",
            Self::ComposeResources => "Compose Resources (.xml)",
            Self::VueI18nJson => "Vue I18n (.json)",
            Self::VueI18nYaml => "Vue I18n (.yaml)",
            Self::JavaProperties => "Java Properties (.properties)",
            Self::Yaml => "YAML (.yaml/.yml)",
            Self::RubyI18n => "Ruby i18n (.yml)",
            Self::PhpArray => "PHP Arrays (.php)",
            Self::LaravelJson => "Laravel JSON (.json)",
            Self::Toml => "TOML (.toml)",
            Self::ChromeJson => "Chrome Extension JSON (.json)",
            Self::ReactIntlJson => "React Intl JSON (.json)",
            Self::AngularTranslateJson => "Angular Translate JSON (.json)",
            Self::NetteNeon => "Nette NEON (.neon)",
            Self::Documents => "Plain-Text Documents (.md/.txt)",
        }
    }

    /// Suggested default target identifier when adding a target in the GUI.
    pub fn default_id(self) -> &'static str {
        match self {
            Self::Fluent => "fluent",
            Self::RustKeys => "rust_keys",
            Self::AppleXcstrings => "apple",
            Self::AppleStrings => "apple_strings",
            Self::AppleXcloc => "apple_xcloc",
            Self::ApplePlist => "apple_plist",
            Self::AndroidXml => "android",
            Self::FlutterArb => "flutter",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::IcuV1 => "icu_v1",
            Self::IcuV2 => "icu_v2",
            Self::I18next => "i18next",
            Self::NextIntl => "next_intl",
            Self::GettextPo => "gettext",
            Self::GettextPot => "gettext_pot",
            Self::XliffV1 => "xliff_v1",
            Self::XliffV2 => "xliff",
            Self::XliffV21 => "xliff_v21",
            Self::XliffV22 => "xliff_v22",
            Self::QtTsId => "qt_ts_id",
            Self::QtTsContext => "qt_ts_context",
            Self::WindowsResjson => "windows_resjson",
            Self::WindowsRc => "windows_rc",
            Self::WixWxl => "wix",
            Self::WpfXaml => "wpf_xaml",
            Self::DotnetResx => "dotnet_resx",
            Self::WindowsResw => "windows_resw",
            Self::MozillaDtd => "mozilla_dtd",
            Self::GoI18nJson => "go_i18n_json",
            Self::GoI18nToml => "go_i18n_toml",
            Self::ComposeResources => "compose_resources",
            Self::VueI18nJson => "vue_i18n_json",
            Self::VueI18nYaml => "vue_i18n_yaml",
            Self::JavaProperties => "java_properties",
            Self::Yaml => "yaml",
            Self::RubyI18n => "ruby_i18n",
            Self::PhpArray => "php_array",
            Self::LaravelJson => "laravel_json",
            Self::Toml => "toml",
            Self::ChromeJson => "chrome_json",
            Self::ReactIntlJson => "react_intl_json",
            Self::AngularTranslateJson => "angular_translate_json",
            Self::NetteNeon => "nette_neon",
            Self::Documents => "documents",
        }
    }

    /// Suggested default output path when adding a target in the GUI.
    pub fn default_output(self) -> PathBuf {
        PathBuf::from(match self {
            Self::Fluent => "build/fluent",
            Self::RustKeys => "build/keys.rs",
            Self::AppleXcstrings => "build/apple/Localizable.xcstrings",
            Self::AppleStrings => "build/apple_strings",
            Self::AppleXcloc => "build/xcloc",
            Self::ApplePlist => "build/plist",
            Self::AndroidXml => "build/android",
            Self::FlutterArb => "build/arb",
            Self::Csv => "build/translations.csv",
            Self::Tsv => "build/translations.tsv",
            Self::IcuV1 => "build/icu_v1",
            Self::IcuV2 => "build/icu_v2",
            Self::I18next => "build/i18next",
            Self::NextIntl => "build/next_intl",
            Self::GettextPo => "build/po",
            Self::GettextPot => "build/pot/messages.pot",
            Self::XliffV1 => "build/xliff_v1",
            Self::XliffV2 => "build/xliff",
            Self::XliffV21 => "build/xliff_v21",
            Self::XliffV22 => "build/xliff_v22",
            Self::QtTsId => "build/qt_id",
            Self::QtTsContext => "build/qt_context",
            Self::WindowsResjson => "build/resjson",
            Self::WindowsRc => "build/rc",
            Self::WixWxl => "build/wix",
            Self::WpfXaml => "build/xaml",
            Self::DotnetResx => "build/resx",
            Self::WindowsResw => "build/resw",
            Self::MozillaDtd => "build/dtd",
            Self::GoI18nJson => "build/go_i18n_json",
            Self::GoI18nToml => "build/go_i18n_toml",
            Self::ComposeResources => "build/composeResources",
            Self::VueI18nJson => "build/vue_i18n_json",
            Self::VueI18nYaml => "build/vue_i18n_yaml",
            Self::JavaProperties => "build/properties",
            Self::Yaml => "build/yaml",
            Self::RubyI18n => "build/ruby_i18n",
            Self::PhpArray => "build/php",
            Self::LaravelJson => "build/laravel_json",
            Self::Toml => "build/toml",
            Self::ChromeJson => "build/chrome",
            Self::ReactIntlJson => "build/react_intl",
            Self::AngularTranslateJson => "build/angular_translate",
            Self::NetteNeon => "build/neon",
            Self::Documents => "build/documents",
        })
    }

    /// Whether the target natively supports all Fluent semantics without flattening.
    pub fn is_native_fluent(self) -> bool {
        matches!(self, Self::Fluent)
    }

    /// Whether the target preserves ICU MessageFormat v2 constructs (multi-selectors, markup) natively.
    pub fn is_native_mf2(self) -> bool {
        matches!(self, Self::IcuV2)
    }

    /// Whether the target preserves inline MF2 markup (`{#tag}...{/tag}`).
    pub fn supports_inline_markup(self) -> bool {
        matches!(self, Self::IcuV2 | Self::NextIntl)
    }
}

/// Plural formatting strategy for Android `strings.xml`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum AndroidPluralStyle {
    /// Modern Android API 24+ ICU `MessageFormat` embedded in `<string>`.
    #[default]
    Icu,
    /// Traditional Android `<plurals>` XML tags.
    PluralsXml,
}

fn default_version() -> u32 {
    1
}

fn default_source_dir() -> PathBuf {
    PathBuf::from("locales")
}

fn default_true() -> bool {
    true
}

impl PolyglotConfig {
    /// Parses a configuration from a TOML string and validates it.
    pub fn from_toml_str(content: &str, source_path: &Path) -> Result<Self, PolyglotError> {
        let mut config: Self =
            toml::from_str(content).map_err(|source| PolyglotError::ConfigParse {
                path: source_path.to_path_buf(),
                source,
            })?;
        config.normalize_and_validate()?;
        Ok(config)
    }

    /// Loads and validates `polyglot.toml` from disk.
    pub fn load(path: &Path) -> Result<Self, PolyglotError> {
        let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&content, path)
    }

    /// Async load of `polyglot.toml` using Tokio.
    pub async fn load_async(path: &Path) -> Result<Self, PolyglotError> {
        let content =
            tokio::fs::read_to_string(path)
                .await
                .map_err(|source| PolyglotError::Io {
                    path: path.to_path_buf(),
                    source,
                })?;
        Self::from_toml_str(&content, path)
    }

    /// Serializes configuration to formatted TOML.
    pub fn to_toml_string(&self) -> Result<String, PolyglotError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Creates a starter configuration using the default source format (ICU MessageFormat v2).
    pub fn default_sample(project_name: impl Into<String>) -> Self {
        Self::default_sample_with_format(project_name, SourceFormat::default())
    }

    /// Creates a starter configuration for the given [`SourceFormat`].
    pub fn default_sample_with_format(
        project_name: impl Into<String>,
        source_format: SourceFormat,
    ) -> Self {
        let mut targets = vec![
            TargetConfig {
                id: "apple".to_string(),
                format: TargetFormat::AppleXcstrings,
                output: PathBuf::from("build/apple/Localizable.xcstrings"),
                plural_style: AndroidPluralStyle::default(),
                include_comments: true,
            },
            TargetConfig {
                id: "android".to_string(),
                format: TargetFormat::AndroidXml,
                output: PathBuf::from("build/android/res"),
                plural_style: AndroidPluralStyle::Icu,
                include_comments: true,
            },
            TargetConfig {
                id: "flutter".to_string(),
                format: TargetFormat::FlutterArb,
                output: PathBuf::from("build/arb"),
                plural_style: AndroidPluralStyle::default(),
                include_comments: true,
            },
            TargetConfig {
                id: "csv".to_string(),
                format: TargetFormat::Csv,
                output: PathBuf::from("build/export/strings.csv"),
                plural_style: AndroidPluralStyle::default(),
                include_comments: true,
            },
            TargetConfig {
                id: "icu_v2".to_string(),
                format: TargetFormat::IcuV2,
                output: PathBuf::from("build/icu2"),
                plural_style: AndroidPluralStyle::default(),
                include_comments: true,
            },
            TargetConfig {
                id: "gettext".to_string(),
                format: TargetFormat::GettextPo,
                output: PathBuf::from("build/po"),
                plural_style: AndroidPluralStyle::default(),
                include_comments: true,
            },
        ];
        if source_format != SourceFormat::Fluent {
            targets.push(TargetConfig {
                id: "fluent".to_string(),
                format: TargetFormat::Fluent,
                output: PathBuf::from("build/fluent"),
                plural_style: AndroidPluralStyle::default(),
                include_comments: true,
            });
        }

        Self {
            version: 1,
            project: ProjectConfig {
                name: project_name.into(),
                source_format,
                source_locale: "en".to_string(),
                locales: vec!["en".to_string(), "es".to_string()],
                source_dir: PathBuf::from("locales"),
                glossaries_dir: None,
                include: source_format.default_include(),
                strict: false,
            },
            targets,
        }
    }

    /// Validates configuration invariants and fills default locales if empty.
    pub fn normalize_and_validate(&mut self) -> Result<(), PolyglotError> {
        if self.version != 1 {
            return Err(PolyglotError::InvalidConfig(format!(
                "unsupported config version {}, expected 1",
                self.version
            )));
        }
        if self.project.name.trim().is_empty() {
            return Err(PolyglotError::InvalidConfig(
                "project.name cannot be empty".to_string(),
            ));
        }
        parse_langid(&self.project.source_locale)?;

        if self.project.locales.is_empty() {
            self.project
                .locales
                .push(self.project.source_locale.clone());
        } else if !self
            .project
            .locales
            .iter()
            .any(|l| l == &self.project.source_locale)
        {
            self.project
                .locales
                .insert(0, self.project.source_locale.clone());
        }

        for locale in &self.project.locales {
            parse_langid(locale)?;
        }

        let mut seen_ids = HashSet::new();
        for target in &self.targets {
            if target.id.trim().is_empty() {
                return Err(PolyglotError::InvalidConfig(
                    "target.id cannot be empty".to_string(),
                ));
            }
            if !seen_ids.insert(&target.id) {
                return Err(PolyglotError::InvalidConfig(format!(
                    "duplicate target.id '{}'",
                    target.id
                )));
            }
        }
        Ok(())
    }

    /// Parses configured locales into `LanguageIdentifier`s preserving order.
    pub fn parsed_locales(&self) -> Result<Vec<LanguageIdentifier>, PolyglotError> {
        self.project
            .locales
            .iter()
            .map(|l| parse_langid(l))
            .collect()
    }

    /// Parses `project.source_locale`.
    pub fn parsed_source_locale(&self) -> Result<LanguageIdentifier, PolyglotError> {
        parse_langid(&self.project.source_locale)
    }
}

/// Partially configured `polyglot.toml` representation used when scaffolding a blank project
/// or editing `polyglot.toml` interactively before a source format, source locale, or targets
/// have been selected.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolyglotConfigDraft {
    /// Configuration schema version.
    #[serde(default = "default_version")]
    pub version: u32,
    /// Partially configured project settings.
    pub project: ProjectConfigDraft,
    /// Output targets configured so far.
    #[serde(default)]
    pub targets: Vec<TargetConfig>,
}

/// Partially configured `[project]` table inside [`PolyglotConfigDraft`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectConfigDraft {
    /// Project name.
    #[serde(default)]
    pub name: String,
    /// Selected source localization format if configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_format: Option<SourceFormat>,
    /// Selected primary source locale if configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_locale: Option<String>,
    /// Configured locale identifiers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locales: Vec<String>,
    /// Root directory containing locale source files.
    #[serde(default = "default_source_dir")]
    pub source_dir: PathBuf,
    /// Optional glob patterns for source file discovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    /// Whether compiler warnings should be treated as build errors.
    #[serde(default)]
    pub strict: bool,
}

impl From<&PolyglotConfig> for PolyglotConfigDraft {
    fn from(cfg: &PolyglotConfig) -> Self {
        Self {
            version: cfg.version,
            project: ProjectConfigDraft {
                name: cfg.project.name.clone(),
                source_format: Some(cfg.project.source_format),
                source_locale: Some(cfg.project.source_locale.clone()),
                locales: cfg.project.locales.clone(),
                source_dir: cfg.project.source_dir.clone(),
                include: cfg.project.include.clone(),
                strict: cfg.project.strict,
            },
            targets: cfg.targets.clone(),
        }
    }
}

impl PolyglotConfigDraft {
    /// Creates a starter draft pre-populated with a source format and source locale, with no
    /// output targets assumed yet.
    pub fn new_starter(
        project_name: impl Into<String>,
        source_format: SourceFormat,
        source_locale: impl Into<String>,
    ) -> Self {
        let locale = source_locale.into();
        Self {
            version: 1,
            project: ProjectConfigDraft {
                name: project_name.into(),
                source_format: Some(source_format),
                source_locale: Some(locale.clone()),
                locales: vec![locale],
                source_dir: default_source_dir(),
                include: Vec::new(),
                strict: false,
            },
            targets: Vec::new(),
        }
    }

    /// Creates an unconfigured starter draft with no assumed source language, format, or targets.
    pub fn new_blank(project_name: impl Into<String>) -> Self {
        Self {
            version: 1,
            project: ProjectConfigDraft {
                name: project_name.into(),
                source_format: None,
                source_locale: None,
                locales: Vec::new(),
                source_dir: default_source_dir(),
                include: Vec::new(),
                strict: false,
            },
            targets: Vec::new(),
        }
    }

    /// Parses a `polyglot.toml` string without requiring `source_format` or `source_locale` yet.
    pub fn from_toml_str(content: &str, source_path: &Path) -> Result<Self, PolyglotError> {
        toml::from_str(content).map_err(|source| PolyglotError::ConfigParse {
            path: source_path.to_path_buf(),
            source,
        })
    }

    /// Loads a `polyglot.toml` draft from disk.
    pub fn load(path: &Path) -> Result<Self, PolyglotError> {
        let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_toml_str(&content, path)
    }

    /// Serializes this draft to formatted TOML.
    pub fn to_toml_string(&self) -> Result<String, PolyglotError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Converts a completed draft into a validated [`PolyglotConfig`].
    pub fn try_into_config(&self) -> Result<PolyglotConfig, PolyglotError> {
        let source_format = self.project.source_format.ok_or_else(|| {
            PolyglotError::InvalidConfig("project.source_format is not configured yet".to_string())
        })?;
        let source_locale = self
            .project
            .source_locale
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                PolyglotError::InvalidConfig(
                    "project.source_locale is not configured yet".to_string(),
                )
            })?
            .to_string();

        let mut cfg = PolyglotConfig {
            version: self.version,
            project: ProjectConfig {
                name: self.project.name.clone(),
                source_format,
                source_locale,
                locales: self.project.locales.clone(),
                source_dir: self.project.source_dir.clone(),
                glossaries_dir: None,
                include: self.project.include.clone(),
                strict: self.project.strict,
            },
            targets: self.targets.clone(),
        };
        cfg.normalize_and_validate()?;
        Ok(cfg)
    }

    /// Returns `true` when both `source_format` and `source_locale` are chosen and the config
    /// passes full [`PolyglotConfig::normalize_and_validate`] validation.
    pub fn is_complete(&self) -> bool {
        self.try_into_config().is_ok()
    }
}

/// Scaffolds a starter `polyglot.toml` inside `project_dir` defaulting to ICU MessageFormat v2
/// (`.mf2`) and the host OS's current locale (preferring regional variants when supported), with
/// no output targets pre-enabled.
pub fn scaffold_empty_project(
    project_dir: &Path,
    project_name: Option<&str>,
) -> Result<PathBuf, PolyglotError> {
    std::fs::create_dir_all(project_dir).map_err(|source| PolyglotError::Io {
        path: project_dir.to_path_buf(),
        source,
    })?;
    let config_path = project_dir.join("polyglot.toml");
    let resolved_name = project_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            project_dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "My Project".to_string());

    let host_locale = crate::locales::detect_host_locale();
    let draft = PolyglotConfigDraft::new_starter(resolved_name, SourceFormat::IcuV2, host_locale);
    let toml_text = draft.to_toml_string()?;
    std::fs::write(&config_path, toml_text).map_err(|source| PolyglotError::Io {
        path: config_path.clone(),
        source,
    })?;
    Ok(config_path)
}

/// Parses a BCP-47 locale string into a `LanguageIdentifier`.
pub fn parse_langid(raw: &str) -> Result<LanguageIdentifier, PolyglotError> {
    raw.parse::<LanguageIdentifier>()
        .map_err(|err| PolyglotError::InvalidLocale(raw.to_string(), err.to_string()))
}

/// Workspace configuration loaded from a workspace-style `polyglot.toml`.
///
/// A workspace groups multiple Polyglot sub-projects under a single root `polyglot.toml`.
/// Nested workspaces are explicitly disallowed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceConfig {
    /// Configuration schema version (currently `1`).
    #[serde(default = "default_version")]
    pub version: u32,
    /// Workspace table defining member sub-projects.
    pub workspace: WorkspaceTable,
}

/// `[workspace]` table inside a workspace `polyglot.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceTable {
    /// Optional human-readable workspace name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional directory containing materialized workspace glossary JSON files (defaults to `glossaries`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glossaries_dir: Option<PathBuf>,
    /// Relative or absolute paths to member sub-project directories or manifests.
    pub members: Vec<PathBuf>,
}

impl WorkspaceTable {
    /// Returns the configured workspace glossaries directory or the default (`glossaries`).
    pub fn effective_glossaries_dir(&self) -> PathBuf {
        self.glossaries_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from(DEFAULT_GLOSSARIES_DIR))
    }
}

/// Validated, resolved Polyglot workspace ready to open or compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWorkspace {
    /// Resolved display name for the workspace.
    pub name: String,
    /// Directory containing the workspace `polyglot.toml`.
    pub root_dir: PathBuf,
    /// Path to the workspace `polyglot.toml` file.
    pub config_path: PathBuf,
    /// Parsed workspace configuration.
    pub config: WorkspaceConfig,
    /// Resolved `polyglot.toml` paths for each member sub-project (guaranteed non-nested).
    pub member_configs: Vec<PathBuf>,
}

/// Parsed top-level `polyglot.toml` manifest: either a single project or a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolyglotManifest {
    /// Single-project manifest.
    Project(PolyglotConfigDraft),
    /// Multi-project workspace manifest.
    Workspace(ResolvedWorkspace),
}

impl WorkspaceConfig {
    /// Parses a workspace `polyglot.toml` string and validates basic schema invariants.
    pub fn from_toml_str(content: &str, source_path: &Path) -> Result<Self, PolyglotError> {
        let raw_table: toml::Table =
            toml::from_str(content).map_err(|source| PolyglotError::ConfigParse {
                path: source_path.to_path_buf(),
                source,
            })?;
        if raw_table.contains_key("workspace") && raw_table.contains_key("project") {
            return Err(PolyglotError::InvalidConfig(
                "polyglot.toml cannot define both [workspace] and [project]".to_string(),
            ));
        }

        let config: Self =
            toml::from_str(content).map_err(|source| PolyglotError::ConfigParse {
                path: source_path.to_path_buf(),
                source,
            })?;
        config.validate()?;
        Ok(config)
    }

    /// Serializes this workspace configuration as formatted TOML.
    pub fn to_toml_string(&self) -> Result<String, PolyglotError> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Validates workspace version and member path declarations.
    pub fn validate(&self) -> Result<(), PolyglotError> {
        if self.version != 1 {
            return Err(PolyglotError::InvalidConfig(format!(
                "unsupported config version {}, expected 1",
                self.version
            )));
        }
        if self.workspace.members.is_empty() {
            return Err(PolyglotError::InvalidConfig(
                "workspace.members cannot be empty".to_string(),
            ));
        }
        for member in &self.workspace.members {
            if member.as_os_str().is_empty() || member.to_str().is_some_and(|s| s.trim().is_empty())
            {
                return Err(PolyglotError::InvalidConfig(
                    "workspace.members cannot contain empty paths".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Loads a workspace `polyglot.toml` from disk and resolves all member sub-projects,
    /// rejecting missing members, duplicates, self-inclusion, and nested workspaces.
    pub fn load_and_resolve(input_path: &Path) -> Result<ResolvedWorkspace, PolyglotError> {
        let (root_dir, config_path) = resolve_config_path(input_path);
        let content =
            std::fs::read_to_string(&config_path).map_err(|source| PolyglotError::Io {
                path: config_path.clone(),
                source,
            })?;
        let config = Self::from_toml_str(&content, &config_path)?;
        resolve_workspace_members(root_dir, config_path, config)
    }
}

impl PolyglotManifest {
    /// Loads a directory or `polyglot.toml` path as either a single project or a workspace.
    ///
    /// Rejects manifests that define both `[workspace]` and `[project]`, as well as nested
    /// workspaces.
    pub fn load(input_path: &Path) -> Result<Self, PolyglotError> {
        let (root_dir, config_path) = resolve_config_path(input_path);
        let content =
            std::fs::read_to_string(&config_path).map_err(|source| PolyglotError::Io {
                path: config_path.clone(),
                source,
            })?;
        let raw_table: toml::Table =
            toml::from_str(&content).map_err(|source| PolyglotError::ConfigParse {
                path: config_path.clone(),
                source,
            })?;

        let has_workspace = raw_table.contains_key("workspace");
        let has_project = raw_table.contains_key("project");

        if has_workspace && has_project {
            return Err(PolyglotError::InvalidConfig(
                "polyglot.toml cannot define both [workspace] and [project]".to_string(),
            ));
        }

        if has_workspace {
            let ws_cfg = WorkspaceConfig::from_toml_str(&content, &config_path)?;
            let resolved = resolve_workspace_members(root_dir, config_path, ws_cfg)?;
            Ok(Self::Workspace(resolved))
        } else {
            let draft = PolyglotConfigDraft::from_toml_str(&content, &config_path)?;
            Ok(Self::Project(draft))
        }
    }
}

fn resolve_workspace_members(
    root_dir: PathBuf,
    config_path: PathBuf,
    config: WorkspaceConfig,
) -> Result<ResolvedWorkspace, PolyglotError> {
    let ws_canon = config_path
        .canonicalize()
        .unwrap_or_else(|_| config_path.clone());
    let mut seen = HashSet::new();
    let mut member_configs = Vec::with_capacity(config.workspace.members.len());

    for member in &config.workspace.members {
        let joined = if member.is_absolute() {
            member.clone()
        } else {
            root_dir.join(member)
        };
        let (_, member_cfg) = resolve_config_path(&joined);
        if !member_cfg.is_file() {
            return Err(PolyglotError::InvalidConfig(format!(
                "workspace member '{}' does not contain a polyglot.toml (expected '{}')",
                member.display(),
                member_cfg.display()
            )));
        }
        let member_canon = member_cfg
            .canonicalize()
            .unwrap_or_else(|_| member_cfg.clone());
        if member_canon == ws_canon {
            return Err(PolyglotError::InvalidConfig(format!(
                "workspace member '{}' cannot reference the workspace itself",
                member.display()
            )));
        }
        if !seen.insert(member_canon.clone()) {
            return Err(PolyglotError::InvalidConfig(format!(
                "duplicate workspace member '{}'",
                member.display()
            )));
        }

        let member_content =
            std::fs::read_to_string(&member_cfg).map_err(|source| PolyglotError::Io {
                path: member_cfg.clone(),
                source,
            })?;
        let member_table: toml::Table =
            toml::from_str(&member_content).map_err(|source| PolyglotError::ConfigParse {
                path: member_cfg.clone(),
                source,
            })?;
        if member_table.contains_key("workspace") {
            return Err(PolyglotError::InvalidConfig(format!(
                "nested workspaces are not allowed: '{}' defines [workspace]",
                member_cfg.display()
            )));
        }

        member_configs.push(member_cfg);
    }

    let name = config
        .workspace
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            root_dir
                .canonicalize()
                .ok()
                .as_deref()
                .unwrap_or(root_dir.as_path())
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "Workspace".to_string());

    Ok(ResolvedWorkspace {
        name,
        root_dir,
        config_path,
        config,
        member_configs,
    })
}

/// Resolves a workspace root directory and `polyglot.toml` path from an input path.
pub fn resolve_config_path(input: &Path) -> (PathBuf, PathBuf) {
    if input.is_dir() {
        (input.to_path_buf(), input.join("polyglot.toml"))
    } else {
        let root = input
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        (root, input.to_path_buf())
    }
}
