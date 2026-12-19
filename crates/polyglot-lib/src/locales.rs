//! Registry-backed BCP 47 locale validation, canonicalization, and supported locale catalog.

use crate::config::parse_langid;
use crate::error::PolyglotError;
use fy_bcp47::Bcp47Tag;
use serde::Serialize;

/// Metadata for a curated, canonical BCP 47 locale supported by Polyglot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SupportedLocale {
    /// Canonical IANA BCP 47 language tag (e.g. `"en-US"`, `"fr-CA"`, `"zh-Hans"`, `"es-419"`).
    pub tag: &'static str,
    /// English display name (e.g. `"French (Canada)"`).
    pub english_name: &'static str,
    /// Native display name (e.g. `"Français (Canada)"`).
    pub native_name: &'static str,
    /// Whether the locale primarily uses a right-to-left script.
    pub rtl: bool,
}

const fn locale(
    tag: &'static str,
    english_name: &'static str,
    native_name: &'static str,
    rtl: bool,
) -> SupportedLocale {
    SupportedLocale {
        tag,
        english_name,
        native_name,
        rtl,
    }
}

/// Curated hard-coded catalog of standard BCP 47 locales covering primary world languages,
/// widely used regional variants, and script variants.
///
/// Every entry is verified in unit tests against the IANA Language Subtag Registry via
/// [`fy_bcp47::Bcp47Tag::parse`] and [`crate::config::parse_langid`].
pub const SUPPORTED_LOCALES: &[SupportedLocale] = &[
    // Afrikaans & African languages
    locale("af", "Afrikaans", "Afrikaans", false),
    locale("am", "Amharic", "አማርኛ", false),
    locale("ha", "Hausa", "Hausa", false),
    locale("ig", "Igbo", "Asụsụ Igbo", false),
    locale("rw", "Kinyarwanda", "Kinyarwanda", false),
    locale("so", "Somali", "Soomaali", false),
    locale("sw", "Swahili", "Kiswahili", false),
    locale("xh", "Xhosa", "isiXhosa", false),
    locale("yo", "Yoruba", "Èdè Yorùbá", false),
    locale("zu", "Zulu", "isiZulu", false),
    // Arabic
    locale("ar", "Arabic", "العربية", true),
    locale(
        "ar-AE",
        "Arabic (United Arab Emirates)",
        "العربية (الإمارات)",
        true,
    ),
    locale("ar-EG", "Arabic (Egypt)", "العربية (مصر)", true),
    locale("ar-MA", "Arabic (Morocco)", "العربية (المغرب)", true),
    locale("ar-SA", "Arabic (Saudi Arabia)", "العربية (السعودية)", true),
    // European & Caucasian
    locale("az", "Azerbaijani", "Azərbaycan", false),
    locale("be", "Belarusian", "Беларуская", false),
    locale("bg", "Bulgarian", "Български", false),
    locale("bs", "Bosnian", "Bosanski", false),
    locale("ca", "Catalan", "Català", false),
    locale("cs", "Czech", "Čeština", false),
    locale("cy", "Welsh", "Cymraeg", false),
    locale("da", "Danish", "Dansk", false),
    locale("de", "German", "Deutsch", false),
    locale("de-AT", "German (Austria)", "Deutsch (Österreich)", false),
    locale("de-CH", "German (Switzerland)", "Deutsch (Schweiz)", false),
    locale("de-DE", "German (Germany)", "Deutsch (Deutschland)", false),
    locale("el", "Greek", "Ελληνικά", false),
    // English
    locale("en", "English", "English", false),
    locale("en-AU", "English (Australia)", "English (Australia)", false),
    locale("en-CA", "English (Canada)", "English (Canada)", false),
    locale(
        "en-GB",
        "English (United Kingdom)",
        "English (United Kingdom)",
        false,
    ),
    locale("en-IE", "English (Ireland)", "English (Ireland)", false),
    locale("en-IN", "English (India)", "English (India)", false),
    locale(
        "en-NZ",
        "English (New Zealand)",
        "English (New Zealand)",
        false,
    ),
    locale("en-SG", "English (Singapore)", "English (Singapore)", false),
    locale(
        "en-US",
        "English (United States)",
        "English (United States)",
        false,
    ),
    locale(
        "en-ZA",
        "English (South Africa)",
        "English (South Africa)",
        false,
    ),
    // Spanish
    locale("es", "Spanish", "Español", false),
    locale(
        "es-419",
        "Spanish (Latin America)",
        "Español (Latinoamérica)",
        false,
    ),
    locale("es-AR", "Spanish (Argentina)", "Español (Argentina)", false),
    locale("es-CL", "Spanish (Chile)", "Español (Chile)", false),
    locale("es-CO", "Spanish (Colombia)", "Español (Colombia)", false),
    locale("es-ES", "Spanish (Spain)", "Español (España)", false),
    locale("es-MX", "Spanish (Mexico)", "Español (México)", false),
    locale(
        "es-US",
        "Spanish (United States)",
        "Español (Estados Unidos)",
        false,
    ),
    // More European
    locale("et", "Estonian", "Eesti", false),
    locale("eu", "Basque", "Euskara", false),
    locale("fa", "Persian", "فارسی", true),
    locale("fi", "Finnish", "Suomi", false),
    // French
    locale("fr", "French", "Français", false),
    locale("fr-BE", "French (Belgium)", "Français (Belgique)", false),
    locale("fr-CA", "French (Canada)", "Français (Canada)", false),
    locale("fr-CH", "French (Switzerland)", "Français (Suisse)", false),
    locale("fr-FR", "French (France)", "Français (France)", false),
    // Celtic, Iberian, Hebrew, South Asian
    locale("ga", "Irish", "Gaeilge", false),
    locale("gd", "Scottish Gaelic", "Gàidhlig", false),
    locale("gl", "Galician", "Galego", false),
    locale("gu", "Gujarati", "ગુજરાતી", false),
    locale("he", "Hebrew", "עברית", true),
    locale("hi", "Hindi", "हिन्दी", false),
    locale("hr", "Croatian", "Hrvatski", false),
    locale("hu", "Hungarian", "Magyar", false),
    locale("hy", "Armenian", "Հայերեն", false),
    // Southeast Asian & Central Asian
    locale("id", "Indonesian", "Bahasa Indonesia", false),
    locale("is", "Icelandic", "Íslenska", false),
    locale("it", "Italian", "Italiano", false),
    locale(
        "it-CH",
        "Italian (Switzerland)",
        "Italiano (Svizzera)",
        false,
    ),
    locale("it-IT", "Italian (Italy)", "Italiano (Italia)", false),
    locale("ja", "Japanese", "日本語", false),
    locale("jv", "Javanese", "Basa Jawa", false),
    locale("ka", "Georgian", "ქართული", false),
    locale("kk", "Kazakh", "Қазақ тілі", false),
    locale("km", "Khmer", "ខ្មែរ", false),
    locale("kn", "Kannada", "ಕನ್ನಡ", false),
    locale("ko", "Korean", "한국어", false),
    locale("ky", "Kyrgyz", "Кыргызча", false),
    locale("lo", "Lao", "ລາວ", false),
    locale("lt", "Lithuanian", "Lietuvių", false),
    locale("lv", "Latvian", "Latviešu", false),
    locale("mk", "Macedonian", "Македонски", false),
    locale("ml", "Malayalam", "മലയാളം", false),
    locale("mn", "Mongolian", "Монгол", false),
    locale("mr", "Marathi", "मराठी", false),
    locale("ms", "Malay", "Bahasa Melayu", false),
    locale("mt", "Maltese", "Malti", false),
    locale("my", "Burmese", "မြန်မာ", false),
    // Nordic, Dutch, Nepali
    locale("nb", "Norwegian Bokmål", "Norsk bokmål", false),
    locale("ne", "Nepali", "नेपाली", false),
    locale("nl", "Dutch", "Nederlands", false),
    locale("nl-BE", "Dutch (Belgium)", "Nederlands (België)", false),
    locale(
        "nl-NL",
        "Dutch (Netherlands)",
        "Nederlands (Nederland)",
        false,
    ),
    locale("nn", "Norwegian Nynorsk", "Norsk nynorsk", false),
    // South Asian, Polish, Portuguese
    locale("or", "Odia", "ଓଡ଼ିଆ", false),
    locale("pa", "Punjabi", "ਪੰਜਾਬੀ", false),
    locale("pl", "Polish", "Polski", false),
    locale("ps", "Pashto", "پښتو", true),
    locale("pt", "Portuguese", "Português", false),
    locale("pt-BR", "Portuguese (Brazil)", "Português (Brasil)", false),
    locale(
        "pt-PT",
        "Portuguese (Portugal)",
        "Português (Portugal)",
        false,
    ),
    // Eastern European & Turkic
    locale("ro", "Romanian", "Română", false),
    locale("ru", "Russian", "Русский", false),
    locale("si", "Sinhala", "සිංහල", false),
    locale("sk", "Slovak", "Slovenčina", false),
    locale("sl", "Slovenian", "Slovenščina", false),
    locale("sq", "Albanian", "Shqip", false),
    locale("sr", "Serbian", "Српски", false),
    locale("sr-Cyrl", "Serbian (Cyrillic)", "Српски (ћирилица)", false),
    locale("sr-Latn", "Serbian (Latin)", "Srpski (latinica)", false),
    locale("sv", "Swedish", "Svenska", false),
    // South & Southeast Asian, Filipino, Turkish
    locale("ta", "Tamil", "தமிழ்", false),
    locale("te", "Telugu", "తెలుగు", false),
    locale("tg", "Tajik", "Тоҷикӣ", false),
    locale("th", "Thai", "ไทย", false),
    locale("fil", "Filipino", "Filipino", false),
    locale("tl", "Tagalog", "Tagalog", false),
    locale("tr", "Turkish", "Türkçe", false),
    locale("uk", "Ukrainian", "Українська", false),
    locale("ur", "Urdu", "اردو", true),
    locale("uz", "Uzbek", "Oʻzbek", false),
    locale("vi", "Vietnamese", "Tiếng Việt", false),
    // Chinese
    locale("zh", "Chinese", "中文", false),
    locale("zh-Hans", "Chinese (Simplified)", "简体中文", false),
    locale("zh-Hant", "Chinese (Traditional)", "繁體中文", false),
    locale("zh-CN", "Chinese (China)", "中文（中国）", false),
    locale("zh-HK", "Chinese (Hong Kong)", "中文（香港）", false),
    locale("zh-SG", "Chinese (Singapore)", "中文（新加坡）", false),
    locale("zh-TW", "Chinese (Taiwan)", "中文（台灣）", false),
];

/// Parses and canonicalizes a BCP 47 locale tag against the IANA Language Subtag Registry
/// via [`fy_bcp47::Bcp47Tag::parse`].
///
/// Rejects unregistered subtags, pure private-use (`x-...`) tags, and historical grandfathered
/// tags without a preferred replacement, and verifies compatibility with [`parse_langid`].
pub fn parse_and_canonicalize_bcp47(raw: &str) -> Result<String, PolyglotError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PolyglotError::InvalidLocale(
            raw.to_string(),
            "locale tag cannot be empty".to_string(),
        ));
    }
    let parsed = Bcp47Tag::parse(trimmed).map_err(|err| {
        PolyglotError::InvalidLocale(
            raw.to_string(),
            format!("{err} (must be a valid IANA BCP 47 tag, e.g. 'fr', 'en-US', 'zh-Hans')"),
        )
    })?;
    let canonical = match parsed {
        Bcp47Tag::Normal(normal) => {
            if normal.language().is_private_language() {
                return Err(PolyglotError::InvalidLocale(
                    raw.to_string(),
                    "private-use primary language subtags are not supported".to_string(),
                ));
            }
            normal.to_string()
        }
        Bcp47Tag::PrivateUse(_) => {
            return Err(PolyglotError::InvalidLocale(
                raw.to_string(),
                "private-use BCP 47 tags (x-...) are not supported".to_string(),
            ));
        }
        Bcp47Tag::Grandfathered(_) => {
            return Err(PolyglotError::InvalidLocale(
                raw.to_string(),
                "legacy grandfathered BCP 47 tags without a replacement are not supported"
                    .to_string(),
            ));
        }
    };
    parse_langid(&canonical)?;
    Ok(canonical)
}

/// Looks up a locale in [`SUPPORTED_LOCALES`] by BCP 47 tag (case-insensitive and canonicalized).
pub fn find_supported_locale(tag: &str) -> Option<&'static SupportedLocale> {
    let needle = parse_and_canonicalize_bcp47(tag).unwrap_or_else(|_| tag.trim().to_string());
    SUPPORTED_LOCALES
        .iter()
        .find(|loc| loc.tag.eq_ignore_ascii_case(&needle))
}

/// Maps a raw OS locale string (such as `"en_US.UTF-8"`, `"en-GB"`, `"zh-Hans-CN"`, or `"es-PE"`)
/// to the best matching tag in [`SUPPORTED_LOCALES`], preferring the regional variant when available.
pub fn match_supported_locale(raw: &str) -> Option<&'static str> {
    let stripped = raw
        .trim()
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .trim()
        .replace('_', "-");
    if stripped.is_empty()
        || stripped.eq_ignore_ascii_case("c")
        || stripped.eq_ignore_ascii_case("posix")
    {
        return None;
    }

    // 1. Exact canonical match (preserves regional/script variants like `en-US`, `fr-CA`, `zh-CN`).
    if let Some(found) = find_supported_locale(&stripped) {
        return Some(found.tag);
    }

    // 2. Fallback ladder using parsed language / script / region subtags.
    let langid = parse_langid(&stripped).ok()?;
    let language = langid.language.as_str();

    // Prefer `language-region` (e.g. `zh-Hans-CN` -> `zh-CN`) when the regional tag is supported.
    if let Some(region) = langid.region {
        let lang_region = format!("{language}-{}", region.as_str());
        if let Some(found) = find_supported_locale(&lang_region) {
            return Some(found.tag);
        }
    }

    // Next try `language-script` (e.g. `zh-Hans-US` -> `zh-Hans`, `sr-Latn-RS` -> `sr-Latn`).
    if let Some(script) = langid.script {
        let lang_script = format!("{language}-{}", script.as_str());
        if let Some(found) = find_supported_locale(&lang_script) {
            return Some(found.tag);
        }
    }

    // Finally fall back to the base language tag (e.g. `es-PE` -> `es`, `en-JP` -> `en`).
    find_supported_locale(language).map(|entry| entry.tag)
}

/// Detects the host OS's current preferred locale and maps it to a canonical tag in
/// [`SUPPORTED_LOCALES`], preferring regional variants when supported and falling back to `"en"`.
pub fn detect_host_locale() -> &'static str {
    if let Some(primary) = sys_locale::get_locale()
        && let Some(matched) = match_supported_locale(&primary)
    {
        return matched;
    }
    for candidate in sys_locale::get_locales() {
        if let Some(matched) = match_supported_locale(&candidate) {
            return matched;
        }
    }
    "en"
}

/// Returns supported BCP 47 locales, optionally filtered by a case-insensitive substring match
/// against tag, English name, or native name.
pub fn search_supported_locales(query: Option<&str>) -> Vec<&'static SupportedLocale> {
    let Some(raw) = query.map(str::trim).filter(|q| !q.is_empty()) else {
        return SUPPORTED_LOCALES.iter().collect();
    };
    let needle = raw.to_lowercase();
    SUPPORTED_LOCALES
        .iter()
        .filter(|loc| {
            loc.tag.to_lowercase().contains(&needle)
                || loc.english_name.to_lowercase().contains(&needle)
                || loc.native_name.to_lowercase().contains(&needle)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn supported_locales_are_valid_unique_canonical_bcp47() {
        let mut seen = HashSet::new();
        for entry in SUPPORTED_LOCALES {
            assert!(
                seen.insert(entry.tag),
                "duplicate supported locale tag: {}",
                entry.tag
            );
            let parsed = Bcp47Tag::parse(entry.tag)
                .unwrap_or_else(|err| panic!("invalid BCP 47 tag '{}': {err}", entry.tag));
            let Bcp47Tag::Normal(normal) = parsed else {
                panic!(
                    "supported locale '{}' must be a Normal BCP 47 tag",
                    entry.tag
                );
            };
            assert_eq!(
                normal.to_string(),
                entry.tag,
                "supported locale '{}' is not in canonical BCP 47 form (expected '{}')",
                entry.tag,
                normal
            );
            let canonical = parse_and_canonicalize_bcp47(entry.tag)
                .unwrap_or_else(|err| panic!("failed canonicalizing '{}': {err}", entry.tag));
            assert_eq!(canonical, entry.tag);
            assert!(!entry.english_name.is_empty());
            assert!(!entry.native_name.is_empty());
        }
    }

    #[test]
    fn canonicalizes_and_validates_bcp47_tags() {
        assert_eq!(parse_and_canonicalize_bcp47("en-us").unwrap(), "en-US");
        assert_eq!(
            parse_and_canonicalize_bcp47("zh-hans-cn").unwrap(),
            "zh-Hans-CN"
        );
        assert_eq!(parse_and_canonicalize_bcp47("iw").unwrap(), "he");
        assert_eq!(parse_and_canonicalize_bcp47("  FR-ca ").unwrap(), "fr-CA");

        assert!(parse_and_canonicalize_bcp47("").is_err());
        assert!(parse_and_canonicalize_bcp47("xx-ZZ").is_err());
        assert!(parse_and_canonicalize_bcp47("en-999").is_err());
        assert!(parse_and_canonicalize_bcp47("x-private").is_err());
        assert!(parse_and_canonicalize_bcp47("qaa").is_err());
    }

    #[test]
    fn lookup_and_search_work() {
        let fr_ca = find_supported_locale("FR-CA").expect("fr-CA exists");
        assert_eq!(fr_ca.tag, "fr-CA");
        assert_eq!(fr_ca.english_name, "French (Canada)");

        let he = find_supported_locale("iw").expect("iw canonicalizes to he");
        assert_eq!(he.tag, "he");
        assert!(he.rtl);

        let all = search_supported_locales(None);
        assert_eq!(all.len(), SUPPORTED_LOCALES.len());

        let french = search_supported_locales(Some("french"));
        assert!(french.iter().any(|l| l.tag == "fr"));
        assert!(french.iter().any(|l| l.tag == "fr-CA"));

        let japanese = search_supported_locales(Some("日本語"));
        assert_eq!(japanese.len(), 1);
        assert_eq!(japanese[0].tag, "ja");
    }

    #[test]
    fn matches_host_os_locale_preferring_regional_variants() {
        assert_eq!(match_supported_locale("en-US"), Some("en-US"));
        assert_eq!(match_supported_locale("en_GB.UTF-8"), Some("en-GB"));
        assert_eq!(match_supported_locale("fr_CA@euro"), Some("fr-CA"));
        assert_eq!(match_supported_locale("zh-Hans-CN"), Some("zh-CN"));
        assert_eq!(match_supported_locale("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(match_supported_locale("zh-Hans-US"), Some("zh-Hans"));
        assert_eq!(match_supported_locale("sr-Latn-RS"), Some("sr-Latn"));
        assert_eq!(match_supported_locale("es-PE"), Some("es"));
        assert_eq!(match_supported_locale("en-JP"), Some("en"));
        assert_eq!(match_supported_locale("C"), None);
        assert_eq!(match_supported_locale("POSIX"), None);
        assert_eq!(match_supported_locale(""), None);

        let detected = detect_host_locale();
        assert!(
            find_supported_locale(detected).is_some(),
            "detected host locale '{detected}' must exist in SUPPORTED_LOCALES"
        );
    }
}
