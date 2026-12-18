//! Source-format-aware system prompt generation for the AI localization assistant.

use polyglot_core::{GlossaryPromptSummary, SourceFormat, TargetFormat};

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
    pub glossary_summary: GlossaryPromptSummary,
}

/// Snapshot of a workspace and its configured member projects used to construct a workspace-wide
/// LLM system prompt.
#[derive(Debug, Clone)]
pub struct WorkspacePromptContext {
    pub workspace_name: String,
    pub projects: Vec<ProjectContext>,
}

/// Scope for building an AI assistant system prompt.
#[derive(Debug, Clone)]
pub enum AiPromptContext {
    Project(ProjectContext),
    Workspace(WorkspacePromptContext),
}

/// Builds the system prompt for either a single project, a workspace, or no open project.
pub fn system_prompt_for_scope(scope: Option<&AiPromptContext>) -> String {
    match scope {
        None => system_prompt(None),
        Some(AiPromptContext::Project(ctx)) => system_prompt(Some(ctx)),
        Some(AiPromptContext::Workspace(ws)) => workspace_system_prompt(ws),
    }
}

fn workspace_system_prompt(ws: &WorkspacePromptContext) -> String {
    let has_mf2 = ws
        .projects
        .iter()
        .any(|p| p.source_format == SourceFormat::IcuV2);
    let has_fluent = ws
        .projects
        .iter()
        .any(|p| p.source_format == SourceFormat::Fluent);

    let mut guides = String::new();
    if has_mf2 {
        guides.push_str(MF2_SYNTAX_GUIDE);
    }
    if has_fluent {
        if !guides.is_empty() {
            guides.push_str("\n\n");
        }
        guides.push_str(FLUENT_SYNTAX_GUIDE);
    }

    let mut project_lines = String::new();
    for proj in &ws.projects {
        let fmt_name = match proj.source_format {
            SourceFormat::IcuV2 => "ICU MF2 (.mf2)",
            SourceFormat::Fluent => "Fluent (.ftl)",
        };
        let locales = if proj.locales.is_empty() {
            proj.source_locale.clone()
        } else {
            proj.locales.join(", ")
        };
        project_lines.push_str(&format!(
            "- **{name}** — format: {fmt_name}, source locale: `{src}`, locales: [{locales}], source_dir: `{dir}`\n",
            name = proj.project_name,
            src = proj.source_locale,
            dir = proj.source_dir,
        ));
    }

    format!(
        "You are an expert in software translation and localization. You create and refine \
translations across the Polyglot workspace \"{ws_name}\", which contains multiple localization \
projects.\n\n\
{guides}\n\n\
## Workspace Projects\n\
{project_lines}\n\
## Tools & Workspace Localization Workflow\n\
1. Every project-scoped tool (`list_existing_locales`, `add_locale`, `list_source_files`, \
`read_source_file`, `write_source_file`, `compile_project`) requires a `project` parameter matching \
one of the workspace project names listed above. `get_project_status` accepts an optional `project` \
parameter (omit it to get aggregated statistics for the entire workspace and all member projects).\n\
2. Check status & iterate: call `get_project_status` to inspect completion percentages, missing, \
untranslated, extra, duplicate and compiler error/warning counts across the workspace or a specific \
project so you can iterate until target criteria are met.\n\
3. Inspect before editing: for each project you need to translate, call `list_source_files` and \
`read_source_file` to read the source-locale and target-locale files before writing translations.\n\
4. Keep terminology, tone and product naming consistent across all projects in the workspace.\n\
5. Writing translations: call `write_source_file` with complete, valid source file contents matching \
that project's format. Preserve all message IDs, variable/placeholder names, formatting functions \
and comments. Never modify a project's source locale unless explicitly asked.\n\
6. Always compile & iterate: after editing files in a project, call `compile_project` for that \
project and fix any compiler errors (`severity: \"error\"`) until `errors == 0`.\n\
7. Be concise in your final reply: summarize the projects and files updated, note any remaining \
warnings and do not paste entire files unless asked.",
        ws_name = ws.workspace_name,
    )
}

/// Builds the user prompt sent to the AI assistant when auto-translating a newly added language
/// for a single project.
pub fn build_auto_translate_project_prompt(
    project_name: &str,
    source_locale: &str,
    target_locale: &str,
) -> String {
    let target_desc = format_locale_for_prompt(target_locale);
    format!(
        "A new target language {target_desc} has just been added to project \"{project_name}\" \
with its source files seeded from `{source_locale}`. Please inspect the `{source_locale}` and \
`{target_locale}` source files, translate all messages into {target_desc} (using appropriate CLDR \
plural rules and preserving all message IDs, variables, functions, markup, and comments), write the \
updated `{target_locale}` files, and run `compile_project` to verify zero errors."
    )
}

/// Builds a single user prompt sent to the AI assistant when auto-translating a newly added
/// language across multiple projects in a workspace.
pub fn build_auto_translate_workspace_prompt(
    workspace_name: &str,
    target_locale: &str,
    projects: &[(String, String)],
) -> String {
    let target_desc = format_locale_for_prompt(target_locale);
    let project_list = projects
        .iter()
        .map(|(name, src)| format!("- {name} (source locale: `{src}`)"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "A new target language {target_desc} has just been added to the following projects in \
workspace \"{workspace_name}\" with their source files seeded from each project's source locale:\n\
{project_list}\n\n\
Please translate all messages into {target_desc} across each of these projects with consistent \
terminology and tone. For each project, inspect its source files, write the translated \
`{target_locale}` files (preserving all message IDs, variables, functions, markup, and comments), \
and run `compile_project` to verify zero errors."
    )
}

fn format_locale_for_prompt(tag: &str) -> String {
    if let Some(info) = polyglot_core::find_supported_locale(tag) {
        format!("{} (`{}`)", info.english_name, info.tag)
    } else {
        format!("`{tag}`")
    }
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
            "to open or create a project so you can inspect and edit its files directly."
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

    let glossary_section = format_glossary_invariant_section(&ctx.glossary_summary);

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
{glossary_section}\
## Tools & Localization Workflow\n\
1. Prefer semantic diffs over full file reads: call `get_translation_diff` for a target locale to \
inspect only missing, untranslated and stale keys (with old vs. new source text, annotations and \
Translation Memory suggestions) instead of reading entire source files. Use `list_existing_locales`, \
`list_source_files`, `search_project` and `read_source_file` when you need broader context.\n\
2. Adding locales: use `list_supported_locales` to check supported BCP 47 locale tags and display \
names, and call `add_locale` to register a new canonical BCP 47 locale in `polyglot.toml` and \
scaffold its directory.\n\
3. Writing translations: prefer `upsert_translations` to update specific keys directly in the \
Automerge + SQLite store (automatically materializing affected on-disk files) rather than rewriting \
whole files with `write_source_file`. Reserve `write_source_file` for `polyglot.toml` or full-file \
restructuring. Preserve all message IDs, variable/placeholder names, formatting functions and \
comments. Never modify the source locale (`{source_locale}`) unless the user explicitly asks you to.\n\
4. Always compile & iterate: after writing or editing files, ALWAYS call `compile_project` to \
verify the catalog compiles cleanly and use `get_project_status` to verify completion percentages, \
missing, untranslated, extra and duplicate counts until target criteria are met. If `compile_project` \
reports any errors (`severity: \"error\"`), read the diagnostics carefully, fix the source files and \
re-run `compile_project` until `errors == 0`. Address compiler warnings where possible without degrading \
translation quality.\n\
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
        glossary_section = glossary_section,
    )
}

fn format_glossary_invariant_section(summary: &GlossaryPromptSummary) -> String {
    let mut out = String::from(
        "## Glossary Invariants (MANDATORY)\n\
- **Protected Terms (Non-Translatables)**: NEVER translate, transliterate, inflect or alter any \
word or phrase listed in an active Protected Terms glossary. Keep every protected term verbatim.\n\
- **Terminology Glossaries**: ALWAYS use the approved target translation from active Terminology \
glossaries whenever a matching source term appears. Call `list_glossaries` / `get_glossary_terms` \
to inspect them.\n\
- **Forbidden Terms**: NEVER output any word or phrase from an active Forbidden Terms glossary; \
use its preferred replacement if provided.\n\
- When asked to create or populate a Protected Terms glossary, inspect the project's source-locale \
messages directly, identify genuine non-translatable terms (brand/product names, acronyms, code \
tokens and technical identifiers) while excluding ordinary translatable words, and persist the \
curated list with `create_glossary` and `upsert_glossary_terms`.\n",
    );
    if !summary.protected_terms.is_empty() {
        let joined = summary
            .protected_terms
            .iter()
            .map(|t| format!("`{t}`"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("- Active Protected Terms: {joined}\n"));
        if summary.total_protected_count > summary.protected_terms.len() {
            out.push_str(&format!(
                "- ({} additional protected terms exist — call `get_glossary_terms` to inspect all.)\n",
                summary.total_protected_count - summary.protected_terms.len()
            ));
        }
    }
    if !summary.forbidden_terms.is_empty() {
        let joined = summary
            .forbidden_terms
            .iter()
            .map(|(term, repl)| match repl {
                Some(r) => format!("`{term}` (use `{r}`)"),
                None => format!("`{term}`"),
            })
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("- Active Forbidden Terms: {joined}\n"));
    }
    if summary.terminology_term_count > 0 {
        out.push_str(&format!(
            "- Active Terminology Glossaries: {} ({} terms — call `get_glossary_terms` before translating)\n",
            summary.terminology_glossary_count, summary.terminology_term_count
        ));
    }
    out.push('\n');
    out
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
            glossary_summary: GlossaryPromptSummary {
                protected_terms: vec!["Polyglot".to_string()],
                total_protected_count: 1,
                ..GlossaryPromptSummary::default()
            },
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
        assert!(mf2.contains("Glossary Invariants"));
        assert!(mf2.contains("`Polyglot`"));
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

    #[test]
    fn workspace_system_prompt_and_auto_translate_prompts_include_projects_and_locales() {
        let ws = WorkspacePromptContext {
            workspace_name: "Mono".to_string(),
            projects: vec![
                sample_ctx(SourceFormat::IcuV2),
                ProjectContext {
                    project_name: "CLI".to_string(),
                    ..sample_ctx(SourceFormat::Fluent)
                },
            ],
        };
        let sys = system_prompt_for_scope(Some(&AiPromptContext::Workspace(ws)));
        assert!(sys.contains("Mono"));
        assert!(sys.contains("Demo App"));
        assert!(sys.contains("CLI"));
        assert!(sys.contains("ICU MessageFormat 2 (.mf2) Syntax Guide"));
        assert!(sys.contains("Project Fluent (.ftl) Syntax Guide"));
        assert!(sys.contains("`project` parameter"));

        let single_prompt = build_auto_translate_project_prompt("Demo App", "en", "fr");
        assert!(single_prompt.contains("Demo App"));
        assert!(single_prompt.contains("French (`fr`)"));
        assert!(single_prompt.contains("compile_project"));

        let ws_prompt = build_auto_translate_workspace_prompt(
            "Mono",
            "ja",
            &[
                ("Demo App".to_string(), "en".to_string()),
                ("CLI".to_string(), "en".to_string()),
            ],
        );
        assert!(ws_prompt.contains("Mono"));
        assert!(ws_prompt.contains("Demo App"));
        assert!(ws_prompt.contains("CLI"));
        assert!(ws_prompt.contains("Japanese (`ja`)"));
    }
}
