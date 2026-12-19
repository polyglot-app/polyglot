//! Integration tests: preview_tests.

use polyglot_lib::{
    PolyglotConfig, ProjectConfig, SourceFormat, VariableKind, build_catalog_from_sources,
    build_message_preview,
};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn test_config(format: SourceFormat) -> PolyglotConfig {
    PolyglotConfig {
        version: 1,
        project: ProjectConfig {
            name: "preview-test".to_string(),
            source_format: format,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "fr".to_string(), "de".to_string()],
            source_dir: PathBuf::from("locales"),
            glossaries_dir: None,
            include: Vec::new(),
            strict: false,
        },
        targets: Vec::new(),
    }
}

#[test]
fn inspects_mf2_plural_and_text_variables_with_sensible_defaults() {
    let cfg = test_config(SourceFormat::IcuV2);
    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("en/ui.mf2"),
            r#"
greeting = Hello, {$user}!
warnings =
    .input {$count :number}
    .match $count
    one {{{$count :number} warning for {$project}}}
    *   {{{$count :number} warnings for {$project}}}
"#
            .to_string(),
        )],
    );
    raw.insert(
        "fr".to_string(),
        vec![(
            PathBuf::from("fr/ui.mf2"),
            r#"
greeting = Bonjour, {$user} !
warnings =
    .input {$count :number}
    .match $count
    one {{{$count :number} avertissement pour {$project}}}
    *   {{{$count :number} avertissements pour {$project}}}
"#
            .to_string(),
        )],
    );
    let catalog = build_catalog_from_sources(&cfg, &raw).ok();
    assert!(catalog.is_some());
    let Some(catalog) = catalog else { return };

    let preview = build_message_preview(&catalog, "warnings");
    assert!(preview.is_some());
    let Some(preview) = preview else { return };

    assert_eq!(preview.variables.len(), 2);
    assert_eq!(preview.variables[0].name, "count");
    assert_eq!(preview.variables[0].kind, VariableKind::Number);
    assert_eq!(preview.variables[0].default_value, "3");
    assert_eq!(preview.variables[1].name, "project");
    assert_eq!(preview.variables[1].kind, VariableKind::Text);
    assert_eq!(preview.variables[1].default_value, "Polyglot");

    let defaults = preview.default_values();
    let rendered = preview.render_all(&defaults);
    assert_eq!(rendered.len(), 3);
    assert_eq!(rendered[0].as_deref(), Some("3 warnings for Polyglot"));
    assert_eq!(
        rendered[1].as_deref(),
        Some("3 avertissements pour Polyglot")
    );
    assert_eq!(rendered[2], None); // missing in de

    // Switch count to 1 and verify singular plural branch triggers.
    let mut singular = defaults;
    singular.insert("count".to_string(), "1".to_string());
    let rendered_one = preview.render_all(&singular);
    assert_eq!(rendered_one[0].as_deref(), Some("1 warning for Polyglot"));
    assert_eq!(
        rendered_one[1].as_deref(),
        Some("1 avertissement pour Polyglot")
    );
}

#[test]
fn inspects_fluent_select_variant_hints_and_attributes() {
    let cfg = test_config(SourceFormat::Fluent);
    let mut raw = BTreeMap::new();
    raw.insert(
        "en".to_string(),
        vec![(
            PathBuf::from("en/app.ftl"),
            r#"
-brand = Polyglot
welcome = { $role ->
    [admin] Welcome administrator { $name } to { -brand }
   *[member] Welcome { $name } to { -brand }
}
    .tooltip = Open { -brand } as { $name }
"#
            .to_string(),
        )],
    );
    let catalog = build_catalog_from_sources(&cfg, &raw).ok();
    assert!(catalog.is_some());
    let Some(catalog) = catalog else { return };

    let preview = build_message_preview(&catalog, "welcome");
    assert!(preview.is_some());
    let Some(preview) = preview else { return };

    assert_eq!(preview.variables.len(), 2);
    assert_eq!(preview.variables[0].name, "role");
    assert_eq!(preview.variables[0].default_value, "admin");
    assert_eq!(preview.variables[0].variant_hints, vec!["admin", "member"]);
    assert_eq!(preview.variables[1].name, "name");
    assert_eq!(preview.variables[1].default_value, "Alex");

    let defaults = preview.default_values();
    let rendered = preview.render_all(&defaults);
    assert_eq!(
        rendered[0].as_deref(),
        Some("Welcome administrator Alex to Polyglot")
    );

    let attr_preview = build_message_preview(&catalog, "welcome.tooltip");
    assert!(attr_preview.is_some());
    let Some(attr_preview) = attr_preview else {
        return;
    };
    let attr_rendered = attr_preview.render_all(&attr_preview.default_values());
    assert_eq!(attr_rendered[0].as_deref(), Some("Open Polyglot as Alex"));
}
