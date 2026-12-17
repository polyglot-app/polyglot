pub mod android;
pub mod apple;
pub mod common;
pub mod compose;
pub mod fluent;
pub mod flutter;
pub mod gettext;
pub mod go_i18n;
pub mod i18next;
pub mod icu;
pub mod java_properties;
pub mod laravel_json;
pub mod mf2_source;
pub mod mozilla_dtd;
pub mod next_intl;
pub mod php;
pub mod qt_ts;
pub mod resjson;
pub mod resx;
pub mod tabular;
pub mod vue_i18n;
pub mod web_formats;
pub mod windows_rc;
pub mod wix;
pub mod xaml;
pub mod xcloc;
pub mod xliff;
pub mod yaml;

use crate::config::{TargetConfig, TargetFormat};
use crate::emitters::common::TargetCompileResult;
use crate::error::PolyglotError;
use crate::ir::ProjectCatalog;

/// Dispatches compilation for a single [`TargetConfig`].
pub fn compile_target(
    catalog: &ProjectCatalog,
    target: &TargetConfig,
) -> Result<TargetCompileResult, PolyglotError> {
    match target.format {
        TargetFormat::Fluent => Ok(fluent::emit_fluent(catalog, target)),
        TargetFormat::RustKeys => Ok(fluent::emit_rust_keys(catalog, target)),
        TargetFormat::AppleXcstrings => apple::emit_apple_xcstrings(catalog, target),
        TargetFormat::AppleStrings => apple::emit_apple_strings(catalog, target),
        TargetFormat::AppleXcloc => xcloc::emit_apple_xcloc(catalog, target),
        TargetFormat::ApplePlist => apple::emit_apple_plist(catalog, target),
        TargetFormat::AndroidXml => android::emit_android_xml(catalog, target),
        TargetFormat::FlutterArb => flutter::emit_flutter_arb(catalog, target),
        TargetFormat::Csv => tabular::emit_tabular(catalog, target, b','),
        TargetFormat::Tsv => tabular::emit_tabular(catalog, target, b'\t'),
        TargetFormat::IcuV1 => icu::emit_icu_v1(catalog, target),
        TargetFormat::IcuV2 => icu::emit_icu_v2(catalog, target),
        TargetFormat::I18next => i18next::emit_i18next(catalog, target),
        TargetFormat::NextIntl => next_intl::emit_next_intl(catalog, target),
        TargetFormat::GettextPo => gettext::emit_gettext_po(catalog, target),
        TargetFormat::GettextPot => gettext::emit_gettext_pot(catalog, target),
        TargetFormat::XliffV1 => xliff::emit_xliff_v1(catalog, target),
        TargetFormat::XliffV2 => xliff::emit_xliff_v2(catalog, target),
        TargetFormat::XliffV21 => xliff::emit_xliff_v21(catalog, target),
        TargetFormat::XliffV22 => xliff::emit_xliff_v22(catalog, target),
        TargetFormat::QtTsId => qt_ts::emit_qt_ts_id(catalog, target),
        TargetFormat::QtTsContext => qt_ts::emit_qt_ts_context(catalog, target),
        TargetFormat::WindowsResjson => resjson::emit_windows_resjson(catalog, target),
        TargetFormat::WindowsRc => Ok(windows_rc::emit_windows_rc(catalog, target)),
        TargetFormat::WixWxl => wix::emit_wix_wxl(catalog, target),
        TargetFormat::WpfXaml => xaml::emit_wpf_xaml(catalog, target),
        TargetFormat::DotnetResx => resx::emit_dotnet_resx(catalog, target),
        TargetFormat::WindowsResw => resx::emit_windows_resw(catalog, target),
        TargetFormat::MozillaDtd => Ok(mozilla_dtd::emit_mozilla_dtd(catalog, target)),
        TargetFormat::GoI18nJson => go_i18n::emit_go_i18n_json(catalog, target),
        TargetFormat::GoI18nToml => go_i18n::emit_go_i18n_toml(catalog, target),
        TargetFormat::ComposeResources => compose::emit_compose_resources(catalog, target),
        TargetFormat::VueI18nJson => vue_i18n::emit_vue_i18n_json(catalog, target),
        TargetFormat::VueI18nYaml => Ok(vue_i18n::emit_vue_i18n_yaml(catalog, target)),
        TargetFormat::JavaProperties => Ok(java_properties::emit_java_properties(catalog, target)),
        TargetFormat::Yaml => Ok(yaml::emit_yaml(catalog, target)),
        TargetFormat::RubyI18n => Ok(yaml::emit_ruby_i18n(catalog, target)),
        TargetFormat::PhpArray => Ok(php::emit_php_array(catalog, target)),
        TargetFormat::LaravelJson => laravel_json::emit_laravel_json(catalog, target),
        TargetFormat::Toml => Ok(web_formats::emit_toml(catalog, target)),
        TargetFormat::ChromeJson => web_formats::emit_chrome_json(catalog, target),
        TargetFormat::ReactIntlJson => web_formats::emit_react_intl_json(catalog, target),
        TargetFormat::AngularTranslateJson => {
            web_formats::emit_angular_translate_json(catalog, target)
        }
        TargetFormat::NetteNeon => Ok(web_formats::emit_nette_neon(catalog, target)),
    }
}
