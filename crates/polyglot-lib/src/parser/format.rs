//! Format-native whitespace and layout normalizers for `.ftl` (Fluent) and `.mf2` (ICU MF2)
//! localization source files.

use crate::compiler::discover_source_files;
use crate::config::{PolyglotConfig, SourceFormat};
use crate::error::PolyglotError;
use std::path::{Path, PathBuf};

/// Summary of formatting localization source files across a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormatFilesReport {
    /// Files whose contents changed and were written back to disk.
    pub formatted_files: Vec<PathBuf>,
    /// Files skipped due to syntax errors `(path, reason)`.
    pub skipped_files: Vec<(PathBuf, String)>,
    /// Total number of source and target locale files inspected.
    pub checked_files: usize,
}

/// Formats a single localization source string according to `format`.
///
/// Returns `Err` if the file contains syntax errors so callers never overwrite broken files.
pub fn format_source_str(source: &str, format: SourceFormat) -> Result<String, String> {
    match format {
        SourceFormat::Fluent => format_fluent_source(source),
        SourceFormat::IcuV2 => format_mf2_source(source),
    }
}

/// Formats a Project Fluent (`.ftl`) document using `fluent-syntax`'s canonical serializer.
pub fn format_fluent_source(source: &str) -> Result<String, String> {
    let normalized = normalize_line_endings(source);
    let resource = fluent_syntax::parser::parse(normalized.as_str()).map_err(|(_, errs)| {
        format!(
            "Fluent syntax error ({} error{})",
            errs.len(),
            if errs.len() == 1 { "" } else { "s" }
        )
    })?;
    let serialized = fluent_syntax::serializer::serialize(&resource);
    Ok(trim_trailing_whitespace_and_eof(&serialized))
}

/// Formats a Polyglot `.mf2` resource file at the container level, preserving `###`, `##` and `#`
/// comments, entry order and raw MF2 message bodies while normalizing indentation and whitespace.
pub fn format_mf2_source(source: &str) -> Result<String, String> {
    let normalized = normalize_line_endings(source);
    let items = parse_mf2_items(&normalized)?;
    let rendered = render_mf2_items(&items);
    Ok(trim_trailing_whitespace_and_eof(&rendered))
}

/// Formats all discovered source-locale and target-locale files in a project in place.
///
/// Only files whose formatted output differs from their current disk contents are written.
/// Files with syntax errors are skipped and recorded in [`FormatFilesReport::skipped_files`].
pub fn format_project_files(
    project_root: &Path,
    config: &PolyglotConfig,
) -> Result<FormatFilesReport, PolyglotError> {
    let discovered = discover_source_files(project_root, config)?;
    let mut report = FormatFilesReport::default();

    for (_locale, files) in discovered {
        for path in files {
            report.checked_files += 1;
            let original = std::fs::read_to_string(&path).map_err(|source| PolyglotError::Io {
                path: path.clone(),
                source,
            })?;
            match format_source_str(&original, config.project.source_format) {
                Ok(formatted) => {
                    if formatted != original {
                        std::fs::write(&path, formatted).map_err(|source| PolyglotError::Io {
                            path: path.clone(),
                            source,
                        })?;
                        report.formatted_files.push(path);
                    }
                }
                Err(reason) => {
                    report.skipped_files.push((path, reason));
                }
            }
        }
    }

    Ok(report)
}

fn normalize_line_endings(source: &str) -> String {
    if source.contains('\r') {
        source.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        source.to_string()
    }
}

fn trim_trailing_whitespace_and_eof(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        out.push_str(line.trim_end_matches([' ', '\t']));
        out.push('\n');
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mf2Item {
    ResourceComment(Vec<String>),
    GroupComment(Vec<String>),
    StandaloneComment(Vec<String>),
    Entry {
        comment: Option<Vec<String>>,
        key: String,
        body: String,
    },
}

fn parse_mf2_items(source: &str) -> Result<Vec<Mf2Item>, String> {
    let raw_lines: Vec<&str> = source.lines().collect();
    let mut items = Vec::new();
    let mut pending_resource: Vec<String> = Vec::new();
    let mut pending_group: Vec<String> = Vec::new();
    let mut pending_msg: Vec<String> = Vec::new();
    let mut idx = 0usize;

    while idx < raw_lines.len() {
        let line = raw_lines[idx];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            flush_comments_as_standalone(
                &mut items,
                &mut pending_resource,
                &mut pending_group,
                &mut pending_msg,
            );
            idx += 1;
            continue;
        }

        if !line.starts_with([' ', '\t']) {
            if let Some(rest) = line.strip_prefix("###") {
                flush_non_resource_comments(&mut items, &mut pending_group, &mut pending_msg);
                pending_resource.push(format_comment_content(rest));
                idx += 1;
                continue;
            }
            if let Some(rest) = line.strip_prefix("##") {
                flush_resource_and_msg_comments(
                    &mut items,
                    &mut pending_resource,
                    &mut pending_msg,
                );
                pending_group.push(format_comment_content(rest));
                idx += 1;
                continue;
            }
            if let Some(rest) = line.strip_prefix('#') {
                flush_resource_and_group_comments(
                    &mut items,
                    &mut pending_resource,
                    &mut pending_group,
                );
                pending_msg.push(format_comment_content(rest));
                idx += 1;
                continue;
            }
        }

        flush_resource_and_group_comments(&mut items, &mut pending_resource, &mut pending_group);

        let Some((key, inline_rest)) = parse_mf2_key_line(line) else {
            return Err(format!(
                "MF2 syntax error at line {}: unparseable entry",
                idx + 1
            ));
        };

        let comment = (!pending_msg.is_empty()).then(|| std::mem::take(&mut pending_msg));
        idx += 1;
        let cont_lines = collect_indented_lines(&raw_lines, &mut idx);
        let body = normalize_mf2_body(inline_rest, &cont_lines);
        items.push(Mf2Item::Entry {
            comment,
            key: key.to_string(),
            body,
        });
    }

    flush_comments_as_standalone(
        &mut items,
        &mut pending_resource,
        &mut pending_group,
        &mut pending_msg,
    );

    Ok(items)
}

fn format_comment_content(rest: &str) -> String {
    rest.trim().to_string()
}

fn flush_comments_as_standalone(
    items: &mut Vec<Mf2Item>,
    pending_resource: &mut Vec<String>,
    pending_group: &mut Vec<String>,
    pending_msg: &mut Vec<String>,
) {
    if !pending_resource.is_empty() {
        items.push(Mf2Item::ResourceComment(std::mem::take(pending_resource)));
    }
    if !pending_group.is_empty() {
        items.push(Mf2Item::GroupComment(std::mem::take(pending_group)));
    }
    if !pending_msg.is_empty() {
        items.push(Mf2Item::StandaloneComment(std::mem::take(pending_msg)));
    }
}

fn flush_non_resource_comments(
    items: &mut Vec<Mf2Item>,
    pending_group: &mut Vec<String>,
    pending_msg: &mut Vec<String>,
) {
    if !pending_group.is_empty() {
        items.push(Mf2Item::GroupComment(std::mem::take(pending_group)));
    }
    if !pending_msg.is_empty() {
        items.push(Mf2Item::StandaloneComment(std::mem::take(pending_msg)));
    }
}

fn flush_resource_and_msg_comments(
    items: &mut Vec<Mf2Item>,
    pending_resource: &mut Vec<String>,
    pending_msg: &mut Vec<String>,
) {
    if !pending_resource.is_empty() {
        items.push(Mf2Item::ResourceComment(std::mem::take(pending_resource)));
    }
    if !pending_msg.is_empty() {
        items.push(Mf2Item::StandaloneComment(std::mem::take(pending_msg)));
    }
}

fn flush_resource_and_group_comments(
    items: &mut Vec<Mf2Item>,
    pending_resource: &mut Vec<String>,
    pending_group: &mut Vec<String>,
) {
    if !pending_resource.is_empty() {
        items.push(Mf2Item::ResourceComment(std::mem::take(pending_resource)));
    }
    if !pending_group.is_empty() {
        items.push(Mf2Item::GroupComment(std::mem::take(pending_group)));
    }
}

fn parse_mf2_key_line(line: &str) -> Option<(&str, &str)> {
    if line.starts_with([' ', '\t']) {
        return None;
    }
    let eq_pos = line.find('=')?;
    let key = line[..eq_pos].trim_end();
    if !is_valid_mf2_key(key) {
        return None;
    }
    let after_eq = line[eq_pos + 1..].trim();
    Some((key, after_eq))
}

fn is_valid_mf2_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let valid_first = first.is_ascii_alphabetic() || first == '_';
    valid_first
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !key.ends_with('.')
}

fn collect_indented_lines<'a>(raw_lines: &[&'a str], idx: &mut usize) -> Vec<&'a str> {
    let mut cont = Vec::new();
    while *idx < raw_lines.len() {
        let line = raw_lines[*idx];
        if line.starts_with([' ', '\t'])
            || (line.trim().is_empty() && has_following_indented(raw_lines, *idx + 1))
        {
            cont.push(line);
            *idx += 1;
        } else {
            break;
        }
    }
    cont
}

fn has_following_indented(raw_lines: &[&str], mut look: usize) -> bool {
    while look < raw_lines.len() && raw_lines[look].trim().is_empty() {
        look += 1;
    }
    look < raw_lines.len() && raw_lines[look].starts_with([' ', '\t'])
}

fn normalize_mf2_body(inline_rest: &str, cont_lines: &[&str]) -> String {
    let mut end = cont_lines.len();
    while end > 0 && cont_lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let trimmed_cont = &cont_lines[..end];
    if trimmed_cont.is_empty() {
        return inline_rest.to_string();
    }

    let min_indent = trimmed_cont
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.bytes().take_while(|&b| b == b' ' || b == b'\t').count())
        .min()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(trimmed_cont.len() + usize::from(!inline_rest.is_empty()));
    if !inline_rest.is_empty() {
        lines.push(inline_rest.trim_end_matches([' ', '\t']));
    }
    for line in trimmed_cont {
        if line.trim().is_empty() {
            lines.push("");
        } else {
            let stripped = line.get(min_indent..).unwrap_or(line);
            lines.push(stripped.trim_end_matches([' ', '\t']));
        }
    }
    lines.join("\n")
}

fn render_mf2_items(items: &[Mf2Item]) -> String {
    let mut out = String::new();
    let mut prev_needs_gap = false;

    for (ix, item) in items.iter().enumerate() {
        match item {
            Mf2Item::ResourceComment(lines) => {
                if ix > 0 {
                    out.push('\n');
                }
                write_comment_block(&mut out, "###", lines);
                prev_needs_gap = true;
            }
            Mf2Item::GroupComment(lines) => {
                if ix > 0 {
                    out.push('\n');
                }
                write_comment_block(&mut out, "##", lines);
                prev_needs_gap = true;
            }
            Mf2Item::StandaloneComment(lines) => {
                if ix > 0 {
                    out.push('\n');
                }
                write_comment_block(&mut out, "#", lines);
                prev_needs_gap = true;
            }
            Mf2Item::Entry { comment, key, body } => {
                let is_multiline = body.contains('\n');
                let has_comment = comment.is_some();
                if ix > 0 && (prev_needs_gap || has_comment || is_multiline) {
                    out.push('\n');
                }
                if let Some(c_lines) = comment {
                    write_comment_block(&mut out, "#", c_lines);
                }
                write_mf2_entry(&mut out, key, body);
                prev_needs_gap = is_multiline;
            }
        }
    }

    out
}

fn write_comment_block(out: &mut String, prefix: &str, lines: &[String]) {
    for line in lines {
        if line.is_empty() {
            out.push_str(prefix);
            out.push('\n');
        } else {
            out.push_str(prefix);
            out.push(' ');
            out.push_str(line);
            out.push('\n');
        }
    }
}

fn write_mf2_entry(out: &mut String, key: &str, body: &str) {
    if body.contains('\n') {
        out.push_str(key);
        out.push_str(" =\n");
        for line in body.lines() {
            if line.is_empty() {
                out.push('\n');
            } else {
                out.push_str("    ");
                out.push_str(line);
                out.push('\n');
            }
        }
    } else if body.is_empty() {
        out.push_str(key);
        out.push_str(" = {{}}\n");
    } else {
        out.push_str(key);
        out.push_str(" = ");
        out.push_str(body);
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_mf2_normalizing_whitespace_comments_and_multiline_idempotently() {
        let input = "###Resource Header   \r\n\r\n\r\n##Section One  \r\n\r\n#   Attached note  \r\ngreeting=   Hello world   \r\nfarewell   =Goodbye  \r\n\r\n\r\nplural=\r\n  .input {$n :number}\r\n  .match $n\r\n  one {{1 item}}\r\n  * {{{$n :number} items}}\r\n\r\nempty =\r\n";
        let expected = "\
### Resource Header

## Section One

# Attached note
greeting = Hello world
farewell = Goodbye

plural =
    .input {$n :number}
    .match $n
    one {{1 item}}
    * {{{$n :number} items}}

empty = {{}}
";
        let formatted = format_mf2_source(input);
        assert_eq!(formatted.as_deref(), Ok(expected));
        if let Ok(ref text) = formatted {
            assert_eq!(format_mf2_source(text).as_deref(), Ok(expected));
        }
    }

    #[test]
    fn formats_fluent_preserving_comments_and_normalizing_whitespace() {
        let input = "###  App strings  \r\n\r\n##  Buttons\r\n\r\nsave=   Save   \r\n    .tooltip=Save changes  \r\n\r\n\r\ncancel   =Cancel\r\n";
        let formatted = format_fluent_source(input);
        assert!(formatted.is_ok());
        if let Ok(ref text) = formatted {
            assert!(text.contains("###  App strings\n") || text.contains("### App strings\n"));
            assert!(text.contains("##  Buttons\n") || text.contains("## Buttons\n"));
            assert!(text.contains("save = Save\n    .tooltip = Save changes\n"));
            assert!(text.contains("cancel = Cancel\n"));
            assert_eq!(format_fluent_source(text).as_deref(), Ok(text.as_str()));
        }
    }

    #[test]
    fn skips_broken_mf2_and_fluent_files_with_errors() {
        assert!(format_mf2_source("this is not a valid entry").is_err());
        assert!(format_fluent_source("broken = { $unclosed").is_err());
    }
}
