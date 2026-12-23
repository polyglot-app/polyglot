//! Span-accurate deletion of individual messages (single-line and multiline declarations)
//! from ICU MessageFormat 2 (`.mf2`) source files.

use crate::config::SourceFormat;
use crate::error::PolyglotError;
use std::ops::Range;
use std::path::PathBuf;

/// Deletes all declarations of `key` from `source` (including multiline bodies, `.input`/`.match`
/// blocks and immediately attached `#` translator comments).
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
