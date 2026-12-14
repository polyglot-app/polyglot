use crate::error::PolyglotError;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use unic_langid::LanguageIdentifier;

/// Root configuration loaded from `polyglot.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PolyglotConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    pub project: ProjectConfig,
    #[serde(default)]
    pub targets: Vec<TargetConfig>,
}

/// Source localization format parsed by Polyglot.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SourceFormat {
    #[default]
    IcuV2,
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
    pub name: String,
    #[serde(default)]
    pub source_format: SourceFormat,
    pub source_locale: String,
    #[serde(default)]
    pub locales: Vec<String>,
    #[serde(default = "default_source_dir")]
    pub source_dir: PathBuf,
    #[serde(default)]
    pub include: Vec<String>,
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
}

/// Output target definition in `polyglot.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TargetConfig {
    pub id: String,
    pub format: TargetFormat,
    pub output: PathBuf,
    #[serde(default)]
    pub plural_style: AndroidPluralStyle,
    #[serde(default = "default_true")]
    pub include_comments: bool,
}

/// Supported target output formats.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum TargetFormat {
    Fluent,
    RustKeys,
    AppleXcstrings,
    AppleStrings,
    AndroidXml,
    FlutterArb,
    Csv,
    Tsv,
    IcuV1,
    IcuV2,
    GettextPo,
}

impl TargetFormat {
    /// Human-readable display label for CLI/GUI output.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fluent => "Fluent (.ftl)",
            Self::RustKeys => "Rust Keys (.rs)",
            Self::AppleXcstrings => "Apple String Catalog (.xcstrings)",
            Self::AppleStrings => "Apple Strings (.strings/.stringsdict)",
            Self::AndroidXml => "Android XML (strings.xml)",
            Self::FlutterArb => "Flutter ARB (.arb)",
            Self::Csv => "CSV (.csv)",
            Self::Tsv => "TSV (.tsv)",
            Self::IcuV1 => "ICU MessageFormat v1",
            Self::IcuV2 => "ICU MessageFormat v2",
            Self::GettextPo => "GNU gettext (.po)",
        }
    }

    /// Whether the target natively supports all Fluent semantics without flattening.
    pub fn is_native_fluent(self) -> bool {
        matches!(self, Self::Fluent)
    }

    /// Whether the target preserves ICU MessageFormat v2 constructs (multi-selectors, markup) natively.
    pub fn is_native_mf2(self) -> bool {
        matches!(self, Self::IcuV2)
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
        let mut config: Self = toml::from_str(content).map_err(|source| PolyglotError::ConfigParse {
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
        let content = tokio::fs::read_to_string(path)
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
            self.project.locales.push(self.project.source_locale.clone());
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

/// Parses a BCP-47 locale string into a `LanguageIdentifier`.
pub fn parse_langid(raw: &str) -> Result<LanguageIdentifier, PolyglotError> {
    raw.parse::<LanguageIdentifier>()
        .map_err(|err| PolyglotError::InvalidLocale(raw.to_string(), err.to_string()))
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
