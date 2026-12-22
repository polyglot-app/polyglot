//! Tests for `UserProfileSettings` defaults and persistence in `GuiSettings`.

use polyglot_gui::settings::{GuiSettings, UserProfileSettings};
use polyglot_lib::{detect_os_display_name, detect_os_locale};

#[test]
fn user_profile_defaults_to_os_username_and_os_locale() {
    let profile = UserProfileSettings::default();
    assert_eq!(profile.username, detect_os_display_name());
    assert_eq!(profile.email, None);
    if let Some(os_loc) = detect_os_locale() {
        assert_eq!(profile.languages, vec![os_loc.to_string()]);
    }
}

#[test]
fn gui_settings_round_trips_user_profile_including_optional_email() {
    let settings = GuiSettings {
        profile: UserProfileSettings {
            username: "Translator One".to_string(),
            email: Some("translator@example.com".to_string()),
            languages: vec!["en-US".to_string(), "fr".to_string(), "id".to_string()],
        },
        ..GuiSettings::default()
    };

    let path = std::env::temp_dir().join(format!(
        "polyglot-profile-settings-{}.json",
        std::process::id()
    ));
    assert!(settings.save_to(&path).is_ok());
    let reloaded = GuiSettings::load_from(&path);
    let _ = std::fs::remove_file(&path);

    assert_eq!(reloaded.profile, settings.profile);
}
