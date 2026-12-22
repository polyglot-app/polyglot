//! Terminal rendering for compiler diagnostics and configuration parse errors
//! using `annotate-snippets` and `anstream`.

use annotate_snippets::renderer::DecorStyle;
use annotate_snippets::{AnnotationKind, Group, Level, Renderer, Snippet};
use polyglot_lib::{BuildReport, CompilerDiagnostic, PolyglotError, Severity, SpanInfo};
use std::collections::HashMap;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Writes all diagnostics in a [`BuildReport`] to `writer`.
pub fn write_build_report(
    writer: &mut dyn Write,
    report: &BuildReport,
    project_root: Option<&Path>,
    styled: bool,
) {
    let rendered = render_build_report(report, project_root, styled);
    if !rendered.is_empty() {
        let _ = write!(writer, "{rendered}");
    }
}

/// Renders all diagnostics in a [`BuildReport`] into a single string.
pub fn render_build_report(
    report: &BuildReport,
    project_root: Option<&Path>,
    styled: bool,
) -> String {
    let mut cache: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut out = String::new();
    for diag in report.all_diagnostics() {
        let block = render_diagnostic(diag, project_root, &mut cache, styled);
        if !block.is_empty() {
            out.push_str(&block);
            if !out.ends_with('\n') {
                out.push('\n');
            }
            out.push('\n');
        }
    }
    out
}

/// Renders a single [`CompilerDiagnostic`] using `annotate-snippets`.
pub fn render_diagnostic(
    diag: &CompilerDiagnostic,
    project_root: Option<&Path>,
    cache: &mut HashMap<PathBuf, Option<String>>,
    styled: bool,
) -> String {
    let level = match diag.severity {
        Severity::Error => Level::ERROR,
        Severity::Warning => Level::WARNING,
    };
    let title_text = format_diagnostic_title(diag);
    let mut group = Group::with_title(level.primary_title(title_text).id(diag.code.as_str()));

    let primary_span = diag.primary_span();
    let primary_file = primary_span.as_ref().and_then(|s| s.file.as_ref());

    // Pre-load primary and related sources into the cache so snippet references can borrow them.
    if let Some(path) = primary_file {
        ensure_cached(path, cache);
    }
    for rel in &diag.related {
        if let Some(path) = rel.span.file.as_ref() {
            ensure_cached(path, cache);
        }
    }

    let mut attached_related: Vec<bool> = vec![false; diag.related.len()];
    let mut display_paths: Vec<String> = Vec::new();

    if let Some(span) = &primary_span
        && let Some(path) = span.file.as_ref()
    {
        display_paths.push(display_path(path, project_root));
    }
    for rel in &diag.related {
        if let Some(path) = rel.span.file.as_ref() {
            display_paths.push(display_path(path, project_root));
        }
    }
    let mut path_iter = display_paths.iter();

    if let Some(span) = &primary_span
        && let Some(path) = span.file.as_ref()
        && let Some(origin) = path_iter.next()
        && let Some(source) = cache.get(path).and_then(|s| s.as_deref())
    {
        let mut snippet = Snippet::source(source).path(origin.as_str()).fold(true);
        if let Some(range) = resolve_byte_range(source, span) {
            let mut ann = AnnotationKind::Primary.span(range);
            if let Some(label) = &diag.primary_label {
                ann = ann.label(label.as_str());
            }
            snippet = snippet.annotation(ann);
        }
        // Attach same-file related annotations onto the primary snippet.
        for (idx, rel) in diag.related.iter().enumerate() {
            if rel.span.file.as_ref() == Some(path)
                && let Some(range) = resolve_byte_range(source, &rel.span)
            {
                snippet = snippet.annotation(
                    AnnotationKind::Context
                        .span(range)
                        .label(rel.label.as_str()),
                );
                attached_related[idx] = true;
            }
        }
        group = group.element(snippet);
    }

    // Attach remaining (cross-file or primary-less) related snippets.
    for (idx, rel) in diag.related.iter().enumerate() {
        let Some(path) = rel.span.file.as_ref() else {
            continue;
        };
        let Some(origin) = path_iter.next() else {
            continue;
        };
        if attached_related[idx] {
            continue;
        }
        if let Some(source) = cache.get(path).and_then(|s| s.as_deref()) {
            let mut snippet = Snippet::source(source).path(origin.as_str()).fold(true);
            if let Some(range) = resolve_byte_range(source, &rel.span) {
                snippet = snippet.annotation(
                    AnnotationKind::Context
                        .span(range)
                        .label(rel.label.as_str()),
                );
            }
            group = group.element(snippet);
        }
    }

    if let Some(help) = &diag.help {
        group = group.element(Level::HELP.message(help.as_str()));
    }

    make_renderer(styled).render(&[group])
}

/// Renders a [`PolyglotError::ConfigParse`] with `annotate-snippets` when possible.
pub fn render_config_error(err: &PolyglotError, styled: bool) -> Option<String> {
    let PolyglotError::ConfigParse { path, source } = err else {
        return None;
    };
    let raw = std::fs::read_to_string(path).ok()?;
    let normalized = normalize_newlines(&raw);
    let origin = path.display().to_string();
    let msg = source.message();
    let mut group = Group::with_title(
        Level::ERROR
            .primary_title(format!("failed to parse configuration: {msg}"))
            .id("E000"),
    );

    if let Some(span) = source.span() {
        let clamped = clamp_range(&normalized, span);
        let snippet = Snippet::source(normalized.as_str())
            .path(origin.as_str())
            .fold(true)
            .annotation(AnnotationKind::Primary.span(clamped).label(msg));
        group = group.element(snippet);
    }

    Some(make_renderer(styled).render(&[group]))
}

/// Writes a top-level CLI error to `writer`, using `annotate-snippets` for `polyglot.toml` parse errors.
pub fn write_top_level_error(writer: &mut dyn Write, err: &anyhow::Error, styled: bool) {
    if let Some(polyglot_err) = err.downcast_ref::<PolyglotError>()
        && let Some(rendered) = render_config_error(polyglot_err, styled)
    {
        let _ = writeln!(writer, "{rendered}");
        return;
    }
    let _ = writeln!(writer, "error: {err:#}");
}

fn make_renderer(styled: bool) -> Renderer {
    let renderer = if styled {
        Renderer::styled()
    } else {
        Renderer::plain()
    };
    renderer.decor_style(DecorStyle::Unicode)
}

fn format_diagnostic_title(diag: &CompilerDiagnostic) -> String {
    let mut prefix = String::new();
    if let Some(target_id) = &diag.target_id {
        prefix.push_str(&format!("[target:{target_id}]"));
    }
    if let Some(locale) = &diag.locale {
        prefix.push_str(&format!("[{locale}]"));
    }
    if let Some(msg_id) = &diag.message_id {
        if !prefix.is_empty() {
            prefix.push(' ');
        }
        prefix.push_str(&format!("({msg_id})"));
    }
    if prefix.is_empty() {
        diag.message.clone()
    } else {
        format!("{prefix} {}", diag.message)
    }
}

fn ensure_cached(path: &Path, cache: &mut HashMap<PathBuf, Option<String>>) {
    if cache.contains_key(path) {
        return;
    }
    let content = std::fs::read_to_string(path)
        .ok()
        .map(|s| normalize_newlines(&s));
    cache.insert(path.to_path_buf(), content);
}

fn normalize_newlines(source: &str) -> String {
    if source.contains('\r') {
        source.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        source.to_string()
    }
}

fn display_path(path: &Path, project_root: Option<&Path>) -> String {
    if let Some(root) = project_root
        && let Ok(rel) = path.strip_prefix(root)
    {
        return rel.display().to_string();
    }
    path.display().to_string()
}

fn resolve_byte_range(source: &str, span: &SpanInfo) -> Option<Range<usize>> {
    if let Some(range) = &span.byte_range {
        return Some(clamp_range(source, range.clone()));
    }
    let line = span.line?;
    let col = span.column.unwrap_or(1);
    line_col_to_byte_range(source, line, col)
}

fn clamp_range(source: &str, range: Range<usize>) -> Range<usize> {
    let len = source.len();
    let mut start = range.start.min(len);
    let mut end = range.end.min(len);
    while start > 0 && !source.is_char_boundary(start) {
        start -= 1;
    }
    while end < len && !source.is_char_boundary(end) {
        end += 1;
    }
    if end < start {
        end = start;
    }
    if start == end && start < len {
        let ch_len = source[start..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(0);
        end = (start + ch_len).min(len);
    }
    start..end
}

fn line_col_to_byte_range(
    source: &str,
    line_1based: usize,
    col_1based: usize,
) -> Option<Range<usize>> {
    if line_1based == 0 || source.is_empty() {
        return None;
    }
    let mut offset = 0usize;
    for (idx, raw_line) in source.split('\n').enumerate() {
        if idx + 1 == line_1based {
            let target_col = col_1based.saturating_sub(1);
            let start_in_line = raw_line
                .char_indices()
                .nth(target_col)
                .map(|(i, _)| i)
                .unwrap_or(raw_line.len());
            let rest = &raw_line[start_in_line..];
            let token_len = rest
                .char_indices()
                .find(|(_, c)| c.is_whitespace() || *c == '=')
                .map(|(i, _)| i)
                .unwrap_or(rest.len());
            let start = offset + start_in_line;
            let end = if token_len > 0 {
                start + token_len
            } else {
                start + rest.chars().next().map(char::len_utf8).unwrap_or(0)
            };
            return Some(clamp_range(source, start..end));
        }
        offset += raw_line.len() + 1;
    }
    None
}
