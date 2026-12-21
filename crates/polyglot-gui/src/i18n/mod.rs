#[allow(dead_code)]
pub mod keys {
    include!(concat!(env!("OUT_DIR"), "/i18n/keys_items.rs"));
}

use polyglot_lib::{FluentLocalizer, MessageArg, SourceFormat, TargetFormat};
use std::sync::OnceLock;

/// Generated English Fluent bundle embedded at build time.
#[doc(hidden)]
pub const EN_FTL: &str = include_str!(concat!(env!("OUT_DIR"), "/i18n/fluent/en.ftl"));

/// Generated Rust i18n key constants file embedded at build time.
#[doc(hidden)]
pub const GENERATED_KEYS_RS: &str = include_str!(concat!(env!("OUT_DIR"), "/i18n/keys.rs"));

/// Compiled localized Markdown prompt documents embedded at build time.
pub mod prompts {
    pub const SYSTEM_DEFAULT: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/system-default.md"
    ));
    pub const QUICK_PROMPTS: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/quick-prompts.md"
    ));
    pub const SYSTEM_NO_PROJECT: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/system-no-project.md"
    ));
    pub const SYSTEM_PROJECT: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/system-project.md"
    ));
    pub const SYSTEM_WORKSPACE: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/system-workspace.md"
    ));
    pub const GUIDE_MF2: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/guide-mf2.md"
    ));
    pub const GUIDE_FLUENT: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/guide-fluent.md"
    ));
    pub const GLOSSARY_INVARIANTS: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/glossary-invariants.md"
    ));
    pub const AUTO_TRANSLATE_PROJECT: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/auto-translate-project.md"
    ));
    pub const AUTO_TRANSLATE_WORKSPACE: &str = include_str!(concat!(
        env!("OUT_DIR"),
        "/i18n/prompts/en/prompts/auto-translate-workspace.md"
    ));
}

static LOCALIZER: OnceLock<FluentLocalizer> = OnceLock::new();

pub fn localizer() -> &'static FluentLocalizer {
    LOCALIZER.get_or_init(|| {
        FluentLocalizer::from_ftl("en", EN_FTL)
            .unwrap_or_else(|err| panic!("generated Fluent bundle en.ftl must be valid: {err}"))
    })
}

/// Resolves a localized UI string from the generated Fluent bundle.
pub fn t(id: &str) -> String {
    localizer().text(id)
}

/// Resolves a localized UI string with named Fluent arguments.
pub fn tf(id: &str, args: &[(&str, MessageArg)]) -> String {
    localizer().format(id, args)
}

/// Returns the localized display name for a [`TargetFormat`].
pub fn target_format_label(format: TargetFormat) -> String {
    let key = match format {
        TargetFormat::Fluent => keys::TARGET_FORMAT_FLUENT,
        TargetFormat::RustKeys => keys::TARGET_FORMAT_RUST_KEYS,
        TargetFormat::AppleXcstrings => keys::TARGET_FORMAT_APPLE_XCSTRINGS,
        TargetFormat::AppleStrings => keys::TARGET_FORMAT_APPLE_STRINGS,
        TargetFormat::AppleXcloc => keys::TARGET_FORMAT_APPLE_XCLOC,
        TargetFormat::ApplePlist => keys::TARGET_FORMAT_APPLE_PLIST,
        TargetFormat::AndroidXml => keys::TARGET_FORMAT_ANDROID_XML,
        TargetFormat::FlutterArb => keys::TARGET_FORMAT_FLUTTER_ARB,
        TargetFormat::Csv => keys::TARGET_FORMAT_CSV,
        TargetFormat::Tsv => keys::TARGET_FORMAT_TSV,
        TargetFormat::IcuV1 => keys::TARGET_FORMAT_ICU_V1,
        TargetFormat::IcuV2 => keys::TARGET_FORMAT_ICU_V2,
        TargetFormat::I18next => keys::TARGET_FORMAT_I18NEXT,
        TargetFormat::NextIntl => keys::TARGET_FORMAT_NEXT_INTL,
        TargetFormat::GettextPo => keys::TARGET_FORMAT_GETTEXT_PO,
        TargetFormat::GettextPot => keys::TARGET_FORMAT_GETTEXT_POT,
        TargetFormat::XliffV1 => keys::TARGET_FORMAT_XLIFF_V1,
        TargetFormat::XliffV2 => keys::TARGET_FORMAT_XLIFF_V2,
        TargetFormat::XliffV21 => keys::TARGET_FORMAT_XLIFF_V21,
        TargetFormat::XliffV22 => keys::TARGET_FORMAT_XLIFF_V22,
        TargetFormat::QtTsId => keys::TARGET_FORMAT_QT_TS_ID,
        TargetFormat::QtTsContext => keys::TARGET_FORMAT_QT_TS_CONTEXT,
        TargetFormat::WindowsResjson => keys::TARGET_FORMAT_WINDOWS_RESJSON,
        TargetFormat::WindowsRc => keys::TARGET_FORMAT_WINDOWS_RC,
        TargetFormat::WixWxl => keys::TARGET_FORMAT_WIX_WXL,
        TargetFormat::WpfXaml => keys::TARGET_FORMAT_WPF_XAML,
        TargetFormat::DotnetResx => keys::TARGET_FORMAT_DOTNET_RESX,
        TargetFormat::WindowsResw => keys::TARGET_FORMAT_WINDOWS_RESW,
        TargetFormat::MozillaDtd => keys::TARGET_FORMAT_MOZILLA_DTD,
        TargetFormat::GoI18nJson => keys::TARGET_FORMAT_GO_I18N_JSON,
        TargetFormat::GoI18nToml => keys::TARGET_FORMAT_GO_I18N_TOML,
        TargetFormat::ComposeResources => keys::TARGET_FORMAT_COMPOSE_RESOURCES,
        TargetFormat::VueI18nJson => keys::TARGET_FORMAT_VUE_I18N_JSON,
        TargetFormat::VueI18nYaml => keys::TARGET_FORMAT_VUE_I18N_YAML,
        TargetFormat::JavaProperties => keys::TARGET_FORMAT_JAVA_PROPERTIES,
        TargetFormat::Yaml => keys::TARGET_FORMAT_YAML,
        TargetFormat::RubyI18n => keys::TARGET_FORMAT_RUBY_I18N,
        TargetFormat::PhpArray => keys::TARGET_FORMAT_PHP_ARRAY,
        TargetFormat::LaravelJson => keys::TARGET_FORMAT_LARAVEL_JSON,
        TargetFormat::Toml => keys::TARGET_FORMAT_TOML,
        TargetFormat::ChromeJson => keys::TARGET_FORMAT_CHROME_JSON,
        TargetFormat::ReactIntlJson => keys::TARGET_FORMAT_REACT_INTL_JSON,
        TargetFormat::AngularTranslateJson => keys::TARGET_FORMAT_ANGULAR_TRANSLATE_JSON,
        TargetFormat::NetteNeon => keys::TARGET_FORMAT_NETTE_NEON,
        TargetFormat::Documents => keys::TARGET_FORMAT_DOCUMENTS,
    };
    t(key)
}

/// Returns the localized display name for a [`SourceFormat`].
pub fn source_format_label(format: SourceFormat) -> String {
    let key = match format {
        SourceFormat::IcuV2 => keys::SOURCE_FORMAT_ICU_V2,
        SourceFormat::Fluent => keys::SOURCE_FORMAT_FLUENT,
    };
    t(key)
}
