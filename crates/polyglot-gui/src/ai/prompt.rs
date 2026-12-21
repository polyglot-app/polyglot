//! Source-format-aware system prompt generation for the AI localization assistant.

use crate::ai::prompts_store::{CustomSystemPrompt, SystemPromptMode};
use polyglot_lib::{GlossaryPromptSummary, SourceFormat, TargetFormat};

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
    system_prompt_for_scope_with_custom(scope, None)
}

/// Builds the system prompt for `scope`, applying optional user-customized instructions.
pub fn system_prompt_for_scope_with_custom(
    scope: Option<&AiPromptContext>,
    custom: Option<&CustomSystemPrompt>,
) -> String {
    if let Some(custom) = custom
        && custom.mode == SystemPromptMode::Replace
        && custom.has_instructions()
    {
        return custom.instructions.trim().to_string();
    }

    let mut base = match scope {
        None => system_prompt(None),
        Some(AiPromptContext::Project(ctx)) => system_prompt(Some(ctx)),
        Some(AiPromptContext::Workspace(ws)) => workspace_system_prompt(ws),
    };

    if let Some(custom) = custom
        && custom.mode == SystemPromptMode::Append
        && custom.has_instructions()
    {
        base.push_str("\n\n## Custom Instructions\n");
        base.push_str(custom.instructions.trim());
    }

    base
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
        guides.push_str(crate::i18n::prompts::GUIDE_MF2.trim_end());
    }
    if has_fluent {
        if !guides.is_empty() {
            guides.push_str("\n\n");
        }
        guides.push_str(crate::i18n::prompts::GUIDE_FLUENT.trim_end());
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

    crate::i18n::prompts::SYSTEM_WORKSPACE
        .trim_end()
        .replace("{ws_name}", &ws.workspace_name)
        .replace("{guides}", &guides)
        .replace("{project_lines}", &project_lines)
}

/// Builds the user prompt sent to the AI assistant when auto-translating a newly added language
/// for a single project.
pub fn build_auto_translate_project_prompt(
    project_name: &str,
    source_locale: &str,
    target_locale: &str,
) -> String {
    let target_desc = format_locale_for_prompt(target_locale);
    crate::i18n::prompts::AUTO_TRANSLATE_PROJECT
        .trim_end()
        .replace("{target_desc}", &target_desc)
        .replace("{project_name}", project_name)
        .replace("{source_locale}", source_locale)
        .replace("{target_locale}", target_locale)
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
    crate::i18n::prompts::AUTO_TRANSLATE_WORKSPACE
        .trim_end()
        .replace("{target_desc}", &target_desc)
        .replace("{workspace_name}", workspace_name)
        .replace("{project_list}", &project_list)
        .replace("{target_locale}", target_locale)
}

fn format_locale_for_prompt(tag: &str) -> String {
    if let Some(info) = polyglot_lib::find_supported_locale(tag) {
        format!("{} (`{}`)", info.english_name, info.tag)
    } else {
        format!("`{tag}`")
    }
}

/// Builds the system prompt tailored to the focused project's [`SourceFormat`] (or a general
/// localization prompt when no project is currently open).
pub fn system_prompt(ctx: Option<&ProjectContext>) -> String {
    let Some(ctx) = ctx else {
        return crate::i18n::prompts::SYSTEM_NO_PROJECT
            .trim_end()
            .to_string();
    };

    let format_name = match ctx.source_format {
        SourceFormat::IcuV2 => "ICU MessageFormat 2 (.mf2)",
        SourceFormat::Fluent => "Project Fluent (.ftl)",
    };

    let format_guide = match ctx.source_format {
        SourceFormat::IcuV2 => crate::i18n::prompts::GUIDE_MF2.trim_end(),
        SourceFormat::Fluent => crate::i18n::prompts::GUIDE_FLUENT.trim_end(),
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

    crate::i18n::prompts::SYSTEM_PROJECT
        .trim_end()
        .replace("{project_name}", &ctx.project_name)
        .replace("{format_name}", format_name)
        .replace("{format_guide}", format_guide)
        .replace("{source_locale}", &ctx.source_locale)
        .replace("{locales}", &locales_str)
        .replace("{source_dir}", &ctx.source_dir)
        .replace("{targets}", &targets_str)
        .replace("{active}", &active_str)
        .replace("{glossary_section}", &glossary_section)
}

fn format_glossary_invariant_section(summary: &GlossaryPromptSummary) -> String {
    let mut out = String::from(crate::i18n::prompts::GLOSSARY_INVARIANTS);
    if !out.ends_with('\n') {
        out.push('\n');
    }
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
