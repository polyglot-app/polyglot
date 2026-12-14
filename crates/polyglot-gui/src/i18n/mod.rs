pub mod keys;

use polyglot_core::{FluentLocalizer, MessageArg, SourceFormat, TargetFormat};
use std::sync::OnceLock;

const EN_FTL: &str = include_str!("fluent/en.ftl");

static LOCALIZER: OnceLock<FluentLocalizer> = OnceLock::new();

pub fn localizer() -> &'static FluentLocalizer {
    LOCALIZER.get_or_init(|| {
        FluentLocalizer::from_ftl("en", EN_FTL)
            .expect("generated Fluent bundle src/i18n/fluent/en.ftl must be valid")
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
        TargetFormat::AndroidXml => keys::TARGET_FORMAT_ANDROID_XML,
        TargetFormat::FlutterArb => keys::TARGET_FORMAT_FLUTTER_ARB,
        TargetFormat::Csv => keys::TARGET_FORMAT_CSV,
        TargetFormat::Tsv => keys::TARGET_FORMAT_TSV,
        TargetFormat::IcuV1 => keys::TARGET_FORMAT_ICU_V1,
        TargetFormat::IcuV2 => keys::TARGET_FORMAT_ICU_V2,
        TargetFormat::GettextPo => keys::TARGET_FORMAT_GETTEXT_PO,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn generated_fluent_matches_mf2_source_and_resolves_plurals() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let config_path = manifest_dir.join("polyglot.toml");
        let (_, _, report) = polyglot_core::compile_project(&config_path, None)
            .expect("polyglot-gui polyglot.toml must compile cleanly");
        assert_eq!(report.error_count(), 0);
        assert_eq!(report.warning_count(), 0);

        let fluent_target = report
            .targets
            .iter()
            .find(|t| t.format == TargetFormat::Fluent)
            .expect("fluent target configured");
        let generated_en = &fluent_target.files[0].content;
        assert_eq!(
            generated_en, EN_FTL,
            "src/i18n/fluent/en.ftl is out of sync with locales/en/ui.mf2; run `just build-gui-i18n`"
        );

        let keys_target = report
            .targets
            .iter()
            .find(|t| t.format == TargetFormat::RustKeys)
            .expect("rust_keys target configured");
        let checked_in_keys = std::fs::read_to_string(manifest_dir.join("src/i18n/keys.rs"))
            .expect("src/i18n/keys.rs exists");
        assert_eq!(
            keys_target.files[0].content, checked_in_keys,
            "src/i18n/keys.rs is out of sync with locales/en/ui.mf2; run `just build-gui-i18n`"
        );

        // Spot-check plain strings, interpolations, and plural rules.
        assert_eq!(localizer().try_text(keys::MENU_APP_NAME).unwrap(), "Polyglot");
        assert_eq!(
            localizer()
                .try_format(keys::STATUS_WARNINGS, &[("count", 1usize.into())])
                .unwrap(),
            "1 warning"
        );
        assert_eq!(
            localizer()
                .try_format(keys::STATUS_WARNINGS, &[("count", 3usize.into())])
                .unwrap(),
            "3 warnings"
        );
        assert_eq!(
            localizer()
                .try_format(keys::DIAGNOSTICS_ERROR_COUNT, &[("count", 0usize.into())])
                .unwrap(),
            "0 errors"
        );
        assert_eq!(
            localizer()
                .try_format(keys::DIAGNOSTICS_ERROR_COUNT, &[("count", 1usize.into())])
                .unwrap(),
            "1 error"
        );
    }
}
