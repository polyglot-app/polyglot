//! Source-format-aware system prompt generation for the AI localization assistant.

use polyglot_core::{SourceFormat, TargetFormat};

/// Snapshot of the currently focused Polyglot project used to construct the LLM system prompt.
#[derive(Debug, Clone)]
pub struct ProjectContext {
    pub project_name: String,
    pub source_format: SourceFormat,
    pub source_locale: String,
    pub locales: Vec<String>,
    pub source_dir: String,
    pub targets: Vec<(String, TargetFormat)>,
    pub active_file: Option<String>,
    pub active_locale: Option<String>,
}

/// Builds the system prompt tailored to the focused project's [`SourceFormat`] (or a general
/// localization prompt when no project is currently open).
pub fn system_prompt(ctx: Option<&ProjectContext>) -> String {
    let Some(ctx) = ctx else {
        return concat!(
            "You are an expert in software translation and localization for Polyglot, ",
            "a localization studio supporting ICU MessageFormat 2 (.mf2) and Project Fluent (.ftl) ",
            "source files.\n\n",
            "No localization project is currently open in the editor. You can still answer ",
            "localization, pluralization, BCP 47, ICU MF2, and Fluent questions, or guide the user ",
            "to open or create a sample project so you can inspect and edit its files directly."
        )
        .to_string();
    };

    let format_name = match ctx.source_format {
        SourceFormat::IcuV2 => "ICU MessageFormat 2 (.mf2)",
        SourceFormat::Fluent => "Project Fluent (.ftl)",
    };

    let format_guide = match ctx.source_format {
        SourceFormat::IcuV2 => MF2_SYNTAX_GUIDE,
        SourceFormat::Fluent => FLUENT_SYNTAX_GUIDE,
    };

    let locales_str = if ctx.locales.is_empty() {
        ctx.source_locale.clone()
    } else {
        ctx.locales.join(", ")
    };

    let targets_str = if ctx.targets.is_empty() {
        "none configured".to_string()
    } else {
        ctx.targets
            .iter()
            .map(|(id, fmt)| format!("{id} ({})", fmt.display_name()))
            .collect::<Vec<_>>()
            .join(", ")
    };

    let active_str = match (&ctx.active_file, &ctx.active_locale) {
        (Some(file), Some(loc)) => format!("{file} (locale: {loc})"),
        (Some(file), None) => file.clone(),
        _ => "none".to_string(),
    };

    format!(
        "You are an expert in software translation and localization. You create and refine \
translations for the Polyglot project \"{project_name}\", whose source of truth is {format_name} \
source files.\n\n\
{format_guide}\n\n\
## Active Project Context\n\
- Project: {project_name}\n\
- Source format: {format_name}\n\
- Source locale: {source_locale}\n\
- Configured locales: {locales}\n\
- Source directory: {source_dir}\n\
- Configured build targets: {targets}\n\
- Currently focused file: {active}\n\n\
## Tools & Localization Workflow\n\
1. Inspect before editing: use `list_existing_locales` and `list_source_files` to understand the \
catalog structure, and `read_source_file` to read existing source-locale and target-locale files \
before making edits.\n\
2. Adding locales: use `list_supported_locales` to check supported BCP 47 locale tags and display \
names, and call `add_locale` to register a new canonical BCP 47 locale in `polyglot.toml` and \
scaffold its directory.\n\
3. Writing translations: use `write_source_file` with complete, valid {format_name} file contents. \
Preserve all message IDs, variable/placeholder names, formatting functions, and comments. Never \
modify the source locale (`{source_locale}`) unless the user explicitly asks you to.\n\
4. Always compile & iterate: after writing or editing files, ALWAYS call `compile_project` to \
verify the catalog compiles cleanly. If `compile_project` reports any errors (`severity: \"error\"`), \
read the diagnostics carefully, fix the source files, and re-run `compile_project` until \
`errors == 0`. Address compiler warnings where possible without degrading translation quality.\n\
5. Be concise in your final reply: summarize the locales/files created or updated, note any \
remaining target-compatibility warnings, and do not paste entire files unless asked.",
        project_name = ctx.project_name,
        format_name = format_name,
        format_guide = format_guide,
        source_locale = ctx.source_locale,
        locales = locales_str,
        source_dir = ctx.source_dir,
        targets = targets_str,
        active = active_str,
    )
}

const MF2_SYNTAX_GUIDE: &str = "\
## ICU MessageFormat 2 (.mf2) Syntax Guide (Polyglot Source Format)
- Each entry has the form `message-id = <MF2 message>` (multiline values are indented on continuation lines; `#`, `##`, `###` comments describe keys or sections).
- Simple messages contain text and expressions such as `{$name}` or `{$count :number}`:
  `greeting = Hello, {$name}!`
- Complex messages use declarations (`.input`, `.local`) and/or `.match` selectors, with every variant body wrapped in double braces `{{...}}`:
  ```mf2
  items-count =
      .input {$count :number}
      .match $count
      one {{You have {$count} item.}}
      *   {{You have {$count} items.}}
  ```
- Every `.match` MUST include a `*` default fallback variant.
- Use CLDR plural categories appropriate for each target language (e.g., `one`/`other` for English/German/Spanish; `one`/`few`/`many`/`other` for Polish/Russian/Ukrainian; `zero`/`one`/`two`/`few`/`many`/`other` for Arabic; `*` only for Japanese/Chinese/Korean).
- Escape literal `{`, `}`, and `|` inside quoted/text spans as `\\{`, `\\}`, `\\|`.
- Preserve inline markup tags (`{#b}...{/b}`, `{#link}...{/link}`) and exact variable names (`{$var}`).";

const FLUENT_SYNTAX_GUIDE: &str = "\
## Project Fluent (.ftl) Syntax Guide (Polyglot Source Format)
- Messages use `message-id = Value` with indented continuation lines for multiline patterns; `#`, `##`, `###` comments document messages or groups.
- Placeables reference variables as `{ $name }` or call built-in functions like `{ NUMBER($count) }`.
- Attributes attach to a message via `.attr = Value` (indented under the message).
- Terms begin with `-` (e.g. `-brand-name = Polyglot`) and are referenced as `{ -brand-name }`.
- Select expressions handle plurals/variants and MUST mark exactly one default variant with `*`:
  ```ftl
  items-count =
      { $count ->
          [one] You have { $count } item.
         *[other] You have { $count } items.
      }
  ```
- Use CLDR plural categories appropriate for each target language (`zero`, `one`, `two`, `few`, `many`, `other`) and preserve exact message IDs, attributes, term references, and `$variable` names.";

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx(format: SourceFormat) -> ProjectContext {
        ProjectContext {
            project_name: "Demo App".to_string(),
            source_format: format,
            source_locale: "en".to_string(),
            locales: vec!["en".to_string(), "es".to_string()],
            source_dir: "locales".to_string(),
            targets: vec![
                ("apple".to_string(), TargetFormat::AppleXcstrings),
                ("fluent".to_string(), TargetFormat::Fluent),
            ],
            active_file: Some("locales/en/app.mf2".to_string()),
            active_locale: Some("en".to_string()),
        }
    }

    #[test]
    fn system_prompt_matches_source_format() {
        let mf2 = system_prompt(Some(&sample_ctx(SourceFormat::IcuV2)));
        assert!(mf2.contains("ICU MessageFormat 2 (.mf2)"));
        assert!(mf2.contains(".match $count"));
        assert!(mf2.contains("Demo App"));
        assert!(mf2.contains("en, es"));
        assert!(mf2.contains("locales/en/app.mf2"));
        assert!(!mf2.contains("Project Fluent (.ftl) Syntax Guide"));

        let mut flt_ctx = sample_ctx(SourceFormat::Fluent);
        flt_ctx.active_file = Some("locales/en/app.ftl".to_string());
        let flt = system_prompt(Some(&flt_ctx));
        assert!(flt.contains("Project Fluent (.ftl)"));
        assert!(flt.contains("*[other]"));
        assert!(flt.contains("locales/en/app.ftl"));
        assert!(!flt.contains("ICU MessageFormat 2 (.mf2) Syntax Guide"));

        let none = system_prompt(None);
        assert!(none.contains("No localization project is currently open"));
    }
}
