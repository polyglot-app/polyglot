//! Persistent Markdown storage, parsing and serialization for customizable AI prompts.
//!
//! Global user prompts live under `<storage_dir>/prompts/`:
//! - `system.md`: Optional YAML frontmatter (`mode: append` or `mode: replace`) followed by
//!   Markdown instructions for the AI assistant.
//! - `quick-prompts.md`: Ordered list of quick prompts using `## <Label>` sections (or plain
//!   Markdown bullet lists when hand-edited).

use pulldown_cmark::{Event, HeadingLevel, MetadataBlockKind, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// File name for custom system prompt instructions inside `<storage_dir>/prompts/`.
pub const SYSTEM_PROMPT_FILE: &str = "system.md";

/// File name for custom quick prompts inside `<storage_dir>/prompts/`.
pub const QUICK_PROMPTS_FILE: &str = "quick-prompts.md";

/// How custom system prompt instructions combine with Polyglot's built-in system prompt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SystemPromptMode {
    /// Appends user instructions as a `## Custom Instructions` section after the built-in prompt.
    #[default]
    Append,
    /// Replaces Polyglot's built-in system prompt entirely with the user's instructions.
    Replace,
}

impl SystemPromptMode {
    /// Returns the frontmatter slug for this mode (`"append"` or `"replace"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Replace => "replace",
        }
    }

    /// Parses a frontmatter mode value, defaulting to [`Self::Append`].
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "replace" => Self::Replace,
            _ => Self::Append,
        }
    }
}

/// Parsed representation of `prompts/system.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomSystemPrompt {
    /// Whether instructions append to or replace the built-in system prompt.
    pub mode: SystemPromptMode,
    /// Effective Markdown instructions (with frontmatter and HTML comments stripped).
    pub instructions: String,
}

impl CustomSystemPrompt {
    /// Returns `true` when there are non-whitespace custom instructions to apply.
    pub fn has_instructions(&self) -> bool {
        !self.instructions.trim().is_empty()
    }
}

/// A single quick prompt button shown in the AI assistant welcome panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickPromptItem {
    /// Short label displayed on the quick prompt button.
    pub label: String,
    /// Full prompt text submitted to the AI assistant when clicked.
    pub prompt: String,
}

/// Resolves `<storage_dir>/prompts/`.
pub fn prompts_dir() -> Result<PathBuf, polyglot_lib::PolyglotError> {
    Ok(polyglot_lib::resolve_storage_dir()?.join("prompts"))
}

/// Resolves `<storage_dir>/prompts/system.md`.
pub fn system_prompt_path() -> Result<PathBuf, polyglot_lib::PolyglotError> {
    Ok(prompts_dir()?.join(SYSTEM_PROMPT_FILE))
}

/// Resolves `<storage_dir>/prompts/quick-prompts.md`.
pub fn quick_prompts_path() -> Result<PathBuf, polyglot_lib::PolyglotError> {
    Ok(prompts_dir()?.join(QUICK_PROMPTS_FILE))
}

/// Returns the starter Markdown template shown when `prompts/system.md` does not exist yet.
pub fn default_system_prompt_markdown() -> String {
    crate::i18n::prompts::SYSTEM_DEFAULT.to_string()
}

/// Returns the 5 localized built-in quick prompts used when `prompts/quick-prompts.md` is absent.
pub fn default_quick_prompts() -> Vec<QuickPromptItem> {
    parse_quick_prompts_markdown(crate::i18n::prompts::QUICK_PROMPTS)
}

/// Returns the built-in "translate all missing/untranslated messages" quick prompt text.
pub fn default_translate_all_prompt() -> String {
    default_quick_prompts()
        .last()
        .map(|item| item.prompt.clone())
        .unwrap_or_default()
}

/// Builds the Command Palette "Translate" prompt, appending guidance for approved-identical
/// loan words and—when `auto_manage_terminology_loanwords` is enabled—instructions to maintain
/// a materialized `terminology` glossary for loan words.
pub fn build_translate_all_prompt(auto_manage_terminology_loanwords: bool) -> String {
    append_loanword_prompt_instructions(
        default_translate_all_prompt(),
        auto_manage_terminology_loanwords,
    )
}

/// Builds the "Update translations" prompt used after Polyglot has already synchronized missing
/// and stale keys deterministically, instructing the AI assistant to translate remaining
/// untranslated and stale messages without syncing keys itself.
pub fn build_update_translations_prompt(auto_manage_terminology_loanwords: bool) -> String {
    append_loanword_prompt_instructions(
        crate::i18n::t(crate::i18n::keys::AI_UPDATE_TRANSLATIONS_PROMPT),
        auto_manage_terminology_loanwords,
    )
}

fn append_loanword_prompt_instructions(
    mut prompt: String,
    auto_manage_terminology_loanwords: bool,
) -> String {
    let approved_note =
        crate::i18n::t(crate::i18n::keys::AI_TRANSLATE_APPROVED_IDENTICAL_INSTRUCTION);
    if !approved_note.is_empty() {
        prompt.push_str("\n\n");
        prompt.push_str(&approved_note);
    }
    if auto_manage_terminology_loanwords {
        let glossary_note =
            crate::i18n::t(crate::i18n::keys::AI_TRANSLATE_LOANWORDS_GLOSSARY_INSTRUCTION);
        if !glossary_note.is_empty() {
            prompt.push_str("\n\n");
            prompt.push_str(&glossary_note);
        }
    }
    prompt
}

/// Returns custom quick prompts when present, or the localized built-in defaults when `None`.
pub fn effective_quick_prompts(custom: Option<&[QuickPromptItem]>) -> Vec<QuickPromptItem> {
    match custom {
        Some(items) => items.to_vec(),
        None => default_quick_prompts(),
    }
}

/// Parses `system.md` Markdown (with optional YAML frontmatter) into a [`CustomSystemPrompt`].
pub fn parse_system_prompt_markdown(src: &str) -> CustomSystemPrompt {
    let options = Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let parser = Parser::new_ext(src, options).into_offset_iter();

    let mut mode = SystemPromptMode::Append;
    let mut in_yaml_metadata = false;
    let mut metadata_text = String::new();
    let mut excluded_ranges: Vec<Range<usize>> = Vec::new();

    for (event, range) in parser {
        match event {
            Event::Start(Tag::MetadataBlock(MetadataBlockKind::YamlStyle)) => {
                in_yaml_metadata = true;
                metadata_text.clear();
                excluded_ranges.push(range);
            }
            Event::End(TagEnd::MetadataBlock(MetadataBlockKind::YamlStyle)) => {
                in_yaml_metadata = false;
                if let Some(parsed) = parse_frontmatter_mode(&metadata_text) {
                    mode = parsed;
                }
            }
            Event::Text(text) if in_yaml_metadata => {
                metadata_text.push_str(&text);
            }
            Event::Start(Tag::HtmlBlock) if src.get(range.clone()).is_some_and(is_html_comment) => {
                excluded_ranges.push(range);
            }
            Event::InlineHtml(html) if is_html_comment(&html) => {
                excluded_ranges.push(range);
            }
            _ => {}
        }
    }

    let instructions = slice_excluding_ranges(src, &excluded_ranges)
        .trim()
        .to_string();

    CustomSystemPrompt { mode, instructions }
}

/// Serializes a [`CustomSystemPrompt`] into clean `system.md` Markdown with YAML frontmatter.
pub fn serialize_system_prompt_markdown(prompt: &CustomSystemPrompt) -> String {
    let body = prompt.instructions.trim();
    if body.is_empty() {
        format!("---\nmode: {}\n---\n", prompt.mode.as_str())
    } else {
        format!("---\nmode: {}\n---\n\n{body}\n", prompt.mode.as_str())
    }
}

/// Parses `quick-prompts.md` into ordered [`QuickPromptItem`] entries.
///
/// Primary schema uses `## <Label>` headings followed by prompt body paragraphs.
/// If no `##` headings are found, falls back to top-level Markdown list items (`- ...`).
pub fn parse_quick_prompts_markdown(src: &str) -> Vec<QuickPromptItem> {
    let h2_items = parse_quick_prompts_by_h2(src);
    if !h2_items.is_empty() {
        return h2_items;
    }
    parse_quick_prompts_by_list_items(src)
}

/// Serializes [`QuickPromptItem`] entries into `quick-prompts.md` Markdown.
pub fn serialize_quick_prompts_markdown(items: &[QuickPromptItem]) -> String {
    let mut out = String::from("# Quick Prompts\n");
    for item in items {
        let label = item.label.trim();
        let prompt = item.prompt.trim();
        if label.is_empty() && prompt.is_empty() {
            continue;
        }
        let heading = if label.is_empty() {
            prompt.lines().next().unwrap_or("").trim()
        } else {
            label
        };
        let body = if prompt.is_empty() { heading } else { prompt };
        out.push_str(&format!("\n## {heading}\n{body}\n"));
    }
    out
}

/// Loads custom system prompt from the default `<storage_dir>/prompts/system.md` path.
pub fn load_system_prompt() -> CustomSystemPrompt {
    match system_prompt_path() {
        Ok(path) => load_system_prompt_from(&path),
        Err(_) => CustomSystemPrompt::default(),
    }
}

/// Loads custom system prompt from an explicit file path (returns empty `Append` if absent).
pub fn load_system_prompt_from(path: &Path) -> CustomSystemPrompt {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_system_prompt_markdown(&text),
        Err(_) => CustomSystemPrompt::default(),
    }
}

/// Loads raw Markdown for `system.md`, falling back to [`default_system_prompt_markdown`].
pub fn load_system_prompt_raw_from(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|_| default_system_prompt_markdown())
}

/// Loads custom quick prompts from `<storage_dir>/prompts/quick-prompts.md`.
///
/// Returns `None` when the file does not exist so the UI uses localized built-in defaults.
pub fn load_quick_prompts() -> Option<Vec<QuickPromptItem>> {
    let path = quick_prompts_path().ok()?;
    load_quick_prompts_from(&path)
}

/// Loads custom quick prompts from an explicit file path (`None` if the file does not exist).
pub fn load_quick_prompts_from(path: &Path) -> Option<Vec<QuickPromptItem>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_quick_prompts_markdown(&text))
}

/// Loads raw Markdown for `quick-prompts.md`, falling back to serialized built-in defaults.
pub fn load_quick_prompts_raw_from(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|_| serialize_quick_prompts_markdown(&default_quick_prompts()))
}

/// Atomically writes Markdown contents to `path`, creating parent directories as needed.
pub fn save_prompt_markdown_to(path: &Path, markdown: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| format!(".{n}.tmp"))
        .unwrap_or_else(|| ".prompt.md.tmp".to_string());
    let tmp_path = path.with_file_name(tmp_name);
    std::fs::write(&tmp_path, markdown)?;
    std::fs::rename(&tmp_path, path)
}

/// Deletes a custom prompt override file so Polyglot falls back to built-in defaults.
pub fn reset_prompt_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn parse_frontmatter_mode(yaml: &str) -> Option<SystemPromptMode> {
    for line in yaml.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once(':')
            && key.trim().eq_ignore_ascii_case("mode")
        {
            return Some(SystemPromptMode::parse(val));
        }
    }
    None
}

fn is_html_comment(html: &str) -> bool {
    html.trim_start().starts_with("<!--")
}

fn slice_excluding_ranges(src: &str, ranges: &[Range<usize>]) -> String {
    if ranges.is_empty() {
        return src.to_string();
    }
    let mut sorted: Vec<Range<usize>> = ranges.to_vec();
    sorted.sort_by_key(|r| r.start);

    let mut out = String::with_capacity(src.len());
    let mut cursor = 0usize;
    for r in sorted {
        let start = r.start.min(src.len());
        let end = r.end.min(src.len());
        if start > cursor {
            out.push_str(&src[cursor..start]);
        }
        cursor = cursor.max(end);
    }
    if cursor < src.len() {
        out.push_str(&src[cursor..]);
    }
    out
}

fn strip_html_comments(src: &str) -> String {
    let parser = Parser::new_ext(src, Options::empty()).into_offset_iter();
    let mut comment_ranges = Vec::new();
    for (event, range) in parser {
        match event {
            Event::Start(Tag::HtmlBlock) if src.get(range.clone()).is_some_and(is_html_comment) => {
                comment_ranges.push(range);
            }
            Event::InlineHtml(html) if is_html_comment(&html) => {
                comment_ranges.push(range);
            }
            _ => {}
        }
    }
    slice_excluding_ranges(src, &comment_ranges)
}

fn parse_quick_prompts_by_h2(src: &str) -> Vec<QuickPromptItem> {
    let options = Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let parser = Parser::new_ext(src, options).into_offset_iter();

    let mut headings: Vec<(usize, usize, String)> = Vec::new();
    let mut in_h2 = false;
    let mut cur_start = 0usize;
    let mut cur_end = 0usize;
    let mut cur_label = String::new();

    for (event, range) in parser {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) => {
                in_h2 = true;
                cur_start = range.start;
                cur_end = range.end;
                cur_label.clear();
            }
            Event::End(TagEnd::Heading(HeadingLevel::H2)) if in_h2 => {
                in_h2 = false;
                cur_end = cur_end.max(range.end);
                headings.push((cur_start, cur_end, cur_label.trim().to_string()));
            }
            Event::Text(text) | Event::Code(text) if in_h2 => {
                cur_label.push_str(&text);
            }
            Event::SoftBreak | Event::HardBreak if in_h2 => {
                cur_label.push(' ');
            }
            _ => {}
        }
    }

    let mut items = Vec::with_capacity(headings.len());
    for (ix, (_, heading_end, label)) in headings.iter().enumerate() {
        let body_end = headings
            .get(ix + 1)
            .map_or(src.len(), |(start, _, _)| *start);
        let raw_body = src.get(*heading_end..body_end).unwrap_or("");
        let body = strip_html_comments(raw_body).trim().to_string();
        if label.is_empty() && body.is_empty() {
            continue;
        }
        let effective_label = if label.is_empty() {
            body.lines().next().unwrap_or("").trim().to_string()
        } else {
            label.clone()
        };
        let effective_prompt = if body.is_empty() {
            effective_label.clone()
        } else {
            body
        };
        items.push(QuickPromptItem {
            label: effective_label,
            prompt: effective_prompt,
        });
    }
    items
}

fn parse_quick_prompts_by_list_items(src: &str) -> Vec<QuickPromptItem> {
    let options = Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let parser = Parser::new_ext(src, options).into_offset_iter();

    let mut list_depth = 0usize;
    let mut items = Vec::new();
    let mut in_top_item = false;
    let mut cur_text = String::new();

    for (event, _) in parser {
        match event {
            Event::Start(Tag::List(_)) => list_depth += 1,
            Event::End(TagEnd::List(_)) => list_depth = list_depth.saturating_sub(1),
            Event::Start(Tag::Item) if list_depth == 1 => {
                in_top_item = true;
                cur_text.clear();
            }
            Event::End(TagEnd::Item) if in_top_item && list_depth == 1 => {
                in_top_item = false;
                let trimmed = cur_text.trim().to_string();
                if !trimmed.is_empty() {
                    items.push(QuickPromptItem {
                        label: trimmed.clone(),
                        prompt: trimmed,
                    });
                }
            }
            Event::Text(text) | Event::Code(text) if in_top_item => {
                cur_text.push_str(&text);
            }
            Event::SoftBreak | Event::HardBreak if in_top_item => {
                cur_text.push(' ');
            }
            _ => {}
        }
    }
    items
}
