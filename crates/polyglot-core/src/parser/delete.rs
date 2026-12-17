//! Span-accurate deletion of individual messages (single-line and multiline declarations)
//! from ICU MessageFormat 2 (`.mf2`) and Project Fluent (`.ftl`) source files.

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use std::ops::Range;
use std::path::PathBuf;

/// Deletes all declarations of `key` from `source` (including multiline bodies, `.input`/`.match`
/// blocks, Fluent select expressions/attributes, and immediately attached `#` translator comments).
///
/// Returns `(updated_source, removed_count)`. When `removed_count == 0`, `updated_source` is
/// identical to `source`.
pub fn delete_message_from_source(
    source: &str,
    key: &str,
    format: SourceFormat,
) -> (String, usize) {
    match format {
        SourceFormat::IcuV2 => delete_mf2_message(source, key),
        SourceFormat::Fluent => {
            if let Some((msg_id, attr_name)) = key.split_once('.') {
                delete_fluent_attribute(source, msg_id, attr_name)
            } else {
                delete_fluent_message(source, key)
            }
        }
    }
}

/// Deletes `key` from every source file in `files` that defines it, writing back only modified
/// files. Returns the total number of message declarations removed across all files.
pub fn delete_message_from_project_files(
    files: &[PathBuf],
    key: &str,
    format: SourceFormat,
) -> Result<usize, PolyglotError> {
    let mut total_removed = 0usize;
    for path in files {
        if !path.is_file() {
            continue;
        }
        let content = std::fs::read_to_string(path).map_err(|source| PolyglotError::Io {
            path: path.clone(),
            source,
        })?;
        let (updated, removed) = delete_message_from_source(&content, key, format);
        if removed > 0 {
            std::fs::write(path, updated).map_err(|source| PolyglotError::Io {
                path: path.clone(),
                source,
            })?;
            total_removed += removed;
        }
    }
    Ok(total_removed)
}

fn delete_mf2_message(source: &str, target_key: &str) -> (String, usize) {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut remove_ranges: Vec<Range<usize>> = Vec::new();
    let mut comment_start: Option<usize> = None;
    let mut i = 0usize;

    while i < lines.len() {
        let stripped = strip_line_ending(lines[i]);
        if stripped.trim().is_empty() {
            comment_start = None;
            i += 1;
            continue;
        }
        if is_attached_single_comment(stripped) {
            if comment_start.is_none() {
                comment_start = Some(i);
            }
            i += 1;
            continue;
        }
        if !stripped.starts_with([' ', '\t']) && stripped.starts_with('#') {
            comment_start = None;
            i += 1;
            continue;
        }

        if let Some(key) = parse_top_level_key(stripped) {
            let block_start = comment_start.unwrap_or(i);
            comment_start = None;
            let block_end = find_mf2_block_end(&lines, i + 1);
            if key == target_key {
                remove_ranges.push(block_start..block_end);
            }
            i = block_end;
        } else {
            comment_start = None;
            i += 1;
        }
    }

    if remove_ranges.is_empty() {
        return (source.to_string(), 0);
    }
    let count = remove_ranges.len();
    (apply_line_removals(&lines, &remove_ranges), count)
}

fn delete_fluent_message(source: &str, target_key: &str) -> (String, usize) {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut remove_ranges: Vec<Range<usize>> = Vec::new();
    let mut comment_start: Option<usize> = None;
    let mut i = 0usize;

    while i < lines.len() {
        let stripped = strip_line_ending(lines[i]);
        if stripped.trim().is_empty() {
            comment_start = None;
            i += 1;
            continue;
        }
        if is_attached_single_comment(stripped) {
            if comment_start.is_none() {
                comment_start = Some(i);
            }
            i += 1;
            continue;
        }
        if !stripped.starts_with([' ', '\t']) && stripped.starts_with('#') {
            comment_start = None;
            i += 1;
            continue;
        }

        if let Some(key) = parse_top_level_key(stripped) {
            let block_start = comment_start.unwrap_or(i);
            comment_start = None;
            let block_end = find_fluent_block_end(&lines, i);
            if key == target_key {
                remove_ranges.push(block_start..block_end);
            }
            i = block_end;
        } else {
            comment_start = None;
            i += 1;
        }
    }

    if remove_ranges.is_empty() {
        return (source.to_string(), 0);
    }
    let count = remove_ranges.len();
    (apply_line_removals(&lines, &remove_ranges), count)
}

fn delete_fluent_attribute(source: &str, msg_id: &str, attr_name: &str) -> (String, usize) {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut remove_ranges: Vec<Range<usize>> = Vec::new();
    let mut comment_start: Option<usize> = None;
    let mut i = 0usize;

    while i < lines.len() {
        let stripped = strip_line_ending(lines[i]);
        if stripped.trim().is_empty() {
            comment_start = None;
            i += 1;
            continue;
        }
        if is_attached_single_comment(stripped) {
            if comment_start.is_none() {
                comment_start = Some(i);
            }
            i += 1;
            continue;
        }
        if !stripped.starts_with([' ', '\t']) && stripped.starts_with('#') {
            comment_start = None;
            i += 1;
            continue;
        }

        if let Some(key) = parse_top_level_key(stripped) {
            let block_start = comment_start.unwrap_or(i);
            comment_start = None;
            let block_end = find_fluent_block_end(&lines, i);
            if key == msg_id
                && let Some(range) =
                    find_fluent_attr_removal_range(&lines, block_start, i, block_end, attr_name)
            {
                remove_ranges.push(range);
            }
            i = block_end;
        } else {
            comment_start = None;
            i += 1;
        }
    }

    if remove_ranges.is_empty() {
        return (source.to_string(), 0);
    }
    let count = remove_ranges.len();
    (apply_line_removals(&lines, &remove_ranges), count)
}

fn find_fluent_attr_removal_range(
    lines: &[&str],
    block_start: usize,
    key_line: usize,
    block_end: usize,
    attr_name: &str,
) -> Option<Range<usize>> {
    let mut attrs: Vec<(String, Range<usize>)> = Vec::new();
    let mut idx = key_line + 1;
    while idx < block_end {
        let stripped = strip_line_ending(lines[idx]);
        if let Some(name) = parse_fluent_attr_name(stripped) {
            let attr_start = idx;
            let attr_end = find_fluent_attr_end(lines, idx, block_end);
            attrs.push((name.to_string(), attr_start..attr_end));
            idx = attr_end;
        } else {
            idx += 1;
        }
    }

    let target_range = attrs
        .iter()
        .find(|(n, _)| n == attr_name)
        .map(|(_, r)| r.clone())?;

    // Check if the parent message has a value or other attributes left; if not, delete the whole block.
    let key_stripped = strip_line_ending(lines[key_line]);
    let has_inline_val = key_stripped
        .split_once('=')
        .is_some_and(|(_, rhs)| !rhs.trim().is_empty());
    let first_attr_start = attrs.first().map(|(_, r)| r.start).unwrap_or(block_end);
    let has_multiline_val =
        (key_line + 1..first_attr_start).any(|l| !strip_line_ending(lines[l]).trim().is_empty());

    if !has_inline_val && !has_multiline_val && attrs.len() == 1 {
        Some(block_start..block_end)
    } else {
        Some(target_range)
    }
}

fn parse_fluent_attr_name(line: &str) -> Option<&str> {
    if !line.starts_with([' ', '\t']) {
        return None;
    }
    let trimmed = line.trim_start();
    let after_dot = trimmed.strip_prefix('.')?;
    let (name, _) = after_dot.split_once('=')?;
    let name = name.trim_end();
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        Some(name)
    } else {
        None
    }
}

fn find_fluent_attr_end(lines: &[&str], attr_line: usize, block_end: usize) -> usize {
    let mut brace_depth = net_brace_delta(strip_line_ending(lines[attr_line]));
    let mut idx = attr_line + 1;
    while idx < block_end {
        let stripped = strip_line_ending(lines[idx]);
        if brace_depth <= 0 && parse_fluent_attr_name(stripped).is_some() {
            break;
        }
        brace_depth = (brace_depth + net_brace_delta(stripped)).max(0);
        idx += 1;
    }
    // Trim trailing blank lines belonging between attributes or after the last attribute.
    while idx > attr_line + 1 && strip_line_ending(lines[idx - 1]).trim().is_empty() {
        idx -= 1;
    }
    idx
}

fn find_mf2_block_end(lines: &[&str], mut idx: usize) -> usize {
    let mut end = idx;
    while idx < lines.len() {
        let stripped = strip_line_ending(lines[idx]);
        if stripped.starts_with([' ', '\t']) {
            idx += 1;
            end = idx;
            continue;
        }
        if stripped.trim().is_empty() {
            let mut look = idx + 1;
            while look < lines.len() && strip_line_ending(lines[look]).trim().is_empty() {
                look += 1;
            }
            if look < lines.len() && strip_line_ending(lines[look]).starts_with([' ', '\t']) {
                idx += 1;
                continue;
            }
            break;
        }
        break;
    }
    end
}

fn find_fluent_block_end(lines: &[&str], key_line: usize) -> usize {
    let mut brace_depth = net_brace_delta(strip_line_ending(lines[key_line]));
    let mut idx = key_line + 1;
    let mut end = idx;

    while idx < lines.len() {
        let stripped = strip_line_ending(lines[idx]);
        if brace_depth > 0 {
            brace_depth = (brace_depth + net_brace_delta(stripped)).max(0);
            idx += 1;
            end = idx;
            continue;
        }
        if stripped.starts_with([' ', '\t']) {
            brace_depth = (brace_depth + net_brace_delta(stripped)).max(0);
            idx += 1;
            end = idx;
            continue;
        }
        if stripped.trim().is_empty() {
            let mut look = idx + 1;
            while look < lines.len() && strip_line_ending(lines[look]).trim().is_empty() {
                look += 1;
            }
            if look < lines.len() && strip_line_ending(lines[look]).starts_with([' ', '\t']) {
                idx += 1;
                continue;
            }
            break;
        }
        break;
    }
    end
}

fn net_brace_delta(line: &str) -> isize {
    let mut delta = 0isize;
    let mut in_string = false;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_string {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn is_attached_single_comment(line: &str) -> bool {
    !line.starts_with([' ', '\t']) && line.starts_with('#') && !line.starts_with("##")
}

fn parse_top_level_key(line: &str) -> Option<&str> {
    if line.starts_with([' ', '\t']) || line.starts_with('#') || line.starts_with('-') {
        return None;
    }
    let (lhs, _) = line.split_once('=')?;
    let key = lhs.trim_end();
    if key.is_empty() {
        return None;
    }
    let mut chars = key.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        Some(key)
    } else {
        None
    }
}

fn strip_line_ending(line: &str) -> &str {
    line.trim_end_matches(['\r', '\n'])
}

fn apply_line_removals(lines: &[&str], ranges: &[Range<usize>]) -> String {
    let mut keep = vec![true; lines.len()];
    for r in ranges {
        for flag in keep.iter_mut().take(r.end).skip(r.start) {
            *flag = false;
        }
        // Collapse a redundant blank line directly after a removed block when preceded by
        // either start-of-file or another blank line.
        let prev_is_blank_or_start = r.start == 0
            || keep[..r.start]
                .iter()
                .rposition(|&k| k)
                .is_none_or(|prev_ix| strip_line_ending(lines[prev_ix]).trim().is_empty());
        if prev_is_blank_or_start
            && r.end < lines.len()
            && strip_line_ending(lines[r.end]).trim().is_empty()
        {
            keep[r.end] = false;
        }
    }

    let mut out = String::new();
    for (idx, line) in lines.iter().enumerate() {
        if keep[idx] {
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletes_single_and_multiline_mf2_messages_with_attached_comments() {
        let src = concat!(
            "### Resource header\n\n",
            "# Greeting comment\n",
            "welcome = Hello, {$name}!\n\n",
            "# Multiline plural message\n",
            "items-count =\n",
            "    .input {$count :number}\n",
            "    .match $count\n",
            "    one {{{$count} item}}\n",
            "    *   {{{$count} items}}\n\n",
            "footer = Goodbye\n",
        );

        let (after_plural, removed) =
            delete_message_from_source(src, "items-count", SourceFormat::IcuV2);
        assert_eq!(removed, 1);
        assert!(after_plural.contains("### Resource header"));
        assert!(after_plural.contains("# Greeting comment\nwelcome = Hello, {$name}!"));
        assert!(!after_plural.contains("items-count"));
        assert!(!after_plural.contains(".input"));
        assert!(!after_plural.contains(".match"));
        assert!(!after_plural.contains("# Multiline plural message"));
        assert!(after_plural.contains("footer = Goodbye"));
    }

    #[test]
    fn deletes_multiline_fluent_select_with_column_zero_closing_brace_and_attributes() {
        let src = concat!(
            "### Header\n\n",
            "# Plural items\n",
            "inbox-count = { $count ->\n",
            "    [0] No messages\n",
            "    [one] { NUMBER($count) } message\n",
            "   *[other] { NUMBER($count) } messages\n",
            "}\n\n",
            "# Greeting with attr\n",
            "greeting = Hello\n",
            "    .tooltip = Tip text\n",
            "    .aria = Aria text\n",
        );

        let (after_select, removed) =
            delete_message_from_source(src, "inbox-count", SourceFormat::Fluent);
        assert_eq!(removed, 1);
        assert!(!after_select.contains("inbox-count"));
        assert!(!after_select.contains("[0] No messages"));
        assert!(!after_select.contains("}\n"));
        assert!(after_select.contains("greeting = Hello"));

        // Delete just one attribute from `greeting`.
        let (after_attr, attr_removed) =
            delete_message_from_source(&after_select, "greeting.tooltip", SourceFormat::Fluent);
        assert_eq!(attr_removed, 1);
        assert!(after_attr.contains("greeting = Hello"));
        assert!(!after_attr.contains(".tooltip"));
        assert!(after_attr.contains("    .aria = Aria text"));

        // Delete the entire `greeting` message including remaining attributes.
        let (after_msg, msg_removed) =
            delete_message_from_source(&after_attr, "greeting", SourceFormat::Fluent);
        assert_eq!(msg_removed, 1);
        assert!(!after_msg.contains("greeting"));
        assert!(!after_msg.contains(".aria"));
        assert!(after_msg.contains("### Header"));
    }
}
